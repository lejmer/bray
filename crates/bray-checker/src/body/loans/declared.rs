use std::sync::Arc;

use bray_ir::{MirCall, MirCallArgument};
use bray_symbols::TypeId;

/// What a declaration says about the borrows in one of its inputs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InputBorrows {
    /// The input isn't taken by borrow. The callee owns what it gets, so it can return it and store it.
    Owned,
    /// The call lends a borrow. The callee can't store it, and the result holds it only when it is `kept`.
    Lent {
        /// Whether the result can keep the borrow.
        kept: bool,
    },
}

/// What a declaration says about the borrows in its inputs.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeclaredBorrows {
    /// The receiver, which only a member has.
    pub receiver: Option<InputBorrows>,
    /// The parameters in declaration order.
    pub parameters: Box<[InputBorrows]>,
    /// Whether the result can contain a future or a task. Its completion value may then hold what the result keeps.
    pub completes_later: bool,
}

impl DeclaredBorrows {
    pub(super) fn of(&self, argument: &MirCallArgument) -> InputBorrows {
        match argument {
            MirCallArgument::Receiver { .. } => self.receiver.expect("a call with a receiver calls a member"),
            MirCallArgument::Explicit { ordinal, .. } => usize::try_from(*ordinal)
                .ok()
                .and_then(|ordinal| self.parameters.get(ordinal))
                .copied()
                // A variadic argument has no parameter.
                .unwrap_or(InputBorrows::Owned),
        }
    }
}

/// What the loans of a body need to know about its types and callees.
#[derive(Clone, Copy)]
pub struct BorrowRules<'body> {
    /// Whether a value of a type can contain a borrow.
    pub carries_borrows: &'body dyn Fn(TypeId) -> bool,
    /// What the callee of a call declares. Without a known declaration the callee may return and store whatever it
    /// gets.
    pub declared: &'body dyn Fn(&MirCall) -> Option<Arc<DeclaredBorrows>>,
}
