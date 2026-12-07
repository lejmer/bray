use std::sync::{Arc, OnceLock, RwLock};

use super::super::{
    CallableInstanceData, CallableInstanceId, ConstantTermData, ConstantTermId, ConstantValueData, ConstantValueId,
    DependencyContractTemplateData, DependencyContractTemplateId, GenericSubstitutionData, GenericSubstitutionId,
    ImplementationInstanceData, ImplementationInstanceId, SemanticValueStoreError, SemanticValueStoreId,
    TraitApplicationData, TraitApplicationId, TypeData, TypeId,
    id::{InternedValueId, SemanticValueId},
};

/// The first segment's slot count. Each later segment doubles it.
const FIRST_SEGMENT: usize = 64;

/// Enough doubling segments to address every `u32` slot.
const SEGMENTS: usize = 27;

/// One interned value with the store that issued its ID.
struct Entry<T> {
    store: SemanticValueStoreId,
    value: Arc<T>,
}

/// Interned values by slot.
///
/// Each slot is written once before its ID is published, and segments are never
/// moved or freed, so readers need no lock and no hash lookup.
struct Values<T> {
    segments: [Segment<T>; SEGMENTS],
}

/// A lazily allocated run of write-once slots.
type Segment<T> = OnceLock<Box<[OnceLock<Entry<T>>]>>;

impl<T> Values<T> {
    fn new() -> Self {
        Self { segments: std::array::from_fn(|_| OnceLock::new()) }
    }

    fn position(slot: u32) -> (usize, usize) {
        let index = slot as usize / FIRST_SEGMENT + 1;
        let segment = index.ilog2() as usize;

        (segment, slot as usize - FIRST_SEGMENT * ((1 << segment) - 1))
    }

    fn get(&self, slot: u32) -> Option<&Entry<T>> {
        let (segment, offset) = Self::position(slot);

        self.segments[segment].get()?[offset].get()
    }

    fn set(&self, slot: u32, entry: Entry<T>) {
        let (segment, offset) = Self::position(slot);

        let segment =
            self.segments[segment].get_or_init(|| (0..FIRST_SEGMENT << segment).map(|_| OnceLock::new()).collect());

        assert!(segment[offset].set(entry).is_ok(), "semantic value slot {slot} is written once");
    }
}

/// The structural index and the next unused slot.
struct Index {
    ids: hashbrown::HashTable<SemanticValueId>,
    next_slot: u32,
}

pub(super) struct InternTable<T, I> {
    values: Values<T>,
    index: RwLock<Index>,
    marker: std::marker::PhantomData<fn() -> I>,
}

impl<T, I> InternTable<T, I>
where
    T: Eq + std::hash::Hash,
    I: InternedValueId,
{
    pub(super) fn new() -> Self {
        Self {
            values: Values::new(),
            index: RwLock::new(Index { ids: hashbrown::HashTable::new(), next_slot: 0 }),
            marker: std::marker::PhantomData,
        }
    }

    /// Copies the values and index published so far for an independent fork.
    pub(super) fn fork(&self) -> Self {
        let index = self.index();
        let values = Values::new();

        for slot in 0..index.next_slot {
            let entry = self.values.get(slot).expect("published semantic value slots are written");

            values.set(
                slot,
                Entry {
                    store: entry.store,
                    value: Arc::clone(&entry.value),
                },
            );
        }

        Self {
            values,
            index: RwLock::new(Index { ids: index.ids.clone(), next_slot: index.next_slot }),
            marker: std::marker::PhantomData,
        }
    }

    pub(super) fn intern(&self, store: SemanticValueStoreId, data: T) -> Result<I, SemanticValueStoreError> {
        let digest = SemanticValueId::digest(&data);

        // Most requests intern an existing value, which needs only shared access.
        if let Some(id) = self.find(&self.index(), digest, &data) {
            return Ok(I::from_value_id(id));
        }

        let mut index = self.index.write().unwrap_or_else(|poisoned| poisoned.into_inner());

        if let Some(id) = self.find(&index, digest, &data) {
            return Ok(I::from_value_id(id));
        }

        let slot = index.next_slot;

        index.next_slot = slot
            .checked_add(1)
            .ok_or(SemanticValueStoreError::CapacityExhausted { kind: I::KIND })?;

        let id = SemanticValueId::new(digest, store, slot);

        // The value is in place before its ID can be found or returned.
        self.values.set(slot, Entry { store, value: Arc::new(data) });
        index.ids.insert_unique(digest, id, |id| id.content_digest());

        Ok(I::from_value_id(id))
    }

    pub(super) fn get(&self, store: SemanticValueStoreId, id: I) -> &T {
        self.shared(store, id)
    }

    pub(super) fn shared(&self, store: SemanticValueStoreId, id: I) -> &Arc<T> {
        let id = id.value_id();

        match self.values.get(id.slot()) {
            Some(entry) if entry.store == id.store() => &entry.value,
            _ => panic!("semantic {:?} ID {id:?} is absent from store {store:?}", I::KIND),
        }
    }

    fn find(&self, index: &Index, digest: u64, data: &T) -> Option<SemanticValueId> {
        index
            .ids
            .find(digest, |id| {
                let entry = self.values.get(id.slot()).expect("indexed semantic value slots are written");

                *entry.value == *data
            })
            .copied()
    }

    fn index(&self) -> std::sync::RwLockReadGuard<'_, Index> {
        self.index.read().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

pub(super) struct SemanticTables {
    pub(super) types: InternTable<TypeData, TypeId>,
    pub(super) statics: InternTable<crate::StaticReferenceSelection, crate::StaticReferenceId>,
    pub(super) constant_values: InternTable<ConstantValueData, ConstantValueId>,
    pub(super) constant_terms: InternTable<ConstantTermData, ConstantTermId>,
    pub(super) substitutions: InternTable<GenericSubstitutionData, GenericSubstitutionId>,
    pub(super) trait_applications: InternTable<TraitApplicationData, TraitApplicationId>,
    pub(super) callable_instances: InternTable<CallableInstanceData, CallableInstanceId>,
    pub(super) implementation_instances: InternTable<ImplementationInstanceData, ImplementationInstanceId>,
    pub(super) dependency_contracts: InternTable<DependencyContractTemplateData, DependencyContractTemplateId>,
}

impl SemanticTables {
    pub(super) fn new() -> Self {
        Self {
            types: InternTable::new(),
            statics: InternTable::new(),
            constant_values: InternTable::new(),
            constant_terms: InternTable::new(),
            substitutions: InternTable::new(),
            trait_applications: InternTable::new(),
            callable_instances: InternTable::new(),
            implementation_instances: InternTable::new(),
            dependency_contracts: InternTable::new(),
        }
    }

    /// Copies every table for an independent fork that keeps inherited IDs valid.
    pub(super) fn fork(&self) -> Self {
        Self {
            types: self.types.fork(),
            statics: self.statics.fork(),
            constant_values: self.constant_values.fork(),
            constant_terms: self.constant_terms.fork(),
            substitutions: self.substitutions.fork(),
            trait_applications: self.trait_applications.fork(),
            callable_instances: self.callable_instances.fork(),
            implementation_instances: self.implementation_instances.fork(),
            dependency_contracts: self.dependency_contracts.fork(),
        }
    }
}
