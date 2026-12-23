use bray_bound_tree::{BoundOperator, CheckedMemoryOperationKind, ConversionTarget, StorageProjection};
use bray_ir::{
    MirAsyncOperation, MirBlockId, MirCall, MirCallArgument, MirCallTarget, MirConstantCall, MirFrameInitializer,
    MirMemoryOperation, MirOperand, MirOperation, MirOperationContract, MirOperationId, MirOperationKind, MirPlace,
    MirValueId,
};
use bray_symbols::{
    BorrowKind, CallableInstanceData, CallablePhaseBehaviors, ConstantTermId, PredicateDomain,
    PredicateSemanticSummary, SemanticValueStoreError, SymbolOrdinal, TypeData,
};
use num_bigint::BigInt;

use super::find::{BodyPremises, Fact, KnownFacts, OperationFacts};
use super::promises::{all_of, integer};
use super::requirements::{DecidedValues, ValueChecks};
use super::results::declared_call_result;
use crate::ExecutionCondition;
use crate::body::accesses::source;
use crate::body::completion::{Completion, completion_at};
use crate::body::dataflow::BodyLocation;
use crate::body::loans::is_behind_reference;
use crate::body::obligations::needs_proof;
use crate::body::suspension::ObservedTask;
use crate::body::terms::{ArgumentTerm, TermsAt, calculates_exactly};
use crate::body::unproven::{UnprovenPostcondition, UnprovenRequirement};
use crate::body::values::TypeRequirement;
use crate::execution_guarantees::parts::{follow, part_of, part_within};
use crate::execution_guarantees::{Facts, Range, decode_completion, decode_condition};

/// What one block says and leaves unproven.
pub(super) struct FoundInBlock {
    pub(super) operations: Vec<OperationFacts>,
    pub(super) unproven: Vec<UnprovenRequirement>,
    pub(super) postconditions: Vec<UnprovenPostcondition>,
    pub(super) values: DecidedValues,
    /// Each condition that the block asked about without a proof.
    pub(super) failed: Vec<ExecutionCondition>,
    /// The calls that the block makes frames for, which complete where the body awaits them.
    pub(super) frames: Vec<StartedCall>,
}

/// Finds what the operations of one block say, and decides what its calls require.
pub(super) struct BlockPass<'pass, 'body> {
    pub(super) premises: &'pass BodyPremises<'body>,
    pub(super) known: &'pass KnownFacts,
    pub(super) block: MirBlockId,
    operations: Vec<OperationFacts>,
    unproven: Vec<UnprovenRequirement>,
    postconditions: Vec<UnprovenPostcondition>,
    pub(super) values: ValueChecks<'pass, 'body>,
    pub(super) failed: Vec<ExecutionCondition>,
    /// What holds so far. Most blocks prove nothing, so the first proof collects it.
    pub(super) facts: Option<Facts>,
    /// A call that the pass just visited. What it promises speaks of what its arguments hold after it.
    started: Option<StartedCall>,
    frames: Vec<StartedCall>,
}

/// A call that has started, with what its arguments were then.
#[derive(Clone)]
pub(super) struct StartedCall {
    pub(super) operation: MirOperationId,
    /// The operation after which the call has completed, and whose result is the call's. The call of an async callable
    /// completes where the body awaits its frame.
    completion: MirOperationId,
    arguments: Vec<ArgumentTerm>,
    /// The task through which the body observes the call, which completed only where the run result says so.
    observed: Option<ObservedTask>,
}

impl StartedCall {
    pub(super) fn new(id: MirOperationId, operation: &MirOperation, terms: &TermsAt<'_>) -> Self {
        // A call gets a value that it is passed for its own run, and its declaration says what it keeps. So a value of
        // the body passed by copy is the same value to the call, with the same owner. A copy of what a reference
        // reaches is a value of its own.
        let arguments = call_operands(operation)
            .into_iter()
            .map(|argument| match argument {
                Some(MirOperand::Copy(place)) if !is_behind_reference(place.projections()) => {
                    terms.argument(&MirOperand::Move(place.clone()))
                }
                Some(argument) => terms.argument(argument),
                None => ArgumentTerm::unknown(),
            })
            .collect();

        Self {
            operation: id,
            completion: id,
            arguments,
            observed: None,
        }
    }

    /// Returns the call of a frame, which completes where the body awaits the frame.
    pub(super) fn awaited(&self, completion: MirOperationId) -> Self {
        Self { completion, ..self.clone() }
    }

    /// Returns the call of a frame that a task runs, which completes where the body awaits an observation of the task.
    pub(super) fn observed(&self, completion: MirOperationId, task: ObservedTask) -> Self {
        Self { completion, observed: Some(task), ..self.clone() }
    }

    /// Returns what has to hold once the observation has completed for the call to have completed, when the body
    /// observes the call through a task.
    pub(super) fn completed_when(
        &self,
        premises: &BodyPremises<'_>,
        terms: &TermsAt<'_>,
    ) -> Option<ExecutionCondition> {
        let task = self.observed?;

        Some(self.awaited_result(premises, terms).matches_variant(task.completed))
    }

    /// Returns the operation after which the call has completed.
    pub(super) const fn completion(&self) -> MirOperationId {
        self.completion
    }

    /// Returns what the arguments held when the call started.
    pub(super) fn before(&self) -> Vec<ExecutionCondition> {
        self.arguments.iter().map(|argument| argument.before.clone()).collect()
    }

    /// Returns what the arguments and then the result hold once the call has completed.
    pub(super) fn after(&self, premises: &BodyPremises<'_>, terms: &TermsAt<'_>) -> Vec<ExecutionCondition> {
        let awaited = self.awaited_result(premises, terms);

        // An observed task holds the result of its call in the payload of the variant that says it completed.
        let result = match self.observed {
            Some(ObservedTask { completed, result: Some(field), .. }) => part_of(
                &awaited,
                StorageProjection::ActiveUnionPayloadField { variant: completed, field },
            ),
            Some(ObservedTask { result: None, .. }) => ExecutionCondition::unknown(),
            None => declared_call_result(premises.operation(self.operation), awaited),
        };

        self.arguments
            .iter()
            .map(|argument| terms.after_call(argument))
            .chain([result])
            .collect()
    }

    /// Returns the result of the operation after which the call has completed.
    fn awaited_result(&self, premises: &BodyPremises<'_>, terms: &TermsAt<'_>) -> ExecutionCondition {
        let completion = premises.operation(self.completion);

        // An awaited call writes its result into the storage that the body gave its frame.
        match (completion.result(), completion.kind()) {
            (Some(result), _) => terms.observed(&MirOperand::Value(result)),
            (
                None,
                MirOperationKind::Async(MirAsyncOperation::CommitAwaitedCompletion {
                    completion: Some(storage), ..
                }),
            ) => {
                let ty = premises
                    .unit
                    .storage(*storage)
                    .expect("a result storage belongs to its body")
                    .ty();

                terms.observed(&MirOperand::Copy(MirPlace::new(*storage, [], ty)))
            }
            (None, _) => ExecutionCondition::unknown(),
        }
    }
}

pub(super) fn is_trusted(predicate: &PredicateSemanticSummary) -> bool {
    predicate.domain() == PredicateDomain::Trusted
}

impl<'pass, 'body> BlockPass<'pass, 'body> {
    pub(super) fn new(premises: &'pass BodyPremises<'body>, known: &'pass KnownFacts, block: MirBlockId) -> Self {
        Self {
            premises,
            known,
            block,
            operations: Vec::new(),
            unproven: Vec::new(),
            postconditions: Vec::new(),
            values: ValueChecks::new(premises, block),
            failed: Vec::new(),
            facts: None,
            started: None,
            frames: Vec::new(),
        }
    }

    pub(super) fn run(mut self) -> Result<FoundInBlock, SemanticValueStoreError> {
        let mut result = Ok(());

        self.premises.terms.visit_block(self.block, |location, terms| {
            if result.is_ok() {
                result = self.visit(location, terms);
            }
        });

        result.map(|()| FoundInBlock {
            operations: self.operations,
            unproven: self.unproven,
            postconditions: self.postconditions,
            values: self.values.decided,
            failed: self.failed,
            frames: self.frames,
        })
    }

    fn visit(&mut self, location: BodyLocation, terms: &TermsAt<'_>) -> Result<(), SemanticValueStoreError> {
        if let Some(call) = self.started.take() {
            let mut started = self.lent_values(&call, terms)?;
            let mut completed = self.completed_call(&call, terms)?;

            // A frame that ends before it completes can leave what it was changing as it is.
            if call.completion != call.operation {
                completed.append(&mut started);
            }

            self.add(OperationFacts { operation: call.completion, started, completed });
        }

        self.check_values(location, terms)?;

        if let Some(completion) = completion_at(self.premises.unit, location) {
            self.complete(location, &completion, terms)?;
        }

        let BodyLocation::Operation(id) = location else {
            return Ok(());
        };

        let operation = self.premises.operation(id);

        if let Some(call) = ContractCall::of(operation) {
            self.start_call(id, &call, terms)?;
        } else if self.premises.callees.body_of(id, operation).is_some() {
            self.started = Some(StartedCall::new(id, operation, terms));
        } else if let MirOperationKind::Async(MirAsyncOperation::CommitAwaitedCompletion { .. }) = operation.kind()
            && let Some(frame) = self.premises.awaited.get(&self.block)
            && let Some(call) = self.known.frames.get(frame)
        {
            self.started = Some(StartedCall { completion: id, ..call.clone() });
        }

        if let Some(definition) = self.definition(operation, terms) {
            self.add(OperationFacts {
                operation: id,
                started: Vec::new(),
                completed: vec![(definition, true)],
            });
        }

        Ok(())
    }

    fn add(&mut self, added: OperationFacts) {
        if added.started.is_empty() && added.completed.is_empty() {
            return;
        }

        if let Some(facts) = &mut self.facts {
            added.holding(true).for_each(|fact| self.premises.add(facts, fact));
        }

        self.operations.push(added);
    }

    /// Takes what holds so far. Whoever takes it puts it back.
    pub(super) fn take_facts(&mut self) -> Facts {
        self.facts.take().unwrap_or_else(|| {
            let mut facts = self.premises.at_start(self.known, self.block);

            for operation in &self.operations {
                operation.holding(true).for_each(|fact| self.premises.add(&mut facts, fact));
            }

            facts
        })
    }

    /// Whether what holds so far proves a condition.
    fn proves(&mut self, goal: &ExecutionCondition) -> bool {
        let mut facts = self.take_facts();
        let proven = self.premises.prove(&mut facts, goal);

        self.facts = Some(facts);

        if !proven {
            self.failed.push(goal.clone());
        }

        proven
    }

    /// Decides what the body's declaration promises where the body completes.
    fn complete(
        &mut self,
        location: BodyLocation,
        completion: &Completion<'_>,
        terms: &TermsAt<'_>,
    ) -> Result<(), SemanticValueStoreError> {
        let BodyPremises { unit, constants, clauses, inputs, .. } = self.premises;

        let mut promises = clauses
            .ensures
            .iter()
            .enumerate()
            .filter(|(_, promise)| promise.domain == PredicateDomain::Value)
            .peekable();

        if promises.peek().is_none() {
            return Ok(());
        }

        let before = inputs.iter().map(|input| input.entry.clone()).collect::<Vec<_>>();
        let mut after = inputs.iter().map(|input| input.completed(terms)).collect::<Vec<_>>();

        after.push(completion.result.map_or_else(ExecutionCondition::unknown, |result| {
            self.premises.declared_result(terms.observed(result))
        }));

        for (clause, promise) in promises {
            let promised = match promise.condition {
                Some(condition) => decode_completion(constants, condition, &after, &before)?,
                None => ExecutionCondition::unknown(),
            };

            if !self.proves(&promised) {
                self.postconditions.push(UnprovenPostcondition {
                    clause,
                    source: source(unit, location),
                    evidence_ends: Vec::new(),
                });
            }
        }

        Ok(())
    }

    /// Decides what a call requires. Once it has started, its requirements held, whether proven or asserted.
    fn start_call(
        &mut self,
        operation: MirOperationId,
        call: &ContractCall<'_>,
        terms: &TermsAt<'_>,
    ) -> Result<(), SemanticValueStoreError> {
        let requirements = call.behaviors.invocation().predicate_requirements();

        let promises = call.constant().is_some()
            || !call.behaviors.body().predicate_guarantees().is_empty()
            || self
                .premises
                .lent_requirements(self.premises.operation(operation))
                .next()
                .is_some();

        if requirements.is_empty() && !promises {
            return Ok(());
        }

        let call_started = StartedCall::new(operation, self.premises.operation(operation), terms);
        let before = call_started.before();
        let mut started = Vec::new();

        for predicate in requirements {
            let condition = predicate.condition();

            let required = match condition {
                Some(condition) => decode_condition(self.premises.constants, condition, &before)?,
                None => ExecutionCondition::unknown(),
            };

            // An async call moves what it requires of the thread into its frame. Awaiting the frame checks it, and starting
            // the frame as a task selects a thread that satisfies it.
            let is_moved = !call.completes
                && predicate.domain() == PredicateDomain::Execution
                && !self.premises.awaited.values().any(|frame| *frame == operation);

            if !is_moved && needs_proof(predicate, self.premises.clauses.compile_time) && !self.proves(&required) {
                self.unproven.push(UnprovenRequirement {
                    source: source(self.premises.unit, BodyLocation::Operation(operation)),
                    operation,
                    callable: call.callable(),
                    cleanup: call.is_cleanup(),
                    memory: call.is_memory(),
                    domain: predicate.domain(),
                    condition,
                    missing: None,
                    evidence_ends: Vec::new(),
                });
            }

            started.extend(self.premises.held(&required));
        }

        self.add(OperationFacts { operation, started, completed: Vec::new() });

        if promises && call.completes {
            self.started = Some(call_started);
        } else if promises {
            self.frames.push(call_started);
        }

        Ok(())
    }

    /// Returns what a call promises once it has completed.
    fn completed_call(&self, started: &StartedCall, terms: &TermsAt<'_>) -> Result<Vec<Fact>, SemanticValueStoreError> {
        let operation = self.premises.operation(started.operation);
        let before = started.before();
        let after = started.after(self.premises, terms);

        let call = ContractCall::of(operation);
        let mut completed = Vec::new();

        let is_settled = self
            .premises
            .terms
            .written(BodyLocation::Operation(started.operation))
            .iter()
            .any(|written| written.is_settled);

        for (_, condition) in call
            .iter()
            .flat_map(|call| conditions(call.behaviors.body().predicate_guarantees()))
        {
            let promised = decode_completion(self.premises.constants, condition, &after, &before)?;

            if is_settled {
                self.add_kept_parts(&promised, (&before[0], &after[0]), &mut completed);
            }

            completed.extend(self.premises.held(&promised));
        }

        let named = self.premises.named_call(operation, before.clone());
        let is_named = named.is_some();

        completed.extend(named.map(|(result, call)| (ExecutionCondition::value_alias(result, call), true)));

        let callees = &self.premises.callees;

        // A condition already says the rest by naming the call.
        if let Some(facts) = callees
            .body_of(started.operation, operation)
            .filter(|facts| !is_named || facts.changes_inputs())
        {
            completed.extend(callees.of_operation(started.operation, facts, &before, &after, None)?);
        }

        Ok(completed
            .into_iter()
            .map(|fact| self.premises.cleanups.promised(started.operation, fact))
            .collect())
    }

    /// Returns that the values which a call got whole through a mutable borrow satisfy what their types require. The callee
    /// leaves them that way also where it panics.
    fn lent_values(&self, started: &StartedCall, terms: &TermsAt<'_>) -> Result<Vec<Fact>, SemanticValueStoreError> {
        let mut held = Vec::new();
        let mut after = None;

        for (position, requirement) in self.premises.lent_requirements(self.premises.operation(started.operation)) {
            let value = &after.get_or_insert_with(|| started.after(self.premises, terms))[position];

            // Nothing more is known of a value that a proof relies on anyway.
            if self.premises.relies_on(value) {
                continue;
            }

            for condition in requirement.known() {
                let required = decode_condition(self.premises.constants, condition, std::slice::from_ref(value))?;

                held.extend(self.premises.held(&required));
            }
        }

        Ok(held)
    }

    /// Adds that the parts of a receiver that a condition names still are what they were before a call that leaves the
    /// receiver as it is. What the references in it reach may have changed.
    fn add_kept_parts(
        &self,
        condition: &ExecutionCondition,
        receiver: (&ExecutionCondition, &ExecutionCondition),
        into: &mut Vec<Fact>,
    ) {
        let (before, after) = receiver;

        let kept = part_within(after, condition).filter(|path| {
            let types = self.premises.groups.types();

            types
                .type_of(after)
                .and_then(|ty| types.own_part(self.premises.constants.unborrowed_type(ty), path))
                .is_some_and(|ty| self.premises.reference_free.contains(&ty))
        });

        if let Some(path) = kept {
            into.push((ExecutionCondition::value_alias(condition.clone(), follow(before, &path)), true));

            return;
        }

        for part in condition.children() {
            self.add_kept_parts(part, receiver, into);
        }
    }

    /// Returns that an operation's result is what it calculates, if that fits the type of the result.
    fn definition(&mut self, operation: &MirOperation, terms: &TermsAt<'_>) -> Option<ExecutionCondition> {
        let result = operation.result()?;
        let name = self.premises.terms.value(result);

        if let MirOperationKind::Memory(memory) = operation.kind() {
            return match memory.kind() {
                CheckedMemoryOperationKind::SequenceLength => self
                    .premises
                    .length(&terms.argument(&memory.operands()[0]).before, memory.operand_types()[0])
                    .map(|length| ExecutionCondition::value_alias(name, length)),
                CheckedMemoryOperationKind::AtomicCompareExchange { weak: false, .. } => {
                    self.exchanged(&name, terms.operand(&memory.operands()[1]))
                }
                _ => None,
            };
        }

        if let MirOperationKind::Convert { operand, conversion } = operation.kind() {
            let operand = terms.operand(operand);
            let is_integer = |value| self.premises.groups.types().range(value).is_some();

            return (*conversion.target() == ConversionTarget::BuiltInScalar
                && is_integer(&name)
                && is_integer(&operand))
            .then(|| self.named(name, operand));
        }

        // A truncation between integers keeps every value that fits the target type.
        if let MirOperationKind::NumericConversion { operand, .. } = operation.kind() {
            let operand = terms.operand(operand);
            let types = self.premises.groups.types();

            types.range(&operand)?;

            let range = types.range(&name).cloned()?;
            let mut cases = self.misfits(&operand, &range, result);
            let kept = self.named(name, operand);

            if cases.is_empty() {
                return Some(kept);
            }

            cases.push(kept);

            return Some(ExecutionCondition::operation(BoundOperator::LogicalOr, cases));
        }

        if let MirOperationKind::SliceLength(place) = operation.kind() {
            let length = match self.premises.slice_extent(place, terms) {
                Some(extent) => extent,
                None => self.premises.length(&terms.place(place), place.ty())?,
            };

            return Some(ExecutionCondition::value_alias(name, length));
        }

        if let MirOperationKind::Borrow { place, .. } = operation.kind() {
            let length = self.premises.slice_extent(place, terms).and_then(|extent| {
                let length = self.premises.length(&name, place.ty())?;

                Some(ExecutionCondition::value_alias(length, extent))
            });

            let slice = self
                .premises
                .slice_of(place, terms, terms)
                .map(|slice| ExecutionCondition::value_alias(name, slice));

            let known = length.into_iter().chain(slice).collect::<Vec<_>>();

            return (!known.is_empty()).then(|| all_of(known));
        }

        // What a condition calculates has no other name.
        if calculates_exactly(self.premises.unit) {
            return None;
        }

        let calculated = terms.calculation(operation)?;

        if calculated.contains_unknown() {
            return None;
        }

        let mut cases = match self.premises.groups.types().range(&name).cloned() {
            Some(range) => self.misfits(&calculated, &range, result),
            None => Vec::new(),
        };

        let defined = self.named(name, calculated);

        if cases.is_empty() {
            return Some(defined);
        }

        // A guard of a promise or a later test can still show that the result fits.
        cases.push(defined);

        Some(ExecutionCondition::operation(BoundOperator::LogicalOr, cases))
    }

    /// Returns that a name has a calculated value.
    fn named(&self, name: ExecutionCondition, calculated: ExecutionCondition) -> ExecutionCondition {
        self.premises.groups.name_result(&name, &calculated);

        ExecutionCondition::value_alias(name, calculated)
    }

    /// Returns that a strong compare-exchange of integers succeeds exactly when it observes the value it expects.
    fn exchanged(&self, result: &ExecutionCondition, expected: ExecutionCondition) -> Option<ExecutionCondition> {
        let [observed, succeeded] = [0, 1].map(|element| {
            result
                .clone()
                .project(StorageProjection::TupleElement(SymbolOrdinal::new(element)))
        });

        (self.premises.groups.types().range(&expected).is_some() && !expected.contains_unknown()).then(|| {
            ExecutionCondition::value_alias(
                succeeded,
                ExecutionCondition::operation(BoundOperator::Equal, vec![observed, expected]),
            )
        })
    }

    /// Returns the ways in which a calculated value may not fit a range, as far as the facts don't rule them out.
    fn misfits(&mut self, value: &ExecutionCondition, range: &Range, result: MirValueId) -> Vec<ExecutionCondition> {
        let ty = self.premises.unit.value(result).expect("a result belongs to its body").ty();
        let calculated = self.premises.groups.types().calculated_range(value);

        // The types of the operands often keep the result within the range, and then no fact has to.
        let is_within = |operator: BoundOperator, limit: &BigInt| {
            calculated.as_ref().is_some_and(|calculated| match operator {
                BoundOperator::GreaterEqual => calculated.minimum.as_ref().is_some_and(|minimum| minimum >= limit),
                _ => calculated.maximum.as_ref().is_some_and(|maximum| maximum <= limit),
            })
        };

        [
            (BoundOperator::GreaterEqual, &range.minimum),
            (BoundOperator::LessEqual, &range.maximum),
        ]
        .into_iter()
        .filter_map(|(operator, limit)| {
            let limit = limit.as_ref()?;

            if is_within(operator, limit) {
                return None;
            }

            let limit = integer(ty, limit.clone());
            let within = ExecutionCondition::operation(operator, vec![value.clone(), limit]);

            (!self.proves(&within)).then(|| ExecutionCondition::operation(BoundOperator::LogicalNot, vec![within]))
        })
        .collect()
    }
}

/// Returns the arguments of a call from the receiver on and then in declaration order.
fn operands(call: &MirCall) -> Vec<&MirOperand> {
    let mut arguments = call.arguments().iter().collect::<Vec<_>>();

    arguments.sort_by_key(|argument| match argument {
        MirCallArgument::Receiver { .. } => None,
        MirCallArgument::Explicit { ordinal, .. } => Some(*ordinal),
    });

    arguments.into_iter().map(MirCallArgument::value).collect()
}

/// A call of an operation to something with a contract.
pub(in crate::body) struct ContractCall<'body> {
    callee: Callee<'body>,
    /// What the callee requires and promises.
    pub(in crate::body) behaviors: &'body CallablePhaseBehaviors,
    /// Whether the call completes with the operation. The call of an async callable starts when its frame runs.
    pub(in crate::body) completes: bool,
}

enum Callee<'body> {
    Callable(&'body MirCall),
    Memory(&'body MirMemoryOperation, &'body MirOperationContract),
    Conversion(&'body MirOperand, &'body MirOperationContract),
}

impl<'body> ContractCall<'body> {
    /// Returns whether a memory operation keeps the contract.
    pub(in crate::body) const fn is_memory(&self) -> bool {
        matches!(self.callee, Callee::Memory(..))
    }

    /// Returns the call that an operation makes, when it has a contract.
    pub(in crate::body) fn of(operation: &'body MirOperation) -> Option<Self> {
        let replaced = |callee, contract: &'body MirOperationContract| Self {
            callee,
            behaviors: contract.behaviors(),
            completes: true,
        };

        let (call, completes) = match operation.kind() {
            MirOperationKind::Call(call) => (call, true),
            MirOperationKind::Async(MirAsyncOperation::CreateFrame {
                initializer: MirFrameInitializer::Callable(call),
                ..
            }) => (call, false),
            MirOperationKind::Memory(memory) => {
                let contract = memory.contract()?;

                return Some(replaced(Callee::Memory(memory, contract), contract));
            }
            MirOperationKind::NumericConversion { operand, contract, .. } => {
                let contract = contract.as_ref()?;

                return Some(replaced(Callee::Conversion(operand, contract), contract));
            }
            _ => return None,
        };

        Some(Self {
            callee: Callee::Callable(call),
            behaviors: call.phase_behaviors()?,
            completes,
        })
    }

    /// Returns the argument of each parameter, from the receiver on and then in declaration order. `None` stands for an
    /// argument that exists at compile time only.
    pub(in crate::body) fn arguments(&self) -> Vec<Option<&'body MirOperand>> {
        match self.callee {
            Callee::Callable(call) => operands(call).into_iter().map(Some).collect(),
            Callee::Memory(memory, contract) => (0..contract.inputs())
                .map(|ordinal| memory.operands().get(memory.kind().runtime_argument_index(ordinal)?))
                .collect(),
            Callee::Conversion(operand, _) => vec![Some(operand)],
        }
    }

    /// Returns how many inputs the conditions of the contract speak of.
    pub(in crate::body) fn inputs(&self) -> usize {
        match self.callee {
            Callee::Callable(call) => call.arguments().len(),
            Callee::Memory(_, contract) | Callee::Conversion(_, contract) => contract.inputs(),
        }
    }

    /// Returns the declaration that states the contract. A callable value has none.
    pub(super) fn callable(&self) -> Option<CallableInstanceData> {
        match self.callee {
            Callee::Callable(call) => match call.target() {
                MirCallTarget::Direct(callee) => Some(callee.instance()),
                _ => None,
            },
            Callee::Memory(_, contract) | Callee::Conversion(_, contract) => Some(contract.callable()),
        }
    }

    /// Returns the `const` function that the call selects.
    pub(in crate::body) fn constant(&self) -> Option<&'body MirConstantCall> {
        match self.callee {
            Callee::Callable(call) => call.constant(),
            Callee::Memory(_, contract) | Callee::Conversion(_, contract) => contract.constant(),
        }
    }

    pub(super) const fn is_cleanup(&self) -> bool {
        match self.callee {
            Callee::Callable(call) => call.is_cleanup(),
            Callee::Memory(..) | Callee::Conversion(..) => false,
        }
    }
}

/// Returns the argument of each parameter of what an operation calls, with or without a contract. `None` stands for an
/// argument that exists at compile time only.
pub(super) fn call_operands(operation: &MirOperation) -> Vec<Option<&MirOperand>> {
    match (ContractCall::of(operation), operation.kind()) {
        (Some(call), _) => call.arguments(),
        (None, MirOperationKind::Call(call)) => operands(call).into_iter().map(Some).collect(),
        _ => panic!("the operation calls nothing"),
    }
}

impl BodyPremises<'_> {
    /// Returns what the types of the values that a call gets whole through a mutable borrow require, with the position of
    /// each argument. The call has to leave such a value valid, also when it says that it changes only a part of it.
    fn lent_requirements(&self, operation: &MirOperation) -> impl Iterator<Item = (usize, &TypeRequirement)> {
        let is_call = ContractCall::of(operation).is_some_and(|call| !call.is_cleanup());

        let operands = if is_call && !self.clauses.types.is_empty() {
            call_operands(operation)
        } else {
            Vec::new()
        };

        operands.into_iter().enumerate().filter_map(|(position, operand)| {
            let ty = self.unit.operand_type(operand?)?;

            let TypeData::Borrow { kind: BorrowKind::Mutable, target } = self.constants.type_data(ty) else {
                return None;
            };

            Some((position, self.clauses.types.get(target)?))
        })
    }
}

/// Returns the predicates that have a condition a proof can read.
fn conditions(
    predicates: &[PredicateSemanticSummary],
) -> impl Iterator<Item = (&PredicateSemanticSummary, ConstantTermId)> {
    predicates
        .iter()
        .filter(|predicate| predicate.domain() != PredicateDomain::Execution)
        .filter_map(|predicate| Some((predicate, predicate.condition()?)))
}
