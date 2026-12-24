//! What the check of a body can prove, prepared only when something in the body needs a proof.

use std::collections::BTreeSet;

use bray_bound_tree::BoundUnitKey;
use bray_checker::flow::{
    BodyOwnership, BodyTypes, ConstantCallee, ContainedParts, KnownCallees, Obligations, SourceCount,
    calls_with_evident_requirements, calls_with_requirements, calls_with_trusted_guarantees, changed_types,
    cleanups_promise, evaluates_trusted, gets_trusted_evidence, limits_writes, transfers_values, uses_raw_memory,
};
use bray_ir::MirOperationId;

use super::super::Compilation;
use super::borrows::TypeContents;
use super::clauses::OwnClauses;
use super::conditions::constant_condition;
use super::elaboration::BodyAnalysis;
use super::ended::EndedTypes;
use super::receiver::is_cleanup_body;
use crate::fact::{CancellationToken, FactQueryError};

/// What a body can prove, and what its own declaration states.
pub(super) struct BodyProofs<'a> {
    pub(super) own_clauses: &'a OwnClauses,
    pub(super) has_postconditions: bool,
    /// Whether the body runs at compile time, so it proves even the asserted requirements of its calls.
    pub(super) compile_time: bool,
    pub(super) ended: &'a EndedTypes,
    /// Whether a proof can use the size limit, which depends on the width of a pointer.
    pub(super) reads_pointer_width: bool,
    pub(super) ownership: &'a BodyOwnership<'a>,
    pub(super) obligations: &'a Obligations<'a>,
}

/// What needs the proofs of a body.
#[derive(Clone, Copy)]
pub(super) enum ProofUse<'a> {
    /// The body itself, when something in it needs a proof.
    Body,
    /// The clauses that hold for the body only where a guard does.
    Guards,
    /// The check that a cursor ends, which also speaks of the cursor's `remaining` function when it has its own.
    Cursor {
        remaining: Option<ConstantCallee>,
        /// The calls that take an element from another cursor that ends.
        steps: &'a BTreeSet<MirOperationId>,
    },
}

impl ProofUse<'_> {
    const fn named(self) -> Option<ConstantCallee> {
        match self {
            Self::Body | Self::Guards => None,
            Self::Cursor { remaining, .. } => remaining,
        }
    }
}

impl Compilation {
    /// Derives what a body can prove.
    pub(super) fn with_proofs<T>(
        &self,
        analysis: &BodyAnalysis<'_>,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
        check: impl FnOnce(&BodyProofs<'_>) -> Result<T, FactQueryError>,
    ) -> Result<T, FactQueryError> {
        self.with_proofs_when(analysis, key, ProofUse::Body, cancellation, check)
    }

    /// Like `with_proofs`, for proofs that `used` describes.
    pub(super) fn with_proofs_when<T>(
        &self,
        analysis: &BodyAnalysis<'_>,
        key: &BoundUnitKey,
        used: ProofUse<'_>,
        cancellation: &CancellationToken,
        check: impl FnOnce(&BodyProofs<'_>) -> Result<T, FactQueryError>,
    ) -> Result<T, FactQueryError> {
        let BodyAnalysis { mir, facts, loans, terms, .. } = *analysis;
        let constants = self.semantic_value_store()?;

        let ended = self.ended_types(
            mir,
            facts,
            self.can_wait(key, cancellation)?,
            &analysis.scope.known(key),
            cancellation,
        )?;

        let compile_time = self.proves_requirements(key, cancellation)?;

        let own_clauses = self.own_clauses(key, loans.declared_writes(), analysis.scope, cancellation)?;
        let has_postconditions = own_clauses.has_postconditions;
        let ownership = BodyOwnership::new(mir, facts, loans);

        // These need proofs, so other bodies skip their clauses: postconditions, also those about isolation, execution
        // promises, the requirements of calls, the completion of finalizers, asserted checks, what must hold at the end of
        // some blocks, union payloads, borrows of elements, trusted evidence about the values that end, copies and partial
        // moves of values that the body's trusted requirements speak of and what a finalizer or a destructor requires.
        let needs_proofs = matches!(used, ProofUse::Guards | ProofUse::Cursor { .. })
            || own_clauses.needs_proofs()
            || loans.states_isolation()
            || (is_cleanup_body(key) && !own_clauses.requires.is_empty())
            || (transfers_values(mir)
                && own_clauses
                    .as_body_clauses(compile_time)
                    .state_trusted_entry(constants)
                    .map_err(FactQueryError::SemanticValueStore)?)
            || !ended.finalizers.is_empty()
            || !mir.asserted_checks().is_empty()
            || !mir.required_proofs().is_empty()
            || ownership.needs_proofs()
            || calls_with_requirements(mir, compile_time)
            || calls_with_evident_requirements(mir)
            || calls_with_trusted_guarantees(mir)
            || key.is_type_requirement()
            || !self.type_requirements(changed_types(mir, constants), cancellation)?.is_empty();

        let mut own_clauses = if needs_proofs {
            let mut own_clauses = self.with_input_types(own_clauses, key, cancellation)?;

            own_clauses.constraints = self.constraint_conditions(key, cancellation)?;

            own_clauses
                .constraints
                .extend(analysis.scope.guards().iter().filter_map(constant_condition));

            // What the body receives tells it about the thread it runs on.
            let held = self.held_thread_conditions(&own_clauses.inputs, cancellation)?;
            let entry = [&own_clauses.requires[..], &held].concat();

            own_clauses.constraints.extend(held);
            own_clauses.constraints.extend(self.known_thread(key, &entry, cancellation)?);

            own_clauses
        } else {
            OwnClauses::default()
        };

        let (types, callees) = if needs_proofs {
            let counts = self.source_counts(mir, analysis.context, cancellation)?;

            let counting = counts.values().filter_map(|count| match count {
                SourceCount::Remaining(remaining) => Some(remaining.callee()),
                SourceCount::Range => None,
            });

            let named = counting.chain(used.named()).collect::<Vec<_>>();

            let (types, callees) = self.proof_types(analysis, &mut own_clauses, compile_time, &named, cancellation)?;

            (types.with_source_counts(counts), callees)
        } else {
            Default::default()
        };

        let types = match used {
            ProofUse::Cursor { steps, .. } => types.with_finite_steps(steps.clone()),
            _ if !own_clauses.promises.promises.is_empty() => {
                types.with_finite_steps(self.finite_steps(mir, analysis, cancellation)?)
            }
            _ => types,
        };

        let types = if own_clauses.vouched.is_empty() {
            types
        } else {
            types.with_reporting_ends(self.reporting_ends(analysis, key, cancellation)?)
        };

        let clauses = own_clauses.as_body_clauses(compile_time);

        check(&BodyProofs {
            own_clauses: &own_clauses,
            has_postconditions,
            compile_time,
            ended: &ended,
            reads_pointer_width: types.reads_pointer_width(),
            ownership: &ownership,
            obligations: &Obligations::new(mir, facts, terms, constants, clauses, types, &callees),
        })
    }

    /// Returns what the proofs of a body know about the types of its values and about the `const` functions that they
    /// speak of, and adds what those types require to `own_clauses`.
    pub(super) fn proof_types(
        &self,
        analysis: &BodyAnalysis<'_>,
        own_clauses: &mut OwnClauses,
        compile_time: bool,
        named: &[ConstantCallee],
        cancellation: &CancellationToken,
    ) -> Result<(BodyTypes, KnownCallees), FactQueryError> {
        let BodyAnalysis { mir, loans, predicates, .. } = *analysis;
        let constants = self.semantic_value_store()?;
        let traits = self.requiring_traits(analysis.context, cancellation)?;

        // The body can break what values require that lie in others, also where it doesn't name them. For that it has to
        // work with raw memory itself, or call what says that a trusted condition is false.
        let contained = if uses_raw_memory(mir) || calls_with_trusted_guarantees(mir) {
            let held = mir.storages().iter().map(|storage| storage.ty());
            let held = held.chain(mir.values().iter().map(|value| value.ty()));

            self.parts_with_trusted_requirements(held, cancellation)?
        } else {
            ContainedParts::new()
        };

        // What a type requires can speak of values of other types, which require something too.
        let (types, callees) = loop {
            let clauses = own_clauses.as_body_clauses(compile_time);
            let callees = self.known_callees(analysis, &clauses, named, cancellation)?;
            let context = self.checker_context_for(analysis.context.key(), cancellation)?;

            let types = BodyTypes::new(
                &context,
                mir,
                &clauses,
                predicates.values(),
                &callees,
                loans.shared_change_parts(),
                &contained,
            )?;

            let described = types.described().iter().copied();
            let mut required = self.type_requirements(described.clone(), cancellation)?;

            self.add_trait_requirements(&mut required, described, &traits, analysis.context.key(), cancellation)?;

            if required == own_clauses.types {
                break (types, callees);
            }

            own_clauses.types = required;
        };

        let types = if cleanups_promise(mir) {
            let reference_free = self.types_without(types.described(), TypeContents::references())?;

            types.with_reference_free(reference_free)
        } else {
            types
        };

        let clauses = own_clauses.as_body_clauses(compile_time);

        // Only trusted evidence and write sets speak of raw memory. Evidence can say that a value is finished, or in a
        // finalizer or a destructor which values are parts of its receiver. A call of a trusted predicate stands for the
        // trusted condition.
        let types = if calls_with_evident_requirements(mir)
            || evaluates_trusted(constants, predicates.values())
            || clauses.promise_evident_conditions()
            || clauses.require_trusted_of_values()
            || clauses
                .state_trusted_entry(constants)
                .map_err(FactQueryError::SemanticValueStore)?
            || clauses
                .require_storage_of_values(constants)
                .map_err(FactQueryError::SemanticValueStore)?
            || limits_writes(clauses.promises)
            || gets_trusted_evidence(mir, &callees)
        {
            self.with_trusted_types(types, analysis, &clauses, &callees, cancellation)?
        } else {
            types
        };

        Ok((types, callees))
    }
}
