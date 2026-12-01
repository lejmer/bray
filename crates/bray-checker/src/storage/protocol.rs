use bray_bound_tree::StorageProtocolCall;
use bray_compiler_known::CompilerKnownDeclarationKey;
use bray_diagnostics::DiagnosticResult;
use bray_symbols::{TypeData, TypeId};

use crate::{CheckerQueryError, CheckerRequestContext, CheckerUnitView};

pub(crate) fn implicit_input_type(
    values: &bray_symbols::SemanticValueStore,
    storage: &bray_bound_tree::StoragePlan,
    plan: bray_bound_tree::StorageAccessPlan,
) -> TypeId {
    let reached = storage.access(plan.access())
        .expect("implicit input retains its checked access")
        .reached_type();

    match plan.purpose() {
        bray_bound_tree::StorageAccessPurpose::Borrow(kind) => values
            .intern_type(TypeData::Borrow { kind, target: values.unborrowed_type(reached) })
            .expect("implicit receiver input retains its passed borrow type"),
        _ => reached,
    }
}

pub(crate) fn selected_storage_protocol_call<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    storage: TypeId,
    target: TypeId,
    member: &CompilerKnownDeclarationKey,
) -> Result<DiagnosticResult<Option<StorageProtocolCall>>, CheckerQueryError<C::UpstreamError>> {
    let selected = request
        .context()
        .storage_protocol_callable(storage, target, member)?;

    let (selected, diagnostics) = selected.into_parts();

    let call = selected
        .filter(|_| !diagnostics.has_errors())
        .and_then(|(callable, signature)| {
            let [parameter] = signature.parameters() else {
                return None;
            };

            if signature.receiver().is_some() {
                return None;
            }

            Some(StorageProtocolCall::new(
                callable,
                signature.callable_type(),
                parameter.ty(),
                signature.result(),
            ))
        });

    Ok(DiagnosticResult::new(call, diagnostics))
}

impl<C: CheckerRequestContext + ?Sized> super::plan::Planner<'_, C> {
    pub(in crate::storage) fn plan_owned_borrows(
        &mut self,
        owner: bray_symbols::TypeId,
    ) -> Result<bool, super::plan::PlanError<C::UpstreamError>> {
        let owner = self.request.semantic_values().unborrowed_type(owner);

        let data = self.request.semantic_values().type_data(owner);

        let TypeData::OwnedIndirection { storage, target } = data else {
            return Ok(false);
        };

        let mut complete = true;

        for (kind, member) in [
            (bray_symbols::BorrowKind::Shared, "StorageBorrow"),
            (bray_symbols::BorrowKind::Mutable, "StorageBorrowMut"),
        ] {
            let member = bray_compiler_known::CompilerKnownDeclarationKey::try_new(member).unwrap_or_else(|| panic!("plan_owned_borrows requires compiler-known declaration key, owner: {owner:?}"));

            let selected =
                super::selected_storage_protocol_call(self.request, *storage, *target, &member)?;

            let (call, diagnostics) = selected.into_parts();

            let rejected = diagnostics.has_errors();

            self.diagnostics.add_range(diagnostics);

            let call = match call {
                Some(call) => Some(call),
                None if !rejected => self.constrained_owned_borrow(*storage, *target, &member)?,
                None => None,
            };

            match call {
                Some(call) => self
                    .builder_mut()
                    .set_owned_borrow(owner, kind, call).unwrap_or_else(|error| panic!("The storage-plan builder rejected one exact relationship. in plan_owned_borrows: {error:?}")),
                None => complete = false,
            }
        }

        Ok(complete)
    }

    /// A generic storage policy has no selected implementation. Its declared `Storage<T>`
    /// constraint supplies the projection, which specialization realizes for each policy.
    fn constrained_owned_borrow(
        &self,
        storage: TypeId,
        target: TypeId,
        member: &CompilerKnownDeclarationKey,
    ) -> Result<Option<StorageProtocolCall>, super::plan::PlanError<C::UpstreamError>> {
        let Some(owner) = self
            .request
            .symbols()
            .symbol_for_key(self.request.unit().key().declared_owner())
        else {
            return Ok(None);
        };

        let selected = self
            .request
            .context()
            .constrained_storage_protocol_callable(owner, storage, target, member)?;

        Ok(selected.and_then(|(callable, signature, dispatch)| {
            let [parameter] = signature.parameters() else {
                return None;
            };

            Some(
                StorageProtocolCall::new(
                    callable,
                    signature.callable_type(),
                    parameter.ty(),
                    signature.result(),
                )
                .with_dispatch(dispatch),
            )
        }))
    }
}
