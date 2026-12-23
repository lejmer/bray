//! How a body uses its borrows.

use bray_bound_tree::CheckedMemoryOperationKind;
use bray_ir::{MirOperand, MirOperationKind, MirUnit, MirValueId};
use hashbrown::{HashMap, HashSet};

use super::super::dense::DenseSet;
use super::model::LoanId;

/// Returns the borrows of pointers that borrows of raw places hold.
pub(super) fn vouched_borrows(unit: &MirUnit, created: &HashMap<MirValueId, LoanId>, loans: usize) -> DenseSet<LoanId> {
    let mut vouched = DenseSet::empty(loans);

    for operation in unit.operations() {
        if let MirOperationKind::Memory(memory) = operation.kind()
            && matches!(
                memory.kind(),
                CheckedMemoryOperationKind::BorrowFrom { .. } | CheckedMemoryOperationKind::BorrowRangeFrom { .. }
            )
            && let Some(MirOperand::Value(owner)) = memory.operands().first()
            && let Some(loan) = created.get(owner)
        {
            vouched.insert(*loan);
        }
    }

    vouched
}

/// Returns those of `borrows` that go only into the calls that end what they borrow.
pub(super) fn ending_borrows(unit: &MirUnit, borrows: HashMap<MirValueId, LoanId>) -> HashSet<LoanId> {
    // Most bodies borrow no element, so they don't pay for the search.
    if borrows.is_empty() {
        return HashSet::new();
    }

    let mut ending = borrows.values().copied().collect::<HashSet<_>>();

    let mut keep = |operand: &MirOperand| {
        if let MirOperand::Value(value) = operand
            && let Some(loan) = borrows.get(value)
        {
            ending.remove(loan);
        }
    };

    for operation in unit.operations() {
        if !matches!(operation.kind(), MirOperationKind::Call(call) if call.is_cleanup()) {
            operation.kind().for_each_operand(&mut keep);
        }
    }

    for block in unit.blocks() {
        let terminator = block.terminator().kind();

        terminator.for_each_input(&mut keep);
        terminator.for_each_successor_edge(|successor| successor.arguments().iter().for_each(&mut keep));
    }

    ending
}
