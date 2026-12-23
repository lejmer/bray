use bray_bound_tree::CheckedMemoryOperationKind;
use bray_ir::{MirFieldReference, MirMemoryOperation, MirOperand, MirOperationKind, MirProjection, MirProjectionKind};
use bray_symbols::{AccessPath, AccessPathRoot, AccessPathStep, StaticReferenceSelection, TypeId};

/// The storage that some code may change, besides the storage that it creates.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct WriteSet {
    inputs: WrittenInputs,
    outside: OutsideStorage,
}

/// The storage that some code may change without an input that leads to it.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum OutsideStorage {
    /// The parts of statics that these entries name, and the storage outside the program when it is `external`.
    Listed {
        statics: Vec<AccessPath>,
        external: bool,
    },
    /// Every static, and the storage outside the program.
    All,
}

impl OutsideStorage {
    const NOTHING: Self = Self::Listed { statics: Vec::new(), external: false };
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
            outside: OutsideStorage::NOTHING,
        }
    }

    /// Returns the set of code that may change what its inputs lead to through mutable borrows and owned values.
    pub const fn mutable_inputs() -> Self {
        Self {
            inputs: WrittenInputs::Mutable,
            outside: OutsideStorage::NOTHING,
        }
    }

    /// Returns the set of code that nothing limits.
    pub const fn anything() -> Self {
        Self {
            inputs: WrittenInputs::All,
            outside: OutsideStorage::All,
        }
    }

    /// Returns the set that a declaration lists: what the inputs at some positions lead to, perhaps the storage outside
    /// the program, and what some entries with a static as their root lead to.
    pub fn listed(
        inputs: impl IntoIterator<Item = u32>,
        external: bool,
        statics: impl IntoIterator<Item = AccessPath>,
    ) -> Self {
        let mut inputs = inputs.into_iter().collect::<Vec<_>>();

        inputs.sort_unstable();
        inputs.dedup();

        Self {
            inputs: WrittenInputs::Listed(inputs),
            outside: OutsideStorage::Listed { statics: statics.into_iter().collect(), external },
        }
    }

    /// Whether the code changes nothing.
    pub(in crate::flow) fn is_nothing(&self) -> bool {
        *self == Self::nothing()
    }

    /// Whether the code may change storage that its inputs don't lead to.
    pub fn reaches_outside(&self) -> bool {
        self.outside != OutsideStorage::NOTHING
    }

    /// Whether the code may change the storage outside the program.
    pub(in crate::flow) const fn includes_external(&self) -> bool {
        matches!(
            self.outside,
            OutsideStorage::All | OutsideStorage::Listed { external: true, .. }
        )
    }

    /// Whether the code may change whatever other code can change without an input that leads to it.
    pub(in crate::flow) fn includes_outside(&self, other: &Self) -> bool {
        match (&self.outside, &other.outside) {
            (OutsideStorage::All, _) => true,
            (_, OutsideStorage::All) => false,
            (
                OutsideStorage::Listed { statics, external },
                OutsideStorage::Listed { statics: named, external: other },
            ) => (*external || !other) && named.iter().all(|path| statics.iter().any(|allowed| allowed.covers(path))),
        }
    }

    /// Whether the code may change what a part of a static leads to.
    pub(in crate::flow) fn includes_static(
        &self,
        reference: &StaticReferenceSelection,
        part: &[MirProjection],
    ) -> bool {
        match &self.outside {
            OutsideStorage::All => true,
            OutsideStorage::Listed { statics, .. } => statics.iter().any(|path| names_static(path, reference, part)),
        }
    }

    /// Whether the code may change everything that it reaches from any input, also what it finds behind a shared borrow.
    pub(in crate::flow) const fn is_unlimited(&self) -> bool {
        matches!((&self.inputs, &self.outside), (WrittenInputs::All, OutsideStorage::All))
    }

    /// Whether a declaration lists the inputs that the code may change.
    pub(in crate::flow) const fn is_listed(&self) -> bool {
        matches!(self.inputs, WrittenInputs::Listed(_))
    }

    /// Whether the code changes what a shared borrow leads to, through a raw pointer or with an atomic operation.
    pub(in crate::flow) const fn passes_shared_borrows(&self) -> bool {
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
    pub(in crate::flow) fn for_each_operand(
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
pub(in crate::flow) fn changed_operands(memory: &MirMemoryOperation) -> impl Iterator<Item = (&MirOperand, TypeId)> {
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

/// Whether a clause entry names a static, and a part of it lies within what the entry selects.
pub(super) fn names_static(entry: &AccessPath, reference: &StaticReferenceSelection, part: &[MirProjection]) -> bool {
    let AccessPathRoot::Static(declaration, arguments) = *entry.root() else {
        return false;
    };

    declaration == reference.template().declaration()
        && arguments.is_none_or(|arguments| arguments == reference.substitution())
        && leads_to(entry.steps(), part)
}

/// Whether a part lies within what the steps of a clause entry select from the same storage.
///
/// A step through a borrow or a box is written only where the entry selects the target itself.
fn leads_to(steps: &[AccessPathStep], part: &[MirProjection]) -> bool {
    let is_target =
        |kind: &MirProjectionKind| matches!(kind, MirProjectionKind::Dereference | MirProjectionKind::OwnedTarget);

    let mut part = part.iter().map(MirProjection::kind).peekable();

    steps.iter().all(|step| {
        if !matches!(step, AccessPathStep::Target) {
            while part.next_if(|kind| is_target(kind)).is_some() {}
        }

        match (step, part.next()) {
            (AccessPathStep::Field(field), Some(MirProjectionKind::Field(MirFieldReference::Struct(selected)))) => {
                field == selected
            }
            (AccessPathStep::TupleElement(index), Some(MirProjectionKind::TupleField(selected))) => {
                index.raw() == *selected
            }
            (AccessPathStep::Target, Some(kind)) => is_target(kind),
            (
                AccessPathStep::Element | AccessPathStep::Range,
                Some(
                    MirProjectionKind::Index(_)
                    | MirProjectionKind::Slice { .. }
                    | MirProjectionKind::ElementFromStart(_)
                    | MirProjectionKind::ElementFromEnd(_),
                ),
            ) => true,
            _ => false,
        }
    })
}
