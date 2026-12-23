use bray_ir::{
    MirFieldReference, MirPlace, MirPlaceEffect, MirProjection, MirProjectionKind, MirStorageId, MirStorageKind,
    MirUnit,
};
use bray_symbols::{BorrowKind, SemanticValueStore, TypeData};

use super::super::dense::{DenseIndex, DenseSet};
use super::super::facts::BodyFacts;
use super::declared::BorrowRules;
use super::model::{Loan, LoanId, LoanOrigin};
use super::places::Loans;
use super::rows::{PlaceRows, Rows, for_each_place};
use super::state::is_behind_reference;

impl Rows {
    /// Adds a loan for what each part of a static leads to, for the parts that the body names and for the rest. Returns
    /// the rows of the parts with their loans.
    pub(super) fn static_loans(
        &self,
        unit: &MirUnit,
        values: &SemanticValueStore,
        rules: &BorrowRules<'_>,
        loans: &mut Vec<Loan>,
    ) -> Box<[(PlaceRows, LoanId)]> {
        let mut found = Vec::new();

        for (storage, data) in unit.storages_with_ids() {
            let (Some(_), Some(row)) = (data.kind().static_reference(), self.storage(storage)) else {
                continue;
            };

            let mut parts = Vec::new();

            self.add_smallest_parts(row, &mut Vec::new(), &mut Vec::new(), &mut parts);

            for (rows, path, ty) in parts {
                let part = MirPlace::new(storage, path, ty);

                let place = match values.type_data(ty) {
                    TypeData::Borrow { target, .. } => part.project(MirProjectionKind::Dereference, *target),
                    _ => part,
                };

                found.push((rows, LoanId::from_index(loans.len())));

                loans.push(Loan {
                    origin: LoanOrigin::Static,
                    kind: BorrowKind::Shared,
                    carries_borrows: (rules.carries_borrows)(place.ty()),
                    takes_named: (rules.names_borrows)(place.ty()),
                    place,
                });
            }
        }

        found.into_boxed_slice()
    }
}

impl Loans<'_> {
    /// Returns these loans for an analysis in which each part of an owned input that the body names, and the rest of its
    /// parts, have loans of their own for the borrows that came in with them. That tells apart what two parts of one
    /// input lead to.
    ///
    /// In an input whose borrows the callers of the body may not see, the references behind a borrow have such loans too.
    pub(in crate::flow) fn with_separate_inputs(&self, facts: &BodyFacts) -> Self {
        let mut loans = self.loans.to_vec();
        let mut separate = Vec::new();

        self.add_references_behind(facts, &mut loans);

        let behind = self.len()..loans.len();

        for (storage, contents, _) in &self.inputs {
            let whole = self.loan(*contents);

            // Nobody sees what a destructor does with the parts of its value, so they stay together.
            let is_kept_by_caller = self
                .unit
                .storage(*storage)
                .is_some_and(|data| matches!(data.kind(), MirStorageKind::BorrowedParameter(_)));

            if is_kept_by_caller || !matches!(whole.origin(), LoanOrigin::Contents(_)) {
                continue;
            }

            let row = self.rows.storage(*storage).expect("an input that brings borrows has a row");
            let mut parts = Vec::new();

            self.rows.add_smallest_parts(row, &mut Vec::new(), &mut Vec::new(), &mut parts);

            for (rows, path, ty) in parts {
                let mut loan = whole.clone();

                loan.place = MirPlace::new(*storage, path, ty);
                loans.push(loan);
                separate.push(rows);
            }
        }

        let mut came_in = DenseSet::empty(loans.len());
        let mut vouched = DenseSet::empty(loans.len());

        self.came_in.iter().for_each(|loan| came_in.insert(loan));
        self.vouched.iter().for_each(|loan| vouched.insert(loan));

        (self.len()..loans.len()).for_each(|loan| came_in.insert(LoanId::from_index(loan)));

        let mut separated = self.clone();

        separated.loans = loans.into_boxed_slice();
        separated.came_in = came_in;
        separated.vouched = vouched;
        separated.behind = behind;
        separated.separate = separate.into_boxed_slice();

        separated
    }

    /// Adds a loan for each reference behind a borrow in the inputs whose borrows the callers of the body may not see,
    /// where the body names what lies behind that reference.
    ///
    /// All that such a reference leads to is one storage. The body never replaces the reference or lends what it is in, so
    /// the same way leads to the same storage everywhere in the body.
    fn add_references_behind(&self, facts: &BodyFacts, loans: &mut Vec<Loan>) {
        let hidden = self
            .inputs
            .iter()
            .map(|(storage, own, inside)| (*storage, inside.unwrap_or(*own)))
            .filter(|(_, contents)| self.is_hidden(*contents) && self.leads_to_several_stores(*contents))
            .collect::<Vec<_>>();

        if hidden.is_empty() {
            return;
        }

        let mut ways = Vec::<(MirStorageId, Vec<MirProjection>)>::new();
        let mut changed = Vec::new();

        for_each_place(self.unit, |storage, projections, effect| {
            let (storage, projections) = facts.move_paths().named(storage, projections);

            if !hidden.iter().any(|(input, _)| *input == storage) {
                return;
            }

            for (end, projection) in projections.iter().enumerate() {
                let way = &projections[..end];

                if self.follows_reference(projection)
                    && is_behind_reference(way)
                    && !ways.iter().any(|(input, known)| *input == storage && known == way)
                {
                    ways.push((storage, way.to_vec()));
                }

                if !self.is_fixed(projection) {
                    break;
                }
            }

            // The body can't use an input again after it moved or ended it.
            let stays = matches!(
                effect,
                MirPlaceEffect::Read | MirPlaceEffect::Measure | MirPlaceEffect::Move | MirPlaceEffect::End
            );

            if !stays {
                changed.push((storage, projections.into_owned()));
            }
        });

        for (storage, way) in ways {
            let is_changed = changed
                .iter()
                .any(|(input, changed)| *input == storage && way.starts_with(changed));

            let ty = way.last().expect("a way behind a reference has a projection").result_type();

            let (_, contents) = hidden.iter().find(|(input, _)| *input == storage).expect("the input is hidden");

            if !is_changed && !self.has_several_stores(ty) {
                let mut loan = self.loan(*contents).clone();

                loan.place = MirPlace::new(storage, way, ty);
                loans.push(loan);
            }
        }
    }

    /// Returns whether a projection steps through a reference.
    fn follows_reference(&self, projection: &MirProjection) -> bool {
        matches!(projection.kind(), MirProjectionKind::Dereference)
            && matches!(self.values.type_data(projection.source_type()), TypeData::Borrow { .. })
    }

    /// Returns whether a projection leads to the same part of a value everywhere in the body.
    fn is_fixed(&self, projection: &MirProjection) -> bool {
        matches!(
            projection.kind(),
            MirProjectionKind::Field(MirFieldReference::Struct(_))
                | MirProjectionKind::TupleField(_)
                | MirProjectionKind::NullableValue
        ) || self.follows_reference(projection)
    }

    /// Replaces the loans of an input in a set with that of the reference behind a borrow that leads to a place, when the
    /// reference has a loan of its own. The set is what the place holds or what leads to it.
    pub(super) fn narrow_to_reference(
        &self,
        storage: MirStorageId,
        projections: &[MirProjection],
        loans: &mut DenseSet<LoanId>,
    ) {
        let reference = self.behind.clone().map(LoanId::from_index).find(|loan| {
            let way = self.loan(*loan).place();
            let steps = way.projections();

            way.storage() == storage && projections.len() > steps.len() && projections.starts_with(steps)
        });

        if let Some(reference) = reference {
            self.narrow_to(reference, loans);
        }
    }

    /// Replaces the loans of an input in a set with that of one reference behind a borrow in the input. The reference also
    /// stands for the borrow that the caller lent, which leads to it.
    pub(super) fn narrow_to(&self, reference: LoanId, loans: &mut DenseSet<LoanId>) {
        let input = self.loan(reference).place().storage();

        // A part that leads to only one storage keeps its loan.
        let replaced = loans
            .iter()
            .filter(|loan| self.is_of_input(*loan, input))
            .filter(|loan| self.leads_to_several_stores(*loan) || self.is_whole_input(*loan))
            .collect::<Vec<_>>();

        for loan in &replaced {
            loans.remove(*loan);
        }

        if !replaced.is_empty() {
            loans.insert(reference);
        }
    }

    /// Returns whether a loan came in with an input, whole or as a part of it.
    fn is_of_input(&self, loan: LoanId, input: MirStorageId) -> bool {
        let loan = self.loan(loan);

        matches!(loan.origin(), LoanOrigin::Lent(_) | LoanOrigin::Contents(_)) && loan.place().storage() == input
    }

    /// Returns whether a loan stands for a whole input that has more loans.
    fn is_whole_input(&self, loan: LoanId) -> bool {
        self.inputs
            .iter()
            .any(|(_, own, inside)| *own == loan && inside.is_some_and(|inside| inside != loan))
    }

    /// Returns whether a loan stands for what a reference behind a borrow in an input leads to, and `around` for the input
    /// itself.
    pub(super) fn lies_behind(&self, loan: LoanId, around: LoanId) -> bool {
        self.is_reference_behind(loan)
            && !self.is_reference_behind(around)
            && self.is_of_input(around, self.loan(loan).place().storage())
    }

    /// Returns whether a loan stands for what a reference behind a borrow in an input leads to.
    pub(super) fn is_reference_behind(&self, loan: LoanId) -> bool {
        self.behind.contains(&loan.index())
    }

    /// Returns the rows of each part of an owned input that has a loan of its own, with that loan.
    pub(super) fn separate_parts(&self) -> impl Iterator<Item = (&PlaceRows, LoanId)> {
        let first = self.len() - self.separate.len();

        self.separate.iter().zip((first..).map(LoanId::from_index))
    }

    /// Returns the loan of the whole input for one of a part or of a reference behind a borrow in it, and any other loan as
    /// it is.
    pub(in crate::flow) fn whole_input(&self, loan: LoanId) -> LoanId {
        if loan.index() < self.len() - self.separate.len() - self.behind.len() {
            return loan;
        }

        let part = self.loan(loan).place().storage();

        self.inputs
            .iter()
            .find_map(|(input, own, inside)| (*input == part).then_some(inside.unwrap_or(*own)))
            .expect("a separate part belongs to an input")
    }

    /// Returns whether the parts of an input have loans of their own.
    pub(super) fn is_separate(&self, input: MirStorageId) -> bool {
        self.separate_parts()
            .any(|(_, loan)| self.loan(loan).place().storage() == input)
    }
}
