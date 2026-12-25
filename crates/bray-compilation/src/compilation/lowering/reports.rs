//! What the end of a value may report, taken from declarations alone.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use bray_bound_tree::{AsyncStorageCleanupRequirement, CheckedStorageCleanup};
use bray_checker::flow::{EndingGuard, EndingPromise, PromisedEffect, ValueEnding, WriteSet};
use bray_compiler_known::{CompilerKnownDeclarationKey, RepresentationRole};
use bray_ir::{MirCleanupReport, MirOperationId, MirOperationKind, MirOutgoingOwner, MirProjectionKind, MirUnit};
use bray_lowering::EndCalls;
use bray_symbols::{
    CallableExecution, CallableInstanceData, CallableSignature, ExecutionProperty, TypeAssociatedLifecycleSlot,
    TypeData, TypeId,
};

use super::super::Compilation;
use super::borrows::TypeContents;
use crate::compilation::generic_constraint::KnownConditions;
use crate::fact::{CancellationToken, FactQueryError};

/// What ending a value may do.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct EndEffects {
    pub(super) report: MirCleanupReport,
    /// Whether everything that the end runs is `confined`.
    pub(super) is_confined: bool,
    /// Whether the end may change storage that the value doesn't own.
    pub(super) changes_outside: bool,
    /// Whether the end may release memory that the value owns.
    pub(super) releases_memory: bool,
}

impl EndEffects {
    const NOTHING: Self = Self {
        report: MirCleanupReport::Nothing,
        is_confined: true,
        changes_outside: false,
        releases_memory: false,
    };
    /// Releasing memory with the standard library. Nothing else can reach the memory that the value owned.
    const DEALLOCATION: Self = Self {
        report: MirCleanupReport::Nothing,
        is_confined: false,
        changes_outside: false,
        releases_memory: true,
    };
    const UNKNOWN: Self = Self {
        report: MirCleanupReport::Failure,
        is_confined: false,
        changes_outside: true,
        releases_memory: true,
    };

    /// Returns the effects of two steps together.
    fn and(self, other: Self) -> Self {
        Self {
            report: self.report.max(other.report),
            is_confined: self.is_confined && other.is_confined,
            changes_outside: self.changes_outside || other.changes_outside,
            releases_memory: self.releases_memory || other.releases_memory,
        }
    }

    fn keeps(self, effect: &PromisedEffect) -> bool {
        match effect {
            // The compiler runs no finalizer or destructor. One that can report something would be missed.
            PromisedEffect::Constant => self.report == MirCleanupReport::Nothing,
            // The capacity for an end is there since the value was made.
            PromisedEffect::Capacity => true,
            PromisedEffect::Confined => self.is_confined,
            PromisedEffect::Writes(_) => !self.changes_outside,
            // An unhandled result of a finalizer leaves a report, which isn't a normal end.
            PromisedEffect::Total => self.report == MirCleanupReport::Nothing,
        }
    }
}

/// What else runs when a value ends.
#[derive(Default)]
pub(super) struct ReachedByEnd {
    /// The types of the values inside of it that end with it.
    pub(super) contents: Vec<TypeId>,
    /// The types of the results that its finalizer returns, which end right away.
    pub(super) results: Vec<TypeId>,
    /// The finalizers and destructors that get the value itself.
    pub(super) lifecycle: Vec<CallableInstanceData>,
    /// The declarations that release the storage of what it owns.
    pub(super) release: Vec<CallableInstanceData>,
}

impl Compilation {
    /// Removes the routes of a body's cleanup that no end in it can take.
    pub(super) fn prune_lowered_cleanup(
        &self,
        mir: MirUnit,
        checked: &CheckedStorageCleanup,
        cancellation: &CancellationToken,
    ) -> Result<MirUnit, FactQueryError> {
        let known = KnownConditions::default();
        let mut reports = HashMap::new();

        for ty in mir.operations().iter().filter_map(|operation| operation.kind().ended_type()) {
            if let std::collections::hash_map::Entry::Vacant(entry) = reports.entry(ty) {
                entry.insert(self.end_effects(ty, ValueEnding::Whole, checked, &known, cancellation)?.report);
            }
        }

        let report = |ty: TypeId| reports[&ty];

        bray_lowering::prune_cleanup(mir, &report).map_err(super::query::lowering_error)
    }

    /// Removes the admissions of capacity for ends that report nothing, with their discharges and failure routes.
    pub(super) fn remove_empty_admissions(
        &self,
        mir: MirUnit,
        checked: &CheckedStorageCleanup,
        cancellation: &CancellationToken,
    ) -> Result<MirUnit, FactQueryError> {
        let empty = self.empty_admissions(&mir, checked, cancellation)?;
        let resolved = bray_lowering::resolve_empty_admissions(&mir, &empty).map_err(FactQueryError::MirCapacity)?;

        Ok(resolved.unwrap_or(mir))
    }

    /// Returns the admissions of capacity for ends that report nothing, and their discharges. What a value contains keeps
    /// the capacity that it got when it was made. A value that holds its contents in memory of its own ends them in a
    /// frame of its own when their ends can suspend, so its capacity covers that frame. Only an end that may report can
    /// suspend.
    fn empty_admissions(
        &self,
        mir: &MirUnit,
        checked: &CheckedStorageCleanup,
        cancellation: &CancellationToken,
    ) -> Result<BTreeSet<MirOperationId>, FactQueryError> {
        let known = KnownConditions::default();
        let mut empty = BTreeSet::new();

        for (id, operation) in mir.operations_with_ids() {
            let (MirOperationKind::AdmitOutgoing { owner, .. } | MirOperationKind::DischargeOutgoing { owner, .. }) =
                operation.kind()
            else {
                continue;
            };

            let report = match owner {
                // This is the report of the whole value, so it covers everything that the value contains.
                MirOutgoingOwner::Contents(ty) => {
                    self.end_effects(*ty, ValueEnding::Whole, checked, &known, cancellation)?.report
                }
                MirOutgoingOwner::Held(value) | MirOutgoingOwner::Unused(value) => {
                    let ty = mir.operand_type(value).expect("a discharged value has a type");

                    self.end_effects(ty, ValueEnding::Whole, checked, &known, cancellation)?.report
                }
                MirOutgoingOwner::Value(ty) => {
                    let mut reached = ReachedByEnd::default();

                    let mut report = self
                        .own_end_effects(*ty, ValueEnding::Whole, &mut reached, &known, cancellation)?
                        .report;

                    if report == MirCleanupReport::Nothing && self.holds_contents_apart(*ty, cancellation)? {
                        for content in reached.contents {
                            let effects =
                                self.end_effects(content, ValueEnding::Whole, checked, &known, cancellation)?;

                            report = report.max(effects.report);
                        }
                    }

                    report
                }
                MirOutgoingOwner::Invocation { selection, .. } => {
                    self.invocation_effects(selection.reference().instance(), cancellation)?.report
                }
                // The evaluated callable selects the frame that needs the capacity.
                MirOutgoingOwner::FrameFactory(_) => continue,
            };

            if report == MirCleanupReport::Nothing {
                empty.insert(id);
            }
        }

        Ok(empty)
    }

    /// Whether a value of `ty` keeps its contents in memory that it owns, as a generator, a raw buffer, a slot buffer and
    /// owned storage do.
    pub(super) fn holds_contents_apart(
        &self,
        ty: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        Ok(match self.semantic_value_store()?.type_data(ty) {
            TypeData::Generator(_) | TypeData::OwnedIndirection { .. } => true,
            TypeData::Named { definition, substitution } => {
                self.raw_buffer_element(*definition, *substitution, cancellation)?.is_some()
                    || self.is_slot_buffer(*definition, cancellation)?
            }
            _ => false,
        })
    }

    fn invocation_effects(
        &self,
        callable: CallableInstanceData,
        cancellation: &CancellationToken,
    ) -> Result<EndEffects, FactQueryError> {
        let mut diagnostics = bray_diagnostics::DiagnosticBag::new();
        let context = self.binding_context(cancellation)?;

        // The selection of the call reported its diagnostics.
        match self.resolve_callable_instance_signature(
            &context,
            callable,
            &KnownConditions::default(),
            &mut diagnostics,
        )? {
            Some(signature) => self.declared_effects(&signature),
            None => Ok(EndEffects::UNKNOWN),
        }
    }

    /// Returns whether ending a value of `ty` keeps a limit.
    pub(super) fn ending_promise(
        &self,
        ty: TypeId,
        ending: ValueEnding,
        effect: &PromisedEffect,
        checked: &CheckedStorageCleanup,
        known: &KnownConditions,
        cancellation: &CancellationToken,
    ) -> Result<EndingPromise, FactQueryError> {
        if self.end_effects(ty, ending, checked, known, cancellation)?.keeps(effect) {
            return Ok(EndingPromise::Kept);
        }

        // Nothing is known about a value whose contents have ended already.
        if ending == ValueEnding::Storage {
            return Ok(EndingPromise::Missing);
        }

        let mut reached = ReachedByEnd::default();

        if ending == ValueEnding::Whole {
            let finalizer = TypeAssociatedLifecycleSlot::Finalizer;

            if !self
                .lifecycle_effects(ty, finalizer, &mut reached, known, cancellation)?
                .keeps(effect)
            {
                return Ok(EndingPromise::Missing);
            }
        }

        let keeps = |ty| {
            self.end_effects(ty, ValueEnding::Whole, checked, known, cancellation)
                .map(|effects| effects.keeps(effect))
        };

        for content in reached.results.drain(..) {
            if !keeps(content)? {
                return Ok(EndingPromise::Missing);
            }
        }

        let mut breaking = Vec::new();

        for part in self.cleanup_parts(ty)? {
            if keeps(part.result_type())? {
                continue;
            }

            if let Some(pattern) = part.kind().required_pattern() {
                breaking.push((Vec::new(), pattern));

                continue;
            }

            // A field that the value holds in place keeps the limit while its own parts don't match their patterns.
            if !matches!(part.kind(), MirProjectionKind::Field(_) | MirProjectionKind::TupleField(_)) {
                return Ok(EndingPromise::Missing);
            }

            let promise =
                self.ending_promise(part.result_type(), ValueEnding::Whole, effect, checked, known, cancellation)?;

            let EndingPromise::Guarded(EndingGuard::Unmatched(inside)) = promise else {
                return Ok(EndingPromise::Missing);
            };

            breaking.extend(inside.into_iter().map(|(mut path, pattern)| {
                path.insert(0, part.clone());

                (path, pattern)
            }));
        }

        let destructor = TypeAssociatedLifecycleSlot::Destructor;

        let always = self
            .lifecycle_effects(ty, destructor, &mut reached, known, cancellation)?
            .keeps(effect);

        match (always, breaking.is_empty()) {
            (true, false) => return Ok(EndingPromise::Guarded(EndingGuard::Unmatched(breaking))),
            (false, true) => {}
            // Either something other than a destructor or a part breaks the limit, or both of them do.
            _ => return Ok(EndingPromise::Missing),
        }

        let selected = self.selected_lifecycle_signature(ty, destructor, known, cancellation)?;

        let Some((destructor, _)) = selected.value() else {
            return Ok(EndingPromise::Missing);
        };

        let contract = self.declared_execution_contract(*destructor, known, cancellation)?;

        let entries = contract
            .domains
            .iter()
            .filter(|domain| {
                effect
                    .kept_by()
                    .is_some_and(|property| domain.properties.iter().any(|declared| declared.implies(property)))
            })
            .map(|domain| Arc::clone(&domain.entry))
            .collect::<Vec<_>>();

        Ok(if entries.is_empty() {
            EndingPromise::Missing
        } else {
            EndingPromise::Guarded(EndingGuard::Promised(entries))
        })
    }

    /// Returns the most that ending a value of `ty` may do: what any type whose values end with it does on its own.
    pub(super) fn end_effects(
        &self,
        ty: TypeId,
        ending: ValueEnding,
        checked: &CheckedStorageCleanup,
        known: &KnownConditions,
        cancellation: &CancellationToken,
    ) -> Result<EndEffects, FactQueryError> {
        self.end_effects_besides(&EndCalls::new(), ty, ending, checked, known, cancellation)
    }

    /// Returns the most that ending a value of `ty` may do besides `calls`, which the body makes itself.
    pub(super) fn end_effects_besides(
        &self,
        calls: &EndCalls,
        ty: TypeId,
        ending: ValueEnding,
        checked: &CheckedStorageCleanup,
        known: &KnownConditions,
        cancellation: &CancellationToken,
    ) -> Result<EndEffects, FactQueryError> {
        let mut effects = EndEffects::NOTHING;
        let mut reached = HashSet::from([(ty, false)]);
        let mut pending = vec![(ty, ending, false)];

        // The call of a destructor covers the ends of the parts that it leaves.
        while let Some((ty, mut ending, is_covered)) = pending.pop() {
            cancellation.check()?;

            // The body's own constraints can show that a generic value needs no cleanup.
            let ends = checked
                .cleanup_type(ty)
                .is_none_or(|shape| shape.cleanup() != AsyncStorageCleanupRequirement::None);

            let made = calls.get(&ty);
            let ty = self.known_type(ty, known, cancellation)?;

            if !ends || self.is_known_copyable(ty, known, cancellation)? {
                continue;
            }

            let mut own = ReachedByEnd::default();

            if let Some(finalizer) = made.and_then(|made| made.finalizer.as_ref()) {
                own.results.push(finalizer.callable.result.ty());
                ending = ValueEnding::Destruction;
            }

            let parts_covered = is_covered || made.is_some_and(|made| made.destructor.is_some());
            let mut own_effects = self.own_end_effects(ty, ending, &mut own, known, cancellation)?;

            if parts_covered {
                own_effects = EndEffects {
                    releases_memory: own_effects.releases_memory,
                    ..EndEffects::NOTHING
                };
            }

            effects = effects.and(own_effects);

            if effects == EndEffects::UNKNOWN {
                break;
            }

            if ending != ValueEnding::Storage {
                let ended = own.contents.into_iter().chain(own.results);
                let reached = ended.filter(|content| reached.insert((*content, parts_covered)));

                pending.extend(reached.map(|content| (content, ValueEnding::Whole, parts_covered)));
            }
        }

        Ok(effects)
    }

    /// Returns what ending a value of `ty` may do apart from the ends of its contents, and adds what it runs to `reached`.
    pub(super) fn own_end_effects(
        &self,
        ty: TypeId,
        ending: ValueEnding,
        reached: &mut ReachedByEnd,
        known: &KnownConditions,
        cancellation: &CancellationToken,
    ) -> Result<EndEffects, FactQueryError> {
        let values = self.semantic_value_store()?;

        match values.type_data(ty) {
            TypeData::ExactInteger { .. } | TypeData::Borrow { .. } | TypeData::Callable(_) => Ok(EndEffects::NOTHING),
            TypeData::Array { element, .. } => {
                reached.contents.push(*element);

                Ok(EndEffects::NOTHING)
            }
            TypeData::Tuple(_) | TypeData::Nullable(_) => {
                reached
                    .contents
                    .extend(self.cleanup_parts(ty)?.iter().map(bray_ir::MirProjection::result_type));

                Ok(EndEffects::NOTHING)
            }
            TypeData::Generator(element) => {
                reached.contents.push(*element);

                Ok(EndEffects::DEALLOCATION)
            }
            TypeData::OwnedIndirection { storage, target } => {
                reached.contents.push(*target);

                let mut effects = EndEffects::NOTHING;

                for member in ["StorageBorrowMut", "StorageRelease"] {
                    effects =
                        effects.and(self.storage_protocol_effects(*storage, *target, member, reached, cancellation)?);
                }

                Ok(effects)
            }
            TypeData::Named { definition, substitution } => {
                match self.available_compiler_known_symbols().type_representation(values, ty) {
                    Some(RepresentationRole::Future | RepresentationRole::Task) => {
                        return Ok(EndEffects::UNKNOWN);
                    }
                    Some(RepresentationRole::String) => return Ok(EndEffects::DEALLOCATION),
                    // Their variants own what their type arguments own.
                    Some(
                        RepresentationRole::Result
                        | RepresentationRole::RunResult
                        | RepresentationRole::ConversionError,
                    )
                    | None => {}
                    // Ending an uninitialized slot leaves its contents alone, and other known types own nothing.
                    Some(_) => return Ok(EndEffects::NOTHING),
                }

                if let Some(element) = self.raw_buffer_element(*definition, *substitution, cancellation)? {
                    reached.contents.push(element);

                    return Ok(EndEffects::DEALLOCATION);
                }

                reached
                    .contents
                    .extend(self.cleanup_parts(ty)?.iter().map(bray_ir::MirProjection::result_type));

                let mut effects =
                    self.lifecycle_effects(ty, TypeAssociatedLifecycleSlot::Destructor, reached, known, cancellation)?;

                if ending != ValueEnding::Destruction {
                    let finalizer = TypeAssociatedLifecycleSlot::Finalizer;

                    effects = effects.and(self.lifecycle_effects(ty, finalizer, reached, known, cancellation)?);
                }

                Ok(effects)
            }
            TypeData::Error
            | TypeData::TypeParameter(_)
            | TypeData::ContextualSelf(_)
            | TypeData::TypeValuedMemberProjection { .. }
            | TypeData::FlexibleArray(_)
            | TypeData::Slice(_)
            | TypeData::TraitView(_) => Ok(EndEffects::UNKNOWN),
        }
    }

    /// Returns what the finalizer or the destructor of a declared type may do. The result of a finalizer ends with the
    /// value.
    fn lifecycle_effects(
        &self,
        ty: TypeId,
        slot: TypeAssociatedLifecycleSlot,
        reached: &mut ReachedByEnd,
        known: &KnownConditions,
        cancellation: &CancellationToken,
    ) -> Result<EndEffects, FactQueryError> {
        let selected = self.selected_lifecycle_signature(ty, slot, known, cancellation)?;

        let Some((callable, signature)) = selected.value() else {
            return Ok(if selected.diagnostics().has_errors() {
                EndEffects::UNKNOWN
            } else {
                EndEffects::NOTHING
            });
        };

        reached.lifecycle.push(*callable);

        if slot == TypeAssociatedLifecycleSlot::Finalizer {
            reached.results.push(signature.result());
        }

        let effects = self.declared_effects(signature)?;

        Ok(EndEffects {
            changes_outside: effects.changes_outside && self.leads_outside(ty, *callable, cancellation)?,
            ..effects
        })
    }

    /// Whether a lifecycle call may change storage that its value doesn't own. Without borrows and raw pointers, a value
    /// leads only to storage of its own.
    fn leads_outside(
        &self,
        ty: TypeId,
        callable: CallableInstanceData,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let definition = callable.definition();
        let declared = self.declared_write_set(definition.callable_symbol(), cancellation)?;

        let limited = declared.or(self
            .declares_constant_callable(definition, cancellation)?
            .then(WriteSet::mutable_inputs));

        Ok(match limited {
            Some(writes) if writes == WriteSet::nothing() => false,
            Some(writes) if !writes.reaches_outside() => {
                self.may_contain(ty, &mut TypeContents::borrows())?
                    || self.may_contain(ty, &mut TypeContents::raw_pointers())?
            }
            _ => true,
        })
    }

    /// Returns what a storage policy's operation on owned storage may do.
    fn storage_protocol_effects(
        &self,
        storage: TypeId,
        target: TypeId,
        member: &str,
        reached: &mut ReachedByEnd,
        cancellation: &CancellationToken,
    ) -> Result<EndEffects, FactQueryError> {
        let member = CompilerKnownDeclarationKey::try_new(member).expect("storage protocol members have valid keys");
        let context = self.binding_context(cancellation)?;

        let selected = crate::compilation::operation::selected_storage_callable(
            self,
            &context,
            storage,
            target,
            &member,
            cancellation,
        )?;

        match selected.value() {
            Some((_, _, callable, signature)) => {
                reached.release.push(*callable);

                Ok(EndEffects {
                    releases_memory: true,
                    ..self.declared_effects(signature)?
                })
            }
            None => Ok(EndEffects::UNKNOWN),
        }
    }

    /// Returns what a lifecycle call may do, from its declaration. A call that declares `total` can't panic or be
    /// cancelled. An error that it returns is reported at once and leaves the collection as it was.
    fn declared_effects(&self, signature: &CallableSignature) -> Result<EndEffects, FactQueryError> {
        let TypeData::Callable(callable) = self.semantic_value_store()?.type_data(signature.callable_type()) else {
            panic!("a selected lifecycle call has a callable type");
        };

        let phases = callable.phase_behaviors();
        let properties = phases.invocation().execution_properties();

        let promises =
            |property| callable.execution() == CallableExecution::Synchronous && properties.contains(&property);

        let report = if promises(ExecutionProperty::Total) {
            MirCleanupReport::Nothing
        } else {
            MirCleanupReport::Failure
        };

        Ok(EndEffects {
            report,
            is_confined: promises(ExecutionProperty::Pure) || promises(ExecutionProperty::Confined),
            changes_outside: !promises(ExecutionProperty::Pure),
            releases_memory: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use bray_checker::flow::ValueEnding;
    use bray_ir::MirCleanupReport;

    use crate::CancellationToken;
    use crate::compilation::generic_constraint::KnownConditions;
    use crate::test_support::{compilation, source_function_body_key, source_function_parameter_type};

    #[test]
    fn the_report_of_an_end_follows_the_declarations_it_reaches() {
        for (declarations, report) in [
            ("struct Value { ready: bool; }", MirCleanupReport::Nothing),
            (
                "struct Value { ready: bool; destruct() executes(total) {} }",
                MirCleanupReport::Nothing,
            ),
            ("struct Value { ready: bool; destruct() {} }", MirCleanupReport::Failure),
            (
                "struct Value { ready: bool; finalize() -> Result<unit, bool> executes(total) { return Error(false); } }",
                MirCleanupReport::Nothing,
            ),
            (
                "struct Part { ready: bool; destruct() {} } struct Value { part: Part?; destruct() executes(total) {} }",
                MirCleanupReport::Failure,
            ),
            ("struct Value { pending: Task<unit>; }", MirCleanupReport::Failure),
        ] {
            let source = format!("module app; {declarations} func keep(pos value: Value) -> Value {{ return value; }}");
            let compilation = compilation(&source);
            let ty = source_function_parameter_type(&compilation, "keep");

            let checked = compilation
                .storage_cleanup(source_function_body_key(&compilation, "keep"))
                .expect("the cleanup of the parameter is planned");

            assert!(!checked.diagnostics().has_errors(), "{source}: {:?}", checked.diagnostics());

            assert_eq!(
                compilation
                    .end_effects(
                        ty,
                        ValueEnding::Whole,
                        checked.value(),
                        &KnownConditions::default(),
                        &CancellationToken::new(),
                    )
                    .expect("the declarations resolve")
                    .report,
                report,
                "{source}"
            );
        }
    }

    #[test]
    fn a_generator_admits_the_frame_that_ends_its_elements() {
        // The runtime's deallocation is total, so a generator's own end reports nothing.
        let compilation = crate::test_support::compilation_with_dependencies(
            r#"
            module app;
            async func record() {}
            struct Owner { async finalize() { await record(); } }
            async func suspending() { let owners = { each item in 0..2 { yield Owner {}; } }; }
            async func plain() { let values = { each item in 0..2 { yield item > 0; } }; }
        "#,
            [crate::test_support::runtime_standard_library_dependency(
                &crate::SelectedTarget::baseline(),
            )],
        );

        assert!(
            !compilation.check_diagnostics().has_errors(),
            "{:?}",
            compilation.check_diagnostics()
        );

        let values = compilation.semantic_value_store().expect("the fixture has semantic values");

        for (function, admits) in [("suspending", true), ("plain", false)] {
            let lowered = crate::test_support::source_function_lowering(&compilation, function);
            let mir = crate::test_support::lowered_mir(&lowered);

            let admitted = mir.operations().iter().any(|operation| {
                matches!(operation.kind(),
                    bray_ir::MirOperationKind::AdmitOutgoing { owner: bray_ir::MirOutgoingOwner::Value(ty), .. }
                        if matches!(values.type_data(*ty), bray_symbols::TypeData::Generator(_)))
            });

            assert_eq!(admitted, admits, "{function}: {mir:?}");
        }
    }
}
