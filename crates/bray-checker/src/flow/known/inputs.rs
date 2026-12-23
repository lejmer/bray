use bray_ir::{MirOperand, MirPlace, MirStorageKind, MirUnit};

use crate::ExecutionCondition;
use crate::flow::obligations::BodyClauses;
use crate::flow::terms::{BodyTerms, TermsAt};
use crate::execution_guarantees::parts::{ELEMENTS, part_of, with_elements};

/// An input of a body, as the clauses of its declaration speak of it.
pub(in crate::flow) struct BodyInput {
    /// What it held when the declaration started.
    pub(in crate::flow) entry: ExecutionCondition,
    /// What it holds when the body starts. Only where the body is a postcondition can the declaration have changed it.
    pub(super) start: ExecutionCondition,
    /// Where the body keeps it, when a reference in it leads to something that can change until the body completes.
    /// What the body owns itself stays as it was, because a clause can't mention an input that the body changes.
    reference: Option<MirPlace>,
    /// What it held when the declaration started, where a postcondition names that through `old`.
    pub(super) old: Option<ExecutionCondition>,
}

impl BodyInput {
    /// Returns the inputs of a body, from a receiver on. A postcondition also gets the result, which comes last.
    pub(in crate::flow) fn of(unit: &MirUnit, terms: &BodyTerms<'_>, clauses: &BodyClauses<'_>) -> Vec<Self> {
        let result = clauses.completion.map(|completion| completion.result);

        let types = clauses.inputs.iter().copied().chain(result).collect::<Vec<_>>();
        let mut places = vec![None; types.len()];
        let mut old_places = vec![None; clauses.inputs.len()];

        for (storage, data) in unit.storages_with_ids() {
            let (MirStorageKind::Parameter(position) | MirStorageKind::BorrowedParameter(position)) = data.kind()
            else {
                continue;
            };

            // What a postcondition names through `old` comes after the inputs, in the same order.
            *usize::try_from(*position)
                .ok()
                .and_then(|position| places.iter_mut().chain(&mut old_places).nth(position))
                .unwrap_or_else(|| panic!("parameter {position} of {:?} is an input it declares", unit.key())) =
                Some(MirPlace::new(storage, [], data.ty()));
        }

        let starts = |place: Option<MirPlace>| place.map(|place| terms.operand_at_entry(&MirOperand::Move(place)));
        let mut old = old_places.into_iter().map(starts);
        let mut inputs = Vec::with_capacity(types.len());

        for ((position, ty), place) in (0..).zip(types).zip(places) {
            let old = old.next().flatten();
            let entry = old.clone().unwrap_or_else(|| BodyTerms::unused_input(position, ty));

            // A body has no storage for a parameter that it never uses.
            let Some(place) = place else {
                inputs.push(Self { start: entry.clone(), entry, reference: None, old });

                continue;
            };

            let start = terms.operand_at_entry(&MirOperand::Move(place.clone()));

            let changeable = clauses
                .completion
                .is_some_and(|completion| completion.changeable.contains(&position));

            let entry = if !changeable {
                start.clone()
            } else if terms.borrows_slice(place.ty()) {
                // Only the elements can differ. It stays the same slice, with the same length.
                with_elements(&start, part_of(&entry, ELEMENTS))
            } else {
                entry
            };

            let reference = terms.carries_references(place.ty()).then_some(place);

            inputs.push(Self { entry, start, reference, old });
        }

        inputs
    }

    /// Returns what the input holds where the body completes.
    pub(super) fn completed(&self, terms: &TermsAt<'_>) -> ExecutionCondition {
        self.reference
            .as_ref()
            .map_or_else(|| self.entry.clone(), |place| terms.place(place))
    }
}
