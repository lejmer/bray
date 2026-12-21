use bray_bound_tree::CheckedMemoryOperationKind;
use bray_ir::{MirMemoryOperation, MirOperand, MirOperationKind};
use bray_symbols::TypeId;

/// The storage that some code may change, besides the storage that it creates.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct WriteSet {
    inputs: WrittenInputs,
    /// Whether the code may change storage that its inputs don't lead to.
    outside: bool,
}

/// The inputs through which some code may change storage.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum WrittenInputs {
    /// The inputs at these positions, in order. The code may change whatever they lead to.
    Listed(Vec<u32>),
    /// Every input, through mutable borrows and owned values only.
    Mutable,
    /// Every input.
    All,
}

impl WriteSet {
    /// Returns the set of code that changes nothing.
    pub const fn nothing() -> Self {
        Self {
            inputs: WrittenInputs::Listed(Vec::new()),
            outside: false,
        }
    }

    /// Returns the set of code that may change what its inputs lead to through mutable borrows and owned values.
    pub const fn mutable_inputs() -> Self {
        Self { inputs: WrittenInputs::Mutable, outside: false }
    }

    /// Returns the set of code that nothing limits.
    pub const fn anything() -> Self {
        Self { inputs: WrittenInputs::All, outside: true }
    }

    /// Returns the set that a declaration lists: what the inputs at some positions lead to, and perhaps the storage
    /// outside the program.
    pub fn listed(inputs: impl IntoIterator<Item = u32>, external: bool) -> Self {
        let mut inputs = inputs.into_iter().collect::<Vec<_>>();

        inputs.sort_unstable();
        inputs.dedup();

        Self {
            inputs: WrittenInputs::Listed(inputs),
            outside: external,
        }
    }

    /// Whether the code changes nothing.
    pub(in crate::body) fn is_nothing(&self) -> bool {
        *self == Self::nothing()
    }

    /// Whether the code may change storage that its inputs don't lead to.
    pub const fn reaches_outside(&self) -> bool {
        self.outside
    }

    /// Whether the code may change everything that it reaches from any input, also what it finds behind a shared borrow.
    pub(in crate::body) const fn is_unlimited(&self) -> bool {
        self.outside && matches!(self.inputs, WrittenInputs::All)
    }

    /// Whether a declaration lists the inputs that the code may change.
    pub(in crate::body) const fn is_listed(&self) -> bool {
        matches!(self.inputs, WrittenInputs::Listed(_))
    }

    /// Whether the code changes what a shared borrow leads to, through a raw pointer or with an atomic operation.
    pub(in crate::body) const fn passes_shared_borrows(&self) -> bool {
        !matches!(self.inputs, WrittenInputs::Mutable)
    }

    /// Whether the code may change what the input at a position leads to.
    pub fn includes(&self, position: u32) -> bool {
        match &self.inputs {
            WrittenInputs::Listed(inputs) => inputs.binary_search(&position).is_ok(),
            WrittenInputs::Mutable | WrittenInputs::All => true,
        }
    }

    /// Visits the operands of an operation that lead the code it runs to what that code may change. An input of a
    /// callable with a listed write set comes with its position.
    pub(in crate::body) fn for_each_operand(
        &self,
        operation: &MirOperationKind,
        mut visit: impl FnMut(&MirOperand, Option<u32>),
    ) {
        match operation {
            MirOperationKind::Call(call) if self.is_listed() => {
                for argument in call.arguments() {
                    let position = call.input_position(argument);

                    if self.includes(position) {
                        visit(argument.value(), Some(position));
                    }
                }
            }
            // An operation that replaces a call takes its inputs in the order of the declaration.
            MirOperationKind::Memory(memory) if self.is_listed() => {
                for (operand, position) in memory.operands().iter().zip(0..) {
                    if self.includes(position) {
                        visit(operand, Some(position));
                    }
                }
            }
            operation => operation.for_each_operand(|operand| visit(operand, None)),
        }
    }
}

/// Returns the operands that say where a memory operation changes something, with their types.
pub(in crate::body) fn changed_operands(memory: &MirMemoryOperation) -> impl Iterator<Item = (&MirOperand, TypeId)> {
    let kind = memory.kind();
    let source = matches!(kind, CheckedMemoryOperationKind::Copy { .. }).then_some(0);

    memory
        .operands()
        .iter()
        .zip(memory.operand_types())
        .enumerate()
        .filter(move |(index, _)| !kind.takes_value(*index) && source != Some(*index))
        .map(|(_, (operand, ty))| (operand, *ty))
}
