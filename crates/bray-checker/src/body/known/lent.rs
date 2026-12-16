use bray_ir::{MirCallArgument, MirOperand, MirOperation, MirOperationKind};
use bray_symbols::{ConstantTermData, ConstantTermId, SymbolOrdinal};

use super::find::BodyPremises;
use super::operations::{ContractCall, is_trusted};
use crate::body::loans::{DeclaredInputs, InputBorrows};
use crate::body::terms::BodyTerms;

/// Returns the arguments of a call that are borrows which end when the call returns, and that `is_selected` accepts, given
/// the declaration and whether the result can keep the borrow.
pub(super) fn lent_operands<'call>(
    terms: &BodyTerms<'_>,
    operation: &'call MirOperationKind,
    is_selected: impl Fn(&DeclaredInputs, bool) -> bool,
) -> Vec<&'call MirOperand> {
    let MirOperationKind::Call(call) = operation else {
        return Vec::new();
    };

    // A call that completes later holds on to its borrows until then.
    let Some(declared) = (terms.loans().rules.declared)(operation).filter(|declared| !declared.completes_later) else {
        return Vec::new();
    };

    let (mut lent, others) = call.arguments().iter().partition::<Vec<_>, _>(|argument| {
        match declared.input(call.input_position(argument)) {
            InputBorrows::Lent { kept, stored: false } => is_selected(&declared, kept),
            // A borrow that the callee can store lasts beyond the call.
            InputBorrows::Lent { stored: true, .. } | InputBorrows::Owned => false,
        }
    });

    // The same borrow can also come in through an input that keeps it.
    lent.retain(|argument| others.iter().all(|other| other.value() != argument.value()));

    lent.into_iter().map(MirCallArgument::value).collect()
}

impl BodyPremises<'_> {
    /// Whether a call promises something about raw memory that a pointer in what it was lent leads to.
    pub(super) fn promises_stored_pointer(&self, operation: &MirOperation) -> bool {
        let (MirOperationKind::Call(_), Some(contract)) = (operation.kind(), ContractCall::of(operation)) else {
            return false;
        };

        let mut promises = contract
            .behaviors
            .body()
            .predicate_guarantees()
            .iter()
            .filter(|predicate| is_trusted(predicate))
            .filter_map(|predicate| predicate.condition())
            .peekable();

        if promises.peek().is_none() {
            return false;
        }

        let Some(declared) = (self.terms.loans().rules.declared)(operation.kind()) else {
            return true;
        };

        // The result comes after the inputs, and nobody lends it to the call.
        let is_lent = |holder: SymbolOrdinal| matches!(declared.input(holder.raw()), InputBorrows::Lent { .. });

        promises.any(|promise| self.named_pointers(promise).into_iter().any(is_lent))
    }

    /// Returns the inputs, and the result after them, that hold the pointers which a condition's raw memory predicates
    /// speak of.
    fn named_pointers(&self, condition: ConstantTermId) -> Vec<SymbolOrdinal> {
        let mut pointers = Vec::new();
        let mut pending = vec![condition];

        while let Some(term) = pending.pop() {
            match self.constants.constant_term_data(term) {
                ConstantTermData::Typed { term, .. } => pending.push(*term),
                ConstantTermData::Unary { operand, .. } => pending.push(*operand),
                ConstantTermData::Binary { left, right, .. } => pending.extend([*left, *right]),
                ConstantTermData::PredicateCall { predicate, arguments }
                    if self.groups.types().memory_predicate(predicate.definition()).is_some() =>
                {
                    let pointer = arguments.first().expect("a raw memory predicate names its pointer first");

                    pointers.extend(self.holder(*pointer));
                }
                _ => {}
            }
        }

        pointers
    }

    /// Returns the input or the result that a value is a part of.
    fn holder(&self, mut value: ConstantTermId) -> Option<SymbolOrdinal> {
        loop {
            value = match self.constants.constant_term_data(value) {
                ConstantTermData::Typed { term, .. } => *term,
                ConstantTermData::Conversion { operand, .. } => *operand,
                ConstantTermData::Projection(projection) => projection.subject(),
                ConstantTermData::CallableArgument(ordinal) => return Some(*ordinal),
                _ => return None,
            };
        }
    }
}
