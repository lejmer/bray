use std::borrow::Cow;

use bray_diagnostics::{
    DiagnosticCallableAbi, DiagnosticName, DiagnosticNameSource, DiagnosticCallableExecution, DiagnosticCallableConstness,
    DiagnosticCallableTrust, DiagnosticCallablePosition, DiagnosticCallableParameterMode,
    DiagnosticCallableParameter, DiagnosticType, DiagnosticInterfaceDeclarationIdentity,
    DiagnosticInterfaceRelationshipKind, DiagnosticInterfaceSymbolIdentity,
    DiagnosticInterfaceSymbolKind, DiagnosticInterfaceSynthesizedIdentity,
};

use crate::{
    CallableAbi, CallableExecution, ExternalDeclarationIdentity, ExternalSymbolKey,
    ExternalSymbolKeyData, ModulePathKey, SymbolKey, SymbolKeyData, SymbolKind, SymbolOrdinal,
    SymbolName, SymbolRelationshipKind, SymbolRootKey, SynthesizedSymbolRole,
};

/// Converts a semantic relationship category into its closed diagnostic category.
pub const fn diagnostic_symbol_relationship_kind(
    kind: SymbolRelationshipKind,
) -> DiagnosticInterfaceRelationshipKind {
    use DiagnosticInterfaceRelationshipKind as Diagnostic;
    use SymbolRelationshipKind as Relationship;

    match kind {
        Relationship::PackageModule => Diagnostic::PackageModule,
        Relationship::ModuleMember => Diagnostic::ModuleMember,
        Relationship::TypeMember => Diagnostic::TypeMember,
        Relationship::TraitMember => Diagnostic::TraitMember,
        Relationship::ImplementationMember => Diagnostic::ImplementationMember,
        Relationship::StructField => Diagnostic::StructField,
        Relationship::UnionVariant => Diagnostic::UnionVariant,
        Relationship::UnionPayloadField => Diagnostic::UnionPayloadField,
        Relationship::GenericParameter => Diagnostic::GenericParameter,
        Relationship::CallableParameter => Diagnostic::CallableParameter,
        Relationship::PredicateParameter => Diagnostic::PredicateParameter,
        Relationship::OverloadArm => Diagnostic::OverloadArm,
        Relationship::ImplementationFulfillment => Diagnostic::ImplementationFulfillment,
        Relationship::DefaultProvider => Diagnostic::DefaultProvider,
    }
}

/// Converts a callable ABI into its locale-neutral diagnostic category.
pub const fn diagnostic_callable_abi(abi: CallableAbi) -> DiagnosticCallableAbi {
    match abi {
        CallableAbi::Bray => DiagnosticCallableAbi::Bray,
        CallableAbi::C => DiagnosticCallableAbi::C,
        CallableAbi::System => DiagnosticCallableAbi::System,
    }
}

/// Converts a callable execution mode into its locale-neutral diagnostic category.
pub const fn diagnostic_callable_execution(
    execution: CallableExecution,
) -> DiagnosticCallableExecution {
    match execution {
        CallableExecution::Synchronous => DiagnosticCallableExecution::Synchronous,
        CallableExecution::Asynchronous => DiagnosticCallableExecution::Asynchronous,
    }
}

/// Describes one parameter after its type has been converted at the owning boundary.
pub fn diagnostic_callable_parameter(
    name: &crate::CallableParameterName,
    position: crate::CallablePosition,
    mode: crate::CallableParameterMode,
    ty: DiagnosticType,
) -> DiagnosticCallableParameter {
    DiagnosticCallableParameter {
        name: DiagnosticName::of(&name),
        position: diagnostic_callable_position(position),
        mode: diagnostic_callable_parameter_mode(mode),
        ty,
    }
}

/// Converts constant evaluation eligibility into its diagnostic category.
pub const fn diagnostic_callable_constness(
    value: crate::CallableConstness,
) -> DiagnosticCallableConstness {
    match value {
        crate::CallableConstness::Runtime => DiagnosticCallableConstness::Runtime,
        crate::CallableConstness::Constant => DiagnosticCallableConstness::Constant,
    }
}

/// Converts a callable trust boundary into its diagnostic category.
pub const fn diagnostic_callable_trust(value: crate::CallableTrust) -> DiagnosticCallableTrust {
    match value {
        crate::CallableTrust::Safe => DiagnosticCallableTrust::Safe,
        crate::CallableTrust::Trusted => DiagnosticCallableTrust::Trusted,
    }
}

/// Converts positional argument permission into its diagnostic category.
pub const fn diagnostic_callable_position(
    value: crate::CallablePosition,
) -> DiagnosticCallablePosition {
    match value {
        crate::CallablePosition::NamedOnly => DiagnosticCallablePosition::NamedOnly,
        crate::CallablePosition::PositionalOrNamed => {
            DiagnosticCallablePosition::PositionalOrNamed
        }
    }
}

/// Converts owned parameter mutation authority into its diagnostic category.
pub const fn diagnostic_callable_parameter_mode(
    value: crate::CallableParameterMode,
) -> DiagnosticCallableParameterMode {
    match value {
        crate::CallableParameterMode::Immutable => {
            DiagnosticCallableParameterMode::Immutable
        }
        crate::CallableParameterMode::Mutable => DiagnosticCallableParameterMode::Mutable,
    }
}

/// Converts a stable compiler symbol key into its locale-neutral diagnostic identity.
pub fn diagnostic_symbol_identity(key: &SymbolKey) -> DiagnosticInterfaceSymbolIdentity {
    match key.data() {
        SymbolKeyData::Root(root) => diagnostic_symbol_root_identity(root),
        SymbolKeyData::Module { owner, path } => DiagnosticInterfaceSymbolIdentity::Module {
            owner: Box::new(diagnostic_symbol_root_identity(owner)),
            path: diagnostic_module_path(path),
        },
        SymbolKeyData::CompilerKnownDeclaration { key, kind } => {
            DiagnosticInterfaceSymbolIdentity::CompilerKnownDeclaration {
                key: DiagnosticName::of(key),
                kind: diagnostic_symbol_kind(*kind),
            }
        }
        SymbolKeyData::SourceDeclaration {
            owner,
            kind,
            declaration,
        } => DiagnosticInterfaceSymbolIdentity::SourceDeclaration {
            owner: Box::new(diagnostic_symbol_identity(owner)),
            kind: diagnostic_symbol_kind(*kind),
            declaration: declaration.raw(),
        },
        SymbolKeyData::Synthesized(synthesized) => DiagnosticInterfaceSymbolIdentity::Synthesized {
            owner: Box::new(diagnostic_symbol_identity(synthesized.subject())),
            identity: diagnostic_synthesized_identity(synthesized.role(), synthesized.ordinal()),
        },
        SymbolKeyData::External(external) => diagnostic_external_symbol_identity(external),
    }
}

/// Converts a semantic symbol category into its closed diagnostic category.
pub const fn diagnostic_symbol_kind(kind: SymbolKind) -> DiagnosticInterfaceSymbolKind {
    use DiagnosticInterfaceSymbolKind as Diagnostic;
    use SymbolKind as Symbol;

    match kind {
        Symbol::CompilerKnownEnvironment => Diagnostic::CompilerKnownEnvironment,
        Symbol::Package => Diagnostic::Package,
        Symbol::Module => Diagnostic::Module,
        Symbol::TrustedCapability => Diagnostic::TrustedCapability,
        Symbol::Constant => Diagnostic::Constant,
        Symbol::Static => Diagnostic::Static,
        Symbol::Function => Diagnostic::Function,
        Symbol::Predicate => Diagnostic::Predicate,
        Symbol::CallableContract => Diagnostic::CallableContract,
        Symbol::CallableOverload => Diagnostic::CallableOverload,
        Symbol::ImplementationOverload => Diagnostic::ImplementationOverload,
        Symbol::Struct => Diagnostic::Struct,
        Symbol::Union => Diagnostic::Union,
        Symbol::Trait => Diagnostic::Trait,
        Symbol::InherentImplementation => Diagnostic::InherentImplementation,
        Symbol::UnnamedTraitImplementation => Diagnostic::UnnamedTraitImplementation,
        Symbol::NamedTraitImplementation => Diagnostic::NamedTraitImplementation,
        Symbol::StructField => Diagnostic::StructField,
        Symbol::UnionVariant => Diagnostic::UnionVariant,
        Symbol::UnionPayloadField => Diagnostic::UnionPayloadField,
        Symbol::TypeCallableMember => Diagnostic::TypeCallableMember,
        Symbol::Constructor => Diagnostic::Constructor,
        Symbol::Finalizer => Diagnostic::Finalizer,
        Symbol::Destructor => Diagnostic::Destructor,
        Symbol::ScopeEnter => Diagnostic::ScopeEnter,
        Symbol::ScopeExit => Diagnostic::ScopeExit,
        Symbol::InherentTypeMember => Diagnostic::InherentTypeMember,
        Symbol::TraitCallableMember => Diagnostic::TraitCallableMember,
        Symbol::TraitConstantMember => Diagnostic::TraitConstantMember,
        Symbol::TraitTypeMember => Diagnostic::TraitTypeMember,
        Symbol::TraitPredicateMember => Diagnostic::TraitPredicateMember,
        Symbol::TraitFinalizerRequirement => Diagnostic::TraitFinalizerRequirement,
        Symbol::TraitDestructorRequirement => Diagnostic::TraitDestructorRequirement,
        Symbol::TraitScopeEnterRequirement => Diagnostic::TraitScopeEnterRequirement,
        Symbol::TraitScopeExitRequirement => Diagnostic::TraitScopeExitRequirement,
        Symbol::TraitCallableFulfillment => Diagnostic::TraitCallableFulfillment,
        Symbol::TraitConstantFulfillment => Diagnostic::TraitConstantFulfillment,
        Symbol::TraitTypeFulfillment => Diagnostic::TraitTypeFulfillment,
        Symbol::TraitPredicateFulfillment => Diagnostic::TraitPredicateFulfillment,
        Symbol::TraitScopeEnterFulfillment => Diagnostic::TraitScopeEnterFulfillment,
        Symbol::TraitScopeExitFulfillment => Diagnostic::TraitScopeExitFulfillment,
        Symbol::GenericTypeParameter => Diagnostic::GenericTypeParameter,
        Symbol::GenericConstParameter => Diagnostic::GenericConstParameter,
        Symbol::CallableParameter => Diagnostic::CallableParameter,
        Symbol::PredicateParameter => Diagnostic::PredicateParameter,
        Symbol::ReceiverParameter => Diagnostic::ReceiverParameter,
        Symbol::CallableParameterDefaultProvider => Diagnostic::CallableParameterDefaultProvider,
        Symbol::StructFieldDefaultProvider => Diagnostic::StructFieldDefaultProvider,
        Symbol::UnionPayloadDefaultProvider => Diagnostic::UnionPayloadDefaultProvider,
        Symbol::LocalBinding => Diagnostic::LocalBinding,
        Symbol::LocalConstant => Diagnostic::LocalConstant,
        Symbol::AnonymousCallable => Diagnostic::AnonymousCallable,
        Symbol::AnonymousCallableParameter => Diagnostic::AnonymousCallableParameter,
        Symbol::PostconditionResult => Diagnostic::PostconditionResult,
    }
}

/// Converts an external semantic symbol key into its locale-neutral diagnostic identity.
pub fn diagnostic_external_symbol_identity(
    key: &ExternalSymbolKey,
) -> DiagnosticInterfaceSymbolIdentity {
    match key.data() {
        ExternalSymbolKeyData::Package(package) => {
            DiagnosticInterfaceSymbolIdentity::Package(DiagnosticName::of(package))
        }
        ExternalSymbolKeyData::Module { package, path } => {
            DiagnosticInterfaceSymbolIdentity::Module {
                owner: Box::new(diagnostic_external_symbol_identity(package)),
                path: diagnostic_module_path(path),
            }
        }
        ExternalSymbolKeyData::Declaration {
            owner,
            kind,
            identity,
        } => DiagnosticInterfaceSymbolIdentity::Declaration {
            owner: Box::new(diagnostic_external_symbol_identity(owner)),
            kind: diagnostic_symbol_kind(*kind),
            identity: match identity {
                ExternalDeclarationIdentity::Name(name) => {
                    DiagnosticInterfaceDeclarationIdentity::Name(DiagnosticName::of(name))
                }
                ExternalDeclarationIdentity::Ordinal(ordinal) => {
                    DiagnosticInterfaceDeclarationIdentity::Ordinal(ordinal.raw())
                }
            },
        },
        ExternalSymbolKeyData::Synthesized {
            owner,
            role,
            ordinal,
        } => DiagnosticInterfaceSymbolIdentity::Synthesized {
            owner: Box::new(diagnostic_external_symbol_identity(owner)),
            identity: diagnostic_synthesized_identity(*role, *ordinal),
        },
    }
}

fn diagnostic_symbol_root_identity(root: &SymbolRootKey) -> DiagnosticInterfaceSymbolIdentity {
    match root {
        SymbolRootKey::CompilerKnownEnvironment => {
            DiagnosticInterfaceSymbolIdentity::CompilerKnownEnvironment
        }
        SymbolRootKey::Package(package) => {
            DiagnosticInterfaceSymbolIdentity::Package(DiagnosticName::of(package))
        }
    }
}

fn diagnostic_module_path(path: &ModulePathKey) -> Box<[DiagnosticName]> {
    path.segments()
        .map(|segment| {
            DiagnosticName::of(
                &SymbolName::try_new(segment).expect("module path segments are nonempty names"),
            )
        })
        .collect()
}

fn diagnostic_synthesized_identity(
    role: SynthesizedSymbolRole,
    ordinal: Option<SymbolOrdinal>,
) -> DiagnosticInterfaceSynthesizedIdentity {
    use DiagnosticInterfaceSynthesizedIdentity as Diagnostic;
    use SynthesizedSymbolRole as Role;

    match (role, ordinal) {
        (Role::ReceiverParameter, None) => Diagnostic::ReceiverParameter,
        (Role::DeclaredGenericTypeParameter, Some(ordinal)) => {
            Diagnostic::DeclaredGenericTypeParameter(ordinal.raw())
        }
        (Role::DeclaredGenericConstParameter, Some(ordinal)) => {
            Diagnostic::DeclaredGenericConstParameter(ordinal.raw())
        }
        (Role::CallableParameter, Some(ordinal)) => Diagnostic::CallableParameter(ordinal.raw()),
        (Role::PredicateParameter, Some(ordinal)) => Diagnostic::PredicateParameter(ordinal.raw()),
        (Role::InferredImplementationTypeParameter, Some(ordinal)) => {
            Diagnostic::InferredImplementationTypeParameter(ordinal.raw())
        }
        (Role::InferredImplementationConstParameter, Some(ordinal)) => {
            Diagnostic::InferredImplementationConstParameter(ordinal.raw())
        }
        (Role::CallableParameterDefaultProvider, None) => {
            Diagnostic::CallableParameterDefaultProvider
        }
        (Role::StructFieldDefaultProvider, None) => Diagnostic::StructFieldDefaultProvider,
        (Role::UnionPayloadDefaultProvider, None) => Diagnostic::UnionPayloadDefaultProvider,
        _ => unreachable!("symbol keys enforce synthesized-role ordinal shape"),
    }
}

impl DiagnosticNameSource for SymbolName {
    fn diagnostic_name(&self) -> Cow<'_, str> {
        Cow::Borrowed(self.as_str())
    }
}

impl DiagnosticNameSource for crate::CallableParameterName {
    fn diagnostic_name(&self) -> Cow<'_, str> {
        Cow::Borrowed(self.as_str())
    }
}

impl DiagnosticNameSource for crate::PackageIdentity {
    fn diagnostic_name(&self) -> Cow<'_, str> {
        Cow::Borrowed(self.as_str())
    }
}

impl DiagnosticNameSource for crate::ProductIdentity {
    fn diagnostic_name(&self) -> Cow<'_, str> {
        Cow::Owned(self.to_string())
    }
}

impl crate::ProductIdentity {
    /// Returns the package-local product name that diagnostics name next to the package.
    pub const fn local_name(&self) -> ProductLocalName<'_> {
        ProductLocalName(self)
    }
}

/// The package-local name of a product that a diagnostic names.
#[derive(Clone, Copy, Debug)]
pub struct ProductLocalName<'product>(&'product crate::ProductIdentity);

impl DiagnosticNameSource for ProductLocalName<'_> {
    fn diagnostic_name(&self) -> Cow<'_, str> {
        Cow::Borrowed(self.0.name())
    }
}

/// Execution properties are named in source by their stable spelling.
impl DiagnosticNameSource for crate::ExecutionProperty {
    fn diagnostic_name(&self) -> Cow<'_, str> {
        Cow::Borrowed((*self).as_str())
    }
}

impl DiagnosticNameSource for ModulePathKey {
    fn diagnostic_name(&self) -> Cow<'_, str> {
        Cow::Owned(self.segments().collect::<Vec<_>>().join("."))
    }
}

/// Ordinal native symbols use the `@ordinal` export spelling.
impl DiagnosticNameSource for crate::NativeSymbolIdentity {
    fn diagnostic_name(&self) -> Cow<'_, str> {
        match self {
            Self::Name(name) => Cow::Borrowed(name.as_str()),
            Self::Ordinal(ordinal) => Cow::Owned(format!("@{ordinal}")),
        }
    }
}
