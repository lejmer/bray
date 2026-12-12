use bray_symbols::TypeId;

use crate::{
    MirAggregate, MirAggregateKind, MirBlockId, MirImmediateValue, MirOperand, MirOperationId, MirOperationKind,
    MirPlace, MirProjection, MirProjectionKind, MirSourceAnchor, MirStorageId, MirStoreKind, MirUnitBuilder,
};

use super::super::MirCapacityError;
use super::plan::{MirDropFlag, MirDropFlagStep};

/// How a place meets the place a drop flag follows.
pub(super) enum FlagMatch {
    /// The place contains the flagged place, so an effect on it reaches every flag entry that `entries` selects.
    Covers {
        /// The selected flag entries.
        entries: MirPlace,
        /// The array types of the flag below the selected entries, outermost first.
        below: Vec<TypeId>,
    },
    /// The place lies inside the flagged place, whose flag entry `entry` selects.
    Inside {
        /// The selected flag entry.
        entry: MirPlace,
    },
}

/// Returns the type of a flag's storage: its array of entries for the outermost elements, or one entry.
pub(super) fn flag_type(flag: &MirDropFlag, entry: TypeId) -> TypeId {
    element_flags(flag.steps()).next().unwrap_or(entry)
}

/// Matches a place against the steps of a flag, whose storage is `storage`. Each element step takes the element that
/// the place's projection at that step selects, so the flag entries follow the elements the place names.
pub(super) fn match_flag(
    flag: &MirDropFlag,
    storage: MirStorageId,
    entry: TypeId,
    place: (MirStorageId, &[MirProjection]),
) -> Option<FlagMatch> {
    let (owner, projections) = place;

    if owner != flag.storage() {
        return None;
    }

    let steps = flag.steps();
    let mut selected = Vec::new();
    let mut ty = flag_type(flag, entry);

    for (position, (step, projection)) in steps.iter().zip(projections).enumerate() {
        match step {
            MirDropFlagStep::Part(kind) => {
                if projection.kind() != kind {
                    return None;
                }
            }
            MirDropFlagStep::Element { flags } => {
                assert_eq!(*flags, ty, "the element steps of {flag:?} nest their flag arrays");

                if !matches!(
                    projection.kind(),
                    MirProjectionKind::Index(_)
                        | MirProjectionKind::ElementFromStart(_)
                        | MirProjectionKind::ElementFromEnd(_)
                ) {
                    return None;
                }

                let next = element_flags(&steps[position + 1..]).next().unwrap_or(entry);

                selected.push(MirProjection::new(projection.kind().clone(), ty, next));
                ty = next;
            }
        }
    }

    let entries = MirPlace::new(storage, selected, ty);

    Some(if projections.len() <= steps.len() {
        FlagMatch::Covers {
            entries,
            below: element_flags(&steps[projections.len()..]).collect(),
        }
    } else {
        FlagMatch::Inside { entry: entries }
    })
}

fn element_flags(steps: &[MirDropFlagStep]) -> impl Iterator<Item = TypeId> + '_ {
    steps.iter().filter_map(|step| match step {
        MirDropFlagStep::Part(_) => None,
        MirDropFlagStep::Element { flags } => Some(*flags),
    })
}

/// One store of drop flag entries.
#[derive(Clone)]
pub(super) struct FlagStore {
    pub(super) source: MirSourceAnchor,
    /// The entries the store sets or clears.
    pub(super) entries: MirPlace,
    /// The array types of the flag below the entries, outermost first.
    pub(super) below: Vec<TypeId>,
    pub(super) set: bool,
    pub(super) initialize: bool,
}

impl FlagStore {
    /// Pushes the store to the end of `block` and returns its operations: one aggregate for each array level below the
    /// entries, from the innermost, and then the store.
    pub(super) fn push(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        entry: TypeId,
    ) -> Result<Vec<MirOperationId>, MirCapacityError> {
        let mut operations = Vec::new();

        let mut value = MirOperand::Immediate {
            value: MirImmediateValue::Boolean(self.set),
            ty: entry,
        };

        for ty in self.below.iter().rev() {
            let aggregate = builder.push_operation(
                block,
                self.source.clone(),
                MirOperationKind::Aggregate(MirAggregate::new(MirAggregateKind::RepeatedArray, [value])),
                Some(*ty),
            )?;

            operations.push(aggregate.operation());
            value = MirOperand::Value(aggregate.result().expect("an aggregate publishes its value"));
        }

        let kind = MirOperationKind::Store {
            kind: if self.initialize {
                MirStoreKind::Initialize
            } else {
                MirStoreKind::Assign
            },
            destination: self.entries.clone(),
            value,
        };

        operations.push(builder.push_operation(block, self.source.clone(), kind, None)?.operation());

        Ok(operations)
    }
}
