use std::collections::BTreeMap;
use std::sync::Arc;

use bray_bound_tree::{BoundReferenceTarget, BoundUnitKey};
use bray_checker::{ExecutionCondition, execution_condition_term};
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_source::SourceSpan;
use bray_symbols::{
    AnySymbolId, CallableExecutionContract, CallableExecutionDomain, CallableInstanceData, ConstantBinaryOperation,
    ConstantTermData, ConstantTermId, SymbolOrdinal,
};

use crate::compilation::{
    Compilation, SemanticDataKind, SemanticQueryContext, SemanticQueryFailure, SemanticQueryViolation,
};
use crate::fact::{CancellationToken, FactQueryError};

/// The conditions of one entry domain as constant terms over the callable's inputs.
pub(in crate::compilation) struct DomainConditions {
    /// What must hold when the callable starts.
    pub(in crate::compilation) entry: Vec<ConstantTermId>,
    /// What holds when it completes, by the clause that states it.
    pub(super) postconditions: BTreeMap<SourceSpan, ConstantTermId>,
}

impl Compilation {
    /// Returns the execution promises that a callable's declaration makes, for its generic arguments. Whether the
    /// callable keeps them is for the check of its own body.
    pub(in crate::compilation) fn declared_execution_contract(
        &self,
        callable: CallableInstanceData,
        cancellation: &CancellationToken,
    ) -> Result<CallableExecutionContract, FactQueryError> {
        let symbol = callable.definition().symbol();

        let Some(owner) = self.execution_contract_owner(symbol)? else {
            // The package that declares the callable reports the problems of its contract.
            return self.imported_execution_contract(callable, &mut DiagnosticBag::new(), cancellation);
        };

        let declaration = self.execution_declaration(owner.source().syntax())?;
        let inputs = self.execution_callable_inputs(symbol, cancellation)?;
        let mut domains = Vec::new();
        let mut postconditions = 0;

        for (index, domain) in declaration.value().domains().iter().enumerate() {
            let anchors = declaration
                .value()
                .requirements()
                .iter()
                .chain(&domain.guards)
                .copied()
                .collect::<Vec<_>>();

            let (conditions, diagnostics) = self
                .domain_conditions(&owner, &inputs, &anchors, &domain.postconditions, &|_| true, cancellation)?
                .into_parts();

            // A domain whose conditions have no term promises nothing that a caller could rely on.
            if diagnostics.has_errors() {
                continue;
            }

            let posts = conditions
                .postconditions
                .into_values()
                .map(|term| {
                    let ordinal = evidence_ordinal(symbol, postconditions)?;

                    postconditions += 1;

                    Ok((ordinal, term))
                })
                .collect::<Result<Vec<_>, FactQueryError>>()?;

            domains.push(CallableExecutionDomain {
                ordinal: evidence_ordinal(symbol, index)?,
                entry: conditions.entry.into(),
                properties: domain.properties.iter().map(|property| property.property).collect(),
                postconditions: posts.into(),
            });
        }

        let contract = CallableExecutionContract { domains: domains.into(), evidence: Arc::from([]) };

        self.semantic_value_store()?
            .substitute_value(&contract, callable.substitution())
            .map_err(FactQueryError::SemanticValueStore)
    }

    /// Returns the conditions of one entry domain. `retained` selects the postconditions to keep by their source: a
    /// clause's own, or that of one of its asserted entries.
    pub(in crate::compilation) fn domain_conditions(
        &self,
        owner: &BoundUnitKey,
        inputs: &[BoundReferenceTarget],
        entry: &[SyntaxAnchor],
        postconditions: &[SyntaxAnchor],
        retained: &dyn Fn(SourceSpan) -> bool,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<DomainConditions>, FactQueryError> {
        let boolean = self.target_property_type(bray_target::TargetPropertyKind::ScalarBool)?;
        let values = self.semantic_value_store()?;

        let (entry, mut diagnostics) = self.execution_condition_inputs(owner, entry, cancellation)?.into_parts();

        let clauses = postconditions
            .iter()
            .copied()
            .filter(|clause| retained(SourceSpan::new(clause.source_id(), clause.range())))
            .collect::<Vec<_>>();

        let (posts, post_diagnostics) = self.execution_condition_inputs(owner, &clauses, cancellation)?.into_parts();

        diagnostics.add_range(post_diagnostics);

        let mut term = |condition: &ExecutionCondition, source| {
            let term = execution_condition_term(values, condition, inputs, boolean)
                .map_err(FactQueryError::SemanticValueStore)?;

            if term.is_none() {
                diagnostics.add(super::failure::unrepresentable_condition_diagnostic(source));
            }

            Ok::<_, FactQueryError>(term)
        };

        let mut conditions = DomainConditions { entry: Vec::new(), postconditions: BTreeMap::new() };

        for (condition, source) in entry {
            conditions.entry.extend(term(&condition, source)?);
        }

        // An asserted entry that the body doesn't prove is checked at runtime. It has no proof to keep.
        for (condition, source) in posts.into_iter().filter(|(_, source)| retained(*source)) {
            let Some(right) = term(&condition, source)? else {
                continue;
            };

            let joined = match conditions.postconditions.get(&source) {
                Some(left) => values
                    .intern_constant_term(ConstantTermData::Binary {
                        operation: ConstantBinaryOperation::LogicalAnd,
                        left: *left,
                        right,
                    })
                    .map_err(FactQueryError::SemanticValueStore)?,
                None => right,
            };

            conditions.postconditions.insert(source, joined);
        }

        // Asserted entries have their own sources. A clause of only asserted entries holds trivially.
        for clause in clauses {
            let source = SourceSpan::new(clause.source_id(), clause.range());

            if let std::collections::btree_map::Entry::Vacant(entry) = conditions.postconditions.entry(source) {
                let holds = execution_condition_term(values, &ExecutionCondition::boolean(true), inputs, boolean)
                    .map_err(FactQueryError::SemanticValueStore)?
                    .expect("a Boolean literal is a portable completion condition");

                entry.insert(holds);
            }
        }

        Ok(DiagnosticResult::new(conditions, diagnostics))
    }
}

pub(super) fn evidence_ordinal(symbol: AnySymbolId, index: usize) -> Result<SymbolOrdinal, FactQueryError> {
    u32::try_from(index).map(SymbolOrdinal::new).map_err(|_| {
        SemanticQueryFailure::contract(
            SemanticQueryContext::Symbol(symbol),
            SemanticQueryViolation::CapacityExceeded {
                data: SemanticDataKind::ExecutionEvidence,
                value: index,
            },
        )
        .into()
    })
}
