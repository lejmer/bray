//! The operations and the routes of a body that could break a promise.

use std::collections::{BTreeMap, BTreeSet};

use bray_diagnostics::DiagnosticExecutionProofFailure as Cause;
use bray_ir::{
    MirAsyncOperation, MirBinaryOperator, MirBlockId, MirCall, MirCallTarget, MirCleanupReport, MirMemoryOperation,
    MirOperationId, MirOperationKind, MirPlaceEffect, MirProjection, MirProjectionKind, MirStorageId, MirStorageKind,
    MirTerminatorKind, MirTextOperationKind, MirUnit, possible_routes,
};
use bray_symbols::{BorrowKind, CallFacts, ExecutionProperty, TypeData};

use super::endings::EndingRule;
use super::model::{
    Breach, CalledCode, EndingPromise, Excuse, ExecutionPromise, PromisedEffect, PromisedEntries, ValueEnding,
};
use super::reach::{start, terminator};
use crate::body::dataflow::BodyLocation;
use crate::body::dense::DenseSet;
use crate::body::facts::BodyFacts;
use crate::body::loans::{
    BodyLoans, LoanAnalysis, LoanId, LoanOrigin, LoanState, is_behind_reference, reference_depth,
};
use crate::body::terms::{BodyTerms, calculates_exactly, calls_constant, changes, stops_the_body};
use crate::body::writes::{WriteSet, changed_operands};
use crate::memory::execution::{StorageEffect, storage_effect};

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
                let reports = code.reporting_ends.contains(&id) && !terms.is_idle(id);

                if kind.ended_type().is_some() && !reports {
                    MirCleanupReport::Nothing
                } else {
                    MirCleanupReport::Failure
                }
            }),
            is_constant: false,
        }
    }

    /// Records whether the body is that of a `const` function.
    pub fn with_constness(self, is_constant: bool) -> Self {
        Self { is_constant, ..self }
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

    /// Returns the properties that the body keeps when only the limits in `broken` are broken, apart from the ends of
    /// values and from cleanup capacity. The ends have to keep a property for every value.
    pub fn kept_properties<E>(
        &self,
        broken: &BTreeSet<PromisedEffect>,
        rule: &mut EndingRule<'_, E>,
    ) -> Result<Vec<ExecutionProperty>, E> {
        let mut kept = Vec::new();

        for property in ExecutionProperty::ALL {
            if kept.iter().any(|kept: &ExecutionProperty| kept.implies(property)) {
                continue;
            }

            let mut is_kept = true;

            for effect in PromisedEffect::apart_from_capacity(property) {
                is_kept = is_kept && !broken.contains(&effect) && self.ends_keep(&effect, rule)?;
            }

            if is_kept {
                kept.push(property);
            }
        }

        Ok(kept)
    }

    /// Whether every end of a value in the body keeps a limit.
    pub fn ends_keep<E>(&self, effect: &PromisedEffect, rule: &mut EndingRule<'_, E>) -> Result<bool, E> {
        let reached = self.reached_blocks(effect).into_iter().collect::<BTreeSet<_>>();

        for id in self.unit.cleanup_candidates() {
            let kind = self.unit.operation(*id).expect("a candidate belongs to its body").kind();

            let MirOperationKind::Cleanup { place, .. } = kind else {
                panic!("cleanup candidate {id:?} is a cleanup");
            };

            let runs = reached.contains(&self.facts.block(BodyLocation::Operation(*id))) && !self.terms.is_idle(*id);

            if runs && rule(place.ty(), ValueEnding::Whole, effect)? != EndingPromise::Kept {
                return Ok(false);
            }
        }

        Ok(true)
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
                let kind = unit.operation(*id).expect("a block lists operations of its body").kind();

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

    /// Finds what could change storage outside a write set.
    fn writes(&self, permitted: &WriteSet, found: &mut Vec<Breach>) {
        let Self { unit, facts, loans, .. } = *self;
        let analysis = LoanAnalysis::new(unit, facts, &loans.loans);
        let effect = PromisedEffect::Writes(permitted.clone());

        for block in self.reached_blocks(&effect) {
            loans.held.replay(&analysis, unit, block, |location, state| {
                let mut add = |cause, excuse| {
                    found.push(Breach { location, effect: effect.clone(), cause, excuse });
                };

                let mut access = |storage, projections: &[MirProjection], effect| {
                    // Nothing changes a static in place, so reading one observes a constant.
                    if changes(effect)
                        && (self.is_shared_storage(storage)
                            || !self.permits_all(permitted, &self.changed_through(state, storage, projections)))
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

                        if let Some((cause, excuse)) = self.changes_beyond(permitted, id, kind, state, &analysis) {
                            add(cause, excuse);
                        }
                    }
                    BodyLocation::Terminator(block) => {
                        let kind = terminator(unit, block);

                        kind.for_each_place_effect(&mut access);
                        kind.for_each_successor_edge(|successor| successor.for_each_place_effect(&mut access));

                        if stops_the_body(kind) {
                            add(Cause::Unproven, Excuse::Unreached);
                        }
                    }
                }
            });
        }
    }

    /// Returns how the code that an operation runs could change storage outside a write set.
    fn changes_beyond(
        &self,
        permitted: &WriteSet,
        id: MirOperationId,
        kind: &MirOperationKind,
        state: &LoanState,
        analysis: &LoanAnalysis<'_>,
    ) -> Option<(Cause, Excuse)> {
        let writes = self.terms.other_code(id);

        if writes.is_nothing() {
            return None;
        }

        let changed = match kind {
            MirOperationKind::Memory(memory) => {
                if storage_effect(memory.kind()) == StorageEffect::None {
                    return None;
                }

                if memory.kind().runs_outside_code() {
                    return Some((Cause::Unproven, Excuse::Unreached));
                }

                self.changed_by_memory(memory, state, analysis)
            }
            _ if writes.is_unlimited() || !permitted.includes_outside(writes) => {
                return self.operation(id, kind, &PromisedEffect::Writes(permitted.clone()));
            }
            _ => {
                let loans = &self.loans.loans;
                let mut given = DenseSet::empty(loans.len());

                writes.for_each_operand(kind, |operand, position| {
                    // A call whose declaration names parts of an input changes only those.
                    if !position.is_some_and(|position| analysis.add_written_parts(state, id, position, &mut given)) {
                        analysis.add_operand_loans(state, operand, &mut given);
                    }
                });

                if writes.passes_shared_borrows() {
                    state.close_over_referents(loans, &mut given);

                    given
                } else {
                    state.mutable(loans, &given)
                }
            }
        };

        if !self.permits_all(permitted, &changed) {
            return Some((Cause::InputMutation, Excuse::Unreached));
        }

        // The loans don't tell which memory a raw pointer leads to.
        Some((Cause::InputMutation, Excuse::InWriteSet))
    }

    /// Returns the loans through which a memory operation changes storage.
    fn changed_by_memory(
        &self,
        memory: &MirMemoryOperation,
        state: &LoanState,
        analysis: &LoanAnalysis<'_>,
    ) -> DenseSet<LoanId> {
        let loans = &self.loans.loans;
        let mut changed = DenseSet::empty(loans.len());

        for (operand, ty) in changed_operands(memory) {
            let TypeData::Borrow { kind, .. } = loans.values().type_data(ty) else {
                continue;
            };

            let mut given = DenseSet::empty(loans.len());

            analysis.add_operand_loans(state, operand, &mut given);

            // An atomic operation changes what a shared borrow leads to.
            changed.union_with(&match kind {
                BorrowKind::Mutable => state.mutable(loans, &given),
                BorrowKind::Shared => given,
            });
        }

        changed
    }

    /// Whether a write set has everything outside the body that some loans borrow.
    fn permits_all(&self, permitted: &WriteSet, changed: &DenseSet<LoanId>) -> bool {
        let loans = &self.loans.loans;

        changed
            .iter()
            .filter(|loan| loans.is_outside(*loan))
            .all(|loan| match loans.loan(loan).origin() {
                // A declaration that names parts of an input lets the body change only those.
                LoanOrigin::Lent(position) | LoanOrigin::Contents(position) | LoanOrigin::Pointer(position) => {
                    loans.changes_part(loan).unwrap_or_else(|| permitted.includes(position))
                }
                LoanOrigin::Outside => permitted.includes_external(),
                LoanOrigin::Borrow(_) | LoanOrigin::Default(_) | LoanOrigin::Static => {
                    let place = loans.loan(loan).place();

                    self.unit
                        .storage(place.storage())
                        .and_then(|storage| storage.kind().static_reference())
                        .is_some_and(|reference| permitted.includes_static(reference, place.projections()))
                }
            })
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
            MirOperationKind::Text(text) => !matches!(
                text.kind(),
                MirTextOperationKind::ScalarSlice | MirTextOperationKind::FromUtf8 | MirTextOperationKind::Release
            ),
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
            | MirOperationKind::ReportPanic { .. }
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
            | MirOperationKind::NumericConversion { .. }
            | MirOperationKind::NullableQuery(_)
            | MirOperationKind::PatternProjection { .. }
            | MirOperationKind::PanicReport(_) => true,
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
        // that needs capacity doesn't promise to end normally either.
        match effect {
            PromisedEffect::Capacity if !is_constant => return None,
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

    /// Returns the loans through which a change of a place changes storage, when it lies behind a reference.
    fn changed_through(
        &self,
        state: &LoanState,
        storage: MirStorageId,
        projections: &[MirProjection],
    ) -> DenseSet<LoanId> {
        let Self { facts, loans, .. } = *self;
        let loans = &loans.loans;
        let mut changed = DenseSet::empty(loans.len());

        let (storage, projections) = facts.move_paths().named(storage, projections);

        if !is_behind_reference(&projections) {
            return changed;
        }

        let mut held = DenseSet::empty(loans.len());

        state.add_storage_loans(loans, storage, &mut held);

        if reference_depth(&projections) > 1 {
            // A change behind a part that the declaration names changes only that part.
            if let Some(part) = loans.part_behind(storage, &projections) {
                changed.insert(part);

                return changed;
            }

            return state.mutable(loans, &held);
        }

        // A change of a part of an input that the declaration names changes only that part.
        loans.narrow_to_part(storage, &projections, &mut held);

        // The change reaches what the reference itself borrows, not what that storage leads to.
        let mut pending = held.iter().collect::<Vec<_>>();
        let mut seen = held;

        while let Some(loan) = pending.pop() {
            let data = loans.loan(loan);

            if data.kind() != BorrowKind::Mutable {
                continue;
            }

            changed.insert(loan);

            if !loans.is_outside(loan) && data.is_behind_reference() {
                let mut behind = DenseSet::empty(loans.len());

                state.referent_loans(loans, loan, &mut behind);
                pending.extend(behind.iter().filter(|loan: &LoanId| !seen.contains(*loan)));
                seen.union_with(&behind);
            }
        }

        changed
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

/// Whether an effect is on an element or a range that the source selects. Only the compiler fills an element that holds
/// nothing, and it counts the elements itself.
pub(in crate::body) fn selects_element(projections: &[MirProjection], effect: MirPlaceEffect) -> bool {
    !matches!(effect, MirPlaceEffect::Initialize | MirPlaceEffect::Measure)
        && projections.iter().any(selects)
}

/// Whether a projection selects an element or a range.
pub(in crate::body) const fn selects(projection: &MirProjection) -> bool {
    matches!(
        projection.kind(),
        MirProjectionKind::Index(_)
            | MirProjectionKind::Slice { .. }
            | MirProjectionKind::ElementFromStart(_)
            | MirProjectionKind::ElementFromEnd(_)
    )
}
