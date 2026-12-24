use bray_bound_tree::{LifecycleCallable, SlotBufferLifecycle};
use bray_symbols::{
    CallableInstanceData, CallableSignature, DeclaredStorageShape, GenericSubstitutionId, MemberLookupResult,
    NamedTypeSymbolId, TypeAssociatedLifecycleSlot, TypeData, TypeId,
};

use crate::compilation::CodegenPreparationError;
use crate::compilation::Compilation;
use crate::compilation::binder::binding_query_error;
use crate::compilation::generic_constraint::KnownConditions;
use crate::fact::{CancellationToken, FactQueryError};
use bray_compiler_known::CompilerKnownDeclarationKey;

impl Compilation {
    pub(in crate::compilation::product) fn lifecycle_callable(
        &self,
        ty: TypeId,
        slot: TypeAssociatedLifecycleSlot,
        cancellation: &CancellationToken,
    ) -> Result<Option<LifecycleCallable>, CodegenPreparationError> {
        let values = self.semantic_value_store()?;

        let data = values.type_data(ty);

        let TypeData::Named { substitution, .. } = data else {
            return Ok(None);
        };

        let selected = self.selected_lifecycle_signature(ty, slot, &KnownConditions::default(), cancellation)?;

        if selected.diagnostics().has_errors() {
            // The failure retains selected lifecycle diagnostics after the query result drops.
            return Err(CodegenPreparationError::Diagnostics(selected.diagnostics().clone()));
        }

        let Some((callable, signature)) = selected.value() else {
            return Ok(None);
        };

        self.concrete_member_callable(*callable, signature, *substitution, cancellation)
            .map(Some)
    }

    /// Returns a member callable with the concrete types that the generic arguments of its owner give its signature.
    fn concrete_member_callable(
        &self,
        callable: CallableInstanceData,
        signature: &CallableSignature,
        substitution: GenericSubstitutionId,
        cancellation: &CancellationToken,
    ) -> Result<LifecycleCallable, CodegenPreparationError> {
        let mut selected = LifecycleCallable::from_signature(
            self.semantic_value_store()?,
            self.available_compiler_known_symbols(),
            callable,
            signature,
        )
        .map_err(FactQueryError::SemanticValueStore)?;

        let concrete = |ty| self.concrete_codegen_type(ty, Some(substitution), None, cancellation);

        selected.receiver = concrete(selected.receiver)?;

        selected.result = match selected.result {
            bray_bound_tree::BoundCallResult::Immediate(ty) => {
                bray_bound_tree::BoundCallResult::Immediate(concrete(ty)?)
            }
            bray_bound_tree::BoundCallResult::LazyFuture(future) => {
                bray_bound_tree::BoundCallResult::LazyFuture(bray_bound_tree::BoundFutureConstruction::new(
                    concrete(future.completion_type())?,
                    concrete(future.future_type())?,
                ))
            }
        };

        Ok(selected)
    }

    /// Returns the parts of a recognized slot buffer and the operations that its end runs, or nothing for another type.
    pub(in crate::compilation::product::realization) fn slot_buffer_lifecycle(
        &self,
        definition: NamedTypeSymbolId,
        substitution: GenericSubstitutionId,
        cancellation: &CancellationToken,
    ) -> Result<Option<SlotBufferLifecycle>, CodegenPreparationError> {
        if !self.is_slot_buffer(definition, cancellation)? {
            return Ok(None);
        }

        let representation = self.declared_type_representation_with_cancellation(definition, cancellation)?;

        let DeclaredStorageShape::Structure(members) = representation.value().storage() else {
            panic!("the recognized slot buffer {definition:?} is a struct");
        };

        let [slots, occupancy] = &**members else {
            panic!("the recognized slot buffer {definition:?} has slots and an occupancy, got {members:?}");
        };

        let values = self.semantic_value_store()?;
        let buffer = self.resolve_codegen_type(slots.ty(), substitution, cancellation)?;
        let occupancy = self.resolve_codegen_type(occupancy.ty(), substitution, cancellation)?;

        let element = match values.type_data(buffer) {
            TypeData::Named { definition, substitution } => {
                self.raw_buffer_element(*definition, *substitution, cancellation)?
            }
            _ => None,
        }
        .expect("a raw buffer owns the slots of a slot buffer");

        let TypeData::Named { definition, substitution } = values.type_data(occupancy) else {
            panic!("a declared type is the occupancy of a slot buffer: {occupancy:?}");
        };

        let member = |name| self.named_member_callable(*definition, *substitution, name, cancellation);

        Ok(Some(SlotBufferLifecycle {
            buffer,
            element,
            occupancy,
            next: member("next_slot")?,
            vacate: member("vacate")?,
        }))
    }

    /// Returns the method `name` of the occupancy of a slot buffer for the generic arguments of the type.
    fn named_member_callable(
        &self,
        definition: NamedTypeSymbolId,
        substitution: GenericSubstitutionId,
        name: &str,
        cancellation: &CancellationToken,
    ) -> Result<LifecycleCallable, CodegenPreparationError> {
        let context = self.binding_context(cancellation)?;

        let MemberLookupResult::Found(member) = context
            .lookup_member(definition.into_any(), name)
            .map_err(binding_query_error)?
        else {
            panic!("the occupancy {definition:?} of a slot buffer declares the method {name}");
        };

        let (callable, mut diagnostics) = self.type_member_callable(member, substitution, cancellation)?.into_parts();

        let signature = match callable {
            Some(callable) => self
                .resolve_callable_instance_signature(&context, callable, &KnownConditions::default(), &mut diagnostics)?
                .map(|signature| (callable, signature)),
            None => None,
        };

        if diagnostics.has_errors() {
            return Err(CodegenPreparationError::Diagnostics(diagnostics));
        }

        let (callable, signature) =
            signature.unwrap_or_else(|| panic!("the method {name} of {definition:?} has a signature"));

        self.concrete_member_callable(callable, &signature, substitution, cancellation)
    }

    pub(in crate::compilation::product::realization) fn storage_lifecycle_callable(
        &self,
        storage: TypeId,
        target: TypeId,
        member: &CompilerKnownDeclarationKey,
        cancellation: &CancellationToken,
    ) -> Result<LifecycleCallable, CodegenPreparationError> {
        let binding_context = self.binding_context(cancellation)?;

        let selected = crate::compilation::operation::selected_storage_callable(
            self,
            &binding_context,
            storage,
            target,
            member,
            cancellation,
        )?;

        if selected.diagnostics().has_errors() {
            // Preserve the selected implementation's diagnostics beyond this query result.
            return Err(CodegenPreparationError::Diagnostics(selected.diagnostics().clone()));
        }

        let (_, _, callable, signature) = selected.value().as_ref().unwrap_or_else(|| {
            panic!("checked storage {storage:?} for {target:?} retains selected operation {member:?}")
        });

        let values = self.semantic_value_store()?;

        let callable_type = values.type_data(signature.callable_type());

        let TypeData::Callable(callable_type) = callable_type else {
            panic!(
                "checked storage operation {member:?} retains callable type {:?}, got {callable_type:?}",
                signature.callable_type()
            );
        };

        let [parameter] = signature.parameters() else {
            panic!(
                "checked storage operation {member:?} retains one parameter, got {:?}",
                signature.parameters()
            );
        };

        Ok(LifecycleCallable {
            callable: *callable,
            abi: callable_type.abi(),
            phase_behaviors: std::sync::Arc::new(callable_type.phase_behaviors().clone()),
            receiver: parameter.ty(),
            result: bray_bound_tree::BoundCallResult::Immediate(signature.result()),
        })
    }
}
