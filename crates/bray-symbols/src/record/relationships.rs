use bray_declarations::SyntaxAnchor;

use crate::relationship::RuntimeDefaultPresence;
use crate::{AnySymbolId, SymbolName};

use super::{
    CallableContractSymbol, CallableOverloadSymbol, CallableParameterSymbol, ConstructorSymbol, DestructorSymbol,
    FinalizerSymbol, FunctionSymbol, GenericConstParameterSymbol, GenericTypeParameterSymbol,
    ImplementationOverloadSymbol, InherentImplementationSymbol, NamedTraitImplementationSymbol,
    PredicateParameterSymbol, PredicateSymbol, ScopeEnterSymbol, ScopeExitSymbol, StaticSymbol, StructFieldSymbol,
    StructSymbol, TraitCallableFulfillmentSymbol, TraitCallableMemberSymbol, TraitDestructorRequirementSymbol,
    TraitFinalizerRequirementSymbol, TraitPredicateFulfillmentSymbol, TraitPredicateMemberSymbol,
    TraitScopeEnterFulfillmentSymbol, TraitScopeEnterRequirementSymbol, TraitScopeExitFulfillmentSymbol,
    TraitScopeExitRequirementSymbol, TraitSymbol, TypeCallableMemberSymbol, UnionPayloadFieldSymbol, UnionSymbol,
    UnionVariantSymbol, UnnamedTraitImplementationSymbol,
};

macro_rules! impl_generic_relationships {
    ($($record:ident),+ $(,)?) => {
        $(
            impl $record {
                /// Returns generic type parameters in declaration order.
                pub fn generic_type_parameters(&self) -> &[crate::GenericTypeParameterSymbolId] {
                    &self.relationships.type_parameters
                }

                /// Returns generic constant parameters in declaration order.
                pub fn generic_const_parameters(&self) -> &[crate::GenericConstParameterSymbolId] {
                    &self.relationships.const_parameters
                }
            }
        )+
    };
}

macro_rules! impl_callable_relationships {
    ($($record:ident),+ $(,)?) => {
        $(
            impl $record {
                /// Returns generic type parameters in declaration order.
                pub fn generic_type_parameters(&self) -> &[crate::GenericTypeParameterSymbolId] {
                    &self.relationships.generics.type_parameters
                }

                /// Returns generic constant parameters in declaration order.
                pub fn generic_const_parameters(&self) -> &[crate::GenericConstParameterSymbolId] {
                    &self.relationships.generics.const_parameters
                }

                /// Returns written callable parameters in declaration order.
                pub fn parameters(&self) -> &[crate::CallableParameterSymbolId] {
                    &self.relationships.parameters
                }

                /// Returns the implicit receiver when this callable is instance-associated.
                pub const fn receiver(&self) -> Option<crate::ReceiverParameterSymbolId> {
                    self.relationships.receiver
                }
            }
        )+
    };
}

macro_rules! impl_predicate_relationships {
    ($($record:ident),+ $(,)?) => {
        $(
            impl $record {
                /// Returns generic type parameters in declaration order.
                pub fn generic_type_parameters(&self) -> &[crate::GenericTypeParameterSymbolId] {
                    &self.relationships.generics.type_parameters
                }

                /// Returns generic constant parameters in declaration order.
                pub fn generic_const_parameters(&self) -> &[crate::GenericConstParameterSymbolId] {
                    &self.relationships.generics.const_parameters
                }

                /// Returns predicate parameters in declaration order.
                pub fn parameters(&self) -> &[crate::PredicateParameterSymbolId] {
                    &self.relationships.parameters
                }
            }
        )+
    };
}

impl_generic_relationships!(StaticSymbol, CallableContractSymbol);

impl_callable_relationships!(
    FunctionSymbol,
    TypeCallableMemberSymbol,
    ConstructorSymbol,
    FinalizerSymbol,
    DestructorSymbol,
    ScopeEnterSymbol,
    ScopeExitSymbol,
    TraitCallableMemberSymbol,
    TraitFinalizerRequirementSymbol,
    TraitDestructorRequirementSymbol,
    TraitScopeEnterRequirementSymbol,
    TraitScopeExitRequirementSymbol,
    TraitCallableFulfillmentSymbol,
    TraitScopeEnterFulfillmentSymbol,
    TraitScopeExitFulfillmentSymbol,
);

impl_predicate_relationships!(PredicateSymbol, TraitPredicateMemberSymbol, TraitPredicateFulfillmentSymbol,);

impl CallableOverloadSymbol {
    /// Returns unresolved overload-arm path anchors in source order.
    pub fn arm_syntax(&self) -> &[SyntaxAnchor] {
        &self.relationships.arm_syntax
    }

    /// Returns imported overload-arm symbols in interface order.
    pub fn arms(&self) -> &[AnySymbolId] {
        &self.relationships.arms
    }
}

impl ImplementationOverloadSymbol {
    /// Returns unresolved overload-arm path anchors in source order.
    pub fn arm_syntax(&self) -> &[SyntaxAnchor] {
        &self.relationships.arm_syntax
    }

    /// Returns imported overload-arm symbols in interface order.
    pub fn arms(&self) -> &[AnySymbolId] {
        &self.relationships.arms
    }
}

macro_rules! impl_named_type_relationships {
    ($record:ident) => {
        impl $record {
            /// Returns generic type parameters in declaration order.
            pub fn generic_type_parameters(&self) -> &[crate::GenericTypeParameterSymbolId] {
                &self.relationships.generics.type_parameters
            }

            /// Returns generic constant parameters in declaration order.
            pub fn generic_const_parameters(&self) -> &[crate::GenericConstParameterSymbolId] {
                &self.relationships.generics.const_parameters
            }

            /// Returns directly declared constructors in source order.
            pub fn constructors(&self) -> &[crate::ConstructorSymbolId] {
                &self.relationships.constructors
            }

            /// Returns directly declared finalizers in source order.
            pub fn finalizers(&self) -> &[crate::FinalizerSymbolId] {
                &self.relationships.finalizers
            }

            /// Returns directly declared destructors in source order.
            pub fn destructors(&self) -> &[crate::DestructorSymbolId] {
                &self.relationships.destructors
            }

            /// Returns directly declared scope-enter members in source order.
            pub fn scope_enters(&self) -> &[crate::ScopeEnterSymbolId] {
                &self.relationships.scope_enters
            }

            /// Returns directly declared scope-exit members in source order.
            pub fn scope_exits(&self) -> &[crate::ScopeExitSymbolId] {
                &self.relationships.scope_exits
            }

            /// Returns directly declared callable members in source order.
            pub fn callable_members(&self) -> &[crate::TypeCallableMemberSymbolId] {
                &self.relationships.callables
            }

            /// Returns directly declared associated constants in source order.
            pub fn constants(&self) -> &[crate::ConstantSymbolId] {
                &self.relationships.constants
            }

            /// Returns directly declared associated predicates in source order.
            pub fn predicates(&self) -> &[crate::PredicateSymbolId] {
                &self.relationships.predicates
            }

            /// Returns directly declared type-valued members in source order.
            pub fn type_members(&self) -> &[crate::InherentTypeMemberSymbolId] {
                &self.relationships.type_members
            }

            /// Returns directly declared callable overload families in source order.
            pub fn callable_overloads(&self) -> &[crate::CallableOverloadSymbolId] {
                &self.relationships.overloads
            }
        }
    };
}

impl_named_type_relationships!(StructSymbol);
impl_named_type_relationships!(UnionSymbol);

impl StructSymbol {
    /// Returns fields in declaration order.
    pub fn fields(&self) -> &[crate::StructFieldSymbolId] {
        &self.relationships.fields
    }
}

impl UnionSymbol {
    /// Returns variants in declaration order.
    pub fn variants(&self) -> &[crate::UnionVariantSymbolId] {
        &self.relationships.variants
    }
}

impl TraitSymbol {
    /// Returns generic type parameters in declaration order.
    pub fn generic_type_parameters(&self) -> &[crate::GenericTypeParameterSymbolId] {
        &self.relationships.generics.type_parameters
    }

    /// Returns generic constant parameters in declaration order.
    pub fn generic_const_parameters(&self) -> &[crate::GenericConstParameterSymbolId] {
        &self.relationships.generics.const_parameters
    }

    /// Returns callable members in declaration order.
    pub fn callable_members(&self) -> &[crate::TraitCallableMemberSymbolId] {
        &self.relationships.callables
    }

    /// Returns constant-valued members in declaration order.
    pub fn constant_members(&self) -> &[crate::TraitConstantMemberSymbolId] {
        &self.relationships.constants
    }

    /// Returns type-valued members in declaration order.
    pub fn type_members(&self) -> &[crate::TraitTypeMemberSymbolId] {
        &self.relationships.types
    }

    /// Returns predicate members in declaration order.
    pub fn predicate_members(&self) -> &[crate::TraitPredicateMemberSymbolId] {
        &self.relationships.predicates
    }

    /// Returns finalizer requirements in declaration order.
    pub fn finalizer_requirements(&self) -> &[crate::TraitFinalizerRequirementSymbolId] {
        &self.relationships.finalizers
    }

    /// Returns destructor requirements in declaration order.
    pub fn destructor_requirements(&self) -> &[crate::TraitDestructorRequirementSymbolId] {
        &self.relationships.destructors
    }

    /// Returns scope-enter requirements in declaration order.
    pub fn scope_enter_requirements(&self) -> &[crate::TraitScopeEnterRequirementSymbolId] {
        &self.relationships.scope_enters
    }

    /// Returns scope-exit requirements in declaration order.
    pub fn scope_exit_requirements(&self) -> &[crate::TraitScopeExitRequirementSymbolId] {
        &self.relationships.scope_exits
    }
}

macro_rules! impl_implementation_relationships {
    ($($record:ident),+ $(,)?) => {
        $(
            impl $record {
                /// Returns generic type parameters in declaration order.
                pub fn generic_type_parameters(&self) -> &[crate::GenericTypeParameterSymbolId] {
                    &self.relationships.generics.type_parameters
                }

                /// Returns generic constant parameters in declaration order.
                pub fn generic_const_parameters(&self) -> &[crate::GenericConstParameterSymbolId] {
                    &self.relationships.generics.const_parameters
                }

                /// Returns inherent callable members in declaration order.
                pub fn callable_members(&self) -> &[crate::TypeCallableMemberSymbolId] {
                    &self.relationships.callables
                }

                /// Returns trait callable fulfillments in declaration order.
                pub fn callable_fulfillments(&self) -> &[crate::TraitCallableFulfillmentSymbolId] {
                    &self.relationships.trait_callables
                }

                /// Returns inherent constants in declaration order.
                pub fn constants(&self) -> &[crate::ConstantSymbolId] {
                    &self.relationships.constants
                }

                /// Returns trait constant fulfillments in declaration order.
                pub fn constant_fulfillments(&self) -> &[crate::TraitConstantFulfillmentSymbolId] {
                    &self.relationships.trait_constants
                }

                /// Returns inherent predicates in declaration order.
                pub fn predicates(&self) -> &[crate::PredicateSymbolId] {
                    &self.relationships.predicates
                }

                /// Returns trait predicate fulfillments in declaration order.
                pub fn predicate_fulfillments(&self) -> &[crate::TraitPredicateFulfillmentSymbolId] {
                    &self.relationships.trait_predicates
                }

                /// Returns inherent type-valued members in declaration order.
                pub fn type_members(&self) -> &[crate::InherentTypeMemberSymbolId] {
                    &self.relationships.types
                }

                /// Returns constructors in declaration order.
                pub fn constructors(&self) -> &[crate::ConstructorSymbolId] {
                    &self.relationships.constructors
                }

                /// Returns finalizers in declaration order.
                pub fn finalizers(&self) -> &[crate::FinalizerSymbolId] {
                    &self.relationships.finalizers
                }

                /// Returns destructors in declaration order.
                pub fn destructors(&self) -> &[crate::DestructorSymbolId] {
                    &self.relationships.destructors
                }

                /// Returns scope-enter members in declaration order.
                pub fn scope_enters(&self) -> &[crate::ScopeEnterSymbolId] {
                    &self.relationships.scope_enters
                }

                /// Returns scope-exit members in declaration order.
                pub fn scope_exits(&self) -> &[crate::ScopeExitSymbolId] {
                    &self.relationships.scope_exits
                }

                /// Returns trait type fulfillments in declaration order.
                pub fn type_fulfillments(&self) -> &[crate::TraitTypeFulfillmentSymbolId] {
                    &self.relationships.trait_types
                }

                /// Returns trait scope-enter fulfillments in declaration order.
                pub fn scope_enter_fulfillments(
                    &self,
                ) -> &[crate::TraitScopeEnterFulfillmentSymbolId] {
                    &self.relationships.trait_scope_enters
                }

                /// Returns trait scope-exit fulfillments in declaration order.
                pub fn scope_exit_fulfillments(
                    &self,
                ) -> &[crate::TraitScopeExitFulfillmentSymbolId] {
                    &self.relationships.trait_scope_exits
                }

                /// Returns callable overload families in declaration order.
                pub fn callable_overloads(&self) -> &[crate::CallableOverloadSymbolId] {
                    &self.relationships.overloads
                }
            }
        )+
    };
}

impl_implementation_relationships!(
    InherentImplementationSymbol,
    UnnamedTraitImplementationSymbol,
    NamedTraitImplementationSymbol,
);

impl UnionVariantSymbol {
    /// Returns the union that owns this variant.
    pub const fn union(&self) -> crate::UnionSymbolId {
        self.relationships.owner
    }

    /// Returns payload fields in declaration order.
    pub fn payload_fields(&self) -> &[crate::UnionPayloadFieldSymbolId] {
        &self.relationships.payload_fields
    }
}

impl GenericTypeParameterSymbol {
    /// Returns the name when no source declaration has it: an implementation inferred the parameter, or a built-in
    /// declaration has it.
    pub const fn inferred_name(&self) -> Option<&SymbolName> {
        self.identity.inferred_name()
    }

    /// Returns syntax occurrences that inferred this implementation parameter.
    pub fn inference_sources(&self) -> &[SyntaxAnchor] {
        self.identity.inference_sources()
    }

    /// Returns the declaration that owns this parameter.
    pub const fn owner(&self) -> crate::GenericOwnerId {
        self.relationships.owner
    }

    /// Returns this parameter's source-order ordinal among all generic parameters.
    pub const fn ordinal(&self) -> u32 {
        self.relationships.ordinal
    }
}

impl GenericConstParameterSymbol {
    /// Returns the name when no source declaration has it: an implementation inferred the parameter, or a built-in
    /// declaration has it.
    pub const fn inferred_name(&self) -> Option<&SymbolName> {
        self.identity.inferred_name()
    }

    /// Returns syntax occurrences that inferred this implementation parameter.
    pub fn inference_sources(&self) -> &[SyntaxAnchor] {
        self.identity.inference_sources()
    }

    /// Returns the declaration that owns this parameter.
    pub const fn owner(&self) -> crate::GenericOwnerId {
        self.relationships.owner
    }

    /// Returns this parameter's source-order ordinal among all generic parameters.
    pub const fn ordinal(&self) -> u32 {
        self.relationships.ordinal
    }
}

impl CallableParameterSymbol {
    /// Returns the generated parameter name when this is compiler-provided.
    pub const fn generated_name(&self) -> Option<&SymbolName> {
        self.identity.inferred_name()
    }
}

impl PredicateParameterSymbol {
    /// Returns the generated parameter name when this is compiler-provided.
    pub const fn generated_name(&self) -> Option<&SymbolName> {
        self.identity.inferred_name()
    }
}

impl CallableParameterSymbol {
    /// Returns the callable that owns this parameter.
    pub const fn owner(&self) -> crate::CallableSymbolId {
        self.relationships.owner
    }

    /// Returns this parameter's source-order ordinal.
    pub const fn ordinal(&self) -> u32 {
        self.relationships.ordinal
    }

    /// Returns the cheap syntax-level default state.
    pub const fn default_presence(&self) -> RuntimeDefaultPresence {
        self.relationships.default_presence
    }

    /// Returns the synthesized provider identity when default syntax exists.
    pub const fn default_provider(&self) -> Option<crate::CallableParameterDefaultProviderSymbolId> {
        self.relationships.default_provider
    }
}

impl PredicateParameterSymbol {
    /// Returns the predicate declaration that owns this parameter.
    pub const fn owner(&self) -> crate::PredicateDefinitionSymbolId {
        self.relationships.owner
    }

    /// Returns this parameter's source-order ordinal.
    pub const fn ordinal(&self) -> u32 {
        self.relationships.ordinal
    }
}

macro_rules! impl_defaultable_field {
    ($record:ident, $owner_method:ident, $owner:ty, $provider:ty) => {
        impl $record {
            /// Returns this field's exact semantic owner.
            pub const fn $owner_method(&self) -> $owner {
                self.relationships.owner
            }

            /// Returns this field's source-order ordinal.
            pub const fn ordinal(&self) -> u32 {
                self.relationships.ordinal
            }

            /// Returns whether the field permits mutation after initialization.
            pub const fn allows_mutation(&self) -> bool {
                self.relationships.allows_mutation
            }

            /// Returns the cheap syntax-level default state.
            pub const fn default_presence(&self) -> RuntimeDefaultPresence {
                self.relationships.default_presence
            }

            /// Returns the synthesized provider identity when default syntax exists.
            pub const fn default_provider(&self) -> Option<$provider> {
                self.relationships.default_provider
            }
        }
    };
}

impl_defaultable_field!(
    StructFieldSymbol,
    structure,
    crate::StructSymbolId,
    crate::StructFieldDefaultProviderSymbolId
);

impl_defaultable_field!(
    UnionPayloadFieldSymbol,
    variant,
    crate::UnionVariantSymbolId,
    crate::UnionPayloadDefaultProviderSymbolId
);

impl UnionPayloadFieldSymbol {
    /// Returns whether this payload field accepts positional construction.
    pub const fn position(&self) -> crate::CallablePosition {
        self.relationships.position
    }
}
