use bray_symbols::{BorrowKind, CallableInstanceData, CallableSymbolId, TypeId};

use super::StoragePlan;
use crate::{RawPlaceAccess, StorageAccessId, StorageAccessPlan, StorageAccessPurpose, StorageProjection};

impl StoragePlan {
    /// Returns the built-in declaration, and its callable type, whose contract an access of a raw place of `pointee`
    /// meets.
    pub fn raw_place(&self, pointee: TypeId, access: RawPlaceAccess) -> Option<(CallableInstanceData, TypeId)> {
        self.raw_places.get(&(pointee, access)).copied()
    }

    /// Returns the built-in declarations whose contracts one evaluated access meets for the raw places in its path.
    pub fn raw_place_declarations(&self, id: StorageAccessId) -> impl Iterator<Item = CallableSymbolId> {
        self.access(id)
            .into_iter()
            .flat_map(|access| access.projections())
            .filter(|projection| projection.is_raw_place())
            .map(move |projection| {
                let is_range = matches!(projection, StorageProjection::AddressRange { .. });
                let access = self.raw_place_access(id, is_range);

                self.raw_places
                    .iter()
                    .find(|((_, planned), _)| *planned == access)
                    .map(|(_, (callable, _))| callable.definition().callable_symbol())
                    .unwrap_or_else(|| panic!("storage planning selects a declaration for each raw access: {access:?}"))
            })
    }

    /// Returns how the body uses the raw place, or the range of them, that an access reaches. A borrow of the place, as
    /// in `&p.*`, plans its own access through the borrow, which names the place's access. A use that changes the place
    /// decides over one that only reads it, and an assignment that also reads the place, as `p.* += 1` does, needs what
    /// both need. A range is always borrowed.
    pub fn raw_place_access(&self, id: StorageAccessId, is_range: bool) -> RawPlaceAccess {
        let uses = |access: &StorageAccessPlan| {
            access.access() == id
                || self
                    .borrow_for_plan(*access)
                    .and_then(|borrow| self.borrow_capability(borrow))
                    .is_some_and(|borrow| borrow.access() == id)
        };

        let purposes = self
            .access_plans()
            .iter()
            .filter(|access| uses(access))
            .map(|access| self.effective_purpose(*access))
            .collect::<Vec<_>>();

        let observed = purposes
            .iter()
            .any(|purpose| purpose.transfers_value() || *purpose == StorageAccessPurpose::Read);

        let access = purposes
            .into_iter()
            .map(|purpose| match purpose {
                StorageAccessPurpose::Borrow(kind) => RawPlaceAccess::Borrow(kind),
                StorageAccessPurpose::Assignment | StorageAccessPurpose::Write | StorageAccessPurpose::Initialize => {
                    RawPlaceAccess::Assign
                }
                _ => RawPlaceAccess::Read,
            })
            .max_by_key(|access| match access {
                RawPlaceAccess::Read => 0,
                RawPlaceAccess::Borrow(BorrowKind::Shared) => 1,
                RawPlaceAccess::Assign | RawPlaceAccess::Update => 2,
                RawPlaceAccess::Borrow(BorrowKind::Mutable) => 3,
                RawPlaceAccess::BorrowRange(_) => unreachable!("a single raw place has no range"),
            })
            .unwrap_or(RawPlaceAccess::Read);

        match access {
            RawPlaceAccess::Borrow(kind) if is_range => RawPlaceAccess::BorrowRange(kind),
            RawPlaceAccess::Assign if is_range => RawPlaceAccess::BorrowRange(BorrowKind::Mutable),
            _ if is_range => RawPlaceAccess::BorrowRange(BorrowKind::Shared),
            RawPlaceAccess::Assign if observed => RawPlaceAccess::Update,
            access => access,
        }
    }
}
