use std::sync::Arc;

use bray_base::shared_slice;

use crate::{
    AnySymbolId, CallablePhaseBehaviors, GenericTypeParameterSymbolId, ImplementationSymbolId, NamedTypeSymbolId,
    SemanticIds, SemanticValue, SymbolIds, SymbolKind, TraitSymbolId, TraitTypeMemberSymbolId,
};

/// The capability represented by one semantic borrow type layer.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum BorrowKind {
    /// Shared observation through the borrow.
    #[semantic(tag = 1)]
    Shared,
    /// Exclusive mutation authority through the borrow.
    #[semantic(tag = 2)]
    Mutable,
}

impl BorrowKind {
    /// Returns this borrow kind's stable machine-readable name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Shared => "shared",
            Self::Mutable => "mutable",
        }
    }
}

/// The callable ABI participating in callable type identity.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum CallableAbi {
    /// Bray's default compiler-defined ABI.
    #[semantic(tag = 1)]
    Bray,
    /// The selected target's C ABI.
    #[semantic(tag = 2)]
    C,
    /// The selected target's system ABI.
    #[semantic(tag = 3)]
    System,
}

impl CallableAbi {
    /// Returns whether this ABI represents the callable's execution mode.
    /// Native code addresses cannot encode Bray's inactive-frame factory contract.
    pub const fn supports_execution(self, execution: CallableExecution) -> bool {
        match self {
            Self::Bray => true,
            Self::C | Self::System => matches!(execution, CallableExecution::Synchronous),
        }
    }
}

/// Whether a callable can run during constant evaluation.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum CallableConstness {
    /// Ordinary runtime-only evaluation.
    #[semantic(tag = 1)]
    Runtime,
    /// Constant-evaluation eligibility.
    #[semantic(tag = 2)]
    Constant,
}

impl CallableConstness {
    /// Declared execution obligations implied by this constant-evaluation contract.
    /// These promises still require implementation certification at their owning boundary.
    pub const fn execution_properties(self) -> &'static [crate::ExecutionProperty] {
        match self {
            Self::Runtime => &[],
            Self::Constant => &[
                crate::ExecutionProperty::Confined,
                crate::ExecutionProperty::Total,
            ],
        }
    }
}

/// A callable's execution mode.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum CallableExecution {
    /// Immediate synchronous execution.
    Synchronous,
    /// Suspendable asynchronous execution.
    Asynchronous,
}

/// Portable dependency templates for invocation and deferred async execution.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CallableDependencyContracts<I: crate::SemanticIds = crate::SymbolIds> {
    invocation: I::DependencyContract,
    deferred_execution: Option<I::DependencyContract>,
}

impl<I: crate::SemanticIds> CallableDependencyContracts<I> {
    /// Creates dependencies for an immediately executing callable.
    pub const fn synchronous(invocation: I::DependencyContract) -> Self {
        Self { invocation, deferred_execution: None }
    }

    /// Creates dependencies for lazy async invocation and deferred body execution.
    ///
    /// The deferred template is retained by `Future<T>` and transfers unchanged to `Task<T>`
    /// when the future is started.
    pub const fn asynchronous(invocation: I::DependencyContract, deferred_execution: I::DependencyContract) -> Self {
        Self {
            invocation,
            deferred_execution: Some(deferred_execution),
        }
    }

    /// Creates the phase shape required by the callable execution mode.
    pub const fn for_execution(
        execution: CallableExecution,
        invocation: I::DependencyContract,
        deferred_execution: I::DependencyContract,
    ) -> Self {
        match execution {
            CallableExecution::Synchronous => Self::synchronous(invocation),
            CallableExecution::Asynchronous => Self::asynchronous(invocation, deferred_execution),
        }
    }

    /// Returns dependencies incurred while invoking the callable.
    pub const fn invocation(self) -> I::DependencyContract {
        self.invocation
    }

    /// Returns dependencies retained by deferred async execution.
    pub const fn deferred_execution(self) -> Option<I::DependencyContract> {
        self.deferred_execution
    }

    /// Returns the callable execution mode implied by the phase shape.
    pub const fn execution(self) -> CallableExecution {
        match self.deferred_execution {
            Some(_) => CallableExecution::Asynchronous,
            None => CallableExecution::Synchronous,
        }
    }
}

/// A callable's trust boundary.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum CallableTrust {
    /// An ordinary safe callable.
    #[semantic(tag = 1)]
    Safe,
    /// A callable with explicit trusted obligations.
    #[semantic(tag = 2)]
    Trusted,
}

/// Whether a callable parameter can be supplied positionally.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum CallablePosition {
    /// The parameter must be supplied by name.
    #[semantic(tag = 1)]
    NamedOnly,
    /// The parameter can be supplied positionally or by name.
    #[semantic(tag = 2)]
    PositionalOrNamed,
}

/// Local mutation authority for an owned callable parameter.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum CallableParameterMode {
    /// The parameter binding is immutable.
    #[semantic(tag = 1)]
    Immutable,
    /// The parameter binding has mutable local authority.
    #[semantic(tag = 2)]
    Mutable,
}

/// The declaration context that gives the contextual `Self` type its meaning.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum SelfTypeContext {
    /// A member declared directly by one named structural type.
    NamedType(NamedTypeSymbolId),
    /// A member or constraint declared by one trait.
    Trait(TraitSymbolId),
    /// A member or constraint declared by one implementation.
    Implementation(ImplementationSymbolId),
}

impl crate::SemanticSymbol for SelfTypeContext {
    fn try_from_symbol(id: AnySymbolId) -> Option<Self> {
        Self::try_new(id)
    }

    fn symbol(self) -> AnySymbolId {
        self.symbol()
    }
}

impl SelfTypeContext {
    /// Classifies an exact symbol that can define contextual `Self`.
    pub const fn try_new(symbol: AnySymbolId) -> Option<Self> {
        match symbol {
            AnySymbolId::Struct(id) => Some(Self::NamedType(NamedTypeSymbolId::Struct(id))),
            AnySymbolId::Union(id) => Some(Self::NamedType(NamedTypeSymbolId::Union(id))),
            AnySymbolId::Trait(id) => Some(Self::Trait(id)),
            AnySymbolId::InherentImplementation(id) => Some(Self::Implementation(ImplementationSymbolId::Inherent(id))),
            AnySymbolId::UnnamedTraitImplementation(id) => {
                Some(Self::Implementation(ImplementationSymbolId::UnnamedTrait(id)))
            }
            AnySymbolId::NamedTraitImplementation(id) => {
                Some(Self::Implementation(ImplementationSymbolId::NamedTrait(id)))
            }
            _ => None,
        }
    }

    /// Returns the exact declaration context retained by this type.
    pub fn symbol(self) -> AnySymbolId {
        match self {
            Self::NamedType(id) => id.into_any(),
            Self::Trait(id) => id.into(),
            Self::Implementation(id) => id.into_any(),
        }
    }

    /// Returns the exact symbol kind of the declaration context.
    pub const fn kind(self) -> SymbolKind {
        match self {
            Self::NamedType(id) => id.kind(),
            Self::Trait(id) => id.kind(),
            Self::Implementation(id) => id.kind(),
        }
    }
}

/// A validated semantic callable-parameter name.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct CallableParameterName(crate::SymbolName);

impl CallableParameterName {
    /// Creates a parameter name unless the canonical name is empty.
    pub fn try_new(name: impl Into<Arc<str>>) -> Option<Self> {
        crate::SymbolName::try_new(name).map(Self)
    }

    /// Returns the canonical parameter name.
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

/// One ordered callable parameter participating in callable type identity.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct CallableParameterData<I: SemanticIds = SymbolIds> {
    name: CallableParameterName,
    position: CallablePosition,
    mode: CallableParameterMode,
    ty: I::Ty,
}

impl<I: SemanticIds> CallableParameterData<I> {
    /// Creates one semantic callable parameter.
    pub const fn new(
        name: CallableParameterName,
        position: CallablePosition,
        mode: CallableParameterMode,
        ty: I::Ty,
    ) -> Self {
        Self { name, position, mode, ty }
    }

    /// Returns the parameter name.
    pub const fn name(&self) -> &CallableParameterName {
        &self.name
    }

    /// Returns the parameter's positional-call permission.
    pub const fn position(&self) -> CallablePosition {
        self.position
    }

    /// Returns the owned binding's local mutation mode.
    pub const fn mode(&self) -> CallableParameterMode {
        self.mode
    }

    /// Returns the parameter type.
    pub const fn ty(&self) -> I::Ty {
        self.ty
    }
}

/// Canonical callable type identity owned by the semantic value store.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct CallableTypeData<I: SemanticIds = SymbolIds> {
    parameters: Arc<[CallableParameterData<I>]>,
    variadic: bool,
    result: I::Ty,
    constness: CallableConstness,
    trust: CallableTrust,
    abi: CallableAbi,
    phase_behaviors: CallablePhaseBehaviors<I>,
}

impl<I: SemanticIds> CallableTypeData<I> {
    /// Creates a callable type from every currently canonical caller-visible component.
    pub fn new(
        parameters: impl IntoIterator<Item = CallableParameterData<I>>,
        result: I::Ty,
        constness: CallableConstness,
        trust: CallableTrust,
        abi: CallableAbi,
        dependency_contracts: CallableDependencyContracts<I>,
    ) -> Self {
        Self {
            parameters: shared_slice(parameters),
            variadic: false,
            result,
            constness,
            trust,
            abi,
            phase_behaviors: CallablePhaseBehaviors::empty(dependency_contracts),
        }
    }

    /// Returns this callable type with its trailing variadic argument contract.
    pub const fn with_variadic(mut self, variadic: bool) -> Self {
        self.variadic = variadic;

        self
    }

    /// Returns this callable type with complete caller-visible phase behavior.
    pub fn with_phase_behaviors(mut self, phase_behaviors: CallablePhaseBehaviors<I>) -> Self {
        self.phase_behaviors = phase_behaviors;

        self
    }

    /// Returns the ordered parameter surface.
    pub fn parameters(&self) -> &[CallableParameterData<I>] {
        &self.parameters
    }

    /// Returns whether calls may supply promoted trailing positional arguments.
    pub const fn is_variadic(&self) -> bool {
        self.variadic
    }

    /// Returns the callable result type.
    pub const fn result(&self) -> I::Ty {
        self.result
    }

    /// Returns the callable's constant-evaluation contract.
    pub const fn constness(&self) -> CallableConstness {
        self.constness
    }

    /// Returns the callable execution mode.
    pub const fn execution(&self) -> CallableExecution {
        self.phase_behaviors.execution()
    }

    /// Returns the callable trust boundary.
    pub const fn trust(&self) -> CallableTrust {
        self.trust
    }

    /// Returns the callable ABI.
    pub const fn abi(&self) -> CallableAbi {
        self.abi
    }

    /// Returns invocation and deferred-execution dependency templates.
    pub fn dependency_contracts(&self) -> CallableDependencyContracts<I> {
        self.phase_behaviors.dependency_contracts()
    }

    /// Returns behavior for every callable execution phase.
    pub const fn phase_behaviors(&self) -> &CallablePhaseBehaviors<I> {
        &self.phase_behaviors
    }
}

/// The closed durable representation of one canonical semantic type.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Type, check = validate)]
pub enum TypeData<I: SemanticIds = SymbolIds> {
    /// The single canonical recovery type.
    #[semantic(tag = 1)]
    Error,
    /// A compiler-only representation of exact integer intermediates.
    /// Checked predicate lowering chooses enough bits for every represented result.
    /// This type has no source spelling and cannot occur in a declaration contract.
    #[semantic(tag = 2)]
    ExactInteger {
        /// Proven sufficient representation width.
        bits: std::num::NonZeroU16,
        /// Whether the exact value can be negative.
        signed: bool,
    },
    /// A named structural type with ordered generic arguments.
    #[semantic(tag = 3)]
    Named {
        /// The exact type definition.
        definition: I::Symbol<NamedTypeSymbolId>,
        /// The ordered generic substitution.
        substitution: I::Substitution,
    },
    /// A generic type parameter.
    #[semantic(tag = 4)]
    TypeParameter(I::Symbol<GenericTypeParameterSymbolId>),
    /// The contextual `Self` type tied to its declaration context.
    #[semantic(tag = 5)]
    ContextualSelf(I::Symbol<SelfTypeContext>),
    /// A trait type member whose selected value remains context-dependent.
    #[semantic(tag = 6)]
    TypeValuedMemberProjection {
        /// The type whose implementation supplies the member.
        subject: I::Ty,
        /// The exact applied trait.
        application: I::TraitApplication,
        /// The projected type-valued member.
        member: I::Symbol<TraitTypeMemberSymbolId>,
    },
    /// An ordered structural tuple.
    #[semantic(tag = 7)]
    Tuple(Arc<[I::Ty]>),
    /// A fixed-size homogeneous array.
    #[semantic(tag = 8)]
    Array {
        /// The element type.
        element: I::Ty,
        /// The checked open or closed length term.
        length: I::ConstantTerm,
    },
    /// An incomplete-extent array used as a C product's final storage field.
    #[semantic(tag = 9)]
    FlexibleArray(I::Ty),
    /// A dynamically sized homogeneous slice.
    #[semantic(tag = 10)]
    Slice(I::Ty),
    /// A lazy homogeneous generator value.
    #[semantic(tag = 11)]
    Generator(I::Ty),
    /// A nullable value type.
    #[semantic(tag = 12)]
    Nullable(I::Ty),
    /// One borrow layer.
    #[semantic(tag = 13)]
    Borrow {
        /// Shared or mutable capability.
        kind: BorrowKind,
        /// The borrowed target type.
        target: I::Ty,
    },
    /// A dynamically dispatched trait view.
    #[semantic(tag = 14)]
    TraitView(I::TraitApplication),
    /// Owned indirection through an explicit storage-policy type.
    #[semantic(tag = 15)]
    OwnedIndirection {
        /// The storage-policy type.
        storage: I::Ty,
        /// The owned target type.
        target: I::Ty,
    },
    /// A complete semantic callable type.
    #[semantic(tag = 16)]
    Callable(CallableTypeData<I>),
}

impl<I: SemanticIds> TypeData<I> {
    /// Creates an ordered tuple type.
    pub fn tuple(elements: impl IntoIterator<Item = I::Ty>) -> Self {
        Self::Tuple(shared_slice(elements))
    }

    /// Checks that a package interface can hold this type. Recovery types and exact integer
    /// intermediates exist only inside one compilation.
    const fn validate(&self) -> Result<(), bray_diagnostics::DiagnosticSemanticValueDefect> {
        match self {
            Self::Error | Self::ExactInteger { .. } => {
                Err(bray_diagnostics::DiagnosticSemanticValueDefect::TypeNotPortable)
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CallableDependencyContracts, CallableExecution, CallableParameterName, SelfTypeContext};
    use crate::{
        AnySymbolId, DependencyContractTemplateData, FunctionSymbolId, SemanticValueStore, StructSymbolId, SymbolId,
        SymbolKind, TraitSymbolId,
    };

    #[test]
    fn callable_parameter_names_reject_empty_text() {
        assert!(CallableParameterName::try_new("").is_none());

        let Some(name) = CallableParameterName::try_new("value") else {
            panic!("non-empty parameter name must be valid");
        };

        assert_eq!(name.as_str(), "value");
    }

    #[test]
    fn async_callable_dependencies_retain_a_distinct_deferred_phase() {
        let Ok(store) = SemanticValueStore::try_new() else {
            panic!("semantic value store must be available");
        };

        let Ok(dependencies) = store.intern_dependency_contract_template(DependencyContractTemplateData::new([]))
        else {
            panic!("empty dependency contract must be valid");
        };

        let synchronous = <CallableDependencyContracts>::synchronous(dependencies);
        let asynchronous = <CallableDependencyContracts>::asynchronous(dependencies, dependencies);

        assert_eq!(synchronous.execution(), CallableExecution::Synchronous);
        assert_eq!(synchronous.deferred_execution(), None);
        assert_eq!(asynchronous.execution(), CallableExecution::Asynchronous);
        assert_eq!(asynchronous.deferred_execution(), Some(dependencies));
    }

    #[test]
    fn contextual_self_accepts_only_declaration_contexts() {
        let structure = StructSymbolId::from_symbol_id(SymbolId::new(1));
        let trait_symbol = TraitSymbolId::from_symbol_id(SymbolId::new(2));

        let Some(structure_context) = SelfTypeContext::try_new(structure.into()) else {
            panic!("named types must define contextual Self");
        };

        let Some(trait_context) = SelfTypeContext::try_new(trait_symbol.into()) else {
            panic!("traits must define contextual Self");
        };

        assert_eq!(structure_context.symbol(), AnySymbolId::Struct(structure));
        assert_eq!(structure_context.kind(), SymbolKind::Struct);
        assert_eq!(trait_context.symbol(), AnySymbolId::Trait(trait_symbol));
        assert_eq!(trait_context.kind(), SymbolKind::Trait);

        let function = FunctionSymbolId::from_symbol_id(SymbolId::new(3));

        assert!(SelfTypeContext::try_new(function.into()).is_none());
    }
}
