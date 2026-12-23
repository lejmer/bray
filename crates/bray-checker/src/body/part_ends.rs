use bray_ir::{MirPlace, MirProjection, MirProjectionKind};
use bray_symbols::{TypeData, TypeId, UnionVariantSymbolId};

use super::accesses::BodyOwnership;
use super::apart::{Overlap, overlap_by_shape};
use super::dataflow::BodyLocation;
use super::elaboration::candidate_runs;
use super::escapes::{BorrowExit, EscapingBorrow, escaping_borrow};
use super::initialization::InitializationAnalysis;
use super::loans::{BodyLoans, LoanAnalysis, LoanId, LoanOrigin, Loans};

/// What decides in which order the parts of a value end.
pub struct PartEnds<'body, Error> {
    /// The parts of a value of a type that end one by one, in declaration order. An array has none of its own.
    pub parts: &'body dyn Fn(TypeId) -> Result<Vec<MirProjection>, Error>,
    /// Whether the end of a value of a type does anything.
    pub needs_cleanup: &'body dyn Fn(TypeId) -> bool,
}

/// Finds the borrows that a part of a value holds of another part that ends earlier.
///
/// The parts of a value end from the last to the first, whatever they borrow. The end of the part that holds the borrow
/// can use it, so what it leads to has to be there until then.
pub fn borrowed_ended_parts<Error>(
    ownership: &BodyOwnership<'_>,
    ends: &PartEnds<'_, Error>,
) -> Result<Vec<EscapingBorrow>, Error> {
    let BodyOwnership {
        unit,
        facts,
        loans: BodyLoans { loans, held, initialized },
        ..
    } = ownership;

    let loan_analysis = LoanAnalysis::new(unit, facts, loans);
    let initialization = InitializationAnalysis::new(unit, facts);
    let paths = facts.move_paths();
    let mut holders = Vec::<(MirPlace, Box<[MirProjection]>, LoanId)>::new();

    for block in facts.order() {
        for (_, run) in candidate_runs(unit, *block) {
            let end = BodyLocation::Operation(run[0].0);

            let owners = run
                .iter()
                .map(|(_, owner)| (owner, own_borrows(loans, owner)))
                .filter(|(_, borrows)| !borrows.is_empty())
                .collect::<Vec<_>>();

            if owners.is_empty() {
                continue;
            }

            let mut held_at_end = Vec::new();

            held.replay(&loan_analysis, unit, *block, |location, state| {
                if location == end {
                    for (owner, borrows) in &owners {
                        for (part, held) in state.held_by_parts(loans, owner.storage()) {
                            let borrows = borrows.iter().copied().filter(|loan| held.contains(*loan));

                            held_at_end.extend(borrows.map(|loan| ((*owner).clone(), part.clone(), loan)));
                        }
                    }
                }
            });

            // A part that was moved away or has ended already no longer uses the borrows it held.
            initialized.replay(&initialization, unit, *block, |location, state| {
                if location == end {
                    held_at_end
                        .retain(|(owner, part, _)| state.may_hold(paths, paths.leading_to(owner.storage(), part).0));
                }
            });

            for holder in held_at_end {
                if !holders.contains(&holder) {
                    holders.push(holder);
                }
            }
        }
    }

    let order = PartOrder { loans, ends };
    let mut found = Vec::new();

    for (owner, part, loan) in holders {
        if !order.outlives(&owner, &part, loans.loan(loan).place().projections())? {
            continue;
        }

        let LoanOrigin::Borrow(operation) = loans.loan(loan).origin() else {
            unreachable!("only borrows that the body makes are looked at");
        };

        let borrow = escaping_borrow(unit, loans, loan, BorrowExit::Part, BodyLocation::Operation(operation));

        if !found.contains(&borrow) {
            found.push(borrow);
        }
    }

    Ok(found)
}

/// Returns the loans of an owner's own storage that the body makes.
fn own_borrows(loans: &Loans<'_>, owner: &MirPlace) -> Vec<LoanId> {
    loans
        .borrowing(owner.storage())
        .iter()
        .copied()
        .filter(|loan| {
            let loan = loans.loan(*loan);

            matches!(loan.origin(), LoanOrigin::Borrow(_)) && !loan.is_behind_reference()
        })
        .collect()
}

/// Compares where the parts of a value are in the order in which they end.
struct PartOrder<'body, Error> {
    loans: &'body Loans<'body>,
    ends: &'body PartEnds<'body, Error>,
}

impl<Error> PartOrder<'_, Error> {
    /// Returns whether a part of the value in `owner` may end with something to do after the part that it borrows has
    /// ended. Both paths start at the storage of the owner.
    fn outlives(&self, owner: &MirPlace, holder: &[MirProjection], borrowed: &[MirProjection]) -> Result<bool, Error> {
        let ended = owner.projections();

        if [holder, borrowed]
            .iter()
            .any(|path| overlap_by_shape(ended, path) == Overlap::Apart)
        {
            return Ok(false);
        }

        let [holder, borrowed] = [holder, borrowed].map(|path| path.get(ended.len()..).unwrap_or_default());

        self.part_outlives(owner.ty(), holder, borrowed)
    }

    /// Decides the same for two paths that start at a value of a type. A path that ends at the value stands for any part
    /// of it.
    fn part_outlives(&self, ty: TypeId, holder: &[MirProjection], borrowed: &[MirProjection]) -> Result<bool, Error> {
        if let TypeData::Array { element, .. } | TypeData::Slice(element) = self.loans.values().type_data(ty) {
            let positions =
                [holder, borrowed].map(|path| path.first().and_then(|step| self.loans.element_position(step)));

            // The last element ends first.
            return match positions {
                [Some(held), Some(ended)] if held == ended => {
                    self.part_outlives(*element, &holder[1..], &borrowed[1..])
                }
                [Some(held), Some(ended)] if held > ended => Ok(false),
                _ => Ok(self.can_use_borrow(*element)),
            };
        }

        let parts = (self.ends.parts)(ty)?;

        if parts.is_empty() {
            return match (holder.split_first(), borrowed.split_first()) {
                (Some((step, holder)), Some((_, borrowed))) => self.part_outlives(step.result_type(), holder, borrowed),
                (Some((step, holder)), None) => self.part_outlives(step.result_type(), holder, &[]),
                (None, Some((step, borrowed))) => self.part_outlives(step.result_type(), &[], borrowed),
                (None, None) => Ok(self.can_use_borrow(ty)),
            };
        }

        let selected = |path: &[MirProjection], part: &MirProjection| match path.first() {
            Some(step) => step.kind() == part.kind(),
            None => true,
        };

        for (position, held) in parts.iter().enumerate().filter(|(_, part)| selected(holder, part)) {
            if !self.can_use_borrow(held.result_type()) {
                continue;
            }

            // The last declared part ends first.
            let ended_before = parts[position + 1..]
                .iter()
                .filter(|part| selected(borrowed, part) && can_be_together(held, part))
                .any(|part| (self.ends.needs_cleanup)(part.result_type()));

            if ended_before
                || (selected(borrowed, held)
                    && self.part_outlives(held.result_type(), after_step(holder), after_step(borrowed))?)
            {
                return Ok(true);
            }
        }

        Ok(false)
    }

    /// Whether the end of a value of a type can use a borrow that the value holds.
    fn can_use_borrow(&self, ty: TypeId) -> bool {
        self.loans.carries_borrows(ty) && (self.ends.needs_cleanup)(ty)
    }
}

/// Returns the rest of a path after its first step.
fn after_step(path: &[MirProjection]) -> &[MirProjection] {
    path.get(1..).unwrap_or_default()
}

/// Whether a value can have two parts at one time. The payloads of two union variants never are.
fn can_be_together(first: &MirProjection, second: &MirProjection) -> bool {
    match (payload_variant(first.kind()), payload_variant(second.kind())) {
        (Some(first), Some(second)) => first == second,
        _ => true,
    }
}

fn payload_variant(kind: &MirProjectionKind) -> Option<UnionVariantSymbolId> {
    match kind {
        MirProjectionKind::ActiveUnionPayloadField { variant, .. }
        | MirProjectionKind::ActiveUnionPayloadElement { variant, .. } => Some(*variant),
        _ => None,
    }
}
