use std::sync::Arc;

use bray_base::sorted_unique_shared_slice;
use bray_symbols::{
    AnySymbolId, CallableInstanceData, CallableOverloadSymbolId, CallableParameterDefaultProviderSymbolId,
    CallableParameterSymbolId, CallableSignature, ReceiverParameterSignature, TypeId, UnionVariantSymbolId,
};

use crate::{
    CallableDeclarationTemplate, PredicateCandidateTemplate, SelectedCallableReference, SelectedImplementationWitness,
};

/// How a call through a trait view finds a member of the trait.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TraitViewDispatch {
    /// The view as the subject that implements its trait.
    pub requirement: bray_symbols::ImplementationRequirementKey,
    /// The slot of the method in the table of the view.
    pub method: bray_symbols::SymbolOrdinal,
    /// The slot of the default value of its first parameter.
    pub defaults: bray_symbols::SymbolOrdinal,
}

/// The exact semantic target of a member selection.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct MemberTarget {
    member: AnySymbolId,
    result_type: Option<TypeId>,
    payload_variant: Option<UnionVariantSymbolId>,
    callable_instance: Option<CallableInstanceData>,
    constant_reference: Option<bray_symbols::ConstantTermId>,
    callable_signature: Option<CallableSignature>,
    callable_templates: Arc<[CallableDeclarationTemplate]>,
    predicate_template: Option<PredicateCandidateTemplate>,
    callable_defaults: Arc<[(CallableParameterSymbolId, CallableParameterDefaultProviderSymbolId)]>,
    trait_dispatch: Option<bray_symbols::ImplementationRequirementKey>,
    trait_view_dispatch: Option<Arc<TraitViewDispatch>>,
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
            result_type: Some(result_type),
            payload_variant: None,
            callable_instance: None,
            constant_reference: None,
            callable_signature: None,
            callable_templates: Arc::new([]),
            predicate_template: None,
            callable_defaults: Arc::new([]),
            trait_dispatch: None,
            trait_view_dispatch: None,
            witnesses: sorted_unique_shared_slice(witnesses),
        }
    }

    /// Creates a target for an overload, whose type is known once a call selects one of its arms.
    pub fn overload(
        member: CallableOverloadSymbolId,
        arms: impl IntoIterator<Item = CallableDeclarationTemplate>,
    ) -> Self {
        Self::called(member.into(), arms)
    }

    fn called(member: AnySymbolId, arms: impl IntoIterator<Item = CallableDeclarationTemplate>) -> Self {
        Self {
            member,
            result_type: None,
            payload_variant: None,
            callable_instance: None,
            constant_reference: None,
            callable_signature: None,
            callable_templates: arms.into_iter().collect(),
            predicate_template: None,
            callable_defaults: Arc::new([]),
            trait_dispatch: None,
            trait_view_dispatch: None,
            witnesses: Arc::new([]),
        }
    }

    /// Creates a target for a trait's predicate on a type, which only a call can use.
    pub fn predicate(template: PredicateCandidateTemplate) -> Self {
        let mut target = Self::called(template.definition().into_any(), []);

        target.trait_dispatch = template.requirement();
        target.predicate_template = Some(template);

        target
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
        self.callable_templates = Arc::new([template]);

        self
    }

    /// Returns a member target dispatched through one surrounding generic constraint.
    pub const fn with_trait_dispatch(mut self, dispatch: bray_symbols::ImplementationRequirementKey) -> Self {
        self.trait_dispatch = Some(dispatch);

        self
    }

    /// Retains how a call through a trait view finds the member.
    pub fn with_trait_view_dispatch(mut self, dispatch: TraitViewDispatch) -> Self {
        self.trait_view_dispatch = Some(Arc::new(dispatch));

        self
    }

    /// Returns how a call through a trait view finds the member.
    pub fn trait_view_dispatch(&self) -> Option<&TraitViewDispatch> {
        self.trait_view_dispatch.as_deref()
    }

    /// Returns the exact selected member.
    pub const fn member(&self) -> AnySymbolId {
        self.member
    }

    /// Returns this member function as a value that nothing calls. It has the callable type that its context expects.
    pub fn into_function_value(mut self) -> Self {
        self.result_type = None;

        self
    }

    /// Returns the member access result type. An overload, a predicate and a function that nothing calls have none.
    pub const fn result_type(&self) -> Option<TypeId> {
        self.result_type
    }

    /// Whether the member names a callable declaration, rather than a stored callable value.
    pub fn is_callable_declaration(&self) -> bool {
        bray_symbols::CallableDefinitionId::try_new(self.member).is_some() || self.is_overload()
    }

    /// Whether the member is an overload, so a call selects one of its arms.
    pub fn is_overload(&self) -> bool {
        self.member.kind() == bray_symbols::SymbolKind::CallableOverload
    }

    /// Returns the exact substituted callable when this member can be invoked.
    pub const fn callable_instance(&self) -> Option<CallableInstanceData> {
        self.callable_instance
    }

    /// Returns the reference to the function that this member names. `callable` is that function with all
    /// its generic arguments.
    pub fn callable_reference(&self, callable: CallableInstanceData) -> SelectedCallableReference {
        let witness = match self.witnesses() {
            [] => None,
            [witness] => Some(*witness),
            witnesses => panic!("a selected member has one implementation, actual: {witnesses:?}"),
        };

        SelectedCallableReference::new(callable).with_dispatch(self.trait_dispatch, witness)
    }

    /// Returns the resolved callable signature when this target is callable.
    pub const fn callable_signature(&self) -> Option<&CallableSignature> {
        self.callable_signature.as_ref()
    }

    /// Returns the generic callable declarations that a call through this member can select.
    pub fn callable_templates(&self) -> &[CallableDeclarationTemplate] {
        &self.callable_templates
    }

    /// Returns the trait's predicate that a call through this member applies.
    pub const fn predicate_template(&self) -> Option<&PredicateCandidateTemplate> {
        self.predicate_template.as_ref()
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
