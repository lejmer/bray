use bray_ir::{MirOperand, MirPlace, MirStorageKind, MirUnit};

use crate::ExecutionCondition;
use crate::body::obligations::BodyClauses;
use crate::body::terms::{BodyTerms, TermsAt};

/// An input of a body, as the clauses of its declaration speak of it.
pub(in crate::body) struct BodyInput {
    /// What it held when the declaration started.
    pub(super) entry: ExecutionCondition,
    /// What it holds when the body starts. Only where the body is a postcondition can the declaration have changed it.
    pub(super) start: ExecutionCondition,
    /// Where the body keeps it, when a reference in it leads to something that can change until the body completes.
    /// What the body owns itself stays as it was, because a clause can't mention an input that the body changes.
    reference: Option<MirPlace>,
}

impl BodyInput {
    /// Returns the inputs of a body, from a receiver on, when its declaration has clauses. A postcondition also gets the
    /// result, which comes last.
    pub(in crate::body) fn of(unit: &MirUnit, terms: &BodyTerms<'_>, clauses: &BodyClauses<'_>) -> Vec<Self> {
        if !clauses.say_something() {
            return Vec::new();
        }

        let result = clauses.completion.map(|completion| completion.result);

        // A body has no storage for a parameter that it never uses.
        let mut inputs = (0..)
            .zip(clauses.inputs.iter().copied().chain(result))
            .map(|(position, ty)| {
                let entry = BodyTerms::unused_input(position, ty);

                Self { start: entry.clone(), entry, reference: None }
            })
            .collect::<Vec<_>>();

        for (storage, data) in unit.storages_with_ids() {
            let (MirStorageKind::Parameter(position) | MirStorageKind::BorrowedParameter(position)) = data.kind()
            else {
                continue;
            };

            let input = usize::try_from(*position)
                .ok()
                .and_then(|position| inputs.get_mut(position))
                .unwrap_or_else(|| panic!("parameter {position} of {:?} is an input it declares", unit.key()));

            let place = MirPlace::new(storage, [], data.ty());

            input.start = terms.operand_at_entry(&MirOperand::Copy(place.clone()));
            input.reference = terms.carries_borrows(data.ty()).then_some(place);

            let changeable = clauses
                .completion
                .is_some_and(|completion| completion.changeable.contains(position));

            if !changeable {
                input.entry = input.start.clone();
            }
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
