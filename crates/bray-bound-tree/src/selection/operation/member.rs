use std::sync::Arc;

use bray_base::sorted_unique_shared_slice;
use bray_symbols::{
    AnySymbolId, CallableInstanceData, CallableParameterDefaultProviderSymbolId, CallableParameterSymbolId,
    CallableSignature, ReceiverParameterSignature, TypeId, UnionVariantSymbolId,
};

use crate::{CallableDeclarationTemplate, SelectedImplementationWitness};

/// The exact semantic target of a member selection.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct MemberTarget {
    member: AnySymbolId,
    result_type: TypeId,
    payload_variant: Option<UnionVariantSymbolId>,
    callable_instance: Option<CallableInstanceData>,
    constant_reference: Option<bray_symbols::ConstantTermId>,
    callable_signature: Option<CallableSignature>,
    callable_template: Option<CallableDeclarationTemplate>,
    callable_defaults: Arc<[(CallableParameterSymbolId, CallableParameterDefaultProviderSymbolId)]>,
    trait_dispatch: Option<bray_symbols::ImplementationRequirementKey>,
    trait_view_dispatch: Option<(bray_symbols::SymbolOrdinal, bray_symbols::SymbolOrdinal)>,
    witnesses: Arc<[SelectedImplementationWitness]>,
}

impl MemberTarget {
    /// Creates one exact member target and its selected implementation witnesses.
    pub fn new(
        member: AnySymbolId,
        result_type: TypeId,
        witnesses: impl IntoIterator<Item = SelectedImplementationWitness>,
    ) -> Self {
        Self {
            member,
            result_type,
            payload_variant: None,
            callable_instance: None,
            constant_reference: None,
            callable_signature: None,
            callable_template: None,
            callable_defaults: Arc::new([]),
            trait_dispatch: None,
            trait_view_dispatch: None,
            witnesses: sorted_unique_shared_slice(witnesses),
        }
    }

    /// Retains the variant that declares the selected payload field.
    pub const fn with_payload_variant(mut self, variant: UnionVariantSymbolId) -> Self {
        self.payload_variant = Some(variant);

        self
    }

    /// Returns the component that this member selects, if it is a stored field.
    pub fn projection(&self) -> Option<crate::StorageProjection> {
        match self.member {
            AnySymbolId::StructField(field) => Some(crate::StorageProjection::ProductField(field)),
            AnySymbolId::UnionPayloadField(field) => Some(crate::StorageProjection::ActiveUnionPayloadField {
                variant: self.payload_variant.expect("selected payload field retains its variant"),
                field,
            }),
            _ => None,
        }
    }

    /// Retains the applied constant or deferred trait constant selected by this member.
    pub const fn with_constant_reference(mut self, term: bray_symbols::ConstantTermId) -> Self {
        self.constant_reference = Some(term);

        self
    }

    /// Returns whether this member denotes a type used as a qualifier.
    pub const fn is_type_qualifier(&self) -> bool {
        matches!(
            self.member,
            AnySymbolId::InherentTypeMember(_) | AnySymbolId::TraitTypeMember(_) | AnySymbolId::TraitTypeFulfillment(_)
        )
    }

    /// Returns the selected constant reference, including its generic context.
    pub const fn constant_reference(&self) -> Option<bray_symbols::ConstantTermId> {
        self.constant_reference
    }

    /// Returns a member target with its exact substituted callable instance and signature.
    pub fn with_callable(
        mut self,
        callable: CallableInstanceData,
        signature: CallableSignature,
        defaults: impl IntoIterator<Item = (CallableParameterSymbolId, CallableParameterDefaultProviderSymbolId)>,
    ) -> Self {
        self.callable_instance = Some(callable);
        self.callable_signature = Some(signature);
        self.callable_defaults = sorted_unique_shared_slice(defaults);

        self
    }

    /// Returns a member target with its unresolved generic callable declaration.
    pub fn with_callable_template(mut self, template: CallableDeclarationTemplate) -> Self {
        self.callable_template = Some(template);

        self
    }

    /// Returns a member target dispatched through one surrounding generic constraint.
    pub const fn with_trait_dispatch(mut self, dispatch: bray_symbols::ImplementationRequirementKey) -> Self {
        self.trait_dispatch = Some(dispatch);

        self
    }

    /// Retains the method slot and first parameter-default slot in the view table.
    pub const fn with_trait_view_dispatch(
        mut self,
        method: bray_symbols::SymbolOrdinal,
        defaults: bray_symbols::SymbolOrdinal,
    ) -> Self {
        self.trait_view_dispatch = Some((method, defaults));

        self
    }

    /// Returns the method slot and first parameter-default slot for runtime dispatch.
    pub const fn trait_view_dispatch(&self) -> Option<(bray_symbols::SymbolOrdinal, bray_symbols::SymbolOrdinal)> {
        self.trait_view_dispatch
    }

    /// Returns the exact selected member.
    pub const fn member(&self) -> AnySymbolId {
        self.member
    }

    /// Returns the member access result type.
    pub const fn result_type(&self) -> TypeId {
        self.result_type
    }

    /// Whether the member names a callable declaration, rather than a stored callable value.
    pub fn is_callable_declaration(&self) -> bool {
        bray_symbols::CallableDefinitionId::try_new(self.member).is_some()
            || self.member.kind() == bray_symbols::SymbolKind::CallableOverload
    }

    /// Returns the exact substituted callable when this member can be invoked.
    pub const fn callable_instance(&self) -> Option<CallableInstanceData> {
        self.callable_instance
    }

    /// Returns the resolved callable signature when this target is callable.
    pub const fn callable_signature(&self) -> Option<&CallableSignature> {
        self.callable_signature.as_ref()
    }

    /// Returns the generic callable declaration selected for this member access.
    pub const fn callable_template(&self) -> Option<&CallableDeclarationTemplate> {
        self.callable_template.as_ref()
    }

    /// Returns the declaration defaults available when this member is invoked directly.
    pub fn callable_defaults(&self) -> &[(CallableParameterSymbolId, CallableParameterDefaultProviderSymbolId)] {
        &self.callable_defaults
    }

    /// Returns the resolved implicit receiver when this target is callable.
    pub const fn receiver(&self) -> Option<ReceiverParameterSignature> {
        match &self.callable_signature {
            Some(signature) => signature.receiver(),
            None => None,
        }
    }

    /// Returns the surrounding generic constraint that supplies dispatch.
    pub const fn trait_dispatch(&self) -> Option<bray_symbols::ImplementationRequirementKey> {
        self.trait_dispatch
    }

    /// Returns implementation requirements and witnesses in canonical order.
    pub fn witnesses(&self) -> &[SelectedImplementationWitness] {
        &self.witnesses
    }
}
