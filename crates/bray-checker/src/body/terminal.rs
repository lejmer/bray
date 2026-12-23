//! What a destructor's body can't do to its receiver, because destruction ends the receiver's graceful cleanup.

use std::collections::HashSet;

use bray_bound_tree::CheckedMemoryOperationKind;
use bray_ir::{
    MirOperand, MirOperationId, MirOperationKind, MirPlaceEffect, MirProjection, MirProjectionKind, MirStorageId,
    MirUnit, MirValueId,
};
use bray_symbols::{TypeData, TypeId};

use super::accesses::BodyOwnership;
use super::cleanup::CleanupReceiver;
use super::dataflow::BodyLocation;
use super::dense::DenseSet;
use super::facts::BodyFacts;
use super::loans::{LoanAnalysis, LoanId, LoanOrigin, Loans};
use super::terms::BodyTerms;

/// What a destructor's body does that could give its receiver a graceful-cleanup obligation again.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TerminalBreach {
    /// The body puts a value of a type whose end runs a finalizer into the receiver.
    Introduced {
        /// The operation that puts it there.
        operation: MirOperationId,
        /// The type of the value.
        ty: TypeId,
    },
    /// Code that the body runs may put such a value into the receiver, as far as its declaration says.
    Unproven {
        /// The operation that runs the code.
        operation: MirOperationId,
    },
}

/// What the check of a destructor's body knows about types.
pub struct TerminalTypes<'body> {
    /// Whether the end of a value of a type may run a finalizer.
    pub graceful: &'body dyn Fn(TypeId) -> bool,
    /// Whether the end of the receiver runs a finalizer. Then the values that it borrows support that and count as its
    /// parts.
    pub receiver_graceful: bool,
    /// Whether the receiver borrows values whose end may run a finalizer.
    pub borrows_graceful: bool,
}

/// Finds what a destructor's body does that could give its receiver a graceful-cleanup obligation again. The body may
/// end the receiver's parts and change them in other ways, but it can't put a value whose end runs a finalizer into
/// them, directly, through a borrow or through the code it runs. What the receiver only borrows counts when the
/// receiver's own end runs a finalizer, because then those values support it. The ends of the parts that the body takes
/// out of the receiver are their own cleanup. A body that never names its receiver has no storage for it.
pub fn terminal_breaches(
    ownership: &BodyOwnership<'_>,
    terms: &BodyTerms<'_>,
    receiver: Option<&CleanupReceiver>,
    types: &TerminalTypes<'_>,
) -> Vec<TerminalBreach> {
    let BodyOwnership { unit, facts, loans: body, .. } = *ownership;
    let loans = &body.loans;
    let analysis = LoanAnalysis::new(unit, facts, loans);

    let scan = TerminalScan {
        facts,
        loans,
        receiver: receiver.map(|receiver| receiver.storage),
        keeps_borrowed: types.receiver_graceful,
        types,
    };

    let parts = receiver.map(|receiver| receiver.moved_parts(unit)).unwrap_or_default();
    let constants = constant_storages(unit);
    let mut pointers = PointerValues::default();
    let mut found = Vec::new();

    for block in facts.order() {
        body.held.replay(&analysis, unit, *block, |location, state| {
            let BodyLocation::Operation(id) = location else {
                return;
            };

            let operation = unit.operation(id).expect("a block lists operations of its body");

            if let Some(result) = operation.result()
                && unit.value(result).is_some_and(|value| loans.is_raw_pointer(value.ty()))
            {
                let mut given = DenseSet::empty(loans.len());

                analysis.add_operation_loans(state, operation.kind(), &mut given);

                if given.iter().any(|loan| scan.is_part(loan)) {
                    pointers.values.insert(result);
                }
            }
        });
    }

    pointers.follow(unit, loans);

    for block in facts.order() {
        let data = unit.block(*block).expect("an ordered block belongs to its body");

        for id in data.operations() {
            let kind = unit.operation(*id).expect("a block lists operations of its body").kind();

            if let Some(breach) = scan.operation(*id, kind, terms, &parts, &constants, &pointers) {
                found.push(breach);
            }
        }
    }

    found
}

struct TerminalScan<'body> {
    facts: &'body BodyFacts,
    loans: &'body Loans<'body>,
    receiver: Option<MirStorageId>,
    /// Whether the values that the receiver borrows count as parts of it.
    keeps_borrowed: bool,
    types: &'body TerminalTypes<'body>,
}

impl TerminalScan<'_> {
    fn operation(
        &self,
        id: MirOperationId,
        kind: &MirOperationKind,
        terms: &BodyTerms<'_>,
        parts: &HashSet<MirStorageId>,
        constants: &HashSet<MirStorageId>,
        pointers: &PointerValues,
    ) -> Option<TerminalBreach> {
        let graceful = self.types.graceful;
        let location = BodyLocation::Operation(id);

        let written_part = |of_type: &dyn Fn(TypeId) -> bool| {
            terms
                .written(location)
                .iter()
                .filter(|written| !written.is_settled)
                .any(|written| {
                    let place = written.place(self.loans);

                    match self.loans.loan(written.loan).origin() {
                        LoanOrigin::Contents(0) | LoanOrigin::Pointer(0) => {
                            self.keeps_borrowed && self.types.borrows_graceful
                        }
                        _ => self.is_part(written.loan) && of_type(place.ty()),
                    }
                })
        };

        let introduced = |ty: TypeId| Some(TerminalBreach::Introduced { operation: id, ty });

        match kind {
            MirOperationKind::Store { destination, value, .. } => {
                let ty = destination.ty();

                if !graceful(ty) || is_constant(value, constants) || self.keeps(value, parts) {
                    return None;
                }

                // A pointer that lowering makes to reach a place holds no loan, but it names the place.
                let (storage, projections) =
                    self.facts.move_paths().named(destination.storage(), destination.projections());

                let into_receiver = Some(storage) == self.receiver && self.is_part_projections(&projections);

                return (into_receiver || written_part(&|_| true))
                    .then_some(())
                    .and_then(|()| introduced(ty));
            }
            // The end of a part of the receiver, or of a value that a borrow of one leads to, is that part's own cleanup.
            MirOperationKind::Cleanup { place, .. } | MirOperationKind::Destroy { place, .. }
                if Some(place.storage()) == self.receiver
                    || parts.contains(&place.storage())
                    || place
                        .projections()
                        .iter()
                        .any(|part| *part.kind() == MirProjectionKind::Dereference) =>
            {
                return None;
            }
            MirOperationKind::Memory(memory) => {
                if let Some(ty) = written_value(memory.kind())
                    && graceful(ty)
                    && (written_part(&|_| true) || memory.operands().iter().any(|operand| pointers.holds(operand)))
                {
                    return introduced(ty);
                }
            }
            _ => {}
        }

        let writes = terms.other_code(id);

        if writes.is_nothing() {
            return None;
        }

        let mut gets_pointer = false;

        writes.for_each_operand(kind, |operand, _| gets_pointer = gets_pointer || pointers.holds(operand));

        // A raw pointer leads to the whole receiver, and code that reaches outside the body may reach what it borrows. The
        // end of a local owner is its own cleanup, which reaches the receiver only through what the owner holds.
        let ends_local = matches!(kind, MirOperationKind::Cleanup { .. } | MirOperationKind::Destroy { .. });

        let unproven = written_part(graceful)
            || (gets_pointer && writes.passes_shared_borrows() && self.keeps_borrowed)
            || (!ends_local && writes.reaches_outside() && self.keeps_borrowed && self.types.borrows_graceful);

        unproven.then_some(TerminalBreach::Unproven { operation: id })
    }

    /// Whether an operand moves or copies a part of the receiver, which keeps what it owns there.
    fn keeps(&self, operand: &MirOperand, parts: &HashSet<MirStorageId>) -> bool {
        matches!(operand, MirOperand::Copy(place) | MirOperand::Move(place)
            if Some(place.storage()) == self.receiver || parts.contains(&place.storage()))
    }

    /// Whether a loan borrows a part of the receiver.
    fn is_part(&self, loan: LoanId) -> bool {
        let data = self.loans.loan(loan);

        match data.origin() {
            LoanOrigin::Borrow(_) | LoanOrigin::Default(_) => {
                Some(data.place().storage()) == self.receiver && self.is_part_projections(data.place().projections())
            }
            LoanOrigin::Lent(position) => position == 0,
            LoanOrigin::Contents(position) | LoanOrigin::Pointer(position) => position == 0 && self.keeps_borrowed,
            LoanOrigin::Static | LoanOrigin::Outside { .. } => false,
        }
    }

    /// Whether a place in the receiver is a part of it, rather than a value that it only borrows.
    fn is_part_projections(&self, projections: &[MirProjection]) -> bool {
        self.keeps_borrowed || !projections.iter().any(|part| self.is_borrow(part))
    }

    fn is_borrow(&self, projection: &MirProjection) -> bool {
        *projection.kind() == MirProjectionKind::Dereference
            && matches!(self.loans.values().type_data(projection.source_type()), TypeData::Borrow { .. })
    }
}

/// The type of the value that a memory operation writes, if it writes one.
pub const fn written_value(kind: &CheckedMemoryOperationKind) -> Option<TypeId> {
    match *kind {
        CheckedMemoryOperationKind::Write { pointee }
        | CheckedMemoryOperationKind::VolatileWrite { pointee, .. }
        | CheckedMemoryOperationKind::Copy { pointee, .. } => Some(pointee),
        CheckedMemoryOperationKind::UninitWrite { element } => Some(element),
        _ => None,
    }
}

/// The raw pointers of a body that lead into its receiver.
#[derive(Default)]
struct PointerValues {
    values: HashSet<MirValueId>,
    storages: HashSet<MirStorageId>,
}

impl PointerValues {
    /// Adds what the body copies the pointers into, and the pointers that it computes from them.
    fn follow(&mut self, unit: &MirUnit, loans: &Loans<'_>) {
        loop {
            let before = self.values.len() + self.storages.len();

            for (_, operation) in unit.operations_with_ids() {
                if let MirOperationKind::Store { destination, value, .. } = operation.kind()
                    && self.holds(value)
                {
                    self.storages.insert(destination.storage());
                }

                if let Some(result) = operation.result()
                    && unit.value(result).is_some_and(|value| loans.is_raw_pointer(value.ty()))
                {
                    let mut derived = false;

                    operation
                        .kind()
                        .for_each_operand(|operand| derived = derived || self.holds(operand));

                    if derived {
                        self.values.insert(result);
                    }
                }
            }

            if self.values.len() + self.storages.len() == before {
                return;
            }
        }
    }

    fn holds(&self, operand: &MirOperand) -> bool {
        match operand {
            MirOperand::Value(value) => self.values.contains(value),
            MirOperand::Copy(place) | MirOperand::Move(place) => self.storages.contains(&place.storage()),
            _ => false,
        }
    }
}

/// Returns the storages whose every value is a constant, or comes from another such storage.
fn constant_storages(unit: &MirUnit) -> HashSet<MirStorageId> {
    let mut sources = std::collections::HashMap::<MirStorageId, Vec<Option<MirStorageId>>>::new();

    for (_, operation) in unit.operations_with_ids() {
        if let MirOperationKind::Store { destination, value, .. } = operation.kind()
            && destination.projections().is_empty()
        {
            let source = match value {
                MirOperand::Constant { .. } | MirOperand::ConstantTerm { .. } | MirOperand::Immediate { .. } => {
                    Some(destination.storage())
                }
                MirOperand::Copy(place) | MirOperand::Move(place) => Some(place.storage()),
                MirOperand::Value(_) => None,
            };

            sources.entry(destination.storage()).or_default().push(source);

            continue;
        }

        operation.kind().for_each_place_effect(|storage, _, effect| {
            if matches!(
                effect,
                MirPlaceEffect::Initialize | MirPlaceEffect::Assign | MirPlaceEffect::Update
            ) {
                sources.entry(storage).or_default().push(None);
            }
        });
    }

    let mut constant = sources
        .iter()
        .filter(|(storage, from)| from.iter().all(|source| *source == Some(**storage)))
        .map(|(storage, _)| *storage)
        .collect::<HashSet<_>>();

    loop {
        let found = sources
            .iter()
            .filter(|(storage, from)| {
                !constant.contains(*storage)
                    && from
                        .iter()
                        .all(|source| source.is_some_and(|source| constant.contains(&source)))
            })
            .map(|(storage, _)| *storage)
            .collect::<Vec<_>>();

        if found.is_empty() {
            return constant;
        }

        constant.extend(found);
    }
}

/// Whether an operand is a constant, which owns nothing.
fn is_constant(operand: &MirOperand, constants: &HashSet<MirStorageId>) -> bool {
    match operand {
        MirOperand::Constant { .. } | MirOperand::ConstantTerm { .. } | MirOperand::Immediate { .. } => true,
        MirOperand::Copy(place) | MirOperand::Move(place) => constants.contains(&place.storage()),
        MirOperand::Value(_) => false,
    }
}
