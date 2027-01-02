//! The operations and the routes of a body that could break a promise.

use std::collections::{BTreeMap, BTreeSet};

use bray_declarations::SyntaxAnchor;
use bray_diagnostics::DiagnosticExecutionProofFailure as Cause;
use bray_ir::{
    MirAsyncOperation, MirBinaryOperator, MirBlockId, MirCall, MirCallTarget, MirCleanupReport, MirOperationId,
    MirOperationKind, MirPlaceEffect, MirProjection, MirProjectionKind, MirSourceAnchor, MirStorageId, MirStorageKind,
    MirTerminatorKind, MirTextOperationKind, MirUnaryOperator, MirUnit, possible_routes,
};
use bray_symbols::{CallFacts, ExecutionProperty};

use super::model::{Breach, CalledCode, Excuse, ExecutionPromise, PromisedEffect, PromisedEntries};
use super::reach::{start, taken_routes};
use crate::flow::dataflow::BodyLocation;
use crate::flow::facts::BodyFacts;
use crate::flow::loans::BodyLoans;
use crate::flow::terms::{BodyTerms, calculates_exactly, calls_constant, stops_the_body};

/// Finds what could break the execution promises of a body.
pub struct PromiseScan<'body> {
    pub(super) unit: &'body MirUnit,
    pub(super) facts: &'body BodyFacts,
    pub(super) loans: &'body BodyLoans<'body>,
    pub(super) terms: &'body BodyTerms<'body>,
    pub(super) code: &'body CalledCode<'body>,
    /// The block where the promised execution starts.
    pub(super) start: MirBlockId,
    /// The terminators with other routes in a `total` execution, where nothing reports anything. What may report is a
    /// breach of its own.
    pub(super) quiet_routes: BTreeMap<MirBlockId, MirTerminatorKind>,
    /// The terminators with other routes in any execution.
    pub(super) routes: BTreeMap<MirBlockId, MirTerminatorKind>,
    /// Whether the body is that of a `const` function.
    pub(super) is_constant: bool,
    /// The operators in the source whose results nothing checks at run time.
    pub(super) unchecked_operators: BTreeSet<SyntaxAnchor>,
}

impl<'body> PromiseScan<'body> {
    /// Prepares the scan of one body.
    pub fn new(
        unit: &'body MirUnit,
        facts: &'body BodyFacts,
        loans: &'body BodyLoans<'body>,
        terms: &'body BodyTerms<'body>,
        code: &'body CalledCode<'body>,
    ) -> Self {
        Self {
            unit,
            facts,
            loans,
            terms,
            code,
            start: start(unit),
            quiet_routes: possible_routes(unit, &|_, _| MirCleanupReport::Nothing),
            routes: taken_routes(unit, terms, code.reporting_ends),
            is_constant: false,
            unchecked_operators: BTreeSet::new(),
        }
    }

    /// Records whether the body is that of a `const` function.
    pub fn with_constness(self, is_constant: bool) -> Self {
        Self { is_constant, ..self }
    }

    /// Records the operators in the source whose results nothing checks at run time. The proofs have to show that each
    /// of them fits its type.
    pub fn with_unchecked_operators(self, unchecked_operators: BTreeSet<SyntaxAnchor>) -> Self {
        Self { unchecked_operators, ..self }
    }

    /// Finds what could break some promises, apart from the ends of values.
    pub fn breaches(&self, promises: &[ExecutionPromise]) -> Vec<Breach> {
        let mut found = Vec::new();
        let effects = promises.iter().map(|promise| &promise.effect).collect::<BTreeSet<_>>();

        for effect in &effects {
            match effect {
                PromisedEffect::Constant => self.constant(effects.contains(&PromisedEffect::Total), &mut found),
                PromisedEffect::Total => self.total(&mut found),
                PromisedEffect::Capacity => self.capacity(&mut found),
                PromisedEffect::Confined => self.confined(&mut found),
                PromisedEffect::Writes(permitted) => self.writes(permitted, &mut found),
            }
        }

        found
    }

    /// Whether an operation at `source` applies an operator whose result nothing checks. The compiler also counts
    /// elements, and its counts always fit.
    fn is_unchecked(&self, source: &MirSourceAnchor) -> bool {
        matches!(source, MirSourceAnchor::Source(origin) if self.unchecked_operators.contains(&origin.source_anchor()))
    }

    fn total(&self, found: &mut Vec<Breach>) {
        let unit = self.unit;
        let blocks = self.reached_blocks(&PromisedEffect::Total);

        // A condition calculates with exact integers, and each number that it hands on has to fit its type.
        let is_exact = calculates_exactly(unit);

        let out_of_range = if is_exact {
            Cause::Unproven
        } else {
            Cause::Panic
        };

        let mut add = |location, (cause, excuse)| {
            found.push(Breach {
                location,
                effect: PromisedEffect::Total,
                cause,
                excuse,
            });
        };

        for block in &blocks {
            let data = unit.block(*block).expect("a reached block belongs to its body");

            for id in data.operations() {
                let operation = unit.operation(*id).expect("a block lists operations of its body");
                let kind = operation.kind();

                let mut indexes = false;

                kind.for_each_place_effect(|_, projections, effect| indexes |= selects_element(projections, effect));

                let is_limited = match kind {
                    MirOperationKind::Binary { operator, .. } => is_restricted(*operator),
                    MirOperationKind::Unary { .. } => false,
                    _ => is_exact,
                };

                if indexes || is_limited {
                    add(BodyLocation::Operation(*id), (out_of_range, Excuse::InRange));
                }

                if overflows(kind) && self.is_unchecked(operation.source()) {
                    add(BodyLocation::Operation(*id), (Cause::Panic, Excuse::Fits));
                }

                if let Some(breach) = self.operation(*id, kind, &PromisedEffect::Total) {
                    add(BodyLocation::Operation(*id), breach);
                }
            }

            let location = BodyLocation::Terminator(*block);
            let kind = data.terminator().kind();
            let mut indexes = false;

            kind.for_each_place_effect(|_, projections, effect| indexes |= selects_element(projections, effect));

            if indexes || is_exact {
                add(location, (out_of_range, Excuse::InRange));
            }

            let cause = match kind {
                MirTerminatorKind::Panic { .. } if self.panic_escapes(*block) => Some(Cause::Panic),
                MirTerminatorKind::CancelCurrentRun { .. } => Some(Cause::Cancellation),
                MirTerminatorKind::Suspend { .. }
                | MirTerminatorKind::InlineAssembly(_)
                | MirTerminatorKind::ForwardRunResult { .. } => Some(Cause::Unproven),
                _ => None,
            };

            if let Some(cause) = cause {
                add(location, (cause, Excuse::Unreached));
            }
        }

        for cycle in self.cycles(&blocks) {
            let start = self.facts.first(cycle.keys().copied());

            add(BodyLocation::Terminator(start), (Cause::UnboundedLoop, Excuse::Ends(cycle)));
        }
    }

    /// Finds what could need cleanup capacity for an owner that it creates.
    fn capacity(&self, found: &mut Vec<Breach>) {
        let effect = PromisedEffect::Capacity;

        for block in self.reached_blocks(&effect) {
            let data = self.unit.block(block).expect("a reached block belongs to its body");

            for id in data.operations() {
                let kind = self.unit.operation(*id).expect("a block lists operations of its body").kind();

                if let Some((cause, excuse)) = self.operation(*id, kind, &effect) {
                    found.push(Breach {
                        location: BodyLocation::Operation(*id),
                        effect: effect.clone(),
                        cause,
                        excuse,
                    });
                }
            }
        }
    }

    /// Finds what could use more than the inputs and the storage of the body.
    fn confined(&self, found: &mut Vec<Breach>) {
        let effect = PromisedEffect::Confined;

        for block in self.reached_blocks(&effect) {
            let data = self.unit.block(block).expect("a reached block belongs to its body");

            let mut add = |location, (cause, excuse)| {
                found.push(Breach { location, effect: effect.clone(), cause, excuse });
            };

            for id in data.operations() {
                let kind = self.unit.operation(*id).expect("a block lists operations of its body").kind();

                if let Some(breach) = self.operation(*id, kind, &effect) {
                    add(BodyLocation::Operation(*id), breach);
                }
            }

            // A cancellation only arrives through something that observes it, which is a breach of its own.
            if stops_the_body(data.terminator().kind()) {
                add(BodyLocation::Terminator(block), (Cause::Unproven, Excuse::Unreached));
            }
        }
    }

    /// Returns how an operation could break a limit by what it runs.
    pub(super) fn operation(
        &self,
        id: MirOperationId,
        kind: &MirOperationKind,
        effect: &PromisedEffect,
    ) -> Option<(Cause, Excuse)> {
        let property = limiting_property(effect);

        let keeps = match kind {
            MirOperationKind::Call(call) => return self.call(id, call, effect),
            MirOperationKind::AdmitOutgoing { .. } | MirOperationKind::DischargeOutgoing { .. } => {
                *effect != PromisedEffect::Capacity
            }
            _ if *effect == PromisedEffect::Capacity => true,
            MirOperationKind::Memory(memory) => crate::memory::execution::guarantees(memory.kind(), property),
            // These allocate or release text.
            MirOperationKind::Text(text) => {
                !matches!(text.kind(), MirTextOperationKind::FromUtf8 | MirTextOperationKind::Release)
            }
            // An async body hands over its result this way.
            MirOperationKind::Async(MirAsyncOperation::PublishTerminalState { .. }) => true,
            MirOperationKind::Async(_)
            | MirOperationKind::Host(_)
            | MirOperationKind::ReleaseBuffer { .. }
            | MirOperationKind::ReleaseOwnedStorage { .. }
            | MirOperationKind::Destroy { .. } => false,
            // The cleanup plan says which of the candidates end a value.
            MirOperationKind::Cleanup { .. }
            | MirOperationKind::SuppressReport { .. }
            | MirOperationKind::ReportPanic { .. }
            | MirOperationKind::PlacePanic { .. }
            | MirOperationKind::AnonymousCallable(_)
            | MirOperationKind::DeclaredCallable(_)
            | MirOperationKind::Store { .. }
            | MirOperationKind::Borrow { .. }
            | MirOperationKind::SliceLength(_)
            | MirOperationKind::TraitView { .. }
            | MirOperationKind::TraitViewMethod { .. }
            | MirOperationKind::Unary { .. }
            | MirOperationKind::Binary { .. }
            | MirOperationKind::Aggregate(_)
            | MirOperationKind::Construct(_)
            | MirOperationKind::Convert { .. }
            | MirOperationKind::Elements(_)
            | MirOperationKind::NumericConversion { .. }
            | MirOperationKind::NullableQuery(_)
            | MirOperationKind::PatternProjection { .. }
            | MirOperationKind::PanicReport { .. } => true,
        };

        (!keeps).then_some((Cause::Unproven, Excuse::Unreached))
    }

    /// Returns how a call could break a limit. Only what the callee declares counts.
    fn call(&self, id: MirOperationId, call: &MirCall, effect: &PromisedEffect) -> Option<(Cause, Excuse)> {
        let property = limiting_property(effect);

        match call.target() {
            // A predicate is checked to observe only.
            MirCallTarget::Predicate(_) => return None,
            MirCallTarget::Runtime(runtime) if runtime.is_cleanup_shield() => return None,
            _ => {}
        }

        let Some(behaviors) = call.phase_behaviors() else {
            // A default value keeps what its body keeps, also one that a call reads from the table of a trait view.
            let facts = self.code.defaults.get(&id);

            let keeps = if *effect == PromisedEffect::Capacity {
                !facts.is_some_and(CallFacts::needs_capacity)
            } else {
                facts.is_some_and(|facts| facts.keeps_apart_from_capacity(property))
            };

            return (!keeps).then_some((Cause::MissingEvidence, Excuse::Unreached));
        };

        // An async call makes a frame, which its own body doesn't speak of.
        if !matches!(call.result(), bray_bound_tree::BoundCallResult::Immediate(_)) {
            return Some((Cause::Unproven, Excuse::Unreached));
        }

        let body = behaviors.body();

        if body.promises(property) {
            return None;
        }

        let is_constant = calls_constant(self.unit, self.loans.loans.values(), call);

        // Only cleanup capacity keeps a `const` function from ending normally or from being `confined`. Any other callee
        // that needs capacity doesn't promise to end normally either. A `const` function only creates such an owner for its
        // result.
        match effect {
            PromisedEffect::Capacity if !is_constant || !self.code.owner_results.contains(&id) => return None,
            PromisedEffect::Total | PromisedEffect::Confined if is_constant => return None,
            _ => {}
        }

        // The declaration that the call selects has promises of its own.
        let declared = self.code.promised.get(&(id, property)).into_iter().flatten().cloned();

        let stated = body
            .settled_promises()
            .filter(|promise| promise.promises(property))
            .filter_map(|promise| promise.entry().iter().map(|entry| entry.condition()).collect());

        let entries = declared.chain(stated).collect::<PromisedEntries>();

        if !entries.is_empty() {
            return Some((Cause::Unproven, Excuse::Promised(entries)));
        }

        let cause = match call.target() {
            MirCallTarget::Indirect { .. } => Cause::ContractMismatch,
            _ => Cause::MissingEvidence,
        };

        Some((cause, Excuse::Unreached))
    }

    /// Whether a storage belongs to the program rather than to one execution of the body.
    pub(super) fn is_shared_storage(&self, storage: MirStorageId) -> bool {
        matches!(
            self.unit
                .storage(storage)
                .expect("an accessed storage belongs to its body")
                .kind(),
            MirStorageKind::Static(_) | MirStorageKind::NativeStatic(_)
        )
    }
}

/// Returns the property of a callee that keeps a limit on what runs.
fn limiting_property(effect: &PromisedEffect) -> ExecutionProperty {
    effect.kept_by().expect("what the compiler can evaluate has a scan of its own")
}

/// Whether an operator on integers is defined for some operands only.
const fn is_restricted(operator: MirBinaryOperator) -> bool {
    matches!(
        operator,
        MirBinaryOperator::Divide
            | MirBinaryOperator::Remainder
            | MirBinaryOperator::Exponentiate
            | MirBinaryOperator::ShiftLeft
            | MirBinaryOperator::ShiftRight
    )
}

/// Whether an operation applies an operator whose exact result may not fit the type of its operands.
const fn overflows(operation: &MirOperationKind) -> bool {
    matches!(
        operation,
        MirOperationKind::Binary {
            operator: MirBinaryOperator::Add
                | MirBinaryOperator::Subtract
                | MirBinaryOperator::Multiply
                | MirBinaryOperator::Exponentiate,
            ..
        } | MirOperationKind::Unary { operator: MirUnaryOperator::Negate, .. }
    )
}

/// Whether an effect is on an element or a range that the source selects. Only the compiler fills an element that holds
/// nothing, and it counts the elements itself.
pub(in crate::flow) fn selects_element(projections: &[MirProjection], effect: MirPlaceEffect) -> bool {
    !matches!(effect, MirPlaceEffect::Initialize | MirPlaceEffect::Measure) && projections.iter().any(selects)
}

/// Whether a projection selects an element or a range.
pub(in crate::flow) const fn selects(projection: &MirProjection) -> bool {
    matches!(
        projection.kind(),
        MirProjectionKind::Index(_)
            | MirProjectionKind::Slice { .. }
            | MirProjectionKind::ElementFromStart(_)
            | MirProjectionKind::ElementFromEnd(_)
    )
}
