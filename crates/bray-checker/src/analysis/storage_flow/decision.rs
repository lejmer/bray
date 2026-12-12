use bray_bound_tree::StorageOperationStatus;

pub(super) const fn more_conservative(
    current: StorageOperationStatus,
    incoming: StorageOperationStatus,
) -> StorageOperationStatus {
    if status_rank(incoming) > status_rank(current) {
        incoming
    } else {
        current
    }
}

const fn status_rank(status: StorageOperationStatus) -> u8 {
    match status {
        StorageOperationStatus::Unreachable => 0,
        StorageOperationStatus::Valid => 1,
        StorageOperationStatus::Recovered => 2,
        StorageOperationStatus::Uninitialized => 3,
        StorageOperationStatus::Moved => 4,
        StorageOperationStatus::InactiveUnionPayload => 5,
        StorageOperationStatus::InactiveProjection => 6,
        StorageOperationStatus::NotCopyable => 7,
        StorageOperationStatus::ConflictingBorrow => 8,
    }
}
