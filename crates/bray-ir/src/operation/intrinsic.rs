use std::sync::Arc;

use bray_base::shared_slice;
use bray_bound_tree::CheckedMemoryOperationKind;
use bray_symbols::{CallableInstanceData, CallablePhaseBehaviors, TypeId};

use crate::{MirCallableReference, MirConstantCall, MirOperand, MirPlace, MirPlaceEffect};

/// Compiler-provided UTF-8 text behavior selected for one call.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum MirTextOperationKind {
    /// Count Unicode scalar values.
    ScalarCount,
    /// Test whether text is empty.
    IsEmpty,
    /// Compare text values for equality.
    Equals,
    /// Order text values by their code points from the start.
    Compare,
    /// Select one Unicode scalar by scalar index.
    ScalarAt,
    /// Copy one half-open scalar range into owned text.
    ScalarSlice,
    /// Borrow the underlying valid UTF-8 bytes.
    Utf8,
    /// Validate and copy borrowed UTF-8 bytes into owned text.
    FromUtf8,
    /// Return a character's Unicode scalar value.
    CharacterScalarValue,
    /// Construct a character from a valid Unicode scalar value.
    CharacterFromScalarValue,
    /// Return a character's UTF-8 encoded length.
    CharacterUtf8Length,
    /// Return one byte from a character's UTF-8 encoding.
    CharacterUtf8Byte,
    /// Test whether a character is alphabetic.
    CharacterIsAlphabetic,
    /// Test whether a character is numeric.
    CharacterIsNumeric,
    /// Test whether a character is whitespace.
    CharacterIsWhitespace,
    /// Release one owned text storage reference.
    Release,
}

/// One explicit UTF-8 text operation with evaluated operands.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct MirTextOperation {
    kind: MirTextOperationKind,
    pub(crate) operands: Arc<[MirOperand]>,
    operand_types: Arc<[TypeId]>,
    result_type: Option<TypeId>,
}

impl MirTextOperation {
    /// Creates one text operation in evaluation order.
    pub fn new(
        kind: MirTextOperationKind,
        operands: impl IntoIterator<Item = MirOperand>,
        operand_types: impl IntoIterator<Item = TypeId>,
        result_type: Option<TypeId>,
    ) -> Self {
        Self {
            kind,
            operands: shared_slice(operands),
            operand_types: shared_slice(operand_types),
            result_type,
        }
    }

    /// Returns the selected text behavior.
    pub const fn kind(&self) -> MirTextOperationKind {
        self.kind
    }

    /// Returns evaluated operands in declaration order.
    pub fn operands(&self) -> &[MirOperand] {
        &self.operands
    }

    /// Returns selected operand types in declaration order.
    pub fn operand_types(&self) -> &[TypeId] {
        &self.operand_types
    }

    /// Returns the exact operation result type.
    pub const fn result_type(&self) -> Option<TypeId> {
        self.result_type
    }
}

/// One explicit compiler-provided memory operation with evaluated operands.
///
/// Buffer release frees an already resolved prefix's backing. Buffer replacement
/// transfers representation into an already emptied destination. Source lowering
/// resolves their owner obligations through the shared lifecycle before either effect.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct MirMemoryOperation {
    kind: CheckedMemoryOperationKind,
    pub(crate) operands: Arc<[MirOperand]>,
    operand_types: Arc<[TypeId]>,
    result_type: Option<TypeId>,
    inline_assembly_symbols: Arc<[MirCallableReference]>,
    accessed: Option<MirPlace>,
    contract: Option<MirOperationContract>,
}

/// The contract of the function whose call an operation replaces.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct MirOperationContract {
    callable: CallableInstanceData,
    behaviors: Arc<CallablePhaseBehaviors>,
    inputs: usize,
    constant: Option<Arc<MirConstantCall>>,
}

impl MirOperationContract {
    /// Keeps the contract of a function with this many parameters.
    pub const fn new(callable: CallableInstanceData, behaviors: Arc<CallablePhaseBehaviors>, inputs: usize) -> Self {
        Self { callable, behaviors, inputs, constant: None }
    }

    /// Keeps which `const` function the call selected, if it selected one.
    pub fn with_constant(mut self, constant: Option<MirConstantCall>) -> Self {
        self.constant = constant.map(Arc::new);

        self
    }

    /// Returns which `const` function the call selected, if it selected one.
    pub fn constant(&self) -> Option<&MirConstantCall> {
        self.constant.as_deref()
    }

    /// Returns the function that states the contract.
    pub const fn callable(&self) -> CallableInstanceData {
        self.callable
    }

    /// Returns what the function requires and promises, for the generic arguments of the call.
    pub fn behaviors(&self) -> &CallablePhaseBehaviors {
        &self.behaviors
    }

    /// Returns the number of the function's parameters.
    pub const fn inputs(&self) -> usize {
        self.inputs
    }
}

impl MirMemoryOperation {
    /// Creates one memory operation in evaluation order.
    pub fn new(
        kind: CheckedMemoryOperationKind,
        operands: impl IntoIterator<Item = MirOperand>,
        operand_types: impl IntoIterator<Item = TypeId>,
        result_type: Option<TypeId>,
    ) -> Self {
        Self {
            kind,
            operands: shared_slice(operands),
            operand_types: shared_slice(operand_types),
            result_type,
            inline_assembly_symbols: Arc::from([]),
            accessed: None,
            contract: None,
        }
    }

    /// Keeps the contract of the function whose call this operation replaces.
    pub fn with_contract(mut self, contract: MirOperationContract) -> Self {
        self.contract = Some(contract);

        self
    }

    /// Returns the contract of the function whose call this operation replaces. An operation that the compiler adds
    /// itself has none.
    pub const fn contract(&self) -> Option<&MirOperationContract> {
        self.contract.as_ref()
    }

    /// Retains closed callable symbols referenced by assembly operands in descriptor order.
    pub fn with_inline_assembly_symbols(mut self, symbols: impl IntoIterator<Item = MirCallableReference>) -> Self {
        self.inline_assembly_symbols = shared_slice(symbols);

        self
    }

    /// Native word operation that this operation calls. Checking admits only 32-bit storage for it.
    pub const fn atomic_word_runtime_role(&self) -> Option<bray_runtime_interface::RuntimeAbiRole> {
        use bray_runtime_interface::RuntimeAbiRole;

        match self.kind {
            CheckedMemoryOperationKind::AtomicWait { .. } => Some(RuntimeAbiRole::AtomicWordWait),
            CheckedMemoryOperationKind::AtomicNotify { all: true, .. } => Some(RuntimeAbiRole::AtomicWordNotifyAll),
            CheckedMemoryOperationKind::AtomicNotify { all: false, .. } => Some(RuntimeAbiRole::AtomicWordNotifyOne),
            _ => None,
        }
    }

    /// Returns native runtime dependencies of the selected memory behavior.
    pub fn runtime_roles(&self) -> impl Iterator<Item = bray_runtime_interface::RuntimeAbiRole> {
        self.atomic_word_runtime_role().into_iter()
    }

    /// Returns how the operation changes whether the storage behind its pointer, its first operand, holds a value.
    /// `None` means that it leaves that as it is, or that it reaches no single value.
    pub const fn pointee_effect(&self) -> Option<MirPlaceEffect> {
        if self.kind.moving_read_type().is_some() {
            Some(MirPlaceEffect::Move)
        } else if self.kind.is_raw_write() {
            Some(MirPlaceEffect::Initialize)
        } else {
            None
        }
    }

    /// Returns the place of the body that the operation's pointer addresses, when the flow checker found it. The
    /// operation moves that place's value out or stores a value in it.
    pub const fn accessed(&self) -> Option<&MirPlace> {
        self.accessed.as_ref()
    }

    pub(crate) fn set_accessed(&mut self, accessed: Option<MirPlace>) {
        self.accessed = accessed;
    }

    /// Returns the checked memory behavior.
    pub const fn kind(&self) -> &CheckedMemoryOperationKind {
        &self.kind
    }

    /// Returns evaluated operands in declaration order.
    pub fn operands(&self) -> &[MirOperand] {
        &self.operands
    }

    /// Returns the selected parameter types in declaration order.
    pub fn operand_types(&self) -> &[TypeId] {
        &self.operand_types
    }

    /// Returns the selected result type when the operation produces a value.
    pub const fn result_type(&self) -> Option<TypeId> {
        self.result_type
    }

    /// Returns closed callable symbols referenced by assembly operands in descriptor order.
    pub fn inline_assembly_symbols(&self) -> &[MirCallableReference] {
        &self.inline_assembly_symbols
    }
}
