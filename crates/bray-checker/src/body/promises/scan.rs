//! The operations and the routes of a body that could break a promise.

use std::collections::{BTreeMap, BTreeSet};

use bray_diagnostics::DiagnosticExecutionProofFailure as Cause;
use bray_ir::{
    MirAsyncOperation, MirBinaryOperator, MirBlockId, MirCall, MirCallTarget, MirCleanupReport, MirOperationId,
    MirOperationKind, MirPlaceEffect, MirProjection, MirProjectionKind, MirStorageId, MirStorageKind,
    MirTerminatorKind, MirTextOperationKind, MirUnit, possible_routes,
};
use bray_symbols::{BorrowKind, ExecutionProperty};

use super::endings::EndingRule;
use super::model::{
    Breach, CalledCode, EndingPromise, Excuse, ExecutionPromise, PermittedChanges, PromisedEntries, ValueEnding,
};
use super::reach::{start, terminator};
use crate::body::dataflow::BodyLocation;
use crate::body::dense::DenseSet;
use crate::body::facts::BodyFacts;
use crate::body::loans::{BodyLoans, LoanAnalysis, LoanId, LoanState, is_behind_reference, reference_depth};
use crate::body::terms::{BodyTerms, OtherCode, changes, stops_the_body};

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
            routes: possible_routes(unit, &|id, kind| {
                let reports = code.reporting_ends.contains(&id) && terms.other_code(id) != OtherCode::None;

                if kind.ended_type().is_some() && !reports {
                    MirCleanupReport::Nothing
                } else {
                    MirCleanupReport::Failure
                }
            }),
        }
    }

    /// Finds what could break some promises, apart from the ends of values.
    pub fn breaches(&self, promises: &[ExecutionPromise]) -> Vec<Breach> {
        let promised = |property| promises.iter().filter(move |promise| promise.property == property);
        let mut found = Vec::new();

        if promised(ExecutionProperty::Total).next().is_some() {
            self.total(&mut found);
        }

        for property in [ExecutionProperty::Pure, ExecutionProperty::Confined] {
            if let Some(permitted) = promised(property).map(|promise| promise.permitted).min() {
                self.effects(property, permitted, &mut found);
            }
        }

        found
    }

    /// Returns the properties that nothing in the body could break, whether or not it ever happens.
    pub fn kept_properties<E>(&self, rule: &mut EndingRule<'_, E>) -> Result<Vec<ExecutionProperty>, E> {
        let mut kept = Vec::new();

        for property in ExecutionProperty::ALL {
            if kept.iter().any(|kept: &ExecutionProperty| kept.implies(property)) {
                continue;
            }

            let permitted = match property {
                ExecutionProperty::Pure | ExecutionProperty::Total => PermittedChanges::Nothing,
                ExecutionProperty::Confined => PermittedChanges::Inputs,
            };

            let promise = ExecutionPromise { entry: Vec::new(), property, permitted };

            let reached = self.reached_blocks(property).into_iter().collect::<BTreeSet<_>>();
            let mut is_kept = self.breaches(&[promise]).is_empty();

            for id in self.unit.cleanup_candidates() {
                let kind = self.unit.operation(*id).expect("a candidate belongs to its body").kind();

                let MirOperationKind::Cleanup { place, .. } = kind else {
                    panic!("cleanup candidate {id:?} is a cleanup");
                };

                is_kept = is_kept
                    && (!reached.contains(&self.facts.block(BodyLocation::Operation(*id)))
                        || self.terms.other_code(*id) == OtherCode::None
                        || rule(place.ty(), ValueEnding::Whole, property)? == EndingPromise::Kept);
            }

            if is_kept {
                kept.push(property);
            }
        }

        Ok(kept)
    }

    fn total(&self, found: &mut Vec<Breach>) {
        let unit = self.unit;
        let blocks = self.reached_blocks(ExecutionProperty::Total);

        let mut add = |location, (cause, excuse)| {
            found.push(Breach {
                location,
                property: ExecutionProperty::Total,
                cause,
                excuse,
            });
        };

        for block in &blocks {
            let data = unit.block(*block).expect("a reached block belongs to its body");

            for id in data.operations() {
                let kind = unit.operation(*id).expect("a block lists operations of its body").kind();

                let mut indexes = false;

                kind.for_each_place_effect(|_, projections, effect| indexes |= selects_element(projections, effect));

                if indexes || matches!(kind, MirOperationKind::Binary { operator, .. } if is_restricted(*operator)) {
                    add(BodyLocation::Operation(*id), (Cause::Panic, Excuse::InRange));
                }

                if let Some(breach) = self.operation(*id, kind, ExecutionProperty::Total) {
                    add(BodyLocation::Operation(*id), breach);
                }
            }

            let location = BodyLocation::Terminator(*block);
            let kind = data.terminator().kind();
            let mut indexes = false;

            kind.for_each_place_effect(|_, projections, effect| indexes |= selects_element(projections, effect));

            if indexes {
                add(location, (Cause::Panic, Excuse::InRange));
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

        for cycle in self.unbounded_cycles(&blocks) {
            let start = self.facts.first(cycle.keys().copied());

            add(BodyLocation::Terminator(start), (Cause::UnboundedLoop, Excuse::Ends(cycle)));
        }
    }

    /// Finds the effects that break `pure` or `confined`.
    fn effects(&self, property: ExecutionProperty, permitted: PermittedChanges, found: &mut Vec<Breach>) {
        let Self { unit, facts, loans, .. } = *self;
        let analysis = LoanAnalysis::new(unit, facts, &loans.loans);

        // A callee that promises only `confined` may change anything, unless it is `const`.
        let asked = if permitted == PermittedChanges::Anything {
            ExecutionProperty::Confined
        } else {
            ExecutionProperty::Pure
        };

        for block in self.reached_blocks(property) {
            loans.held.replay(&analysis, unit, block, |location, state| {
                let mut add = |cause, excuse| {
                    found.push(Breach { location, property, cause, excuse });
                };

                let mut access = |storage, projections: &[MirProjection], effect| {
                    // Nothing changes a static in place, so reading one observes a constant.
                    if permitted == PermittedChanges::Anything {
                        return;
                    }

                    if changes(effect) && self.is_shared_storage(storage) {
                        add(Cause::Unproven, Excuse::Unreached);
                    } else if permitted == PermittedChanges::Nothing
                        && self.changes_outside(state, storage, projections, effect)
                    {
                        add(Cause::InputMutation, Excuse::Unreached);
                    }
                };

                match location {
                    BodyLocation::Operation(id) => {
                        let kind = unit.operation(id).expect("a block lists operations of its body").kind();

                        // The cleanup plan says which of the candidates end a value.
                        if matches!(kind, MirOperationKind::Cleanup { .. }) {
                            return;
                        }

                        kind.for_each_place_effect(&mut access);

                        if let Some((cause, excuse)) = self.operation(id, kind, asked) {
                            add(cause, excuse);
                        } else if permitted == PermittedChanges::Nothing
                            && self.terms.other_code(id) == OtherCode::WritesArguments
                        {
                            let mut given = DenseSet::empty(loans.loans.len());

                            analysis.add_operation_loans(state, kind, &mut given);

                            if state
                                .mutable(&loans.loans, &given)
                                .iter()
                                .any(|loan| loans.loans.is_outside(loan))
                            {
                                add(Cause::InputMutation, Excuse::Unreached);
                            }
                        }
                    }
                    BodyLocation::Terminator(block) => {
                        let kind = terminator(unit, block);

                        kind.for_each_place_effect(&mut access);
                        kind.for_each_successor_edge(|successor| successor.for_each_place_effect(&mut access));

                        // A cancellation only arrives through something that observes it, which is a breach of its own.
                        if stops_the_body(kind) {
                            add(Cause::Unproven, Excuse::Unreached);
                        }
                    }
                }
            });
        }
    }

    /// Returns how an operation could break a property by what it runs.
    pub(super) fn operation(
        &self,
        id: MirOperationId,
        kind: &MirOperationKind,
        property: ExecutionProperty,
    ) -> Option<(Cause, Excuse)> {
        let keeps = match kind {
            MirOperationKind::Call(call) => return self.call(id, call, property),
            MirOperationKind::Memory(memory) => crate::memory::execution::guarantees(memory.kind(), property),
            // These allocate or release text.
            MirOperationKind::Text(text) => !matches!(
                text.kind(),
                MirTextOperationKind::ScalarSlice | MirTextOperationKind::FromUtf8 | MirTextOperationKind::Release
            ),
            MirOperationKind::AdmitOutgoing { .. } | MirOperationKind::DischargeOutgoing { .. } => {
                self.code.needless_admissions.contains(&id)
            }
            // An async body hands over its result this way.
            MirOperationKind::Async(MirAsyncOperation::PublishTerminalState { .. }) => true,
            MirOperationKind::Async(_)
            | MirOperationKind::Host(_)
            | MirOperationKind::Quiesce { .. }
            | MirOperationKind::ReleaseBuffer { .. }
            | MirOperationKind::ReleaseOwnedStorage { .. }
            | MirOperationKind::Destroy { .. } => false,
            // The cleanup plan says which of the candidates end a value.
            MirOperationKind::Cleanup { .. }
            | MirOperationKind::SuppressReport { .. }
            | MirOperationKind::AnonymousCallable(_)
            | MirOperationKind::DeclaredCallable(_)
            | MirOperationKind::Store { .. }
            | MirOperationKind::Borrow { .. }
            | MirOperationKind::TraitView { .. }
            | MirOperationKind::TraitViewMethod { .. }
            | MirOperationKind::Unary { .. }
            | MirOperationKind::Binary { .. }
            | MirOperationKind::Aggregate(_)
            | MirOperationKind::Construct(_)
            | MirOperationKind::Convert { .. }
            | MirOperationKind::NumericConversion { .. }
            | MirOperationKind::NullableQuery(_)
            | MirOperationKind::PatternProjection { .. }
            | MirOperationKind::PanicReport(_) => true,
        };

        (!keeps).then_some((Cause::Unproven, Excuse::Unreached))
    }

    /// Returns how a call could break a property. Only what the callee declares counts.
    fn call(&self, id: MirOperationId, call: &MirCall, property: ExecutionProperty) -> Option<(Cause, Excuse)> {
        match call.target() {
            // A predicate is checked to observe only.
            MirCallTarget::Predicate(_) => return None,
            MirCallTarget::Runtime(runtime) if runtime.is_cleanup_shield() => return None,
            MirCallTarget::DefaultValue { .. } => {
                let keeps = self.code.defaults.get(&id).is_some_and(|facts| facts.keeps(property));

                return (!keeps).then_some((Cause::MissingEvidence, Excuse::Unreached));
            }
            _ => {}
        }

        let Some(behaviors) = call.phase_behaviors() else {
            return Some((Cause::MissingEvidence, Excuse::Unreached));
        };

        // An async call makes a frame, which its own body doesn't speak of.
        if !matches!(call.result(), bray_bound_tree::BoundCallResult::Immediate(_)) {
            return Some((Cause::Unproven, Excuse::Unreached));
        }

        let body = behaviors.body();

        // The caller still has to look at what a `const` function changes.
        let required = if property == ExecutionProperty::Pure && self.terms.other_code(id) == OtherCode::WritesArguments
        {
            ExecutionProperty::Confined
        } else {
            property
        };

        if body.promises(required) {
            return None;
        }

        let entries = match call.target() {
            MirCallTarget::Direct(callee) => self.code.promised.get(&(callee.instance(), property)).cloned(),
            _ => Some(
                body.execution_promises()
                    .iter()
                    .filter(|promise| promise.properties().iter().any(|declared| declared.implies(property)))
                    .filter_map(|promise| promise.entry().iter().map(|entry| entry.condition()).collect())
                    .collect::<PromisedEntries>(),
            ),
        };

        if let Some(entries) = entries.filter(|entries| !entries.is_empty()) {
            return Some((Cause::Unproven, Excuse::Promised(entries)));
        }

        let cause = match call.target() {
            MirCallTarget::Indirect { .. } => Cause::ContractMismatch,
            _ => Cause::MissingEvidence,
        };

        Some((cause, Excuse::Unreached))
    }

    /// Whether a storage belongs to the program rather than to one execution of the body.
    fn is_shared_storage(&self, storage: MirStorageId) -> bool {
        matches!(
            self.unit
                .storage(storage)
                .expect("an accessed storage belongs to its body")
                .kind(),
            MirStorageKind::Static(_) | MirStorageKind::NativeStatic(_)
        )
    }

    /// Whether an effect on a place changes storage that a caller can reach.
    fn changes_outside(
        &self,
        state: &LoanState,
        storage: MirStorageId,
        projections: &[MirProjection],
        effect: MirPlaceEffect,
    ) -> bool {
        let Self { facts, loans, .. } = *self;

        if !changes(effect) {
            return false;
        }

        let (storage, projections) = facts.move_paths().named(storage, projections);

        if !is_behind_reference(&projections) {
            return false;
        }

        let loans = &loans.loans;
        let mut held = DenseSet::empty(loans.len());

        state.add_storage_loans(loans, storage, &mut held);

        if reference_depth(&projections) > 1 {
            return state.mutable(loans, &held).iter().any(|loan| loans.is_outside(loan));
        }

        // The change reaches what the reference itself borrows, not what that storage leads to.
        let mut pending = held.iter().collect::<Vec<_>>();
        let mut seen = held;

        while let Some(loan) = pending.pop() {
            let data = loans.loan(loan);

            if data.kind() != BorrowKind::Mutable {
                continue;
            }

            if loans.is_outside(loan) {
                return true;
            }

            if data.is_behind_reference() {
                let mut behind = DenseSet::empty(loans.len());

                state.add_storage_loans(loans, data.place().storage(), &mut behind);
                pending.extend(behind.iter().filter(|loan: &LoanId| !seen.contains(*loan)));
                seen.union_with(&behind);
            }
        }

        false
    }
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

/// Whether an effect is on an element or a range that the source selects. Only the compiler fills an element that holds
/// nothing, and it counts the elements itself.
pub(in crate::body) fn selects_element(projections: &[MirProjection], effect: MirPlaceEffect) -> bool {
    effect != MirPlaceEffect::Initialize
        && projections.iter().any(|projection| {
            matches!(
                projection.kind(),
                MirProjectionKind::Index(_)
                    | MirProjectionKind::Slice { .. }
                    | MirProjectionKind::ElementFromStart(_)
                    | MirProjectionKind::ElementFromEnd(_)
            )
        })
}
