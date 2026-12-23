use std::cmp::Ordering;
use std::sync::Arc;

use bray_base::{NonEmptySharedStr, shared_slice};
use bray_compiler_known::CompilerKnownDeclarationKey;
use bray_declarations::DeclarationId;

use crate::{ExternalSymbolKey, SymbolKind, SymbolName};

/// A package identity, such as `example.math`.
///
/// An identity is one or more segments separated by `.`. Each segment starts with a lowercase
/// ASCII letter, followed by lowercase ASCII letters, digits, `_` or `-`. This type owns that
/// spelling, so every identity is valid wherever it comes from.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct PackageIdentity(NonEmptySharedStr);

impl PackageIdentity {
    /// Creates a package identity when `value` is spelled as one.
    pub fn try_new(value: impl Into<Arc<str>>) -> Option<Self> {
        let value = value.into();

        if !value.split('.').all(is_package_identity_segment) {
            return None;
        }

        NonEmptySharedStr::try_new(value).map(Self)
    }

    /// Returns the package identity text.
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl AsRef<str> for PackageIdentity {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

fn is_package_identity_segment(segment: &str) -> bool {
    let mut characters = segment.chars();

    characters.next().is_some_and(|character| character.is_ascii_lowercase())
        && characters.all(|character| {
            character.is_ascii_lowercase() || character.is_ascii_digit() || matches!(character, '_' | '-')
        })
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
enum ModulePathKeyData {
    Present(Arc<[SymbolName]>),
    Recovered(DeclarationId),
}

/// A logical module path used in deterministic symbol keys.
///
/// Present paths contain one or more segments, each spelled as an identifier. A recovered empty syntax path is
/// anchored by its stable declaration ID without pretending a source spelling was present.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ModulePathKey(ModulePathKeyData);

impl ModulePathKey {
    /// Creates a logical path when it contains at least one segment and every segment is an identifier.
    pub fn try_new<I, S>(segments: I) -> Result<Self, ModulePathKeyError>
    where
        I: IntoIterator<Item = S>,
        S: Into<Arc<str>>,
    {
        let segments = segments
            .into_iter()
            .enumerate()
            .map(|(index, segment)| SymbolName::try_new(segment).ok_or(ModulePathKeyError::InvalidSegment { index }))
            .collect::<Result<Vec<_>, _>>()?;

        if segments.is_empty() {
            return Err(ModulePathKeyError::NoSegments);
        }

        Ok(Self(ModulePathKeyData::Present(shared_slice(segments))))
    }

    /// Iterates over the path segments in semantic order.
    pub fn segments(&self) -> impl ExactSizeIterator<Item = &str> {
        let segments = match &self.0 {
            ModulePathKeyData::Present(segments) => segments.as_ref(),
            ModulePathKeyData::Recovered(_) => &[],
        };

        segments.iter().map(SymbolName::as_str)
    }

    /// Returns whether this path represents recovered syntax without a present segment.
    pub const fn is_recovered(&self) -> bool {
        matches!(self.0, ModulePathKeyData::Recovered(_))
    }

    /// Returns the stable declaration anchor for a recovered path.
    pub const fn recovery_anchor(&self) -> Option<DeclarationId> {
        match self.0 {
            ModulePathKeyData::Present(_) => None,
            ModulePathKeyData::Recovered(declaration) => Some(declaration),
        }
    }

    pub(crate) const fn recovered(declaration: DeclarationId) -> Self {
        Self(ModulePathKeyData::Recovered(declaration))
    }
}

/// A stable source-order ordinal used when a key permits repeated unnamed entities.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct SymbolOrdinal(u32);

impl SymbolOrdinal {
    /// Creates an ordinal from its stable source-order value.
    pub const fn new(value: u32) -> Self {
        Self(value)
    }

    /// Returns the stable source-order value.
    pub const fn raw(self) -> u32 {
        self.0
    }

    /// Converts the ordinal to a checked collection index for the current target.
    pub fn to_index(self) -> Option<usize> {
        usize::try_from(self.0).ok()
    }
}

/// Identifies a deterministic symbol-tree root independently of numeric symbol IDs.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum SymbolRootKey {
    /// The single compiler-known environment root.
    CompilerKnownEnvironment,
    /// A package root identified by the package layer.
    Package(PackageIdentity),
}

impl SymbolRootKey {
    /// Returns the semantic symbol kind represented by this root key.
    pub const fn kind(&self) -> SymbolKind {
        match self {
            Self::CompilerKnownEnvironment => SymbolKind::CompilerKnownEnvironment,
            Self::Package(_) => SymbolKind::Package,
        }
    }
}

/// Why segments cannot form a module path key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModulePathKeyError {
    /// The path has no segments.
    NoSegments,
    /// One segment is not spelled as an identifier.
    InvalidSegment {
        /// Zero-based position of the invalid segment.
        index: usize,
    },
}

/// Why a synthesized symbol role and an ordinal do not agree.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SynthesizedOrdinalError {
    /// The role numbers its symbols, but no ordinal was given.
    Required,
    /// The role names a single symbol, but an ordinal was given.
    Forbidden,
}

/// The closed role vocabulary for synthesized declaration-surface symbols.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum SynthesizedSymbolRole {
    /// The receiver parameter attached to a callable member.
    ReceiverParameter,
    /// A written generic type parameter supplied by generated declaration syntax.
    DeclaredGenericTypeParameter,
    /// A written generic constant parameter supplied by generated declaration syntax.
    DeclaredGenericConstParameter,
    /// A written callable parameter supplied by generated declaration syntax.
    CallableParameter,
    /// A written predicate parameter supplied by generated declaration syntax.
    PredicateParameter,
    /// An inferred type parameter attached to an implementation.
    InferredImplementationTypeParameter,
    /// An inferred constant parameter attached to an implementation.
    InferredImplementationConstParameter,
    /// A provider that binds a callable parameter default.
    CallableParameterDefaultProvider,
    /// A provider that binds a struct field default.
    StructFieldDefaultProvider,
    /// A provider that binds a union payload field default.
    UnionPayloadDefaultProvider,
}

impl SynthesizedSymbolRole {
    /// Checks that an ordinal is present exactly when this role numbers its symbols.
    pub const fn check_ordinal(self, ordinal: Option<SymbolOrdinal>) -> Result<(), SynthesizedOrdinalError> {
        let numbered = !matches!(
            self,
            Self::ReceiverParameter
                | Self::CallableParameterDefaultProvider
                | Self::StructFieldDefaultProvider
                | Self::UnionPayloadDefaultProvider
        );

        match (numbered, ordinal) {
            (true, None) => Err(SynthesizedOrdinalError::Required),
            (false, Some(_)) => Err(SynthesizedOrdinalError::Forbidden),
            (true, Some(_)) | (false, None) => Ok(()),
        }
    }

    /// Returns the exact symbol kind produced by this synthesized role.
    pub const fn kind(self) -> SymbolKind {
        match self {
            Self::ReceiverParameter => SymbolKind::ReceiverParameter,
            Self::DeclaredGenericTypeParameter => SymbolKind::GenericTypeParameter,
            Self::DeclaredGenericConstParameter => SymbolKind::GenericConstParameter,
            Self::CallableParameter => SymbolKind::CallableParameter,
            Self::PredicateParameter => SymbolKind::PredicateParameter,
            Self::InferredImplementationTypeParameter => SymbolKind::GenericTypeParameter,
            Self::InferredImplementationConstParameter => SymbolKind::GenericConstParameter,
            Self::CallableParameterDefaultProvider => SymbolKind::CallableParameterDefaultProvider,
            Self::StructFieldDefaultProvider => SymbolKind::StructFieldDefaultProvider,
            Self::UnionPayloadDefaultProvider => SymbolKind::UnionPayloadDefaultProvider,
        }
    }
}

/// A deterministic key for a synthesized declaration-surface symbol.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct SynthesizedSymbolKey {
    role: SynthesizedSymbolRole,
    subject: SymbolKey,
    ordinal: Option<SymbolOrdinal>,
}

impl SynthesizedSymbolKey {
    /// Creates a synthesized key when the role and ordinal shape agree.
    pub fn try_new(
        role: SynthesizedSymbolRole,
        subject: SymbolKey,
        ordinal: Option<SymbolOrdinal>,
    ) -> Result<Self, SynthesizedOrdinalError> {
        role.check_ordinal(ordinal)?;

        Ok(Self { role, subject, ordinal })
    }

    /// Creates the implicit receiver key for a callable member.
    pub fn receiver_parameter(subject: SymbolKey) -> Self {
        Self::without_ordinal(SynthesizedSymbolRole::ReceiverParameter, subject)
    }

    /// Creates a written generic type-parameter key for generated declaration syntax.
    pub fn declared_generic_type_parameter(subject: SymbolKey, ordinal: SymbolOrdinal) -> Self {
        Self::with_ordinal(SynthesizedSymbolRole::DeclaredGenericTypeParameter, subject, ordinal)
    }

    /// Creates a written generic constant-parameter key for generated declaration syntax.
    pub fn declared_generic_const_parameter(subject: SymbolKey, ordinal: SymbolOrdinal) -> Self {
        Self::with_ordinal(SynthesizedSymbolRole::DeclaredGenericConstParameter, subject, ordinal)
    }

    /// Creates a written callable-parameter key for generated declaration syntax.
    pub fn callable_parameter(subject: SymbolKey, ordinal: SymbolOrdinal) -> Self {
        Self::with_ordinal(SynthesizedSymbolRole::CallableParameter, subject, ordinal)
    }

    /// Creates a written predicate-parameter key for generated declaration syntax.
    pub fn predicate_parameter(subject: SymbolKey, ordinal: SymbolOrdinal) -> Self {
        Self::with_ordinal(SynthesizedSymbolRole::PredicateParameter, subject, ordinal)
    }

    /// Creates an inferred implementation type-parameter key.
    pub fn inferred_implementation_type_parameter(subject: SymbolKey, ordinal: SymbolOrdinal) -> Self {
        Self::with_ordinal(SynthesizedSymbolRole::InferredImplementationTypeParameter, subject, ordinal)
    }

    /// Creates an inferred implementation constant-parameter key.
    pub fn inferred_implementation_const_parameter(subject: SymbolKey, ordinal: SymbolOrdinal) -> Self {
        Self::with_ordinal(SynthesizedSymbolRole::InferredImplementationConstParameter, subject, ordinal)
    }

    /// Creates a callable parameter default-provider key.
    pub fn callable_parameter_default_provider(subject: SymbolKey) -> Self {
        Self::without_ordinal(SynthesizedSymbolRole::CallableParameterDefaultProvider, subject)
    }

    /// Creates a struct field default-provider key.
    pub fn struct_field_default_provider(subject: SymbolKey) -> Self {
        Self::without_ordinal(SynthesizedSymbolRole::StructFieldDefaultProvider, subject)
    }

    /// Creates a union payload field default-provider key.
    pub fn union_payload_default_provider(subject: SymbolKey) -> Self {
        Self::without_ordinal(SynthesizedSymbolRole::UnionPayloadDefaultProvider, subject)
    }

    /// Returns this key's synthesized role.
    pub const fn role(&self) -> SynthesizedSymbolRole {
        self.role
    }

    /// Returns the symbol key from which this symbol is synthesized.
    pub const fn subject(&self) -> &SymbolKey {
        &self.subject
    }

    /// Returns the stable ordinal when the role permits repeated synthesized symbols.
    pub const fn ordinal(&self) -> Option<SymbolOrdinal> {
        self.ordinal
    }

    /// Returns the exact symbol kind produced by this key.
    pub const fn kind(&self) -> SymbolKind {
        self.role.kind()
    }

    fn without_ordinal(role: SynthesizedSymbolRole, subject: SymbolKey) -> Self {
        Self { role, subject, ordinal: None }
    }

    fn with_ordinal(role: SynthesizedSymbolRole, subject: SymbolKey, ordinal: SymbolOrdinal) -> Self {
        Self { role, subject, ordinal: Some(ordinal) }
    }
}

/// Structured data forming a deterministic semantic symbol key.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum SymbolKeyData {
    /// A package or compiler-known environment root.
    Root(SymbolRootKey),
    /// A logical module under a package or compiler-known environment.
    Module {
        /// The root owning the logical module.
        owner: SymbolRootKey,
        /// The module's complete logical path.
        path: ModulePathKey,
    },
    /// A declaration supplied by the immutable compiler-known catalog.
    CompilerKnownDeclaration {
        /// The stable language identity assigned by the catalog.
        key: CompilerKnownDeclarationKey,
        /// The ordinary semantic symbol kind materialized for the declaration.
        kind: SymbolKind,
    },
    /// A source declaration under its immediate semantic owner.
    SourceDeclaration {
        /// The immediate semantic owner.
        owner: SymbolKey,
        /// The semantic kind introduced by the declaration.
        kind: SymbolKind,
        /// The declaration discovery identity.
        declaration: DeclarationId,
    },
    /// A symbol synthesized from another semantic surface symbol.
    Synthesized(SynthesizedSymbolKey),
    /// An imported symbol identified by its stable cross-compilation key.
    External(ExternalSymbolKey),
}

impl SymbolKeyData {
    /// Returns the semantic symbol kind represented by this key data.
    pub fn kind(&self) -> SymbolKind {
        match self {
            Self::Root(root) => root.kind(),
            Self::Module { .. } => SymbolKind::Module,
            Self::CompilerKnownDeclaration { kind, .. } => *kind,
            Self::SourceDeclaration { kind, .. } => *kind,
            Self::Synthesized(key) => key.kind(),
            Self::External(key) => key.kind(),
        }
    }
}

/// A stable deterministic semantic identity for a surface symbol.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct SymbolKey(Arc<SymbolKeyData>);

impl Ord for SymbolKey {
    fn cmp(&self, other: &Self) -> Ordering {
        // Most keys that are compared share the keys of their owners, which `Arc` checks only for equality.
        if Arc::ptr_eq(&self.0, &other.0) {
            Ordering::Equal
        } else {
            self.0.cmp(&other.0)
        }
    }
}

impl PartialOrd for SymbolKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl SymbolKey {
    /// Creates the single compiler-known environment root key.
    pub fn compiler_known_environment() -> Self {
        Self::root(SymbolRootKey::CompilerKnownEnvironment)
    }

    /// Creates a package root key.
    pub fn package(identity: PackageIdentity) -> Self {
        Self::root(SymbolRootKey::Package(identity))
    }

    /// Creates a logical module key under a root.
    pub fn module(owner: SymbolRootKey, path: ModulePathKey) -> Self {
        Self(Arc::new(SymbolKeyData::Module { owner, path }))
    }

    /// Creates a key for a source declaration under its immediate semantic owner.
    ///
    /// Returns `None` for roots, modules, synthesized-only kinds, and body-local kinds.
    pub fn source_declaration(owner: SymbolKey, kind: SymbolKind, declaration: DeclarationId) -> Option<Self> {
        if !kind.can_be_source_declared() {
            return None;
        }

        Some(Self(Arc::new(SymbolKeyData::SourceDeclaration { owner, kind, declaration })))
    }

    /// Creates a key for one compiler-known declaration.
    pub fn compiler_known_declaration(key: CompilerKnownDeclarationKey, kind: SymbolKind) -> Option<Self> {
        if !kind.can_be_source_declared() {
            return None;
        }

        Some(Self(Arc::new(SymbolKeyData::CompilerKnownDeclaration { key, kind })))
    }

    /// Creates a key for a synthesized declaration-surface symbol.
    pub fn synthesized(key: SynthesizedSymbolKey) -> Self {
        Self(Arc::new(SymbolKeyData::Synthesized(key)))
    }

    /// Creates a semantic key for an imported interface symbol.
    pub fn external(key: ExternalSymbolKey) -> Self {
        Self(Arc::new(SymbolKeyData::External(key)))
    }

    /// Returns the structured data forming this key.
    pub fn data(&self) -> &SymbolKeyData {
        &self.0
    }

    /// Returns the semantic symbol kind represented by this key.
    pub fn kind(&self) -> SymbolKind {
        self.0.kind()
    }

    /// Returns the package owning this symbol, or `None` for compiler-known symbols.
    pub fn package_identity(&self) -> Option<&PackageIdentity> {
        match self.data() {
            SymbolKeyData::Root(SymbolRootKey::Package(package))
            | SymbolKeyData::Module { owner: SymbolRootKey::Package(package), .. } => Some(package),
            SymbolKeyData::SourceDeclaration { owner, .. } => owner.package_identity(),
            SymbolKeyData::Synthesized(key) => key.subject().package_identity(),
            SymbolKeyData::External(key) => Some(key.package_identity()),
            SymbolKeyData::Root(SymbolRootKey::CompilerKnownEnvironment)
            | SymbolKeyData::Module { owner: SymbolRootKey::CompilerKnownEnvironment, .. }
            | SymbolKeyData::CompilerKnownDeclaration { .. } => None,
        }
    }

    /// Returns the source declaration underlying this key or its synthesized subject.
    pub fn source_declaration_id(&self) -> Option<DeclarationId> {
        match self.data() {
            SymbolKeyData::SourceDeclaration { declaration, .. } => Some(*declaration),
            SymbolKeyData::Synthesized(key) => key.subject().source_declaration_id(),
            SymbolKeyData::Root(_)
            | SymbolKeyData::Module { .. }
            | SymbolKeyData::CompilerKnownDeclaration { .. }
            | SymbolKeyData::External(_) => None,
        }
    }

    fn root(root: SymbolRootKey) -> Self {
        Self(Arc::new(SymbolKeyData::Root(root)))
    }
}

impl From<ExternalSymbolKey> for SymbolKey {
    fn from(key: ExternalSymbolKey) -> Self {
        Self::external(key)
    }
}

#[cfg(test)]
mod tests {
    use bray_declarations::DeclarationId;

    use super::{
        ModulePathKey, PackageIdentity, SymbolKey, SymbolOrdinal, SymbolRootKey, SynthesizedSymbolKey,
        SynthesizedSymbolRole,
    };
    use crate::SymbolKind;

    fn package_identity() -> PackageIdentity {
        match PackageIdentity::try_new("example.package") {
            Some(identity) => identity,
            None => panic!("test package identity is non-empty"),
        }
    }

    fn module_path() -> ModulePathKey {
        match ModulePathKey::try_new(["example", "module"]) {
            Ok(path) => path,
            Err(error) => panic!("test module path is valid: {error:?}"),
        }
    }

    fn module_key() -> SymbolKey {
        SymbolKey::module(SymbolRootKey::Package(package_identity()), module_path())
    }

    fn source_key(kind: SymbolKind, declaration: u32) -> SymbolKey {
        match SymbolKey::source_declaration(module_key(), kind, DeclarationId::new(declaration)) {
            Some(key) => key,
            None => panic!("test symbol kind is source-declared"),
        }
    }

    #[test]
    fn package_identities_follow_their_segment_spelling() {
        for valid in [
            "std",
            "example.math",
            "example.math_core",
            "bray-runtime.smoke",
            "a1",
        ] {
            assert!(PackageIdentity::try_new(valid).is_some(), "{valid:?}");
        }

        for invalid in [
            "",
            "example.",
            ".example",
            "example..math",
            "Example",
            "9example",
            "_example",
            "two words",
            "line\nbreak",
            "bell\u{7}",
            "tick`",
        ] {
            assert_eq!(PackageIdentity::try_new(invalid), None, "{invalid:?}");
        }
    }

    #[test]
    fn module_path_keys_hold_identifier_segments() {
        assert_eq!(
            ModulePathKey::try_new(Vec::<&str>::new()),
            Err(crate::ModulePathKeyError::NoSegments)
        );

        assert_eq!(
            ModulePathKey::try_new(["example", ""]),
            Err(crate::ModulePathKeyError::InvalidSegment { index: 1 })
        );

        assert_eq!(
            ModulePathKey::try_new(["example", "two words"]),
            Err(crate::ModulePathKeyError::InvalidSegment { index: 1 })
        );

        let path = module_path();

        assert_eq!(path.segments().len(), 2);
        assert_eq!(path.segments().collect::<Vec<_>>(), ["example", "module"]);
        assert!(!path.is_recovered());
        assert_eq!(path.recovery_anchor(), None);
    }

    #[test]
    fn independently_constructed_keys_are_deterministic() {
        let first = source_key(SymbolKind::Function, 4);
        let second = source_key(SymbolKind::Function, 4);

        assert_eq!(first, second);
        assert_eq!(first.kind(), SymbolKind::Function);
    }

    #[test]
    fn symbol_keys_expose_their_package_domain() {
        let package = package_identity();
        let source = source_key(SymbolKind::Function, 4);

        assert_eq!(source.package_identity(), Some(&package));

        assert_eq!(SymbolKey::compiler_known_environment().package_identity(), None);
    }

    #[test]
    fn duplicate_declarations_remain_distinct() {
        let first = source_key(SymbolKind::Function, 4);
        let duplicate = source_key(SymbolKind::Function, 5);

        assert_ne!(first, duplicate);
    }

    #[test]
    fn roots_and_module_owners_participate_in_identity() {
        let package_module = module_key();

        let compiler_module = SymbolKey::module(SymbolRootKey::CompilerKnownEnvironment, module_path());

        assert_ne!(package_module, compiler_module);

        assert_eq!(package_module.kind(), SymbolKind::Module);
        assert_eq!(compiler_module.kind(), SymbolKind::Module);

        assert_ne!(SymbolKey::package(package_identity()), SymbolKey::compiler_known_environment());
    }

    #[test]
    fn source_keys_reject_non_source_symbol_kinds() {
        let owner = module_key();

        assert_eq!(
            SymbolKey::source_declaration(owner.clone(), SymbolKind::ReceiverParameter, DeclarationId::new(0)),
            None
        );

        assert_eq!(
            SymbolKey::source_declaration(owner, SymbolKind::LocalBinding, DeclarationId::new(1)),
            None
        );
    }

    #[test]
    fn synthesized_roles_determine_kinds_and_ordinals() {
        let implementation = source_key(SymbolKind::InherentImplementation, 8);

        let first =
            SynthesizedSymbolKey::inferred_implementation_type_parameter(implementation.clone(), SymbolOrdinal::new(0));

        let second =
            SynthesizedSymbolKey::inferred_implementation_type_parameter(implementation, SymbolOrdinal::new(1));

        assert_eq!(first.role(), SynthesizedSymbolRole::InferredImplementationTypeParameter);

        assert_eq!(first.kind(), SymbolKind::GenericTypeParameter);
        assert_eq!(first.ordinal(), Some(SymbolOrdinal::new(0)));
        assert_ne!(first, second);

        let receiver = SynthesizedSymbolKey::receiver_parameter(source_key(SymbolKind::TypeCallableMember, 9));

        assert_eq!(receiver.kind(), SymbolKind::ReceiverParameter);
        assert_eq!(receiver.ordinal(), None);

        let receiver = SymbolKey::synthesized(receiver);

        assert_eq!(receiver.kind(), SymbolKind::ReceiverParameter);

        assert_eq!(receiver.source_declaration_id(), Some(DeclarationId::new(9)));
    }

    #[test]
    fn keys_are_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}

        assert_send_sync::<PackageIdentity>();
        assert_send_sync::<ModulePathKey>();
        assert_send_sync::<SymbolKey>();
    }
}
