use bray_compiler_known::{CatalogDeclarationSurface, CompilerKnownDeclarationId};
use bray_declarations::{DeclarationId, SyntaxAnchor};

use crate::relationship::{
    BuildRelationships, CallableParameterRelationships, CallableRelationships, GenericParameterRelationships,
    GenericRelationships, ImplementationRelationships, LeafRelationships, OverloadRelationships,
    PredicateParameterRelationships, PredicateRelationships, RelationshipIndex,
    StructFieldRelationships, StructRelationships, TraitRelationships, UnionPayloadFieldRelationships,
    UnionRelationships, VariantRelationships,
};
use crate::{
    AnySymbolId, ImportedInterfaceId, ImportedSemanticKey, InterfaceSymbolId, MemberVisibility, SymbolKey, SymbolName,
    SymbolOrigin,
};

macro_rules! for_each_declaration_symbol {
    ($consumer:ident) => {
        $consumer! {
            TrustedCapabilitySymbol, TrustedCapabilitySymbolId, TrustedCapability, trusted_capability, trusted_capabilities, LeafRelationships;
            ConstantSymbol, ConstantSymbolId, Constant, constant, constants, LeafRelationships;
            StaticSymbol, StaticSymbolId, Static, static_symbol, statics, GenericRelationships;
            FunctionSymbol, FunctionSymbolId, Function, function, functions, CallableRelationships;
            PredicateSymbol, PredicateSymbolId, Predicate, predicate, predicates, PredicateRelationships;
            CallableContractSymbol, CallableContractSymbolId, CallableContract, callable_contract, callable_contracts, GenericRelationships;
            CallableOverloadSymbol, CallableOverloadSymbolId, CallableOverload, callable_overload, callable_overloads, OverloadRelationships;
            ImplementationOverloadSymbol, ImplementationOverloadSymbolId, ImplementationOverload, implementation_overload, implementation_overloads, OverloadRelationships;
            StructSymbol, StructSymbolId, Struct, structure, structures, StructRelationships;
            UnionSymbol, UnionSymbolId, Union, union, unions, UnionRelationships;
            TraitSymbol, TraitSymbolId, Trait, trait_symbol, traits, TraitRelationships;
            InherentImplementationSymbol, InherentImplementationSymbolId, InherentImplementation, inherent_implementation, inherent_implementations, ImplementationRelationships;
            UnnamedTraitImplementationSymbol, UnnamedTraitImplementationSymbolId, UnnamedTraitImplementation, unnamed_trait_implementation, unnamed_trait_implementations, ImplementationRelationships;
            NamedTraitImplementationSymbol, NamedTraitImplementationSymbolId, NamedTraitImplementation, named_trait_implementation, named_trait_implementations, ImplementationRelationships;
            StructFieldSymbol, StructFieldSymbolId, StructField, struct_field, struct_fields, StructFieldRelationships;
            UnionVariantSymbol, UnionVariantSymbolId, UnionVariant, union_variant, union_variants, VariantRelationships;
            UnionPayloadFieldSymbol, UnionPayloadFieldSymbolId, UnionPayloadField, union_payload_field, union_payload_fields, UnionPayloadFieldRelationships;
            TypeCallableMemberSymbol, TypeCallableMemberSymbolId, TypeCallableMember, type_callable_member, type_callable_members, CallableRelationships;
            ConstructorSymbol, ConstructorSymbolId, Constructor, constructor, constructors, CallableRelationships;
            FinalizerSymbol, FinalizerSymbolId, Finalizer, finalizer, finalizers, CallableRelationships;
            DestructorSymbol, DestructorSymbolId, Destructor, destructor, destructors, CallableRelationships;
            ScopeEnterSymbol, ScopeEnterSymbolId, ScopeEnter, scope_enter, scope_enters, CallableRelationships;
            ScopeExitSymbol, ScopeExitSymbolId, ScopeExit, scope_exit, scope_exits, CallableRelationships;
            InherentTypeMemberSymbol, InherentTypeMemberSymbolId, InherentTypeMember, inherent_type_member, inherent_type_members, LeafRelationships;
            TraitCallableMemberSymbol, TraitCallableMemberSymbolId, TraitCallableMember, trait_callable_member, trait_callable_members, CallableRelationships;
            TraitConstantMemberSymbol, TraitConstantMemberSymbolId, TraitConstantMember, trait_constant_member, trait_constant_members, LeafRelationships;
            TraitTypeMemberSymbol, TraitTypeMemberSymbolId, TraitTypeMember, trait_type_member, trait_type_members, LeafRelationships;
            TraitPredicateMemberSymbol, TraitPredicateMemberSymbolId, TraitPredicateMember, trait_predicate_member, trait_predicate_members, PredicateRelationships;
            TraitFinalizerRequirementSymbol, TraitFinalizerRequirementSymbolId, TraitFinalizerRequirement, trait_finalizer_requirement, trait_finalizer_requirements, CallableRelationships;
            TraitDestructorRequirementSymbol, TraitDestructorRequirementSymbolId, TraitDestructorRequirement, trait_destructor_requirement, trait_destructor_requirements, CallableRelationships;
            TraitScopeEnterRequirementSymbol, TraitScopeEnterRequirementSymbolId, TraitScopeEnterRequirement, trait_scope_enter_requirement, trait_scope_enter_requirements, CallableRelationships;
            TraitScopeExitRequirementSymbol, TraitScopeExitRequirementSymbolId, TraitScopeExitRequirement, trait_scope_exit_requirement, trait_scope_exit_requirements, CallableRelationships;
            TraitCallableFulfillmentSymbol, TraitCallableFulfillmentSymbolId, TraitCallableFulfillment, trait_callable_fulfillment, trait_callable_fulfillments, CallableRelationships;
            TraitConstantFulfillmentSymbol, TraitConstantFulfillmentSymbolId, TraitConstantFulfillment, trait_constant_fulfillment, trait_constant_fulfillments, LeafRelationships;
            TraitTypeFulfillmentSymbol, TraitTypeFulfillmentSymbolId, TraitTypeFulfillment, trait_type_fulfillment, trait_type_fulfillments, LeafRelationships;
            TraitPredicateFulfillmentSymbol, TraitPredicateFulfillmentSymbolId, TraitPredicateFulfillment, trait_predicate_fulfillment, trait_predicate_fulfillments, PredicateRelationships;
            TraitScopeEnterFulfillmentSymbol, TraitScopeEnterFulfillmentSymbolId, TraitScopeEnterFulfillment, trait_scope_enter_fulfillment, trait_scope_enter_fulfillments, CallableRelationships;
            TraitScopeExitFulfillmentSymbol, TraitScopeExitFulfillmentSymbolId, TraitScopeExitFulfillment, trait_scope_exit_fulfillment, trait_scope_exit_fulfillments, CallableRelationships;
            GenericTypeParameterSymbol, GenericTypeParameterSymbolId, GenericTypeParameter, generic_type_parameter, generic_type_parameters, GenericParameterRelationships;
            GenericConstParameterSymbol, GenericConstParameterSymbolId, GenericConstParameter, generic_const_parameter, generic_const_parameters, GenericParameterRelationships;
            CallableParameterSymbol, CallableParameterSymbolId, CallableParameter, callable_parameter, callable_parameters, CallableParameterRelationships;
            PredicateParameterSymbol, PredicateParameterSymbolId, PredicateParameter, predicate_parameter, predicate_parameters, PredicateParameterRelationships;
        }
    };
}

pub(crate) use for_each_declaration_symbol;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) enum DeclarationSymbolIdentity {
    Source {
        key: SymbolKey,
        containing_symbol: AnySymbolId,
        declaration: DeclarationId,
        syntax: SyntaxAnchor,
        visibility: MemberVisibility,
    },
    InferredImplementationParameter {
        key: SymbolKey,
        containing_symbol: AnySymbolId,
        name: SymbolName,
        inference_sources: Box<[SyntaxAnchor]>,
        is_recovered: bool,
    },
    CompilerKnown {
        key: SymbolKey,
        containing_symbol: AnySymbolId,
        declaration: CompilerKnownDeclarationId,
        surface: CatalogDeclarationSurface,
        origin: SymbolOrigin,
        parameter_name: Option<SymbolName>,
    },
    Imported {
        key: SymbolKey,
        containing_symbol: AnySymbolId,
        backing: ImportedSymbolBacking,
        visibility: MemberVisibility,
    },
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct ImportedSymbolBacking {
    interface: ImportedInterfaceId,
    symbol: InterfaceSymbolId,
}

impl ImportedSymbolBacking {
    pub(crate) const fn new(interface: ImportedInterfaceId, symbol: InterfaceSymbolId) -> Self {
        Self { interface, symbol }
    }

    pub(crate) fn semantic_key<I: crate::ExactSymbolId>(self) -> ImportedSemanticKey<I> {
        ImportedSemanticKey::from_validated(self.interface, self.symbol)
    }
}

impl DeclarationSymbolIdentity {
    pub(crate) const fn new(
        key: SymbolKey,
        containing_symbol: AnySymbolId,
        declaration: DeclarationId,
        syntax: SyntaxAnchor,
        visibility: MemberVisibility,
    ) -> Self {
        Self::Source {
            key,
            containing_symbol,
            declaration,
            syntax,
            visibility,
        }
    }

    pub(crate) const fn compiler_known(
        key: SymbolKey,
        containing_symbol: AnySymbolId,
        declaration: CompilerKnownDeclarationId,
        surface: CatalogDeclarationSurface,
        origin: SymbolOrigin,
    ) -> Self {
        Self::CompilerKnown {
            key,
            containing_symbol,
            declaration,
            surface,
            origin,
            parameter_name: None,
        }
    }

    pub(crate) const fn compiler_known_parameter(
        key: SymbolKey,
        containing_symbol: AnySymbolId,
        declaration: CompilerKnownDeclarationId,
        surface: CatalogDeclarationSurface,
        origin: SymbolOrigin,
        name: SymbolName,
    ) -> Self {
        Self::CompilerKnown {
            key,
            containing_symbol,
            declaration,
            surface,
            origin,
            parameter_name: Some(name),
        }
    }

    pub(crate) fn inferred_implementation_parameter(
        key: SymbolKey,
        containing_symbol: AnySymbolId,
        name: SymbolName,
        inference_sources: impl IntoIterator<Item = SyntaxAnchor>,
    ) -> Self {
        let inference_sources = inference_sources.into_iter().collect::<Box<[_]>>();
        let is_recovered = inference_sources.iter().any(|source| source.is_recovered());

        Self::InferredImplementationParameter {
            key,
            containing_symbol,
            name,
            inference_sources,
            is_recovered,
        }
    }

    pub(crate) const fn imported(
        key: SymbolKey,
        containing_symbol: AnySymbolId,
        backing: ImportedSymbolBacking,
        visibility: MemberVisibility,
    ) -> Self {
        Self::Imported { key, containing_symbol, backing, visibility }
    }

    const fn visibility(&self) -> MemberVisibility {
        match self {
            Self::Source { visibility, .. } | Self::Imported { visibility, .. } => *visibility,
            Self::InferredImplementationParameter { .. } | Self::CompilerKnown { .. } => MemberVisibility::Public,
        }
    }

    pub(crate) const fn containing_symbol(&self) -> AnySymbolId {
        match self {
            Self::Source { containing_symbol, .. }
            | Self::InferredImplementationParameter { containing_symbol, .. }
            | Self::CompilerKnown { containing_symbol, .. }
            | Self::Imported { containing_symbol, .. } => *containing_symbol,
        }
    }

    pub(crate) const fn source_declaration(&self) -> Option<DeclarationId> {
        match self {
            Self::Source { declaration, .. } => Some(*declaration),
            Self::InferredImplementationParameter { .. } | Self::CompilerKnown { .. } | Self::Imported { .. } => None,
        }
    }

    const fn key(&self) -> &SymbolKey {
        match self {
            Self::Source { key, .. }
            | Self::InferredImplementationParameter { key, .. }
            | Self::CompilerKnown { key, .. }
            | Self::Imported { key, .. } => key,
        }
    }

    const fn origin(&self) -> SymbolOrigin {
        match self {
            Self::Source { .. } => SymbolOrigin::Source,
            Self::InferredImplementationParameter { .. } => SymbolOrigin::Synthesized,
            Self::CompilerKnown { origin, .. } => *origin,
            Self::Imported { .. } => SymbolOrigin::Imported,
        }
    }

    const fn syntax_anchor(&self) -> Option<SyntaxAnchor> {
        match self {
            Self::Source { syntax, .. } => Some(*syntax),
            Self::InferredImplementationParameter { inference_sources, .. } => inference_sources.first().copied(),
            Self::CompilerKnown { .. } | Self::Imported { .. } => None,
        }
    }

    fn imported_semantic_key<I: crate::ExactSymbolId>(&self) -> Option<ImportedSemanticKey<I>> {
        match self {
            Self::Imported { backing, .. } => Some(backing.semantic_key()),
            Self::Source { .. } | Self::InferredImplementationParameter { .. } | Self::CompilerKnown { .. } => None,
        }
    }

    pub(crate) const fn inferred_name(&self) -> Option<&SymbolName> {
        match self {
            Self::InferredImplementationParameter { name, .. } => Some(name),
            Self::CompilerKnown { parameter_name, .. } => parameter_name.as_ref(),
            Self::Source { .. } | Self::Imported { .. } => None,
        }
    }

    pub(super) fn inference_sources(&self) -> &[SyntaxAnchor] {
        match self {
            Self::InferredImplementationParameter { inference_sources, .. } => inference_sources,
            Self::Source { .. } | Self::CompilerKnown { .. } | Self::Imported { .. } => &[],
        }
    }
}

macro_rules! define_declaration_symbol_records {
    ($($record:ident, $id:ident, $variant:ident, $singular:ident, $plural:ident, $relationships:ty;)+) => {
        $(
            #[doc = concat!("The immutable identity record for a `", stringify!($variant), "` symbol.")]
            #[derive(Clone, Debug, Eq, Hash, PartialEq)]
            pub struct $record {
                id: crate::$id,
                pub(super) identity: DeclarationSymbolIdentity,
                pub(super) relationships: $relationships,
            }

            impl $record {
                pub(crate) fn new(
                    id: crate::$id,
                    identity: DeclarationSymbolIdentity,
                    relationship_index: &RelationshipIndex,
                ) -> Option<Self> {
                    let relationships =
                        <$relationships as BuildRelationships<crate::$id>>::build(
                            id,
                            relationship_index,
                        )?;

                    Some(Self {
                        id,
                        identity,
                        relationships,
                    })
                }

                /// Returns this symbol's exact compilation-local ID.
                pub const fn id(&self) -> crate::$id {
                    self.id
                }

                /// Returns this symbol's stable semantic key.
                pub const fn key(&self) -> &SymbolKey {
                    self.identity.key()
                }

                /// Returns the declaration's accessibility at its own boundary.
                pub const fn visibility(&self) -> MemberVisibility {
                    self.identity.visibility()
                }

                /// Returns this symbol's origin.
                pub const fn origin(&self) -> SymbolOrigin {
                    self.identity.origin()
                }

                /// Returns this symbol's immediate semantic container.
                pub const fn containing_symbol(&self) -> AnySymbolId {
                    self.identity.containing_symbol()
                }

                /// Returns the declaration that introduced this symbol.
                pub const fn declaration(&self) -> Option<DeclarationId> {
                    self.identity.source_declaration()
                }

                /// Returns the stable syntax anchor that introduced this symbol.
                pub const fn syntax_anchor(&self) -> Option<SyntaxAnchor> {
                    self.identity.syntax_anchor()
                }

                /// Returns the catalog-local declaration identity for compiler-known symbols.
                pub const fn compiler_known_declaration(
                    &self,
                ) -> Option<CompilerKnownDeclarationId> {
                    match &self.identity {
                        DeclarationSymbolIdentity::Source { .. }
                        | DeclarationSymbolIdentity::InferredImplementationParameter { .. } => None,
                        DeclarationSymbolIdentity::Imported { .. } => None,
                        DeclarationSymbolIdentity::CompilerKnown { declaration, .. } => {
                            Some(*declaration)
                        }
                    }
                }

                /// Returns the generated declaration surface for compiler-known symbols.
                pub const fn compiler_known_surface(&self) -> Option<CatalogDeclarationSurface> {
                    match &self.identity {
                        DeclarationSymbolIdentity::Source { .. }
                        | DeclarationSymbolIdentity::InferredImplementationParameter { .. } => None,
                        DeclarationSymbolIdentity::Imported { .. } => None,
                        DeclarationSymbolIdentity::CompilerKnown { surface, .. } => Some(*surface),
                    }
                }

                /// Returns the imported semantic key, when available.
                pub fn imported_semantic_key(&self) -> Option<ImportedSemanticKey<crate::$id>> {
                    self.identity.imported_semantic_key()
                }

                /// Returns whether the introducing syntax contains parser recovery.
                pub const fn is_recovered(&self) -> bool {
                    match &self.identity {
                        DeclarationSymbolIdentity::Source { syntax, .. } => syntax.is_recovered(),
                        DeclarationSymbolIdentity::InferredImplementationParameter {
                            is_recovered, ..
                        } => *is_recovered,
                        DeclarationSymbolIdentity::CompilerKnown { .. }
                        | DeclarationSymbolIdentity::Imported { .. } => false,
                    }
                }
            }
        )+
    };
}

for_each_declaration_symbol!(define_declaration_symbol_records);

/// The synthesized receiver parameter of an instance-associated callable.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct ReceiverParameterSymbol {
    id: crate::ReceiverParameterSymbolId,
    key: SymbolKey,
    owner: crate::CallableSymbolId,
    imported: Option<ImportedSymbolBacking>,
}

impl ReceiverParameterSymbol {
    pub(crate) const fn new(
        id: crate::ReceiverParameterSymbolId,
        key: SymbolKey,
        owner: crate::CallableSymbolId,
    ) -> Self {
        Self { id, key, owner, imported: None }
    }

    pub(crate) const fn new_imported(
        id: crate::ReceiverParameterSymbolId,
        key: SymbolKey,
        owner: crate::CallableSymbolId,
        imported: ImportedSymbolBacking,
    ) -> Self {
        Self { id, key, owner, imported: Some(imported) }
    }

    /// Returns this receiver's exact compilation-local ID.
    pub const fn id(&self) -> crate::ReceiverParameterSymbolId {
        self.id
    }

    /// Returns this receiver's deterministic synthesized key.
    pub const fn key(&self) -> &SymbolKey {
        &self.key
    }

    /// Returns this receiver's synthesized origin.
    pub const fn origin(&self) -> SymbolOrigin {
        if self.imported.is_some() {
            SymbolOrigin::Imported
        } else {
            SymbolOrigin::Synthesized
        }
    }

    /// Returns the callable that owns this receiver.
    pub const fn owner(&self) -> crate::CallableSymbolId {
        self.owner
    }

    /// Returns the receiver's fixed position before written parameters.
    pub const fn ordinal(&self) -> u32 {
        0
    }

    /// Returns the imported semantic key, when available.
    pub fn imported_semantic_key(&self) -> Option<ImportedSemanticKey<crate::ReceiverParameterSymbolId>> {
        self.imported.map(ImportedSymbolBacking::semantic_key)
    }
}
