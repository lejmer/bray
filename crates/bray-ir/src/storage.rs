use std::borrow::Cow;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use bray_base::shared_slice;
use bray_bound_tree::StorageAccessId;
use bray_symbols::{StaticReferenceSelection, TypeId, UnionPayloadFieldSymbolId, UnionVariantSymbolId};

use crate::{MirFieldReference, MirOperand, MirSourceAnchor, MirStorageId};

/// Semantic role of one MIR storage allocation.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum MirStorageKind {
    /// Caller-supplied parameter storage at its semantic ABI position.
    Parameter(u32),
    /// Caller-owned argument storage borrowed by a runtime-default provider.
    BorrowedParameter(u32),
    /// Source-correlated local storage.
    Local,
    /// Compiler-created temporary storage.
    Temporary,
    /// Temporary used only within cancellation broadcast, never retained by the frame.
    BroadcastLocal,
    /// Completed result retained in a protected frame until transfer or cleanup.
    FrameCompletion,
    /// Storage for the unit's returned value.
    Return,
    /// Inactive protected-frame storage that may still be moved.
    InactiveFrame,
    /// Stable storage of the currently executing protected frame.
    CurrentFrame,
    /// Stable storage owned by the currently executing task.
    CurrentTask,
    /// Stable storage owned by one child task control record.
    ChildTask,
    /// One open or closed Bray-owned static instance selected by checked semantics.
    Static(StaticReferenceSelection),
    /// One provider-owned native static address selected by checked semantics.
    NativeStatic(StaticReferenceSelection),
}

impl MirStorageKind {
    /// Returns the reference to a static.
    pub const fn static_reference(&self) -> Option<&StaticReferenceSelection> {
        match self {
            Self::Static(selection) | Self::NativeStatic(selection) => Some(selection),
            _ => None,
        }
    }
}

/// One typed storage allocation owned by a MIR unit.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct MirStorage {
    source: MirSourceAnchor,
    kind: MirStorageKind,
    ty: TypeId,
    addresses: Option<MirPlace>,
}

impl MirStorage {
    pub(crate) const fn new(
        source: MirSourceAnchor,
        kind: MirStorageKind,
        ty: TypeId,
        addresses: Option<MirPlace>,
    ) -> Self {
        Self { source, kind, ty, addresses }
    }

    /// Returns the source construct associated with this storage.
    pub const fn source(&self) -> &MirSourceAnchor {
        &self.source
    }

    /// Returns the storage's semantic role.
    pub const fn kind(&self) -> &MirStorageKind {
        &self.kind
    }

    /// Returns the storage's checked type.
    pub const fn ty(&self) -> TypeId {
        self.ty
    }

    /// Returns the place that this pointer storage addresses, when lowering made the pointer to reach a place. A move
    /// through the pointer is a move of that place. An `OwnedTarget` projection in it marks the target of an owned
    /// indirection, which the pointer reaches through the storage policy's borrow.
    pub const fn addresses(&self) -> Option<&MirPlace> {
        self.addresses.as_ref()
    }

    pub(crate) fn forget_address(&mut self) {
        self.addresses = None;
    }
}

/// Returns the place a place names, following each pointer that lowering made to reach a place. `addressed` returns the
/// place that such a pointer storage addresses.
pub fn named_place<'place>(
    addressed: impl Fn(MirStorageId) -> Option<&'place MirPlace>,
    storage: MirStorageId,
    projections: &'place [MirProjection],
) -> (MirStorageId, Cow<'place, [MirProjection]>) {
    let mut place = (storage, Cow::Borrowed(projections));

    while let Some(target) = place
        .1
        .first()
        .filter(|projection| projection.kind() == &MirProjectionKind::Dereference)
        .and_then(|_| addressed(place.0))
    {
        let projections = target.projections().iter().chain(&place.1[1..]).cloned().collect();

        place = (target.storage(), Cow::Owned(projections));
    }

    place
}

/// One typed projection from a storage place.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum MirProjectionKind {
    /// Dereference a pointer or reference.
    Dereference,
    /// Select a declared field or payload field.
    Field(MirFieldReference),
    /// Select a tuple element by ordinal.
    TupleField(u32),
    /// Select a fixed element counted from the start.
    ElementFromStart(u32),
    /// Select a fixed element counted from the end.
    ElementFromEnd(u32),
    /// Select an element using a checked index value.
    Index(MirOperand),
    /// Select a range using optional checked bounds.
    Slice {
        /// Inclusive lower bound.
        start: Option<MirOperand>,
        /// Exclusive upper bound.
        end: Option<MirOperand>,
    },
    /// Select the payload of a checked union variant.
    Variant(UnionVariantSymbolId),
    /// Select a field from the checked active union payload.
    ActiveUnionPayloadField {
        /// The variant proven active for this projection.
        variant: UnionVariantSymbolId,
        /// The selected payload field.
        field: UnionPayloadFieldSymbolId,
    },
    /// Select a represented member from the checked active union payload without a visible field name.
    ActiveUnionPayloadElement {
        /// The variant proven active for this projection.
        variant: UnionVariantSymbolId,
        /// The member's position in the complete represented payload.
        ordinal: bray_symbols::SymbolOrdinal,
    },
    /// Select the present contents of nullable storage.
    NullableValue,
    /// Select the storage-policy value represented by owned indirection.
    OwnedStorage,
    /// Select the target of owned indirection. Reaching the target at run time takes the storage policy's borrow, so only
    /// the place that a pointer storage addresses names it, and the borrow of the target of a box of a trait view.
    OwnedTarget,
}

impl MirProjectionKind {
    /// Returns the pattern a value must match for the projection to reach a part of it: the active variant of a union
    /// payload member, or the presence of a nullable value.
    pub const fn required_pattern(&self) -> Option<crate::MirPatternPredicate> {
        match self {
            Self::ActiveUnionPayloadField { variant, .. } | Self::ActiveUnionPayloadElement { variant, .. } => {
                Some(crate::MirPatternPredicate::ActiveUnionVariant(*variant))
            }
            Self::NullableValue => Some(crate::MirPatternPredicate::NullablePresent),
            Self::Dereference
            | Self::Field(_)
            | Self::TupleField(_)
            | Self::ElementFromStart(_)
            | Self::ElementFromEnd(_)
            | Self::Index(_)
            | Self::Slice { .. }
            | Self::Variant(_)
            | Self::OwnedStorage
            | Self::OwnedTarget => None,
        }
    }
}

/// One projection step with its checked input and result types.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct MirProjection {
    kind: MirProjectionKind,
    source_type: TypeId,
    result_type: TypeId,
}

impl MirProjection {
    /// Creates a typed projection step.
    pub const fn new(kind: MirProjectionKind, source_type: TypeId, result_type: TypeId) -> Self {
        Self { kind, source_type, result_type }
    }

    /// Returns the projection operation.
    pub const fn kind(&self) -> &MirProjectionKind {
        &self.kind
    }

    /// Returns the checked type before this projection.
    pub const fn source_type(&self) -> TypeId {
        self.source_type
    }

    /// Returns the checked type after this projection.
    pub const fn result_type(&self) -> TypeId {
        self.result_type
    }
}

/// A typed addressable storage location and its projections.
#[derive(Clone, Debug)]
pub struct MirPlace {
    storage: MirStorageId,
    projections: Arc<[MirProjection]>,
    ty: TypeId,
    /// The planned access that the program reaches the place with. It says where the place comes from and not which
    /// place it is, so equal places can come from different accesses.
    access: Option<StorageAccessId>,
}

impl PartialEq for MirPlace {
    fn eq(&self, other: &Self) -> bool {
        (self.storage, &self.projections, self.ty) == (other.storage, &other.projections, other.ty)
    }
}

impl Eq for MirPlace {}

impl Hash for MirPlace {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (self.storage, &self.projections, self.ty).hash(state);
    }
}

impl MirPlace {
    pub(crate) fn remap_local_ids(&mut self, mappings: &impl crate::unit::local_id_remap::MirLocalIdMapping) {
        let replacement = mappings.storage_place(self.storage);

        self.storage = replacement.map_or_else(|| mappings.storage(self.storage), MirPlace::storage);

        self.ty = mappings.ty(self.ty);

        for projection in Arc::make_mut(&mut self.projections) {
            projection.source_type = mappings.ty(projection.source_type);
            projection.result_type = mappings.ty(projection.result_type);

            match &mut projection.kind {
                MirProjectionKind::Index(operand) => operand.remap_local_ids(mappings),
                MirProjectionKind::Slice { start, end } => {
                    for operand in start.iter_mut().chain(end) {
                        operand.remap_local_ids(mappings);
                    }
                }
                MirProjectionKind::Dereference
                | MirProjectionKind::Field(_)
                | MirProjectionKind::TupleField(_)
                | MirProjectionKind::ElementFromStart(_)
                | MirProjectionKind::ElementFromEnd(_)
                | MirProjectionKind::Variant(_)
                | MirProjectionKind::ActiveUnionPayloadField { .. }
                | MirProjectionKind::ActiveUnionPayloadElement { .. }
                | MirProjectionKind::NullableValue
                | MirProjectionKind::OwnedStorage
                | MirProjectionKind::OwnedTarget => {}
            }
        }

        if let Some(replacement) = replacement {
            // A specialized receiver tail can use a concrete type while its caller
            // retains the equivalent symbolic type. Continue from the caller's path.
            match Arc::make_mut(&mut self.projections).first_mut() {
                Some(projection) => projection.source_type = replacement.ty(),
                None => self.ty = replacement.ty(),
            }

            // Each instruction owns its complete path into the caller's shared record.
            self.projections = replacement
                .projections()
                .iter()
                .cloned()
                .chain(self.projections.iter().cloned())
                .collect();
        }
    }

    /// Creates a place from its root storage, source-order projections, and resulting type.
    pub fn new(storage: MirStorageId, projections: impl IntoIterator<Item = MirProjection>, ty: TypeId) -> Self {
        Self {
            storage,
            projections: shared_slice(projections),
            ty,
            access: None,
        }
    }

    /// Records the planned access that the program reaches the place with.
    #[must_use]
    pub const fn with_access(mut self, access: Option<StorageAccessId>) -> Self {
        self.access = access;

        self
    }

    /// Returns the owned indirection whose whole target this place is.
    pub fn target_owner(&self) -> Option<Self> {
        let (target, owner) = self.projections.split_last()?;

        matches!(target.kind, MirProjectionKind::OwnedTarget)
            .then(|| Self::new(self.storage, owner.iter().cloned(), target.source_type))
    }

    /// Returns the place of the borrow or pointer through which this place is reached, for a place that ends with it.
    pub fn dereferenced(&self) -> Option<Self> {
        let (target, borrow) = self.projections.split_last()?;

        matches!(target.kind, MirProjectionKind::Dereference)
            .then(|| Self::new(self.storage, borrow.iter().cloned(), target.source_type))
    }

    /// Returns a new place extending this checked path by one typed projection.
    pub fn project(&self, kind: MirProjectionKind, ty: TypeId) -> Self {
        // A projected place owns its path independently of the retained parent place.
        let projections = self.projections.iter().cloned().chain([MirProjection::new(kind, self.ty, ty)]);

        Self::new(self.storage, projections, ty).with_access(self.access)
    }

    /// Returns the root storage allocation.
    pub const fn storage(&self) -> MirStorageId {
        self.storage
    }

    /// Returns projections in evaluation order.
    pub fn projections(&self) -> &[MirProjection] {
        &self.projections
    }

    /// Returns the checked type after applying every projection.
    pub const fn ty(&self) -> TypeId {
        self.ty
    }

    /// Returns the planned access that the program reaches the place with, or that the place extends. `None` when
    /// lowering made the place for itself.
    pub const fn access(&self) -> Option<StorageAccessId> {
        self.access
    }
}

#[cfg(test)]
mod tests {
    use super::{MirPlace, MirProjectionKind};
    use crate::{MirStorageId, MirUnitId};
    use bray_symbols::{SemanticValueStore, TypeData};

    #[test]
    fn extending_a_place_preserves_the_parent_and_each_projection_type() {
        let values = SemanticValueStore::try_new().expect("fixture semantic value store must be valid");

        let leaf = values.intern_type(TypeData::tuple([])).expect("fixture type must be interned");

        let inner = values
            .intern_type(TypeData::tuple([leaf]))
            .expect("fixture type must be interned");

        let outer = values
            .intern_type(TypeData::tuple([inner]))
            .expect("fixture type must be interned");

        let storage = MirStorageId::from_slot(MirUnitId::new(4), 2);

        let parent = MirPlace::new(storage, [], outer).project(MirProjectionKind::TupleField(0), inner);

        let child = parent.project(MirProjectionKind::TupleField(0), leaf);

        assert_eq!(parent.ty(), inner);
        assert_eq!(parent.projections().len(), 1);
        assert_eq!(child.storage(), storage);
        assert_eq!(child.ty(), leaf);
        assert_eq!(child.projections().len(), 2);
        assert_eq!(child.projections()[0], parent.projections()[0]);
        assert_eq!(child.projections()[1].source_type(), inner);
        assert_eq!(child.projections()[1].result_type(), leaf);
    }
}
