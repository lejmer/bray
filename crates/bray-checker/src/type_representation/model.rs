use std::{num::NonZeroU16, sync::Arc};

use bray_base::{Cancellation, shared_slice};
use bray_compiler_known::{IntegerRepresentation, RepresentationRole};
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{DiagnosticResult, DiagnosticType};
use bray_source::SourceSpan;
use bray_symbols::{
    AvailableCompilerKnownSymbols, DeclarationExpressionTemplate, DirectiveSurface, GenericParameterSymbolId,
    IntegerConstant, NamedTypeSymbolId, SemanticValueStore, StructFieldSymbolId, TypeExpressionTemplate, TypeId,
    UnionPayloadFieldSymbolId, UnionVariantSymbolId,
};

/// The exact declaration represented by one storage member.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeclaredStorageMemberIdentity {
    /// A product field.
    StructField(StructFieldSymbolId),
    /// A union payload field.
    UnionPayloadField(UnionPayloadFieldSymbolId),
}

use crate::{CheckerQueryResult, CheckerSource};

/// A resolved integer type and the representation used to validate tag values.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RepresentationIntegerType {
    ty: TypeId,
    pub(super) representation: IntegerRepresentation,
    target_width: NonZeroU16,
}

impl RepresentationIntegerType {
    /// Creates one integer type usable by a source-level tag contract.
    pub const fn new(ty: TypeId, representation: IntegerRepresentation, target_width: NonZeroU16) -> Self {
        Self { ty, representation, target_width }
    }

    /// Returns the canonical semantic type.
    pub const fn ty(self) -> TypeId {
        self.ty
    }

    /// Returns the fixed or target-sized integer representation.
    pub const fn representation(self) -> IntegerRepresentation {
        self.representation
    }

    /// Returns the selected target pointer width used by target-sized integers.
    pub const fn target_width(self) -> NonZeroU16 {
        self.target_width
    }

    /// Returns whether this type can represent one integer tag.
    pub fn accepts(self, value: &IntegerConstant) -> bool {
        crate::constant::fits_integer_representation(value, self.representation, || self.target_width)
    }
}

/// One represented field or union payload field.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeclaredStorageMember {
    identity: DeclaredStorageMemberIdentity,
    ty: TypeExpressionTemplate,
    span: SourceSpan,
    recovered: bool,
}

impl DeclaredStorageMember {
    /// Creates one source-backed product field.
    pub const fn struct_field(
        field: StructFieldSymbolId,
        ty: TypeExpressionTemplate,
        span: SourceSpan,
        recovered: bool,
    ) -> Self {
        Self {
            identity: DeclaredStorageMemberIdentity::StructField(field),
            ty,
            span,
            recovered,
        }
    }

    /// Creates one source-backed union payload field.
    pub const fn union_payload_field(
        field: UnionPayloadFieldSymbolId,
        ty: TypeExpressionTemplate,
        span: SourceSpan,
        recovered: bool,
    ) -> Self {
        Self {
            identity: DeclaredStorageMemberIdentity::UnionPayloadField(field),
            ty,
            span,
            recovered,
        }
    }

    /// Returns the exact represented declaration.
    pub const fn identity(&self) -> DeclaredStorageMemberIdentity {
        self.identity
    }

    /// Returns the member's bound type template.
    pub const fn ty(&self) -> &TypeExpressionTemplate {
        &self.ty
    }

    /// Returns the member declaration span.
    pub const fn span(&self) -> SourceSpan {
        self.span
    }

    /// Returns whether syntax recovery affected the member.
    pub const fn is_recovered(&self) -> bool {
        self.recovered
    }
}

/// One union variant participating in representation checking.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeclaredUnionVariant {
    id: UnionVariantSymbolId,
    span: SourceSpan,
    payload: Arc<[DeclaredStorageMember]>,
    directives: DirectiveSurface,
    recovered: bool,
}

impl DeclaredUnionVariant {
    /// Creates one source-backed union variant.
    pub fn new(
        id: UnionVariantSymbolId,
        span: SourceSpan,
        payload: impl IntoIterator<Item = DeclaredStorageMember>,
        directives: DirectiveSurface,
        recovered: bool,
    ) -> Self {
        Self {
            id,
            span,
            payload: shared_slice(payload),
            directives,
            recovered,
        }
    }

    /// Returns the exact variant identity.
    pub const fn id(&self) -> UnionVariantSymbolId {
        self.id
    }

    /// Returns the variant declaration span.
    pub const fn span(&self) -> SourceSpan {
        self.span
    }

    /// Returns represented payload fields in declaration order.
    pub fn payload(&self) -> &[DeclaredStorageMember] {
        &self.payload
    }

    /// Returns directives attached to this variant.
    pub const fn directives(&self) -> &DirectiveSurface {
        &self.directives
    }

    /// Returns whether syntax recovery affected the variant.
    pub const fn is_recovered(&self) -> bool {
        self.recovered
    }
}

/// The declaration data needed to derive one named type's representation contract.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeclaredTypeDefinition {
    pub(super) subject: NamedTypeSymbolId,
    span: SourceSpan,
    fields: Arc<[DeclaredStorageMember]>,
    variants: Arc<[DeclaredUnionVariant]>,
    directives: DirectiveSurface,
    has_body: bool,
    has_lifecycle: bool,
    is_generic: bool,
    recovered: bool,
}

impl DeclaredTypeDefinition {
    /// Creates one product-type definition.
    #[expect(
        clippy::too_many_arguments,
        reason = "nominal structure validation preserves each independent declaration property"
    )]
    pub fn structure(
        subject: NamedTypeSymbolId,
        span: SourceSpan,
        fields: impl IntoIterator<Item = DeclaredStorageMember>,
        directives: DirectiveSurface,
        has_body: bool,
        has_lifecycle: bool,
        is_generic: bool,
        recovered: bool,
    ) -> Self {
        Self {
            subject,
            span,
            fields: shared_slice(fields),
            variants: Arc::from([]),
            directives,
            has_body,
            has_lifecycle,
            is_generic,
            recovered,
        }
    }

    /// Creates one union-type definition.
    pub fn union(
        subject: NamedTypeSymbolId,
        span: SourceSpan,
        variants: impl IntoIterator<Item = DeclaredUnionVariant>,
        directives: DirectiveSurface,
        has_lifecycle: bool,
        is_generic: bool,
        recovered: bool,
    ) -> Self {
        Self {
            subject,
            span,
            fields: Arc::from([]),
            variants: shared_slice(variants),
            directives,
            has_body: true,
            has_lifecycle,
            is_generic,
            recovered,
        }
    }

    /// Returns the named type described by this definition.
    pub const fn subject(&self) -> NamedTypeSymbolId {
        self.subject
    }

    /// Returns the declaration span.
    pub const fn span(&self) -> SourceSpan {
        self.span
    }

    /// Returns product fields in declaration order.
    pub fn fields(&self) -> &[DeclaredStorageMember] {
        &self.fields
    }

    /// Returns union variants in declaration order.
    pub fn variants(&self) -> &[DeclaredUnionVariant] {
        &self.variants
    }

    /// Returns directives attached to the type declaration.
    pub const fn directives(&self) -> &DirectiveSurface {
        &self.directives
    }

    /// Returns whether the source declaration supplies a representation body.
    pub const fn has_body(&self) -> bool {
        self.has_body
    }

    /// Returns whether any lifecycle declaration is associated with the type.
    pub const fn has_lifecycle(&self) -> bool {
        self.has_lifecycle
    }

    /// Returns whether the declaration has generic parameters.
    pub const fn is_generic(&self) -> bool {
        self.is_generic
    }

    /// Returns whether syntax recovery affected the declaration.
    pub const fn is_recovered(&self) -> bool {
        self.recovered
    }
}

/// How the values of a named type contain values of other types.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StoredParts {
    /// A built-in type, or a type that reaches its content through raw memory. Its members don't say what it contains.
    Arguments {
        /// Whether it contains values of its type arguments.
        held: bool,
    },
    /// A type that contains what its fields contain.
    Members {
        /// The generic parameters of the type.
        parameters: Vec<GenericParameterSymbolId>,
        /// The types of the fields.
        types: Vec<TypeExpressionTemplate>,
    },
}

/// Dependencies used while checking declared type representation contracts.
pub trait TypeRepresentationContext: Sync {
    /// Exact failures owned by the coordinating query layer.
    type UpstreamError: Send;

    /// Returns the canonical semantic value store.
    fn semantic_values(&self) -> &SemanticValueStore;

    /// Returns compiler-known identities available for the selected target.
    fn available_compiler_known_symbols(&self) -> &AvailableCompilerKnownSymbols;

    /// Describes a type for a diagnostic.
    fn diagnostic_type(&self, ty: TypeId) -> CheckerQueryResult<DiagnosticType, Self::UpstreamError>;

    /// Returns one named type definition and its dependency diagnostics.
    fn type_definition(
        &self,
        subject: NamedTypeSymbolId,
    ) -> CheckerQueryResult<DiagnosticResult<DeclaredTypeDefinition>, Self::UpstreamError>;

    /// Returns how the values of a named type without a built-in representation contain values of other types.
    fn stored_parts(&self, subject: NamedTypeSymbolId) -> CheckerQueryResult<StoredParts, Self::UpstreamError>;

    /// Returns an imported representation contract when the subject is dependency-owned.
    fn imported_type_representation(
        &self,
        subject: NamedTypeSymbolId,
    ) -> CheckerQueryResult<DiagnosticResult<Option<bray_symbols::DeclaredTypeRepresentation>>, Self::UpstreamError>;

    /// Resolves one directive expression to its exact source text.
    fn source(&self, syntax: SyntaxAnchor) -> CheckerSource<'_>;

    /// Evaluates one layout-size expression as a nonnegative integer.
    fn unsigned_integer(
        &self,
        expression: DeclarationExpressionTemplate,
    ) -> CheckerQueryResult<DiagnosticResult<Option<u64>>, Self::UpstreamError>;

    /// Evaluates one union tag expression using its selected integer type.
    fn integer_constant(
        &self,
        expression: DeclarationExpressionTemplate,
        expected: Option<RepresentationIntegerType>,
    ) -> CheckerQueryResult<DiagnosticResult<Option<IntegerConstant>>, Self::UpstreamError>;

    /// Resolves one directive expression as a built-in integer type.
    fn integer_type(
        &self,
        expression: DeclarationExpressionTemplate,
    ) -> CheckerQueryResult<Option<RepresentationIntegerType>, Self::UpstreamError>;

    /// Resolves one fixed-width integer representation role.
    fn integer_type_for_role(
        &self,
        role: RepresentationRole,
    ) -> CheckerQueryResult<RepresentationIntegerType, Self::UpstreamError>;

    /// Runs `operation` on a new stack, for a chain of types that is too deep for the current one.
    fn on_new_stack<T: Send>(&self, operation: impl FnOnce() -> T + Send)
    -> CheckerQueryResult<T, Self::UpstreamError>;

    /// Returns the cancellation source for this request.
    fn cancellation(&self) -> &dyn Cancellation;
}
