use std::sync::Arc;

use bray_base::shared_slice;
use bray_symbols::{
    AnySymbolId, BorrowKind, ConstantBinaryOperation, ConstantCode, ConstantUnaryOperation, SemanticIds, SemanticValue,
    SymbolIds,
};

use super::{
    CheckedTemplateConstantUsage, CheckedTemplateDispatch, CheckedTemplateInputId, CheckedTemplateLoopBody,
    CheckedTemplateNodeId, CheckedTemplateShortCircuitKind, CheckedTemplateTemporaryId,
};

/// The checked callable and access capability selected for custom indexing.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct CheckedTemplateIndexCall<I: SemanticIds = SymbolIds> {
    /// The selected concrete fulfillment or constrained trait member.
    pub callable: I::Symbol<AnySymbolId>,
    /// The exact checked generic application.
    pub substitution: I::Substitution,
    /// The implicit receiver borrow and result-place capability.
    pub borrow_kind: BorrowKind,
    /// The exact checked witness source.
    pub dispatch: CheckedTemplateDispatch<I>,
}

/// The closed normalized operation vocabulary of a checked template.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum CheckedTemplateOperation<I: SemanticIds = SymbolIds> {
    /// A path with no normal value, established by checked control flow or entry requirements.
    #[semantic(tag = 21)]
    Unreachable,
    /// Evaluates a preceding operation before producing the following value.
    #[semantic(tag = 22)]
    Sequence {
        /// The operation whose result is discarded.
        before: CheckedTemplateNodeId,
        /// The result evaluated after the preceding operation completes.
        value: CheckedTemplateNodeId,
    },
    /// Captures an evaluated value before later operations can mutate its storage.
    #[semantic(tag = 27)]
    Snapshot {
        /// The value observed at this evaluation boundary.
        value: CheckedTemplateNodeId,
    },
    /// Replaces one inline component of the current value using an evaluated destination path.
    #[semantic(tag = 28)]
    Update {
        /// Current root, evaluated after the replacement expression.
        subject: CheckedTemplateNodeId,
        /// Root used when evaluating the destination.
        base: CheckedTemplateNodeId,
        /// Inline projection chain whose indices were evaluated before the replacement.
        component: CheckedTemplateNodeId,
        /// Replacement value.
        value: CheckedTemplateNodeId,
    },
    /// The current value bound by one enclosing loop kernel.
    #[semantic(tag = 30)]
    LoopValue {
        /// Initial value evaluated before the first condition.
        initial: CheckedTemplateNodeId,
    },
    /// Repeats one immutable checked body with explicit value bindings and committed owner outputs.
    #[semantic(tag = 31)]
    Loop {
        /// First node whose value belongs to an iteration's evaluation epoch.
        start: CheckedTemplateNodeId,
        /// Unique LoopValue nodes, in state-output ordinal order.
        bindings: Arc<[CheckedTemplateNodeId]>,
        /// Condition evaluated at entry and after each normal body completion.
        condition: CheckedTemplateNodeId,
        /// Body and its established completion protocol.
        body: CheckedTemplateLoopBody,
        /// Binding values committed after a normal body completion.
        next: Arc<[CheckedTemplateNodeId]>,
        /// Result after a false condition.
        completed: CheckedTemplateNodeId,
        /// Owner values after a false condition, including effects of that condition.
        outputs: Arc<[CheckedTemplateNodeId]>,
    },
    /// Reads one explicitly declared contextual or generic input.
    #[semantic(tag = 1)]
    Input(CheckedTemplateInputId),
    /// Materializes an already checked open or closed constant term.
    #[semantic(tag = 2)]
    Constant {
        /// The checked open or closed constant term.
        term: I::ConstantTerm,
        /// Materialization work no longer recoverable from a closed value.
        usage: CheckedTemplateConstantUsage,
    },
    /// Applies a selected unary constant operation.
    #[semantic(tag = 12)]
    Unary {
        /// Exact checked operation.
        operation: ConstantUnaryOperation,
        /// Operand evaluated before the operation.
        operand: CheckedTemplateNodeId,
    },
    /// Applies a selected binary constant operation.
    #[semantic(tag = 13)]
    Binary {
        /// Exact checked operation.
        operation: ConstantBinaryOperation,
        /// Left operand evaluated first.
        left: CheckedTemplateNodeId,
        /// Right operand evaluated second unless the operation short-circuits.
        right: CheckedTemplateNodeId,
    },
    /// Applies the source callable's typed unary machine operation.
    #[semantic(tag = 25)]
    MachineUnary {
        /// Exact checked operation.
        operation: ConstantUnaryOperation,
        /// Operand evaluated before the operation.
        operand: CheckedTemplateNodeId,
    },
    /// Applies the source callable's typed binary machine operation.
    #[semantic(tag = 26)]
    MachineBinary {
        /// Exact checked operation.
        operation: ConstantBinaryOperation,
        /// Left operand evaluated first.
        left: CheckedTemplateNodeId,
        /// Right operand evaluated second.
        right: CheckedTemplateNodeId,
    },
    /// Borrows one evaluated place with its checked capability.
    #[semantic(tag = 14)]
    Borrow {
        /// Exact borrow capability.
        kind: BorrowKind,
        /// Place evaluated before creating the borrow.
        operand: CheckedTemplateNodeId,
    },
    /// Reads a declaration-owned value through stable semantic identity.
    #[semantic(tag = 3)]
    Declaration {
        /// Selected declaration.
        declaration: I::Symbol<AnySymbolId>,
        /// Exact closed generic application when the declaration is selected explicitly.
        substitution: Option<I::Substitution>,
        /// The exact selected witness source when the declaration is a function of a trait's implementation.
        dispatch: Option<CheckedTemplateDispatch<I>>,
    },
    /// Applies one selected callable or predicate with deterministic argument order.
    #[semantic(tag = 4)]
    Call {
        /// The selected callable or predicate declaration.
        callable: I::Symbol<AnySymbolId>,
        /// Ordered generic arguments applied to the callable declaration.
        substitution: I::Substitution,
        /// Arguments in source evaluation order.
        arguments: Arc<[CheckedTemplateNodeId]>,
        /// Receiver-first parameter ordinal for each evaluated argument.
        ordinals: Arc<[u32]>,
        /// The receiver-first mutable inputs whose final state the caller reads.
        /// It is present, and may be empty, for a callable that isn't declared `const`.
        state_inputs: Option<Arc<[u32]>>,
        /// The memory that the call can change. The memory after the call is its only state output.
        memory: Option<CheckedTemplateNodeId>,
        /// Saved implementation declarations and generic applications in lookup priority order.
        #[expect(
            clippy::type_complexity,
            reason = "the SemanticValue derive reads the structure of this field from its spelled type, so an alias would hide it"
        )]
        implementation_witnesses: Arc<[(I::Symbol<AnySymbolId>, I::Substitution)]>,
        /// The exact selected witness source when dispatch requires one.
        dispatch: Option<CheckedTemplateDispatch<I>>,
    },
    /// Creates the value of a lambda expression.
    #[semantic(tag = 38)]
    Lambda(ConstantCode<I>),
    /// Calls the function that a callable value stands for.
    #[semantic(tag = 39)]
    CallValue {
        /// The callable value, evaluated before the arguments.
        callee: CheckedTemplateNodeId,
        /// Arguments in source evaluation order.
        arguments: Arc<[CheckedTemplateNodeId]>,
        /// Parameter ordinal for each evaluated argument.
        ordinals: Arc<[u32]>,
        /// The memory that the call can change. The memory after the call is its only state output.
        memory: Option<CheckedTemplateNodeId>,
    },
    /// Reads an operation's committed owner value after normal completion.
    #[semantic(tag = 29)]
    StateAfter {
        /// The invocation or control operation publishing this state.
        operation: CheckedTemplateNodeId,
        /// The owner's ordinal in the operation's state outputs.
        ordinal: u32,
    },
    /// Applies an already checked semantic conversion.
    #[semantic(tag = 5)]
    Convert {
        /// The converted value.
        value: CheckedTemplateNodeId,
        /// The checked destination type.
        target: I::Ty,
    },
    /// Constructs a tuple from values in element order.
    #[semantic(tag = 6)]
    Tuple(Arc<[CheckedTemplateNodeId]>),
    /// Constructs an array from values in element order.
    #[semantic(tag = 7)]
    Array(Arc<[CheckedTemplateNodeId]>),
    /// Copies one evaluated element across the checked result array extent.
    #[semantic(tag = 32)]
    RepeatedArray {
        /// The element evaluated once, including for an empty array.
        value: CheckedTemplateNodeId,
    },
    /// The element snapshot bound only while an array transform evaluates its body.
    #[semantic(tag = 23)]
    ArrayElement {
        /// The array supplying successive element values.
        subject: CheckedTemplateNodeId,
    },
    /// Evaluates one checked element computation for each element, in array order.
    #[semantic(tag = 24)]
    ArrayTransform {
        /// The array evaluated once before the first conversion.
        subject: CheckedTemplateNodeId,
        /// The element node bound separately for each body evaluation.
        element: CheckedTemplateNodeId,
        /// The converted element, whose computation is retained once.
        value: CheckedTemplateNodeId,
    },
    /// Constructs a nominal aggregate while evaluating fields in source order.
    #[semantic(tag = 17)]
    Construct {
        /// The selected active variant for a union. Struct construction has no variant.
        variant: Option<I::Symbol<AnySymbolId>>,
        /// Checked declaration-owned fields and their evaluated inputs.
        fields: Arc<[(I::Symbol<AnySymbolId>, CheckedTemplateNodeId)]>,
    },
    /// Projects a selected declaration-owned member from a value.
    #[semantic(tag = 8)]
    Project {
        /// The projected subject.
        subject: CheckedTemplateNodeId,
        /// The selected field, payload, or associated declaration.
        member: I::Symbol<AnySymbolId>,
    },
    /// Tests the active tag of a union without inspecting payload contents.
    #[semantic(tag = 19)]
    VariantTest {
        /// Evaluated union subject.
        subject: CheckedTemplateNodeId,
        /// Exact checked variant declaration.
        variant: I::Symbol<AnySymbolId>,
    },
    /// Observes the payload of a nullable value already established to be present.
    #[semantic(tag = 20)]
    NullableValue {
        /// Evaluated nullable subject.
        subject: CheckedTemplateNodeId,
    },
    /// Names the target of the borrow that the subject holds.
    #[semantic(tag = 33)]
    Target {
        /// The borrow whose target is named.
        subject: CheckedTemplateNodeId,
    },
    /// Projects a tuple component using its checked ordinal.
    #[semantic(tag = 18)]
    TupleElement {
        /// The projected tuple.
        subject: CheckedTemplateNodeId,
        /// The component's actual ordinal in the tuple type.
        index: bray_symbols::SymbolOrdinal,
    },
    /// Projects one element using the checked indexing operation.
    #[semantic(tag = 15)]
    Index {
        /// Selected custom access. Absence denotes the built-in operation.
        call: Option<Arc<CheckedTemplateIndexCall<I>>>,
        /// The indexed subject, evaluated first.
        subject: CheckedTemplateNodeId,
        /// The checked element index.
        index: CheckedTemplateNodeId,
    },
    /// Projects a half-open range using the checked indexing operation.
    #[semantic(tag = 16)]
    Slice {
        /// Selected custom access. Absence denotes the built-in operation.
        call: Option<Arc<CheckedTemplateIndexCall<I>>>,
        /// The sliced subject, evaluated first.
        subject: CheckedTemplateNodeId,
        /// Inclusive lower bound. Absence means the start of the subject.
        lower: Option<CheckedTemplateNodeId>,
        /// Exclusive upper bound. Absence means the end of the subject.
        upper: Option<CheckedTemplateNodeId>,
    },
    /// Evaluates a condition once and then exactly one selected branch.
    #[semantic(tag = 9)]
    Conditional {
        /// The condition evaluated before either branch.
        condition: CheckedTemplateNodeId,
        /// The result evaluated only when the condition is true.
        when_true: CheckedTemplateNodeId,
        /// The result evaluated only when the condition is false.
        when_false: CheckedTemplateNodeId,
        /// Committed owner values on each branch. Absence means that owner is inactive on that path.
        state_outputs: Arc<[(Option<CheckedTemplateNodeId>, Option<CheckedTemplateNodeId>)]>,
    },
    /// Evaluates the left operand and evaluates the right operand only when required.
    #[semantic(tag = 10)]
    ShortCircuit {
        /// The exact conjunction or disjunction evaluation rule.
        kind: CheckedTemplateShortCircuitKind,
        /// The operand evaluated first.
        left: CheckedTemplateNodeId,
        /// The operand evaluated conditionally.
        right: CheckedTemplateNodeId,
    },
    /// Reads one explicitly materialized template-local temporary.
    #[semantic(tag = 11)]
    Temporary(CheckedTemplateTemporaryId),
    /// The memory at the start of a body: the caller's variables, and the variables of this body, which have no value
    /// yet. Only variables that a mutable borrow can name live in memory.
    #[semantic(tag = 34)]
    Memory {
        /// The number of variables of this body.
        cells: u32,
    },
    /// The place of a variable of this body.
    #[semantic(tag = 35)]
    Cell {
        /// The number of the variable in this body.
        cell: u32,
    },
    /// Reads the value at a place.
    #[semantic(tag = 36)]
    Load {
        /// The memory that is read.
        memory: CheckedTemplateNodeId,
        /// The mutable borrow that names the place.
        place: CheckedTemplateNodeId,
    },
    /// The memory after the value at a place is replaced.
    #[semantic(tag = 37)]
    Store {
        /// The memory before the change.
        memory: CheckedTemplateNodeId,
        /// The mutable borrow that names the place.
        place: CheckedTemplateNodeId,
        /// The new value.
        value: CheckedTemplateNodeId,
    },
}

impl<I: SemanticIds> CheckedTemplateOperation<I> {
    /// Returns the subject of an inline value projection, excluding indirection and custom access.
    pub fn inline_projection_subject(&self) -> Option<CheckedTemplateNodeId> {
        match self {
            Self::Project { subject, .. }
            | Self::TupleElement { subject, .. }
            | Self::NullableValue { subject }
            | Self::Index { subject, call: None, .. } => Some(*subject),
            _ => None,
        }
    }

    /// Checks a component path in an already topologically ordered graph.
    pub fn is_inline_component<'a>(
        base: CheckedTemplateNodeId,
        mut component: CheckedTemplateNodeId,
        mut operation: impl FnMut(CheckedTemplateNodeId) -> Option<&'a Self>,
    ) -> bool
    where
        Self: 'a,
    {
        while component != base {
            let Some(subject) = operation(component).and_then(Self::inline_projection_subject) else {
                return false;
            };

            if subject.raw() >= component.raw() {
                return false;
            }

            component = subject;
        }

        true
    }

    /// Creates a selected callable or predicate application with stable argument order.
    pub fn call(
        callable: I::Symbol<AnySymbolId>,
        substitution: I::Substitution,
        arguments: impl IntoIterator<Item = CheckedTemplateNodeId>,
        dispatch: Option<CheckedTemplateDispatch<I>>,
    ) -> Self {
        let arguments = shared_slice(arguments);

        let ordinals = (0..arguments.len())
            .map(|ordinal| u32::try_from(ordinal).expect("checked template call fits its ordinal table"))
            .collect::<Vec<_>>();

        Self::Call {
            callable,
            substitution,
            arguments,
            ordinals: shared_slice(ordinals),
            state_inputs: None,
            memory: None,
            implementation_witnesses: Arc::from([]),
            dispatch,
        }
    }

    /// Retains source evaluation order independently of the selected parameter mapping.
    pub fn ordered_call(
        callable: I::Symbol<AnySymbolId>,
        substitution: I::Substitution,
        arguments: impl IntoIterator<Item = CheckedTemplateNodeId>,
        ordinals: impl IntoIterator<Item = u32>,
        dispatch: Option<CheckedTemplateDispatch<I>>,
    ) -> Self {
        Self::Call {
            callable,
            substitution,
            arguments: shared_slice(arguments),
            ordinals: shared_slice(ordinals),
            state_inputs: None,
            memory: None,
            implementation_witnesses: Arc::from([]),
            dispatch,
        }
    }

    /// Retains concrete implementation choices independently of the callable's dispatch route.
    pub fn with_implementation_witnesses(
        mut self,
        witnesses: impl IntoIterator<Item = (I::Symbol<AnySymbolId>, I::Substitution)>,
    ) -> Self {
        let Self::Call { implementation_witnesses, .. } = &mut self else {
            panic!("only invocation operations retain implementation witnesses");
        };

        *implementation_witnesses = shared_slice(witnesses);

        self
    }

    /// Returns the value snapshot supplying one declared mutable call input.
    pub fn state_argument(&self, ordinal: u32) -> Option<CheckedTemplateNodeId> {
        let Self::Call {
            state_inputs: Some(inputs), arguments, ordinals, ..
        } = self
        else {
            return None;
        };

        if inputs.binary_search(&ordinal).is_err() {
            return None;
        }

        ordinals
            .iter()
            .position(|actual| *actual == ordinal)
            .and_then(|index| arguments.get(index))
            .copied()
    }

    /// Returns the defining values for one committed state output.
    pub fn state_output_nodes(
        &self,
        ordinal: u32,
    ) -> Option<(Option<CheckedTemplateNodeId>, Option<CheckedTemplateNodeId>)> {
        match self {
            Self::Call { memory: Some(memory), .. } | Self::CallValue { memory: Some(memory), .. } => {
                (ordinal == 0).then_some((Some(*memory), None))
            }
            Self::Call { .. } => self.state_argument(ordinal).map(|value| (Some(value), None)),
            Self::Conditional { state_outputs, .. } => state_outputs.get(usize::try_from(ordinal).ok()?).copied(),
            Self::Loop { next, outputs, .. } => {
                let index = usize::try_from(ordinal).ok()?;

                Some((Some(*next.get(index)?), Some(*outputs.get(index)?)))
            }
            _ => None,
        }
    }

    /// Makes the final state of these mutable inputs available to the caller.
    pub fn with_state_inputs(mut self, inputs: impl IntoIterator<Item = u32>) -> Self {
        let Self::Call { state_inputs, .. } = &mut self else {
            panic!("mutable input state belongs to a checked call");
        };

        *state_inputs = Some(shared_slice(inputs));

        self
    }

    /// Lets the call read and change the caller's memory.
    pub fn with_memory(mut self, memory: Option<CheckedTemplateNodeId>) -> Self {
        let (Self::Call { memory: current, .. } | Self::CallValue { memory: current, .. }) = &mut self else {
            panic!("only a call reads and changes the memory of its caller");
        };

        *current = memory;

        self
    }

    /// Creates an ordered tuple construction.
    pub fn tuple(elements: impl IntoIterator<Item = CheckedTemplateNodeId>) -> Self {
        Self::Tuple(shared_slice(elements))
    }

    /// Creates an ordered array construction.
    pub fn array(elements: impl IntoIterator<Item = CheckedTemplateNodeId>) -> Self {
        Self::Array(shared_slice(elements))
    }

    /// Creates a field-identified product construction in evaluation order.
    pub fn construct(
        variant: Option<I::Symbol<AnySymbolId>>,
        fields: impl IntoIterator<Item = (I::Symbol<AnySymbolId>, CheckedTemplateNodeId)>,
    ) -> Self {
        Self::Construct { variant, fields: shared_slice(fields) }
    }

    /// Rebinds operand identities when applying a checked graph to existing inputs.
    pub fn map_node_references(&mut self, mut map: impl FnMut(CheckedTemplateNodeId) -> CheckedTemplateNodeId) {
        match self {
            Self::Call { arguments, memory, .. } => {
                for argument in Arc::make_mut(arguments).iter_mut().chain(memory) {
                    *argument = map(*argument);
                }
            }
            Self::CallValue { callee, arguments, memory, .. } => {
                *callee = map(*callee);

                for argument in Arc::make_mut(arguments).iter_mut().chain(memory) {
                    *argument = map(*argument);
                }
            }
            Self::Tuple(arguments) | Self::Array(arguments) => {
                for argument in Arc::make_mut(arguments) {
                    *argument = map(*argument);
                }
            }
            Self::Load { memory, place } => {
                *memory = map(*memory);
                *place = map(*place);
            }
            Self::Store { memory, place, value } => {
                *memory = map(*memory);
                *place = map(*place);
                *value = map(*value);
            }
            Self::Construct { fields, .. } => {
                for field in Arc::make_mut(fields) {
                    // The applied graph owns new operand identities while sharing stable declarations.
                    *field = (field.0.clone(), map(field.1));
                }
            }
            Self::ArrayTransform { subject, element, value } => {
                *subject = map(*subject);
                *element = map(*element);
                *value = map(*value);
            }
            Self::LoopValue { initial } => *initial = map(*initial),
            Self::Loop {
                start,
                bindings,
                condition,
                body,
                next,
                completed,
                outputs,
            } => {
                *start = map(*start);

                for value in Arc::make_mut(bindings)
                    .iter_mut()
                    .chain(Arc::make_mut(next))
                    .chain(Arc::make_mut(outputs))
                {
                    *value = map(*value);
                }

                *condition = map(*condition);
                *body = body.map(&mut map);
                *completed = map(*completed);
            }
            Self::RepeatedArray { value } => *value = map(*value),
            Self::ArrayElement { subject } => *subject = map(*subject),
            Self::Sequence { before, value } => {
                *before = map(*before);
                *value = map(*value);
            }
            Self::Update { subject, base, component, value } => {
                *subject = map(*subject);
                *base = map(*base);
                *component = map(*component);
                *value = map(*value);
            }
            Self::StateAfter { operation, .. } => *operation = map(*operation),
            Self::Snapshot { value } | Self::Convert { value, .. } => *value = map(*value),
            Self::Unary { operand, .. } | Self::MachineUnary { operand, .. } | Self::Borrow { operand, .. } => {
                *operand = map(*operand)
            }
            Self::Binary { left, right, .. }
            | Self::MachineBinary { left, right, .. }
            | Self::ShortCircuit { left, right, .. } => {
                *left = map(*left);
                *right = map(*right);
            }
            Self::VariantTest { subject, .. }
            | Self::Project { subject, .. }
            | Self::TupleElement { subject, .. }
            | Self::NullableValue { subject }
            | Self::Target { subject } => *subject = map(*subject),
            Self::Index { subject, index, .. } => {
                *subject = map(*subject);
                *index = map(*index);
            }
            Self::Slice { subject, lower, upper, .. } => {
                *subject = map(*subject);

                for bound in [lower, upper].into_iter().flatten() {
                    *bound = map(*bound);
                }
            }
            Self::Conditional { condition, when_true, when_false, state_outputs } => {
                *condition = map(*condition);
                *when_true = map(*when_true);
                *when_false = map(*when_false);

                for (when_true, when_false) in Arc::make_mut(state_outputs) {
                    *when_true = when_true.map(&mut map);
                    *when_false = when_false.map(&mut map);
                }
            }
            Self::Unreachable
            | Self::Input(_)
            | Self::Constant { .. }
            | Self::Declaration { .. }
            | Self::Lambda(_)
            | Self::Memory { .. }
            | Self::Cell { .. }
            | Self::Temporary(_) => {}
        }
    }

    /// Visits direct node dependencies in evaluation order, including conditional branches.
    pub fn try_for_each_node_reference<E>(
        &self,
        mut visit: impl FnMut(CheckedTemplateNodeId) -> Result<(), E>,
    ) -> Result<(), E> {
        match self {
            Self::Call { arguments, memory, .. } => {
                for argument in arguments.iter().chain(memory) {
                    visit(*argument)?;
                }
            }
            Self::CallValue { callee, arguments, memory, .. } => {
                visit(*callee)?;

                for argument in arguments.iter().chain(memory) {
                    visit(*argument)?;
                }
            }
            Self::Tuple(arguments) | Self::Array(arguments) => {
                for argument in arguments.iter() {
                    visit(*argument)?;
                }
            }
            Self::Load { memory, place } => {
                visit(*memory)?;
                visit(*place)?;
            }
            Self::Store { memory, place, value } => {
                visit(*memory)?;
                visit(*place)?;
                visit(*value)?;
            }
            Self::Construct { fields, .. } => {
                for field in fields.iter() {
                    visit(field.1)?;
                }
            }
            Self::ArrayTransform { subject, element, value } => {
                visit(*subject)?;
                visit(*element)?;
                visit(*value)?;
            }
            Self::LoopValue { initial } => visit(*initial)?,
            Self::Loop {
                bindings,
                condition,
                body,
                next,
                completed,
                outputs,
                ..
            } => {
                for binding in bindings.iter() {
                    visit(*binding)?;
                }

                visit(*condition)?;
                visit(body.node())?;

                for value in next.iter().chain(outputs.iter()) {
                    visit(*value)?;
                }

                visit(*completed)?;
            }
            Self::RepeatedArray { value } => visit(*value)?,
            Self::ArrayElement { subject } => visit(*subject)?,
            Self::Sequence { before, value } => {
                visit(*before)?;
                visit(*value)?;
            }
            Self::Update { subject, base, component, value } => {
                visit(*base)?;
                visit(*component)?;
                visit(*value)?;
                visit(*subject)?;
            }
            Self::StateAfter { operation, .. } => visit(*operation)?,
            Self::Snapshot { value } | Self::Convert { value, .. } => visit(*value)?,
            Self::Unary { operand, .. } | Self::MachineUnary { operand, .. } | Self::Borrow { operand, .. } => {
                visit(*operand)?
            }
            Self::Binary { left, right, .. } | Self::MachineBinary { left, right, .. } => {
                visit(*left)?;
                visit(*right)?;
            }
            Self::VariantTest { subject, .. }
            | Self::Project { subject, .. }
            | Self::TupleElement { subject, .. }
            | Self::NullableValue { subject }
            | Self::Target { subject } => visit(*subject)?,
            Self::Index { subject, index, .. } => {
                visit(*subject)?;
                visit(*index)?;
            }
            Self::Slice { subject, lower, upper, .. } => {
                visit(*subject)?;

                for bound in [lower, upper].into_iter().flatten() {
                    visit(*bound)?;
                }
            }
            Self::Conditional { condition, when_true, when_false, state_outputs } => {
                visit(*condition)?;
                visit(*when_true)?;
                visit(*when_false)?;

                for value in state_outputs.iter().flat_map(|(left, right)| [*left, *right]).flatten() {
                    visit(value)?;
                }
            }
            Self::ShortCircuit { left, right, .. } => {
                visit(*left)?;
                visit(*right)?;
            }
            Self::Unreachable
            | Self::Input(_)
            | Self::Constant { .. }
            | Self::Declaration { .. }
            | Self::Lambda(_)
            | Self::Memory { .. }
            | Self::Cell { .. }
            | Self::Temporary(_) => {}
        }

        Ok(())
    }
}
