use crate::{StorageContents, StorageTarget as Target, StorageValueBinding};
use std::collections::BTreeMap;

pub fn merge_storage_contents(
    target: &mut BTreeMap<Target, StorageContents>,
    incoming: &BTreeMap<Target, StorageContents>,
) -> bool {
    let mut changed = false;

    for (key, contents) in target.iter_mut() {
        match incoming.get(key) {
            Some(incoming) => changed |= contents.merge(incoming, key),
            None => {
                changed |= contents.clear_initialization();
            }
        }
    }

    for (key, contents) in incoming {
        if !target.contains_key(key) {
            // Joined contents retain possible obligations, but no one-sided initialization proof.
            let mut contents = contents.clone();

            contents.clear_initialization();
            target.insert(key.clone(), contents);
            changed = true;
        }
    }

    changed
}

pub fn merge_storage_bindings(
    target: &mut BTreeMap<Target, StorageValueBinding>,
    incoming: &BTreeMap<Target, StorageValueBinding>,
    known_target_absent: impl Fn(&Target) -> bool,
    known_incoming_absent: impl Fn(&Target) -> bool,
    path: Option<u32>,
) -> bool {
    let physical_absence = |values: &BTreeMap<Target, StorageValueBinding>| {
        values
            .iter()
            .filter_map(|(slot, value)| value.is_no_payload().then(|| slot.storage_path()).flatten().cloned())
            .collect::<Vec<_>>()
    };

    let target_no_payload = physical_absence(target);
    let incoming_no_payload = physical_absence(incoming);

    let physically_absent = |slot: &Target, physical: &[crate::StoragePath]| {
        slot.storage_path()
            .is_some_and(|slot| physical.iter().any(|parent| parent.contains_storage(slot)))
    };

    let target_absent = |slot: &Target| known_target_absent(slot) || physically_absent(slot, &target_no_payload);
    let incoming_absent = |slot: &Target| known_incoming_absent(slot) || physically_absent(slot, &incoming_no_payload);
    let mut changed = false;

    for (slot, value) in target.iter_mut() {
        match incoming.get(slot) {
            Some(other) if *value == *other => {}
            Some(other) if target_absent(slot) => {
                *value = other.clone();
                changed = true;
            }
            Some(_) if incoming_absent(slot) => {}
            Some(other) => {
                let previous = value.clone();

                value.join(other, path);
                changed |= *value != previous;
            }
            None if !incoming_absent(slot) => {
                let previous = value.clone();

                *value = join_unrecorded(std::mem::take(value));
                changed |= *value != previous;
            }
            None => {}
        }
    }

    for (slot, value) in incoming {
        if !target.contains_key(slot) {
            let value = if target_absent(slot) {
                value.clone()
            } else {
                join_unrecorded(value.clone())
            };

            target.insert(slot.clone(), value);
            changed = true;
        }
    }

    changed
}

/// Joins a binding with a present alternative that recorded no binding for the slot. An inactive
/// payload contributes nothing, so the join is the other alternative's unrecorded binding.
fn join_unrecorded(mut value: StorageValueBinding) -> StorageValueBinding {
    if value.is_no_payload() {
        return StorageValueBinding::default();
    }

    value.lose_information();

    value
}

#[cfg(test)]
mod tests {
    use super::merge_storage_bindings;
    use crate::{BoundUnitId, StorageIdentityId, StoragePath, StorageProjection, StorageTarget, StorageValueBinding};
    use std::collections::BTreeMap;

    #[test]
    fn an_inactive_payload_adds_no_unknown_dependencies_to_a_present_alternative() {
        let owner = StorageTarget::storage(StoragePath::root(StorageIdentityId::from_slot(BoundUnitId::new(1), 0)));
        let payload = owner.project(&[StorageProjection::NullableValue]);
        let absent = BTreeMap::from([(payload.clone(), StorageValueBinding::no_payload())]);

        // The present alternative recorded no binding for its payload slot.
        for (mut target, incoming) in [(absent.clone(), BTreeMap::new()), (BTreeMap::new(), absent)] {
            merge_storage_bindings(&mut target, &incoming, |_| false, |_| false, None);

            let joined = &target[&payload];

            assert!(!joined.is_no_payload());
            assert!(!joined.unknown_dependencies(), "{joined:?}");
            assert_eq!(*joined, StorageValueBinding::default());
        }
    }
}
