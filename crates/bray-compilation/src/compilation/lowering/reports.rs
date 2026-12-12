//! What the end of a value may report, taken from declarations alone.

use std::collections::{BTreeSet, HashMap, HashSet};

use bray_bound_tree::{AsyncStorageCleanupRequirement, CheckedAsync};
use bray_compiler_known::{CompilerKnownDeclarationKey, RepresentationRole};
use bray_ir::{MirCleanupReport, MirOperationKind, MirOutgoingOwner, MirUnit};
use bray_symbols::{
    CallableExecution, CallableInstanceData, CallableSignature, ExecutionProperty, TypeAssociatedLifecycleSlot,
    TypeData, TypeId,
};

use super::super::Compilation;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Removes the routes of a body's cleanup that no end in it can take.
    pub(super) fn prune_lowered_cleanup(
        &self,
        mir: MirUnit,
        checked: &CheckedAsync,
        cancellation: &CancellationToken,
    ) -> Result<MirUnit, FactQueryError> {
        let mir = self.remove_empty_admissions(mir, checked, cancellation)?;
        let mut reports = HashMap::new();

        for ty in mir.operations().iter().filter_map(|operation| operation.kind().ended_type()) {
            if let std::collections::hash_map::Entry::Vacant(entry) = reports.entry(ty) {
                entry.insert(self.cleanup_report(ty, checked, cancellation)?);
            }
        }

        let report = |ty: TypeId| reports[&ty];
        let state = self.scalar_type(RepresentationRole::ScalarU32)?;

        bray_lowering::prune_cleanup(mir, self.semantic_value_store()?, state, &report)
            .map_err(super::query::lowering_error)
    }

    /// Removes the admissions of capacity for ends that report nothing, with their discharges and failure routes.
    fn remove_empty_admissions(
        &self,
        mir: MirUnit,
        checked: &CheckedAsync,
        cancellation: &CancellationToken,
    ) -> Result<MirUnit, FactQueryError> {
        let mut empty = BTreeSet::new();

        for (id, operation) in mir.operations_with_ids() {
            let (MirOperationKind::AdmitOutgoing { owner, .. } | MirOperationKind::DischargeOutgoing { owner, .. }) =
                operation.kind()
            else {
                continue;
            };

            let report = match owner {
                MirOutgoingOwner::Value(ty) => self.cleanup_report(*ty, checked, cancellation)?,
                MirOutgoingOwner::Invocation { selection, .. } => {
                    self.invocation_report(selection.reference().instance(), cancellation)?
                }
                // The evaluated callable selects the frame that needs the capacity.
                MirOutgoingOwner::FrameFactory(_) => continue,
            };

            if report == MirCleanupReport::Nothing {
                empty.insert(id);
            }
        }

        let resolved = bray_lowering::resolve_empty_admissions(&mir, &empty).map_err(FactQueryError::MirCapacity)?;

        Ok(resolved.unwrap_or(mir))
    }

    fn invocation_report(
        &self,
        callable: CallableInstanceData,
        cancellation: &CancellationToken,
    ) -> Result<MirCleanupReport, FactQueryError> {
        let mut diagnostics = bray_diagnostics::DiagnosticBag::new();
        let context = self.binding_context(cancellation)?;

        // The selection of the call reported its diagnostics.
        match self.resolve_callable_instance_signature(&context, callable, &mut diagnostics)? {
            Some(signature) => self.declared_report(&signature),
            None => Ok(MirCleanupReport::Failure),
        }
    }

    /// Returns the most that ending a value of `ty` may report: the most that any type whose values end with it does on
    /// its own.
    fn cleanup_report(
        &self,
        ty: TypeId,
        checked: &CheckedAsync,
        cancellation: &CancellationToken,
    ) -> Result<MirCleanupReport, FactQueryError> {
        let mut report = MirCleanupReport::Nothing;
        let mut reached = HashSet::from([ty]);
        let mut pending = vec![ty];

        while let Some(ty) = pending.pop() {
            cancellation.check()?;

            // The body's own constraints can show that a generic value needs no cleanup.
            let ends = checked
                .cleanup_types()
                .iter()
                .find(|shape| shape.ty() == ty)
                .is_none_or(|shape| shape.cleanup() != AsyncStorageCleanupRequirement::None);

            if !ends {
                continue;
            }

            let mut contents = Vec::new();

            report = report.max(self.own_cleanup_report(ty, &mut contents, cancellation)?);

            if report == MirCleanupReport::Failure {
                break;
            }

            pending.extend(contents.into_iter().filter(|content| reached.insert(*content)));
        }

        Ok(report)
    }

    /// Returns what ending a value of `ty` may report apart from the ends of its contents, whose types it adds to
    /// `contents`.
    fn own_cleanup_report(
        &self,
        ty: TypeId,
        contents: &mut Vec<TypeId>,
        cancellation: &CancellationToken,
    ) -> Result<MirCleanupReport, FactQueryError> {
        let values = self.semantic_value_store()?;

        match values.type_data(ty) {
            TypeData::ExactInteger { .. } | TypeData::Borrow { .. } | TypeData::Callable(_) => {
                Ok(MirCleanupReport::Nothing)
            }
            TypeData::Array { element, .. } => {
                contents.push(*element);

                Ok(MirCleanupReport::Nothing)
            }
            TypeData::Tuple(_) | TypeData::Nullable(_) => {
                contents.extend(self.cleanup_parts(ty)?.iter().map(bray_ir::MirProjection::result_type));

                Ok(MirCleanupReport::Nothing)
            }
            TypeData::Generator(element) => {
                contents.push(*element);

                self.deallocation_report(cancellation)
            }
            TypeData::OwnedIndirection { storage, target } => {
                contents.push(*target);

                let mut report = MirCleanupReport::Nothing;

                for member in ["StorageBorrowMut", "StorageRelease"] {
                    report = report.max(self.storage_protocol_report(*storage, *target, member, cancellation)?);
                }

                Ok(report)
            }
            TypeData::Named { definition, substitution } => {
                match self.available_compiler_known_symbols().type_representation(values, ty) {
                    Some(RepresentationRole::Future | RepresentationRole::Task) => {
                        return Ok(MirCleanupReport::Failure);
                    }
                    Some(RepresentationRole::String) => return self.deallocation_report(cancellation),
                    // Their variants own what their type arguments own.
                    Some(
                        RepresentationRole::Result
                        | RepresentationRole::RunResult
                        | RepresentationRole::ConversionError,
                    )
                    | None => {}
                    // Ending an uninitialized slot leaves its contents alone, and other known types own nothing.
                    Some(_) => return Ok(MirCleanupReport::Nothing),
                }

                if let Some(element) = self.raw_buffer_element(*definition, *substitution, cancellation)? {
                    contents.push(element);

                    return self.deallocation_report(cancellation);
                }

                contents.extend(self.cleanup_parts(ty)?.iter().map(bray_ir::MirProjection::result_type));

                self.lifecycle_report(ty, contents, cancellation)
            }
            TypeData::Error
            | TypeData::TypeParameter(_)
            | TypeData::ContextualSelf(_)
            | TypeData::TypeValuedMemberProjection { .. }
            | TypeData::FlexibleArray(_)
            | TypeData::Slice(_)
            | TypeData::TraitView(_) => Ok(MirCleanupReport::Failure),
        }
    }

    /// Returns what the finalizer and the destructor of a declared type may report. The result of a finalizer ends with
    /// the value.
    fn lifecycle_report(
        &self,
        ty: TypeId,
        contents: &mut Vec<TypeId>,
        cancellation: &CancellationToken,
    ) -> Result<MirCleanupReport, FactQueryError> {
        let mut report = MirCleanupReport::Nothing;

        for slot in [
            TypeAssociatedLifecycleSlot::Finalizer,
            TypeAssociatedLifecycleSlot::Destructor,
        ] {
            let selected = self.selected_lifecycle_signature(ty, slot, cancellation)?;

            let Some((_, signature)) = selected.value() else {
                if selected.diagnostics().has_errors() {
                    return Ok(MirCleanupReport::Failure);
                }

                continue;
            };

            report = report.max(self.declared_report(signature)?);

            if slot == TypeAssociatedLifecycleSlot::Finalizer {
                contents.push(signature.result());
            }
        }

        Ok(report)
    }

    /// Returns what releasing memory with the standard library may report.
    fn deallocation_report(&self, cancellation: &CancellationToken) -> Result<MirCleanupReport, FactQueryError> {
        let total = self.standard_deallocation_is_total(&self.binding_context(cancellation)?)?;

        Ok(if total {
            MirCleanupReport::Nothing
        } else {
            MirCleanupReport::Failure
        })
    }

    /// Returns what a storage policy's operation on owned storage may report.
    fn storage_protocol_report(
        &self,
        storage: TypeId,
        target: TypeId,
        member: &str,
        cancellation: &CancellationToken,
    ) -> Result<MirCleanupReport, FactQueryError> {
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
            Some((_, _, _, signature)) => self.declared_report(signature),
            None => Ok(MirCleanupReport::Failure),
        }
    }

    /// Returns what a lifecycle call may report, from its declaration. A call that declares `total` can't panic or be
    /// cancelled, but it may still return an error.
    fn declared_report(&self, signature: &CallableSignature) -> Result<MirCleanupReport, FactQueryError> {
        let TypeData::Callable(callable) = self.semantic_value_store()?.type_data(signature.callable_type()) else {
            panic!("a selected lifecycle call has a callable type");
        };

        let total = callable.execution() == CallableExecution::Synchronous
            && callable
                .phase_behaviors()
                .invocation()
                .execution_properties()
                .contains(&ExecutionProperty::Total);

        let unit = self
            .available_compiler_known_symbols()
            .type_representation(self.semantic_value_store()?, callable.result())
            == Some(RepresentationRole::Unit);

        Ok(match (total, unit) {
            (true, true) => MirCleanupReport::Nothing,
            (true, false) => MirCleanupReport::Incidents,
            (false, _) => MirCleanupReport::Failure,
        })
    }
}

#[cfg(test)]
mod tests {
    use bray_ir::MirCleanupReport;

    use crate::CancellationToken;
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
                MirCleanupReport::Incidents,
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
                .async_analysis(source_function_body_key(&compilation, "keep"))
                .expect("the cleanup of the parameter is checked");

            assert!(!checked.diagnostics().has_errors(), "{source}: {:?}", checked.diagnostics());

            assert_eq!(
                compilation
                    .cleanup_report(ty, checked.value(), &CancellationToken::new())
                    .expect("the declarations resolve"),
                report,
                "{source}"
            );
        }
    }
}
