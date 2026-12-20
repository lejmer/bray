use std::sync::Arc;

use bray_base::shared_slice;
use bray_symbols::{
    AnonymousCallableParameterSymbolId, CallableParameterSymbolId, PostconditionResultSymbolId,
    PredicateParameterSymbolId, ReceiverParameterSymbolId, StaticReferenceSelection, StructFieldSymbolId,
    SymbolOrdinal, TypeId, UnionPayloadFieldSymbolId, UnionVariantSymbolId,
};

use crate::identity::define_unit_scoped_id;
use crate::{AnyBoundNodeId, BoundExpressionId, BoundNodeOrigin, BoundSourceAnchor, BoundUnitId};

define_unit_scoped_id!(
    StorageIdentityId,
    "Identifies one exact or symbolic storage origin in a checked semantic unit."
);

#[cfg(any(test, feature = "test-support"))]
impl StorageIdentityId {
    pub(crate) const fn from_test_slot(unit: crate::BoundUnitId, slot: u32) -> Self {
        Self { unit, slot }
    }
}
define_unit_scoped_id!(
    StorageAccessId,
    "Identifies one evaluated storage-access occurrence in a checked semantic unit."
);
define_unit_scoped_id!(
    StorageAlternativeId,
    "Identifies one branch-dependent storage alias in a checked semantic unit."
);
define_unit_scoped_id!(
    BorrowCapabilityId,
    "Identifies one semantic borrow capability created in a checked semantic unit."
);

macro_rules! impl_storage_id {
    ($id:ident) => {
        impl $id {
            pub(super) const fn from_storage_slot(unit: BoundUnitId, slot: u32) -> Self {
                Self { unit, slot }
            }

            pub(super) fn storage_index(self) -> Option<usize> {
                usize::try_from(self.slot).ok()
            }
        }
    };
}

impl_storage_id!(StorageIdentityId);
impl_storage_id!(StorageAccessId);
impl_storage_id!(StorageAlternativeId);
impl_storage_id!(BorrowCapabilityId);

/// One exact or symbolic storage origin and its semantic provenance.
///
/// A storage identity is deliberately distinct from the symbol or bound node that introduced it.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum StorageIdentity {
    /// Owned storage introduced by a local binding or pattern.
    LocalOwned(AnyBoundNodeId),
    /// Storage supplied through an owned or borrowed callable parameter.
    Parameter(CallableParameterSymbolId),
    /// Storage observed through a callable-type clause's local parameter placeholder.
    ContractParameter(bray_symbols::LocalBindingSymbolId),
    /// Storage supplied through a callable receiver.
    Receiver(ReceiverParameterSymbolId),
    /// Storage owned by one selected static instance.
    Static(Arc<StaticReferenceSelection>),
    /// Storage supplied through an anonymous callable parameter.
    AnonymousParameter(AnonymousCallableParameterSymbolId),
    /// Storage supplied through a predicate parameter.
    PredicateParameter(PredicateParameterSymbolId),
    /// A callable result supplied to a postcondition.
    PostconditionResult(PostconditionResultSymbolId),
    /// Storage receiving the value produced by this semantic unit.
    Result(AnyBoundNodeId),
    /// Source-correlated temporary storage.
    Temporary(BoundExpressionId),
    /// Materialized expression value, distinct from its aliased source storage.
    Evaluated(BoundExpressionId),
    /// A value staged for one call, owned until callee admission transfers it.
    InvocationInput {
        /// The call whose evaluation owns this slot.
        expression: BoundExpressionId,
        /// The receiver-first input ordinal.
        ordinal: SymbolOrdinal,
    },
    /// The borrow returned by a custom indexing operation.
    CustomIndexBorrow(BoundExpressionId),
    /// The owned result of one selected implicit invocation.
    InvocationResult(crate::BoundExecutionSite),
    /// Capability retained from successful entry until its matching scoped exit.
    ScopedCapability {
        /// The actual with occurrence selecting this capability.
        expression: BoundExpressionId,
        /// The pattern reached only after successful entry initializes the capability.
        pattern: crate::BoundPatternId,
        /// Fallible entry first produces a tagged result. Its success edge transfers the capability.
        fallible_entry: bool,
    },
    /// A with expression's previous result, owned by its replacement cleanup.
    ScopedResultReplacement(BoundExpressionId),
    /// Storage created by an allocation operation.
    Allocation(BoundExpressionId),
    /// Storage introduced by a compiler-required operation.
    CompilerCreated(BoundNodeOrigin),
    /// One logical pattern binding that aliases branch-dependent source storage.
    Alternative {
        /// The alternative pattern that establishes the logical binding.
        pattern: crate::BoundPatternId,
        /// The exact source accesses selected by the pattern alternatives.
        alternative: StorageAlternativeId,
    },
    /// Conservative storage used while recovering from an earlier error.
    Error(BoundSourceAnchor),
}

impl StorageIdentity {
    pub(crate) const fn owns_slot(&self) -> bool {
        matches!(
            self,
            StorageIdentity::LocalOwned(_)
                | StorageIdentity::Parameter(_)
                | StorageIdentity::ContractParameter(_)
                | StorageIdentity::Receiver(_)
                | StorageIdentity::AnonymousParameter(_)
                | StorageIdentity::PredicateParameter(_)
                | StorageIdentity::PostconditionResult(_)
                | StorageIdentity::Result(_)
                | StorageIdentity::Temporary(_)
                | StorageIdentity::Evaluated(_)
                | StorageIdentity::InvocationInput { .. }
                | StorageIdentity::InvocationResult(_)
                | StorageIdentity::ScopedCapability { .. }
                | StorageIdentity::ScopedResultReplacement(_)
                | StorageIdentity::Allocation(_)
                | StorageIdentity::CompilerCreated(_)
        )
    }

    /// Whether this identity denotes a distinct value slot owned by the current invocation.
    /// Default and contract inputs retain the storage of their originating context.
    pub fn is_invocation_owned(&self, unit: crate::BoundUnitKind) -> bool {
        self.owns_slot() && !self.borrows_input_storage(unit)
    }

    /// Whether this unit observes an input slot owned by its enclosing context.
    pub fn borrows_input_storage(&self, unit: crate::BoundUnitKind) -> bool {
        use crate::BoundUnitKind;

        match unit {
            BoundUnitKind::CallableBody | BoundUnitKind::AnonymousCallable => false,
            BoundUnitKind::RuntimeDefault
            | BoundUnitKind::ConstantTemplate
            | BoundUnitKind::EmbeddedConstant
            | BoundUnitKind::PredicateDefinition
            | BoundUnitKind::Constraint
            | BoundUnitKind::ContractClause
            | BoundUnitKind::TargetGate => {
                matches!(
                    self,
                    Self::ContractParameter(_)
                        | Self::Parameter(_)
                        | Self::Receiver(_)
                        | Self::AnonymousParameter(_)
                        | Self::PredicateParameter(_)
                        | Self::PostconditionResult(_)
                )
            }
        }
    }

    /// Whether this identity is a compiler-owned string literal with permanent backing storage.
    pub fn has_permanent_literal_storage(&self, view: crate::BoundUnitView<'_>) -> bool {
        matches!(self, Self::Temporary(expression)
            if matches!(view.expression(*expression), Some(crate::BoundExpression::Literal(literal))
                if literal.kind() == crate::BoundLiteralKind::String))
    }

    /// Returns this storage identity's stable machine-readable category.
    pub const fn kind_name(&self) -> &'static str {
        match self {
            Self::LocalOwned(_) => "local_owned",
            Self::Parameter(_) => "parameter",
            Self::ContractParameter(_) => "contract_parameter",
            Self::Receiver(_) => "receiver",
            Self::Static(_) => "static",
            Self::AnonymousParameter(_) => "anonymous_parameter",
            Self::PredicateParameter(_) => "predicate_parameter",
            Self::PostconditionResult(_) => "postcondition_result",
            Self::Result(_) => "result",
            Self::Temporary(_) => "temporary",
            Self::Evaluated(_) => "evaluated",
            Self::InvocationInput { .. } => "invocation_input",
            Self::CustomIndexBorrow(_) => "custom_index_borrow",
            Self::InvocationResult(_) => "invocation_result",
            Self::ScopedCapability { .. } => "scoped_capability",
            Self::ScopedResultReplacement(_) => "scoped_result_replacement",
            Self::Allocation(_) => "allocation",
            Self::CompilerCreated(_) => "compiler_created",
            Self::Alternative { .. } => "alternative",
            Self::Error(_) => "error",
        }
    }

    /// Returns whether this storage receives an initialized value at unit entry.
    pub const fn is_initialized_at_entry(&self) -> bool {
        matches!(
            self,
            Self::Parameter(_)
                | Self::ContractParameter(_)
                | Self::Receiver(_)
                | Self::Static(_)
                | Self::AnonymousParameter(_)
                | Self::PredicateParameter(_)
                | Self::PostconditionResult(_)
        )
    }

    /// Returns the operation that creates this value, independently of its source owner.
    pub const fn definition_occurrence(&self) -> Option<crate::BoundExecutionSite> {
        match self {
            Self::InvocationResult(occurrence) => Some(*occurrence),
            Self::InvocationInput { expression, ordinal } => {
                Some(crate::BoundExecutionSite::CallInput { expression: *expression, ordinal: *ordinal })
            }
            Self::ScopedCapability { expression, fallible_entry: false, .. } => {
                Some(crate::BoundExecutionSite::ScopedEnter(*expression))
            }
            Self::ScopedCapability { fallible_entry: true, .. } => None,
            _ => match self.definition_node() {
                Some(node) => Some(crate::BoundExecutionSite::Node(node)),
                None => None,
            },
        }
    }

    /// Returns the bound node that introduces this storage, when one exists.
    pub const fn definition_node(&self) -> Option<AnyBoundNodeId> {
        match self {
            Self::LocalOwned(node) | Self::Result(node) => Some(*node),
            Self::InvocationResult(occurrence) => Some(occurrence.node()),
            Self::Temporary(expression)
            | Self::Evaluated(expression)
            | Self::InvocationInput { expression, .. }
            | Self::CustomIndexBorrow(expression)
            | Self::Allocation(expression) => Some(AnyBoundNodeId::Expression(*expression)),
            Self::Alternative { pattern, .. } | Self::ScopedCapability { pattern, .. } => {
                Some(AnyBoundNodeId::Pattern(*pattern))
            }
            Self::Parameter(_)
            | Self::ContractParameter(_)
            | Self::Receiver(_)
            | Self::Static(_)
            | Self::AnonymousParameter(_)
            | Self::PredicateParameter(_)
            | Self::PostconditionResult(_)
            | Self::ScopedResultReplacement(_)
            | Self::CompilerCreated(_)
            | Self::Error(_) => None,
        }
    }

    pub(super) fn is_valid_for(&self, unit: BoundUnitId) -> bool {
        match self {
            Self::LocalOwned(node) | Self::Result(node) => node.unit() == unit,
            Self::InvocationResult(occurrence) => occurrence.node().unit() == unit,
            Self::Temporary(expression)
            | Self::Evaluated(expression)
            | Self::InvocationInput { expression, .. }
            | Self::CustomIndexBorrow(expression)
            | Self::ScopedResultReplacement(expression)
            | Self::Allocation(expression) => expression.unit() == unit,
            Self::Alternative { pattern, alternative } => pattern.unit() == unit && alternative.unit() == unit,
            Self::ScopedCapability { expression, pattern, .. } => expression.unit() == unit && pattern.unit() == unit,
            Self::AnonymousParameter(parameter) => parameter.region().raw() == unit.raw(),
            Self::ContractParameter(parameter) => parameter.region().raw() == unit.raw(),
            Self::Parameter(_)
            | Self::Static(_)
            | Self::PredicateParameter(_)
            | Self::PostconditionResult(_)
            | Self::Receiver(_)
            | Self::CompilerCreated(_)
            | Self::Error(_) => true,
        }
    }
}

/// The root from which one storage-access occurrence is evaluated.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum StorageAccessRoot {
    /// Direct access to a unit-local storage origin.
    Storage(StorageIdentityId),
    /// Access derived through an active borrow capability.
    Borrow(BorrowCapabilityId),
    /// Access derived through a borrow capability whose runtime borrow value is retained in storage.
    BorrowedStorage {
        /// The capability that relates the borrow to its source access.
        capability: BorrowCapabilityId,
        /// The storage retaining the runtime borrow value.
        storage: StorageIdentityId,
    },
    /// Access to storage owned through a value's indirection layer.
    OwnedIndirection {
        /// The evaluated owner value occurrence.
        owner: BoundExpressionId,
        /// The persistent storage identity owned by that value.
        storage: StorageIdentityId,
    },
    /// Conservative access through recovery storage.
    Recovery(StorageIdentityId),
}

impl StorageAccessRoot {
    pub(super) fn is_valid_for(self, unit: BoundUnitId) -> bool {
        match self {
            Self::Storage(storage) | Self::Recovery(storage) => storage.unit() == unit,
            Self::Borrow(capability) => capability.unit() == unit,
            Self::BorrowedStorage { capability, storage } => capability.unit() == unit && storage.unit() == unit,
            Self::OwnedIndirection { owner, storage } => owner.unit() == unit && storage.unit() == unit,
        }
    }

    /// Returns the borrow capability governing this access, when present.
    pub const fn borrow_capability(self) -> Option<BorrowCapabilityId> {
        match self {
            Self::Borrow(capability) | Self::BorrowedStorage { capability, .. } => Some(capability),
            Self::Storage(_) | Self::OwnedIndirection { .. } | Self::Recovery(_) => None,
        }
    }

    pub(crate) const fn retained_borrow_storage(self) -> Option<StorageIdentityId> {
        match self {
            Self::BorrowedStorage { storage, .. } => Some(storage),
            Self::Storage(_) | Self::Borrow(_) | Self::OwnedIndirection { .. } | Self::Recovery(_) => None,
        }
    }
}

/// One checked component of an evaluated storage access path.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum StorageProjection {
    /// A named product field.
    ProductField(StructFieldSymbolId),
    /// A tuple element by stable ordinal.
    TupleElement(SymbolOrdinal),
    /// A fixed array or slice element counted from the start.
    ElementFromStart(SymbolOrdinal),
    /// A fixed array or slice element counted from the end.
    ElementFromEnd(SymbolOrdinal),
    /// A field of the checked active union payload.
    ActiveUnionPayloadField {
        /// The variant proven active for this projection.
        variant: UnionVariantSymbolId,
        /// The selected payload field.
        field: UnionPayloadFieldSymbolId,
    },
    /// An array or slice element selected by a checked expression occurrence.
    Element(BoundExpressionId),
    /// An element selected by the immutable entry value of a positional input.
    ElementFromInput(SymbolOrdinal),
    /// A conservative element region whose selector is not available in this unit.
    AnyElement,
    /// A raw-address load in an incoming reference route, without ownership or access authority.
    AddressTarget,
    /// The raw place at an element of a raw pointer, selected by a checked index expression, as in `p[i]`.
    AddressElement(BoundExpressionId),
    /// The raw place over the elements of a raw pointer from `start` up to, but not including, `end`, as in `p[a..b]`.
    AddressRange {
        /// The inclusive lower-bound expression.
        start: BoundExpressionId,
        /// The exclusive upper-bound expression.
        end: BoundExpressionId,
    },
    /// A slice range selected by checked optional bound expressions.
    SliceRange {
        /// The inclusive lower-bound expression, when supplied.
        start: Option<BoundExpressionId>,
        /// The exclusive upper-bound expression, when supplied.
        end: Option<BoundExpressionId>,
    },
    /// The present contents of a nullable storage value.
    NullableValue,
    /// The storage owned through an indirection layer.
    OwnedTarget,
    /// Inline protected storage. This projection establishes neither initialization nor access authority.
    UninitPayload,
}

impl StorageProjection {
    /// Whether these relative projections stay in one allocation, including protected inline storage.
    pub fn remains_in_allocation(projections: &[Self]) -> bool {
        !projections.contains(&Self::OwnedTarget)
    }

    /// Whether this selector identifies one component independently of evaluation.
    pub const fn is_exact(self) -> bool {
        !matches!(
            self,
            Self::Element(_)
                | Self::AnyElement
                | Self::SliceRange { .. }
                | Self::AddressElement(_)
                | Self::AddressRange { .. }
        )
    }

    /// Whether this selector reaches raw memory through the address in a raw pointer.
    pub const fn is_raw_place(self) -> bool {
        matches!(self, Self::AddressTarget | Self::AddressElement(_) | Self::AddressRange { .. })
    }

    /// Whether this selector is the only way to name one component of a value.
    pub const fn names_component(self) -> bool {
        matches!(
            self,
            Self::ProductField(_)
                | Self::TupleElement(_)
                | Self::ElementFromStart(_)
                | Self::ActiveUnionPayloadField { .. }
                | Self::NullableValue
        )
    }

    pub(super) fn is_valid_for(self, unit: BoundUnitId) -> bool {
        match self {
            Self::Element(selector) | Self::AddressElement(selector) => selector.unit() == unit,
            Self::AddressRange { start, end } => start.unit() == unit && end.unit() == unit,
            Self::SliceRange { start, end } => {
                optional_expression_is_valid_for(start, unit) && optional_expression_is_valid_for(end, unit)
            }
            Self::ProductField(_)
            | Self::TupleElement(_)
            | Self::ElementFromStart(_)
            | Self::ElementFromEnd(_)
            | Self::ElementFromInput(_)
            | Self::AnyElement
            | Self::AddressTarget
            | Self::ActiveUnionPayloadField { .. }
            | Self::NullableValue
            | Self::OwnedTarget
            | Self::UninitPayload => true,
        }
    }
}

impl From<crate::PatternProjection> for StorageProjection {
    fn from(projection: crate::PatternProjection) -> Self {
        use crate::PatternProjection;

        match projection {
            PatternProjection::ProductField(field) => Self::ProductField(field),
            PatternProjection::TupleElement(ordinal) => Self::TupleElement(ordinal),
            PatternProjection::ActiveUnionPayloadField { variant, field } => {
                Self::ActiveUnionPayloadField { variant, field }
            }
            PatternProjection::ElementFromStart(ordinal) => Self::ElementFromStart(ordinal),
            PatternProjection::ElementFromEnd(ordinal) => Self::ElementFromEnd(ordinal),
            PatternProjection::NullableValue => Self::NullableValue,
            PatternProjection::OwnedTarget => Self::OwnedTarget,
        }
    }
}

fn optional_expression_is_valid_for(expression: Option<BoundExpressionId>, unit: BoundUnitId) -> bool {
    match expression {
        Some(expression) => expression.unit() == unit,
        None => true,
    }
}

/// One evaluated occurrence of a storage access path.
///
/// Access records are not structural interning keys. Repeated evaluation of an identical path
/// creates distinct [`StorageAccessId`] values because selector values can change between
/// occurrences.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct StorageAccess {
    root: StorageAccessRoot,
    projections: Arc<[StorageProjection]>,
    reached_type: TypeId,
    source: BoundSourceAnchor,
    is_recovered: bool,
}

impl StorageAccess {
    /// Creates one evaluated storage access occurrence.
    pub fn new(
        root: StorageAccessRoot,
        projections: impl IntoIterator<Item = StorageProjection>,
        reached_type: TypeId,
        source: BoundSourceAnchor,
        is_recovered: bool,
    ) -> Self {
        Self {
            root,
            projections: shared_slice(projections),
            reached_type,
            source,
            is_recovered,
        }
    }

    /// Returns the evaluated root of this access occurrence.
    pub const fn root(&self) -> StorageAccessRoot {
        self.root
    }

    /// Returns the ordered checked projection path.
    pub fn projections(&self) -> &[StorageProjection] {
        &self.projections
    }

    /// Returns the type reached after every projection.
    pub const fn reached_type(&self) -> TypeId {
        self.reached_type
    }

    /// Returns the source construct that evaluated this access.
    pub const fn source(&self) -> BoundSourceAnchor {
        self.source
    }

    /// Returns whether checking recovered this access after an earlier error.
    pub const fn is_recovered(&self) -> bool {
        self.is_recovered
    }

    pub(super) fn is_valid_for(&self, unit: BoundUnitId) -> bool {
        self.root.is_valid_for(unit) && self.projections.iter().all(|projection| projection.is_valid_for(unit))
    }
}

/// A checker-proven relationship between two evaluated storage accesses.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum StorageRelationship {
    /// Both accesses are proven to reach the same storage or substorage.
    Identical,
    /// The accesses are proven not to overlap.
    Disjoint,
    /// The accesses can overlap because disjointness was not proven.
    PotentiallyOverlapping,
    /// Recovery prevented a meaningful relationship proof.
    Error,
}

impl BoundUnitId {
    /// Returns a storage identity only when it belongs to this unit.
    pub fn checked_storage_identity(self, id: StorageIdentityId) -> Option<StorageIdentityId> {
        (id.unit() == self).then_some(id)
    }

    /// Returns a storage-access occurrence only when it belongs to this unit.
    pub fn checked_storage_access(self, id: StorageAccessId) -> Option<StorageAccessId> {
        (id.unit() == self).then_some(id)
    }

    /// Returns a storage alternative only when it belongs to this unit.
    pub fn checked_storage_alternative(self, id: StorageAlternativeId) -> Option<StorageAlternativeId> {
        (id.unit() == self).then_some(id)
    }

    /// Returns a borrow capability only when it belongs to this unit.
    pub fn checked_borrow_capability(self, id: BorrowCapabilityId) -> Option<BorrowCapabilityId> {
        (id.unit() == self).then_some(id)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        StorageAccess, StorageAccessId, StorageAccessRoot, StorageAlternativeId, StorageIdentity, StorageIdentityId,
        StorageProjection, StorageRelationship,
    };
    use crate::test_support::{error_type, source_anchor};
    use crate::{BoundExpressionId, BoundUnitId};

    #[test]
    fn pattern_projections_preserve_their_storage_component_identity() {
        use crate::PatternProjection;

        use bray_symbols::{
            StructFieldSymbolId, SymbolId, SymbolOrdinal, UnionPayloadFieldSymbolId, UnionVariantSymbolId,
        };

        let field = StructFieldSymbolId::from_symbol_id(SymbolId::new(3));
        let payload = UnionPayloadFieldSymbolId::from_symbol_id(SymbolId::new(4));
        let variant = UnionVariantSymbolId::from_symbol_id(SymbolId::new(5));
        let ordinal = SymbolOrdinal::new(u32::MAX);

        for (pattern, storage) in [
            (PatternProjection::ProductField(field), StorageProjection::ProductField(field)),
            (
                PatternProjection::TupleElement(ordinal),
                StorageProjection::TupleElement(ordinal),
            ),
            (
                PatternProjection::ElementFromStart(ordinal),
                StorageProjection::ElementFromStart(ordinal),
            ),
            (
                PatternProjection::ElementFromEnd(ordinal),
                StorageProjection::ElementFromEnd(ordinal),
            ),
            (
                PatternProjection::ActiveUnionPayloadField { variant, field: payload },
                StorageProjection::ActiveUnionPayloadField { variant, field: payload },
            ),
            (PatternProjection::NullableValue, StorageProjection::NullableValue),
            (PatternProjection::OwnedTarget, StorageProjection::OwnedTarget),
        ] {
            assert_eq!(StorageProjection::from(pattern), storage);
        }
    }

    #[test]
    fn storage_identity_is_distinct_from_provenance_and_access_occurrences() {
        let unit = BoundUnitId::new(4);
        let expression = BoundExpressionId::from_slot(unit, 2);
        let identity = StorageIdentityId::from_slot(unit, 2);

        let first_access = StorageAccessId::from_slot(unit, 2);
        let second_access = StorageAccessId::from_slot(unit, 3);

        assert!(StorageIdentity::Temporary(expression).is_valid_for(unit));
        assert_ne!(first_access, second_access);
        assert_eq!(identity.unit(), expression.unit());
    }

    #[test]
    fn storage_access_retains_dynamic_selector_occurrence() {
        let unit = BoundUnitId::new(1);
        let selector = BoundExpressionId::from_slot(unit, 8);
        let root = StorageAccessRoot::Storage(StorageIdentityId::from_slot(unit, 0));

        let ty = error_type();
        let source = source_anchor();

        let access = StorageAccess::new(root, [StorageProjection::Element(selector)], ty, source, false);

        assert_eq!(access.root(), root);

        assert_eq!(access.projections(), &[StorageProjection::Element(selector)]);

        assert_eq!(access.reached_type(), ty);
        assert_eq!(access.source(), source);

        assert!(!access.is_recovered());
        assert!(access.is_valid_for(unit));
        assert!(!access.is_valid_for(BoundUnitId::new(2)));
    }

    #[test]
    fn relationship_requires_an_explicit_conservative_outcome() {
        let outcomes = [
            StorageRelationship::Identical,
            StorageRelationship::Disjoint,
            StorageRelationship::PotentiallyOverlapping,
            StorageRelationship::Error,
        ];

        assert_eq!(outcomes.len(), 4);

        assert_ne!(StorageRelationship::Disjoint, StorageRelationship::PotentiallyOverlapping);
    }

    #[test]
    fn checked_accessors_reject_foreign_unit_ids() {
        let unit = BoundUnitId::new(12);
        let local = StorageAccessId::from_slot(unit, 0);
        let foreign = StorageAccessId::from_slot(BoundUnitId::new(13), 0);
        let alternative = StorageAlternativeId::from_slot(unit, 0);

        assert_eq!(unit.checked_storage_access(local), Some(local));
        assert_eq!(unit.checked_storage_access(foreign), None);

        assert_eq!(unit.checked_storage_alternative(alternative), Some(alternative));
    }
}
