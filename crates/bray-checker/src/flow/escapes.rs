use std::collections::{BTreeMap, BTreeSet};

use bray_declarations::SyntaxAnchor;
use bray_ir::{
    MirBlockId, MirOperand, MirOperation, MirOperationId, MirOperationKind, MirSourceAnchor, MirStorageKind,
    MirSuccessor, MirTerminatorKind, MirUnit,
};
use bray_symbols::{AccessPath, AccessPathRoot, SemanticValueStoreError, StaticSymbolId, TypeId};

use super::BodyFacts;
use super::accesses::{BodyOwnership, source};
use super::apart::stored_behind_other_element;
use super::completion::{Completion, completion_at};
use super::dataflow::{BodyLocation, ForwardAnalysis, ForwardResults, solve_forward};
use super::dense::DenseSet;
use super::loans::{BodyLoans, LoanAnalysis, LoanId, LoanOrigin, LoanState, Loans, UnseenStores};
use super::obligations::Obligations;

/// A borrow that would last longer than it may.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EscapingBorrow {
    /// Where the borrow leaves the body, or where a borrow that only leaves a scope was made.
    pub source: SyntaxAnchor,
    /// How it gets away.
    pub exit: BorrowExit,
    /// Why it may not.
    pub limit: BorrowLimit,
    /// The definition of the storage that the borrow reaches or came in with, or the borrow itself when it is in storage
    /// that it reaches.
    pub storage: SyntaxAnchor,
    /// The position of that storage among the inputs of the body, when it is one.
    pub input: Option<u32>,
    /// The type of the value that holds the borrow, when it gets behind a hidden borrow.
    pub stored: Option<TypeId>,
}

/// How a borrow gets away from what limits it.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum BorrowExit {
    /// The result holds it.
    Result,
    /// It is in storage that a caller can reach.
    Storage,
    /// It came in with an input and is in storage outside the program.
    External,
    /// It is in storage outside the body that it reaches itself.
    Circle,
    /// It is in storage behind another borrow that the declaration of the body hides.
    Hidden,
    /// It is still in use after control left the scope of the borrowed storage.
    Scope,
    /// It is in a part of a value that ends after the borrowed part of the same value.
    Part,
    /// It points into the storage of an input, and is in what another input reaches although an `isolated(...)`
    /// postcondition of the declaration says that nothing there does.
    Isolation,
}

/// What ends a borrow at the latest.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BorrowLimit {
    /// The borrowed storage ends with the body or with a scope in it.
    Storage,
    /// The call only lent the borrow, and the declaration doesn't say that the result keeps it.
    Declaration,
    /// Code can change a static through the borrow, and the declaration doesn't name the static. It never can for a borrow
    /// that is stored in an input.
    Static {
        /// The static.
        declaration: StaticSymbolId,
        /// Whether an entry for it borrows the static. Otherwise it names the borrows that the static holds.
        is_borrowed: bool,
    },
    /// Code can change storage outside the program through the borrow, and the declaration doesn't name `external`. It never
    /// can for a borrow that is stored in an input.
    External,
}

/// Finds the borrows that leave a body although the storage they reach ends with it, or although its declaration only
/// borrows them for the call, and the borrows that are in use after the scope of the storage they reach.
pub fn escaping_borrows(
    ownership: &BodyOwnership<'_>,
    obligations: &Obligations<'_>,
) -> Result<Vec<EscapingBorrow>, SemanticValueStoreError> {
    let BodyOwnership {
        unit,
        facts,
        loans: BodyLoans { loans, held, .. },
        conflicts,
        ..
    } = ownership;

    let analysis = LoanAnalysis::new(unit, facts, loans);
    let mut escaping = BTreeMap::new();
    let mut stored = DenseSet::empty(loans.len());
    let mut divided = false;

    for loan in &conflicts.outliving {
        let LoanOrigin::Borrow(operation) = loans.loan(*loan).origin() else {
            panic!("only a borrow operation borrows the storage of a scope or of a call, not {loan:?}");
        };

        escaping.insert((*loan, BorrowExit::Scope), BodyLocation::Operation(operation));
    }

    for block in facts.order() {
        let terminator = unit
            .block(*block)
            .expect("an ordered block belongs to its body")
            .terminator()
            .kind();

        // What is stored outside stays there, so the ends of the body see all of it.
        let mut is_end = true;

        terminator.for_each_successor_edge(|_| is_end = false);

        if !is_end {
            continue;
        }

        held.replay(&analysis, unit, *block, |location, state| {
            if let BodyLocation::Terminator(_) = location {
                stored.union_with(state.stored_outside());
                divided |= state.stored_outside().iter().any(|loan| state.split().contains(loan));
            }

            let Some(Completion { result: Some(result) }) = completion_at(unit, location) else {
                return;
            };

            for loan in undeclared_in_result(unit, &analysis, loans, state, result) {
                // A borrow that already got out of its scope is reported there.
                if !conflicts.outliving.contains(&loan) {
                    escaping.entry((loan, BorrowExit::Result)).or_insert(location);
                }
            }
        });
    }

    drop_vouched_results(ownership, &mut escaping);

    // Only a borrow of something behind an input can reach storage outside the body. A borrow that came in can't get into
    // storage that it reaches unless several borrows were made from it.
    let may_be_unseen = divided
        || (loans.has_hidden_inputs() || loans.names_external()) && !stored.is_empty()
        || stored.iter().any(|loan| {
            let borrow = loans.loan(loan);

            borrow.is_made_by_body() && borrow.is_behind_reference() || loans.outside_entry(loan).is_some()
        });

    let stored = stored
        .iter()
        .filter(|loan| !loans.may_store_outside(*loan) && !conflicts.outliving.contains(loan))
        .collect::<Vec<_>>();

    if !stored.is_empty() {
        for (loan, location) in first_stores(ownership, &analysis, &stored) {
            escaping.insert((loan, BorrowExit::Storage), location);
        }
    }

    if may_be_unseen {
        for (loan, (exit, location)) in first_unseen_stores(ownership, obligations)? {
            // That the storage is outside the program says more than that the call only lent the borrow.
            if exit == BorrowExit::External && escaping.get(&(loan, BorrowExit::Storage)) == Some(&location) {
                escaping.remove(&(loan, BorrowExit::Storage));
            }

            // One store is one error, whatever it does wrong and however many borrows it is about.
            let is_reported = escaping.iter().any(|((_, exit), at)| {
                matches!(
                    exit,
                    BorrowExit::Storage | BorrowExit::External | BorrowExit::Circle | BorrowExit::Hidden
                ) && *at == location
            });

            if !is_reported {
                escaping.insert((loan, exit), location);
            }
        }
    }

    // A lent borrow that is stored outside is already an error there.
    for (loan, location) in first_broken_isolations(ownership, &analysis, held, facts.order().iter()) {
        if !escaping.contains_key(&(loan, BorrowExit::Storage)) {
            escaping.insert((loan, BorrowExit::Isolation), location);
        }
    }

    // A borrow and the borrows inside the same input can leave in one place, which is one error.
    let mut found = Vec::<EscapingBorrow>::with_capacity(escaping.len());

    for ((loan, exit), location) in escaping {
        let escaping = escaping_borrow(unit, loans, loan, exit, location);

        if !found.contains(&escaping) {
            found.push(escaping);
        }
    }

    Ok(found)
}

/// Returns the loans that a result holds, or that its references lead to, although the body's declaration doesn't say so.
fn undeclared_in_result(
    unit: &MirUnit,
    analysis: &LoanAnalysis<'_>,
    loans: &Loans<'_>,
    state: &LoanState,
    result: &MirOperand,
) -> Vec<LoanId> {
    let (own, behind) = (analysis.operand(state, result), analysis.behind_operand(state, result));

    let ty = unit.operand_type(result).expect("a result belongs to its body");

    let kept = own.iter().filter(|loan| !loans.may_return(*loan));
    let led_to = behind.iter().filter(|loan| !loans.may_return_behind(*loan));

    let unnamed = own
        .iter()
        .chain(behind.iter().filter(|loan| !own.contains(*loan)))
        .filter(|loan| loans.may_return(*loan) && loans.leads_to_unnamed_storage(*loan, ty));

    kept.chain(led_to).chain(unnamed).collect()
}

/// The paths through a body that control can take when some conditions hold at its entry.
pub struct EntryPaths {
    /// The blocks that control never gets to then.
    pub(super) unreached: BTreeSet<MirBlockId>,
    /// What holds each loan on those paths.
    pub(super) held: ForwardResults<LoanState>,
}

impl EntryPaths {
    pub(super) fn new(unit: &MirUnit, facts: &BodyFacts, loans: &Loans<'_>, unreached: BTreeSet<MirBlockId>) -> Self {
        let analysis = ReachedPaths {
            analysis: &LoanAnalysis::new(unit, facts, loans),
            unreached: &unreached,
        };

        let held = solve_forward(unit, facts, &analysis);

        Self { unreached, held }
    }
}

/// Finds the borrows that a body keeps in its result, or in storage that is isolated from them, although its declaration
/// doesn't allow that on some paths.
pub fn escaping_borrows_on(ownership: &BodyOwnership<'_>, paths: &EntryPaths) -> Vec<EscapingBorrow> {
    let BodyOwnership { unit, facts, loans: BodyLoans { loans, .. }, .. } = ownership;

    let analysis = LoanAnalysis::new(unit, facts, loans);
    let blocks = facts.order().iter().filter(|block| !paths.unreached.contains(block));
    let mut escaping = BTreeMap::new();

    for block in blocks.clone() {
        paths.held.replay(&analysis, unit, *block, |location, state| {
            let Some(Completion { result: Some(result) }) = completion_at(unit, location) else {
                return;
            };

            for loan in undeclared_in_result(unit, &analysis, loans, state, result) {
                escaping.entry((loan, BorrowExit::Result)).or_insert(location);
            }
        });
    }

    drop_vouched_results(ownership, &mut escaping);

    for (loan, location) in first_broken_isolations(ownership, &analysis, &paths.held, blocks) {
        escaping.insert((loan, BorrowExit::Isolation), location);
    }

    let mut found = Vec::with_capacity(escaping.len());

    for ((loan, exit), location) in escaping {
        let escaping = escaping_borrow(unit, loans, loan, exit, location);

        if !found.contains(&escaping) {
            found.push(escaping);
        }
    }

    found
}

/// Follows a forward analysis only along the paths that don't go through some blocks.
struct ReachedPaths<'paths, A> {
    analysis: &'paths A,
    unreached: &'paths BTreeSet<MirBlockId>,
}

impl<A: ForwardAnalysis> ForwardAnalysis for ReachedPaths<'_, A> {
    type State = A::State;

    fn unreached(&self) -> Self::State {
        self.analysis.unreached()
    }

    fn entry(&self) -> Self::State {
        self.analysis.entry()
    }

    fn apply_operation(&self, state: &mut Self::State, id: MirOperationId, operation: &MirOperation) {
        self.analysis.apply_operation(state, id, operation);
    }

    fn apply_terminator(&self, state: &mut Self::State, block: MirBlockId, terminator: &MirTerminatorKind) {
        self.analysis.apply_terminator(state, block, terminator);
    }

    fn apply_edge(&self, state: &mut Self::State, block: MirBlockId, successor: &MirSuccessor<'_>) {
        if self.unreached.contains(&block) {
            *state = self.analysis.unreached();
        } else {
            self.analysis.apply_edge(state, block, successor);
        }
    }

    fn join(&self, state: &mut Self::State, block: MirBlockId, incoming: &Self::State) -> bool {
        self.analysis.join(state, block, incoming)
    }
}

/// What the result of a default value can lead to.
#[derive(Clone, Debug)]
pub struct DefaultResult {
    /// The positions of the inputs whose own storage it borrows.
    pub lent: Vec<u32>,
    /// The positions of the inputs whose borrows it can hold.
    pub handed_on: Vec<u32>,
    /// The parts of statics and the storage outside the program that code can change through it, as entries of a
    /// `borrows(...)` clause.
    pub outside: Vec<AccessPath>,
}

/// Returns what the result of the body of a default value can lead to.
pub fn default_result(unit: &MirUnit, facts: &BodyFacts, loans: &BodyLoans<'_>) -> DefaultResult {
    let BodyLoans { loans, held, .. } = loans;
    let analysis = LoanAnalysis::new(unit, facts, loans);
    let mut kept = DenseSet::empty(loans.len());

    for block in facts.order() {
        held.replay(&analysis, unit, *block, |location, state| {
            if let Some(Completion { result: Some(result) }) = completion_at(unit, location) {
                kept.union_with(&analysis.operand(state, result));
                kept.union_with(&analysis.reached_through_operand(state, result));
            }
        });
    }

    let (mut lent, mut handed_on) = (BTreeSet::new(), BTreeSet::new());

    let outside = kept
        .iter()
        .filter_map(|loan| loans.outside_entry(loan))
        .collect::<BTreeSet<_>>();

    for loan in kept.iter().map(|loan| loans.loan(loan)) {
        let storage = unit
            .storage(loan.place().storage())
            .expect("a borrowed storage belongs to its body");

        if let MirStorageKind::Parameter(position) | MirStorageKind::BorrowedParameter(position) = *storage.kind() {
            let positions = if loan.is_behind_reference() {
                &mut handed_on
            } else {
                &mut lent
            };

            positions.insert(position);
        }
    }

    DefaultResult {
        lent: lent.into_iter().collect(),
        handed_on: handed_on.into_iter().collect(),
        outside: outside.into_iter().collect(),
    }
}

/// Drops the borrows inside inputs that the result holds only because it holds a borrow of a raw place whose pointer came
/// from such an input. The declaration of the body says what such a result depends on, and vouches that the target lives
/// that long. The body's own storage never does, so a pointer into it still counts.
fn drop_vouched_results(ownership: &BodyOwnership<'_>, escaping: &mut BTreeMap<(LoanId, BorrowExit), BodyLocation>) {
    let BodyOwnership { unit, facts, loans, .. } = ownership;

    let came_in = |loan| !loans.loans.loan(loan).is_made_by_body();

    if !escaping.keys().any(|&(loan, exit)| exit == BorrowExit::Result && came_in(loan)) {
        return;
    }

    let Some(without_pointers) = loans.loans.without_raw_pointers() else {
        return;
    };

    let analysis = LoanAnalysis::new(unit, facts, &without_pointers);
    let held = solve_forward(unit, facts, &analysis);
    let mut kept = DenseSet::empty(without_pointers.len());

    for block in facts.order() {
        held.replay(&analysis, unit, *block, |location, state| {
            if let Some(Completion { result: Some(result) }) = completion_at(unit, location) {
                kept.union_with(&analysis.operand(state, result));
                kept.union_with(&analysis.behind_operand(state, result));
            }
        });
    }

    escaping.retain(|&(loan, exit), _| exit != BorrowExit::Result || !came_in(loan) || kept.contains(loan));
}

/// Finds where each borrow first gets into storage outside the body where callers can't see it: storage that the borrow
/// reaches itself, storage behind another borrow that the declaration hides, storage outside the program for a borrow from
/// an input, and all storage of the caller for one through which code can change a static or storage outside the program.
/// Callers count on that not happening.
fn first_unseen_stores(
    ownership: &BodyOwnership<'_>,
    obligations: &Obligations<'_>,
) -> Result<BTreeMap<LoanId, (BorrowExit, BodyLocation)>, SemanticValueStoreError> {
    let BodyOwnership { unit, facts, loans, .. } = ownership;

    let loans = loans.loans.with_separate_inputs(facts);
    let analysis = LoanAnalysis::new(unit, facts, &loans);
    let held = solve_forward(unit, facts, &analysis);
    let mut stores = Vec::new();

    for block in facts.order() {
        held.replay(&analysis, unit, *block, |location, state| {
            let BodyLocation::Operation(id) = location else {
                return;
            };

            let operation = unit.operation(id).expect("a block lists operations of its body");

            let UnseenStores { circular, hidden, changing, external } = analysis.unseen_stores(state, id, operation);
            let whole = |loan| loans.whole_input(loan);

            stores.extend(circular.iter().map(|loan| (whole(loan), BorrowExit::Circle, id)));
            stores.extend(hidden.iter().map(|loan| (whole(loan), BorrowExit::Hidden, id)));
            stores.extend(external.iter().map(|loan| (whole(loan), BorrowExit::External, id)));

            let changing = changing.iter().filter(|loan| {
                loans.may_store_outside(*loan) && passes_change(unit, &analysis, state, operation, *loan)
            });

            stores.extend(changing.map(|loan| (loan, BorrowExit::Storage, id)));
        });
    }

    let mut found = BTreeMap::new();

    for (loan, exit, store) in stores {
        // What another element leads to is behind another borrow, as far as a caller sees it.
        if exit != BorrowExit::Circle || !stored_behind_other_element(ownership, obligations, loan, store)? {
            found.entry(loan).or_insert((exit, BodyLocation::Operation(store)));
        }
    }

    Ok(found)
}

/// Returns whether an operation gets a value that leads to a static or outside the program through a loan and lets code
/// change what is there.
fn passes_change(
    unit: &MirUnit,
    analysis: &LoanAnalysis<'_>,
    state: &LoanState,
    operation: &MirOperation,
    loan: LoanId,
) -> bool {
    let mut passes = false;

    operation.kind().for_each_operand(|operand| {
        let ty = unit.operand_type(operand).expect("an operand belongs to its body");

        passes |= analysis.loans().can_change(loan, ty)
            && (analysis.operand(state, operand).contains(loan)
                || analysis.reached_through_operand(state, operand).contains(loan));
    });

    passes
}

/// Finds where each of these loans is first stored outside the body.
fn first_stores(
    ownership: &BodyOwnership<'_>,
    analysis: &LoanAnalysis<'_>,
    stored: &[LoanId],
) -> BTreeMap<LoanId, BodyLocation> {
    let mut found = BTreeMap::new();

    for block in ownership.facts.order() {
        ownership
            .loans
            .held
            .replay(analysis, ownership.unit, *block, |location, state| {
                let BodyLocation::Operation(id) = location else {
                    return;
                };

                let operation = ownership.unit.operation(id).expect("a block lists operations of its body");

                let added = analysis.stores_outside(state, id, operation);

                for loan in stored.iter().filter(|loan| added.contains(**loan)) {
                    found.entry(*loan).or_insert(location);
                }
            });
    }

    assert_eq!(found.len(), stored.len(), "only an operation stores a borrow");

    found
}

/// Finds where each loan that breaks an `isolated(...)` postcondition of the body's declaration first gets into what the
/// other input reaches.
fn first_broken_isolations<'blocks>(
    ownership: &BodyOwnership<'_>,
    analysis: &LoanAnalysis<'_>,
    held: &ForwardResults<LoanState>,
    blocks: impl Iterator<Item = &'blocks MirBlockId>,
) -> BTreeMap<LoanId, BodyLocation> {
    let mut found = BTreeMap::new();

    if ownership.loans.loans.isolations().is_empty() {
        return found;
    }

    for block in blocks {
        held.replay(analysis, ownership.unit, *block, |location, state| {
            let BodyLocation::Operation(id) = location else {
                return;
            };

            let operation = ownership.unit.operation(id).expect("a block lists operations of its body");

            for (loan, _) in analysis.after(state, id, operation).broken_isolations(&ownership.loans.loans) {
                found.entry(loan).or_insert(location);
            }
        });
    }

    found
}

pub(super) fn escaping_borrow(
    unit: &MirUnit,
    loans: &Loans<'_>,
    loan: LoanId,
    exit: BorrowExit,
    location: BodyLocation,
) -> EscapingBorrow {
    // A borrow that the declaration doesn't allow in the result is limited by the declaration.
    let declared = loans.mutably_borrows_shared_part(loan);

    let named = match exit {
        BorrowExit::Result if loans.may_return(loan) => loans.outside_entry(loan),
        BorrowExit::Storage if loans.may_store_outside(loan) => loans.outside_entry(loan),
        _ => None,
    };

    let loan = loans.loan(loan);

    let storage = unit
        .storage(loan.place().storage())
        .expect("a borrowed storage belongs to its body");

    let MirSourceAnchor::Source(definition) = storage.source() else {
        panic!("a body that borrows has source, but its storage is {storage:?}");
    };

    // Such a borrow reaches storage of the caller, so the place where the body makes it says more than an input does.
    let made = match (exit, loan.origin()) {
        (BorrowExit::Circle | BorrowExit::Hidden, LoanOrigin::Borrow(operation)) => {
            source(unit, BodyLocation::Operation(operation))
        }
        _ => None,
    };

    EscapingBorrow {
        source: source(unit, location).expect("a body that borrows has source"),
        exit,
        limit: match loan.origin() {
            _ if let Some(entry) = &named => match *entry.root() {
                AccessPathRoot::Static(declaration, _) => {
                    BorrowLimit::Static { declaration, is_borrowed: entry.borrow().is_some() }
                }
                _ => BorrowLimit::External,
            },
            LoanOrigin::Borrow(_) if declared => BorrowLimit::Declaration,
            LoanOrigin::Borrow(_) | LoanOrigin::Default(_) => BorrowLimit::Storage,
            LoanOrigin::Lent(_)
            | LoanOrigin::Contents(_)
            | LoanOrigin::Pointer(_)
            | LoanOrigin::Static
            | LoanOrigin::Outside { .. } => BorrowLimit::Declaration,
        },
        storage: made.unwrap_or(definition.source_anchor()),
        input: match storage.kind() {
            MirStorageKind::Parameter(position) if made.is_none() => Some(*position),
            _ => None,
        },
        stored: (exit == BorrowExit::Hidden).then(|| match location {
            BodyLocation::Operation(operation)
                if let Some(MirOperationKind::Store { value, .. }) =
                    unit.operation(operation).map(MirOperation::kind) =>
            {
                unit.operand_type(value).expect("a stored value belongs to its body")
            }
            _ => storage.ty(),
        }),
    }
}
