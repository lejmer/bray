use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bray_bound_tree::{BoundOperator, BoundSourceAnchor, PatternOperation};
use bray_diagnostics::DiagnosticWitnessTransferKind;
use bray_ir::{
    MirAggregateKind, MirBlockId, MirOperand, MirOperationId, MirOperationKind, MirPlace, MirProjectionKind,
    MirRequiredProof, MirTerminatorKind, MirUnit, MirValueId,
};
use bray_symbols::{
    AnySymbolId, CallFacts, CallableExecutionContract, CallableInstanceData, ConstantTermId, ExecutionProperty,
    PredicateDefinitionSymbolId, PredicateDomain, PredicateSemanticSummary, SemanticValueStore,
    SemanticValueStoreError, TypeData, TypeId, UnionVariantSymbolId,
};

use super::accesses::source;
use super::callees::{KnownCallees, promised_facts};
use super::dataflow::BodyLocation;
use super::facts::BodyFacts;
use super::known::{BodyInput, BodyPremises, CalleeBodies, CleanupCalls, ContractCall, ImpliedFacts, KnownFacts};
use super::promises::{Breach, BrokenPromise, ExecutionPromise};
use super::recursion::{CallSizes, CalledWith, CursorProgress, InputChanges, InputSize, RecursiveCall, endless_call};
use super::repeated::without_repeated_cleanups;
use super::terms::{BodyTerms, absent};
use super::types::BodyTypes;
use super::values::TypeRequirements;
use crate::execution_guarantees::{ConditionEncoder, FactGroups, Facts, decode_condition};
use crate::{ExecutionCondition, ExecutionConditionKind};

/// What the declaration or the lambda of a body states about it.
#[derive(Clone, Copy)]
pub struct BodyClauses<'body> {
    /// The conditions over constants that the generic declarations around the body require. They mention no input.
    pub constraints: &'body [ConstantTermId],
    /// The types of the inputs that the conditions speak of, from a receiver on.
    pub inputs: &'body [TypeId],
    /// What the types of the body's values require of them.
    pub types: &'body TypeRequirements,
    /// The conditions that hold when the body starts.
    pub requires: &'body [ConstantTermId],
    /// The conditions that the body has to establish wherever it completes normally.
    pub ensures: &'body [Postcondition],
    /// The trusted conditions that the author of a trusted declaration vouches for wherever it completes normally.
    pub vouched: &'body [ConstantTermId],
    /// What the body follows, when it is itself a postcondition. It speaks of the inputs where the declaration
    /// completes, while `requires` speaks of them where the declaration starts.
    pub completion: Option<CompletionClauses<'body>>,
    /// What the declaration promises about how the body runs.
    pub promises: &'body [ExecutionPromise],
    /// Whether the body is evaluated at compile time. It can't check a requirement, so it must establish even those
    /// that a callee asserts.
    pub compile_time: bool,
}

/// A condition that a declaration promises for every normal completion.
#[derive(Clone, Copy, Debug)]
pub struct Postcondition {
    /// The condition. One that no portable condition expresses can't be proven.
    pub condition: Option<ConstantTermId>,
    /// Whether only trusted evidence can prove it.
    pub trusted: bool,
}

impl BodyClauses<'_> {
    /// Whether the body promises something that only trusted evidence can prove.
    pub fn promise_trusted_conditions(&self) -> bool {
        self.ensures.iter().any(|promise| promise.trusted)
    }

    /// Whether a condition that holds where the body starts or completes has a trusted part, which is then evidence.
    pub fn state_trusted_entry(&self, values: &SemanticValueStore) -> Result<bool, SemanticValueStoreError> {
        let established = self.completion.map_or(&[][..], |completion| completion.established);

        for term in self.requires.iter().chain(self.constraints).chain(established) {
            if crate::execution_condition_from_type_term(values, *term, self.inputs.len())?.contains_trusted() {
                return Ok(true);
            }
        }

        Ok(false)
    }

    /// Whether a type of the body's values requires something of them that only trusted evidence can prove.
    pub fn require_trusted_of_values(&self) -> bool {
        self.types
            .values()
            .any(|requirement| requirement.known_trusted().next().is_some())
    }

    /// Whether the clauses name any condition, so the inputs matter.
    pub fn say_something(&self) -> bool {
        let established = self.completion.map_or(&[][..], |completion| completion.established);

        !(self.requires.is_empty()
            && self.ensures.is_empty()
            && established.is_empty()
            && self.promises.iter().all(|promise| promise.entry.is_empty()))
    }
}

/// What is known where a declaration completes and one of its postconditions is read.
#[derive(Clone, Copy)]
pub struct CompletionClauses<'body> {
    /// The type of the result, which comes after the inputs.
    pub result: TypeId,
    /// The postconditions before this one.
    pub established: &'body [ConstantTermId],
    /// The positions of the inputs that lead to something the declaration can change.
    pub changeable: &'body [u32],
}

/// What a finalizer's declaration promises about its result.
#[derive(Clone, Debug)]
pub struct FinalizerPromise {
    /// The declared execution contract, over the finalized value.
    pub contract: Arc<CallableExecutionContract>,
    /// The variant of a successful `Result`. `None` means that the finalizer returns `unit`.
    pub success: Option<UnionVariantSymbolId>,
    /// What the finalizer always requires. It follows from the type, so it holds wherever a value ends.
    pub requires: BTreeSet<ConstantTermId>,
    /// Whether the finalizer is async and the body can't wait for it.
    pub waits: bool,
}

/// Whether a body must prove something before one of its calls.
pub fn calls_with_requirements(unit: &MirUnit, compile_time: bool) -> bool {
    unit.operations().iter().filter_map(ContractCall::of).any(|call| {
        call.behaviors
            .invocation()
            .predicate_requirements()
            .iter()
            .any(|requirement| needs_proof(requirement, compile_time))
    })
}

/// Whether a body needs trusted evidence before one of its calls.
pub fn calls_with_trusted_requirements(unit: &MirUnit) -> bool {
    unit.operations().iter().filter_map(ContractCall::of).any(|call| {
        call.behaviors
            .invocation()
            .predicate_requirements()
            .iter()
            .any(|requirement| requirement.domain() == PredicateDomain::Trusted)
    })
}

/// Whether a body copies a value, by naming its place or by repeating it into an array, or moves a part of a value.
pub fn transfers_values(unit: &MirUnit) -> bool {
    let hands_on = unit.blocks().iter().any(|block| {
        handed_on(block.terminator().kind()).any(|operand| match operand {
            MirOperand::Copy(_) => true,
            _ => moved_part(operand).is_some(),
        })
    });

    hands_on
        || unit.operations().iter().any(|operation| {
            let mut transfers = matches!(operation.kind(), MirOperationKind::Aggregate(aggregate)
            if aggregate.kind() == MirAggregateKind::RepeatedArray);

            operation
                .kind()
                .for_each_operand(|operand| transfers |= matches!(operand, MirOperand::Copy(_)));

            transfers || moves_a_part(operation.kind())
        })
}

/// Returns the values that a terminator hands on: the one that the body returns, and the results of inner blocks.
pub(super) fn handed_on(kind: &MirTerminatorKind) -> impl Iterator<Item = &MirOperand> {
    let returned = match kind {
        MirTerminatorKind::Return { value } => value.as_ref(),
        _ => None,
    };

    let mut results = Vec::new();

    kind.for_each_successor_edge(|successor| results.extend(successor.arguments()));

    returned.into_iter().chain(results)
}

/// Returns the place of the part of a value that an operand moves out of the value.
pub(super) fn moved_part(operand: &MirOperand) -> Option<&MirPlace> {
    match operand {
        MirOperand::Move(place) if !place.projections().is_empty() => Some(place),
        _ => None,
    }
}

/// Whether an operation moves a part out of a value, by naming its place, by taking it apart with a pattern or by
/// reading it out through a raw pointer.
pub(super) fn moves_a_part(kind: &MirOperationKind) -> bool {
    let mut moves = match kind {
        MirOperationKind::PatternProjection { operation: PatternOperation::Consume, .. } => true,
        MirOperationKind::Memory(memory) => memory.kind().moving_read_type().is_some(),
        _ => false,
    };

    kind.for_each_operand(|operand| {
        moves |= moved_part(operand).is_some();
    });

    moves
}

/// Whether a body calls a callable that promises a trusted condition.
pub fn calls_with_trusted_guarantees(unit: &MirUnit) -> bool {
    unit.operations().iter().filter_map(ContractCall::of).any(|call| {
        call.behaviors
            .body()
            .predicate_guarantees()
            .iter()
            .any(|guarantee| guarantee.domain() == PredicateDomain::Trusted)
    })
}

/// Whether a body gets values that trusted evidence can stand for: from calls that promise it, or from default values.
pub fn gets_trusted_evidence(unit: &MirUnit, callees: &KnownCallees) -> bool {
    calls_with_trusted_guarantees(unit) || callees.all_facts().any(|facts| !facts.evidence().is_empty())
}

/// Whether the body of a caller must prove what a callee requires.
pub(super) fn needs_proof(requirement: &PredicateSemanticSummary, compile_time: bool) -> bool {
    match requirement.domain() {
        PredicateDomain::Value => compile_time || requirement.assertion().is_none(),
        PredicateDomain::Execution => true,
        PredicateDomain::Trusted => false,
    }
}

/// A requirement of a call that nothing known where the call starts proves.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnprovenRequirement {
    /// The call.
    pub operation: MirOperationId,
    /// The source of the call, in a body that has source.
    pub source: Option<BoundSourceAnchor>,
    /// The declaration that states the requirement. A callable value has none.
    pub callable: Option<CallableInstanceData>,
    /// Whether the call cleans up, so no expression makes it.
    pub cleanup: bool,
    /// Whether a memory operation keeps the declaration's contract, as an access to a raw place does, which the source
    /// can write as a place instead of a call.
    pub memory: bool,
    /// What the requirement speaks of: values, trusted conditions that only trusted evidence establishes, or the thread
    /// that runs the code.
    pub domain: PredicateDomain,
    /// The condition of the callee's clause, over the callee's inputs. `None` when it has no form that another body can
    /// read, so nothing proves it.
    pub condition: Option<ConstantTermId>,
    /// The part of the condition that nothing proves, when the condition joins several with `&&`.
    pub missing: Option<ConstantTermId>,
    /// The source of the operations that ended trusted evidence for the requirement before the call.
    pub evidence_ends: Vec<BoundSourceAnchor>,
}

/// A promise of a body's own declaration that nothing known where the body completes proves.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnprovenPostcondition {
    /// The position of the promise in [`BodyClauses::ensures`].
    pub clause: usize,
    /// The source of the completion, in a body that has source.
    pub source: Option<BoundSourceAnchor>,
    /// Where the evidence for a trusted condition ended on the way to the completion.
    pub evidence_ends: Vec<BoundSourceAnchor>,
}

/// Something that a body must prove at the end of a block and doesn't.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MissingProof {
    /// The source that requires the proof.
    pub source: BoundSourceAnchor,
    /// What the body has to prove.
    pub required: MirRequiredProof,
    /// How many elements the range of an array generator has, when both of its bounds are literals.
    pub elements: Option<u64>,
}

/// Something that a type requires of every value, when a body creates or changes a value and nothing proves it where the
/// value is used next.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnprovenValue {
    /// Where the value has to satisfy it, in a body that has source.
    pub source: Option<BoundSourceAnchor>,
    /// The declaration of the type.
    pub declaration: AnySymbolId,
    /// The condition over the value. `None` when it has no form that a body can read, so nothing proves it.
    pub condition: Option<ConstantTermId>,
    /// Whether only trusted evidence can prove it.
    pub trusted: bool,
}

/// What a body doesn't prove of the contracts that it has to keep.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct UnprovenClauses {
    /// The requirements of the body's calls.
    pub requirements: Vec<UnprovenRequirement>,
    /// What the body's own declaration promises, once for each completion that lacks it.
    pub postconditions: Vec<UnprovenPostcondition>,
    /// What the types of the values that the body creates or changes require.
    pub values: Vec<UnprovenValue>,
    /// The copies and partial moves of values whose trusted guarantees still stand.
    pub transferred_witnesses: Vec<TransferredWitness>,
}

/// A copy of a value that carries a trusted guarantee, which the copy would duplicate, or a move of a part of such a
/// value, which would separate the part from the guarantee.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TransferredWitness {
    pub kind: DiagnosticWitnessTransferKind,
    /// The source of the copy or move, in a body that has source.
    pub source: Option<BoundSourceAnchor>,
    /// The guarantee that the value carries.
    pub guarantee: ExecutionCondition,
}

/// Decides obligations of one body from the conditions on the paths that reach them.
///
/// Each branch edge that every path to an obligation takes says that the branch condition held or failed. Each call that
/// every path to it starts says that the callee's `requires` held, and one that every path to it completes says that its
/// `ensures` held. The same goes for the body's own `requires`, which name what its parameters held when it started.
pub struct Obligations<'body> {
    pub(super) premises: BodyPremises<'body>,
    /// Found when the first obligation asks for a proof, because most bodies have none.
    known: OnceCell<KnownFacts>,
    /// The trusted predicates that the body's evidence applies to values, found when something first asks for one.
    vouched: OnceCell<Vec<ExecutionCondition>>,
}

impl<'body> Obligations<'body> {
    /// Prepares the obligations of one body. `types` says what the types of its values say about them, and `callees` what
    /// the `const` functions do that its proofs speak of.
    pub fn new(
        unit: &'body MirUnit,
        facts: &'body BodyFacts,
        terms: &'body BodyTerms<'body>,
        constants: &'body SemanticValueStore,
        clauses: BodyClauses<'body>,
        types: BodyTypes,
        callees: &'body KnownCallees,
    ) -> Self {
        // A body that proves nothing comes without the types of its inputs.
        let inputs = if clauses.inputs.is_empty() && clauses.completion.is_none() {
            Vec::new()
        } else {
            BodyInput::of(unit, terms, &clauses)
        };

        let values = Arc::new(types.values);

        Self {
            premises: BodyPremises {
                unit,
                facts,
                terms,
                constants,
                clauses,
                inputs,
                groups: FactGroups::new(Arc::clone(&values)),
                length: types.length,
                trusted: types.trusted,
                reference_free: types.reference_free,
                callees: CalleeBodies::new(constants, callees, values),
                implied: ImpliedFacts::default(),
                cleanups: CleanupCalls::new(unit, facts, constants),
                awaited: crate::body::suspension::awaited_frames(unit),
                observed: crate::body::suspension::observed_tasks(unit),
            },
            known: OnceCell::new(),
            vouched: OnceCell::new(),
        }
    }

    fn known(&self) -> Result<&KnownFacts, SemanticValueStoreError> {
        if let Some(known) = self.known.get() {
            return Ok(known);
        }

        let known = self.premises.find()?;

        Ok(self.known.get_or_init(|| known))
    }

    /// Returns what is known before a location.
    fn facts_at(&self, location: BodyLocation) -> Result<Facts, SemanticValueStoreError> {
        Ok(self.premises.at(self.known()?, location))
    }

    /// Returns the requirements of the body's calls and the promises of its own declaration that nothing proves. Those that
    /// a contract asserts are checked at run time and need no proof.
    pub fn unproven_clauses(&self) -> Result<UnprovenClauses, SemanticValueStoreError> {
        let BodyPremises { unit, clauses, .. } = &self.premises;
        let mut unproven = UnprovenClauses::default();

        if calls_with_requirements(unit, clauses.compile_time)
            || !clauses.ensures.is_empty()
            || !clauses.types.is_empty()
        {
            let known = self.known()?;

            unproven.requirements.clone_from(&known.unproven);
            unproven.postconditions.clone_from(&known.postconditions);
            unproven.values.extend(known.unproven_values().cloned());
        }

        let transfers_witnesses = transfers_values(unit)
            && (calls_with_trusted_guarantees(unit) || clauses.state_trusted_entry(self.premises.constants)?);

        if calls_with_trusted_requirements(unit)
            || clauses.promise_trusted_conditions()
            || clauses.require_trusted_of_values()
            || transfers_witnesses
        {
            let trusted = self.premises.unproven_trusted_clauses(self.known()?)?;

            unproven.requirements.extend(trusted.requirements);
            unproven.postconditions.extend(trusted.postconditions);
            unproven.values.extend(trusted.values);
            unproven.transferred_witnesses = trusted.transferred_witnesses;
        }

        unproven.requirements = without_repeated_cleanups(unit, self.premises.facts, unproven.requirements);

        Ok(unproven)
    }

    /// Returns the positions of the requirements of a type's own finalizer or destructor that don't follow from what the
    /// type requires of every value.
    pub fn unfollowed_requirements(&self) -> Result<Vec<usize>, SemanticValueStoreError> {
        self.premises.unfollowed_requirements()
    }

    /// Returns what a caller knows about the body of a `const` function once a call to it completes.
    pub fn call_facts(&self, boolean_type: TypeId) -> Result<CallFacts, SemanticValueStoreError> {
        let BodyPremises { unit, terms, constants, clauses, .. } = &self.premises;
        let inputs = BodyInput::of(unit, terms, clauses);
        let before = inputs.iter().map(|input| input.entry.clone());
        let mut encoder = ConditionEncoder::for_body(constants, boolean_type, before);
        let established = self.premises.established(self.known()?, &inputs, &mut encoder)?;

        promised_facts(constants, &mut encoder, clauses, established)
    }

    /// Returns the trusted conditions about the result that the body establishes wherever it completes normally. They
    /// hold for whoever gets the result.
    pub fn result_evidence(&self, boolean_type: TypeId) -> Result<Vec<ConstantTermId>, SemanticValueStoreError> {
        self.premises.result_evidence(self.known()?, boolean_type)
    }

    /// Decides a goal where it must hold. `None` means the facts neither prove nor refute it.
    pub fn decide(
        &self,
        location: BodyLocation,
        goal: &ExecutionCondition,
    ) -> Result<Option<bool>, SemanticValueStoreError> {
        Ok(self.premises.decide(&mut self.facts_at(location)?, goal))
    }

    /// Returns whether trusted evidence before a location applies `predicate` to the values in `places`.
    pub(super) fn vouches(
        &self,
        location: BodyLocation,
        predicate: PredicateDefinitionSymbolId,
        places: &[&MirPlace],
    ) -> Result<bool, SemanticValueStoreError> {
        let known = self.known()?;

        let vouched = match self.vouched.get() {
            Some(vouched) => vouched,
            None => {
                let vouched = self.premises.vouched(known)?;

                self.vouched.get_or_init(|| vouched)
            }
        };

        self.premises.vouches(known, vouched, location, predicate, places)
    }

    /// Returns whether a union is known to hold a variant where a location reaches into its payload.
    pub(super) fn holds_variant(
        &self,
        location: BodyLocation,
        union: &MirPlace,
        variant: UnionVariantSymbolId,
    ) -> Result<bool, SemanticValueStoreError> {
        let held = self.premises.terms.operand_at(location, &MirOperand::Copy(union.clone()));

        self.holds(location, &held.matches_variant(variant))
    }

    /// Returns whether a value holds, at a location, the result of one of `results`. A nullable holds it when its
    /// contents do.
    pub(super) fn holds_result_of(&self, location: BodyLocation, place: &MirPlace, results: &[MirValueId]) -> bool {
        let held = self.premises.terms.operand_at(location, &MirOperand::Copy(place.clone()));

        if results.iter().any(|result| self.premises.terms.value(*result) == held) {
            return true;
        }

        let TypeData::Nullable(element) = self.premises.constants.type_data(place.ty()) else {
            return false;
        };

        let contents = place.project(MirProjectionKind::NullableValue, *element);

        self.holds_result_of(location, &contents, results)
    }

    /// Returns whether a part of a value is known to hold nothing at a location: a nullable that is `none`, or a part
    /// of the payload of a union variant that the union doesn't hold.
    pub(super) fn holds_nothing(
        &self,
        location: BodyLocation,
        part: &MirPlace,
    ) -> Result<bool, SemanticValueStoreError> {
        for (position, payload) in part.projections().iter().enumerate() {
            let around = MirPlace::new(
                part.storage(),
                part.projections()[..position].iter().cloned(),
                payload.source_type(),
            );

            let empty = match payload.kind() {
                MirProjectionKind::ActiveUnionPayloadField { variant, .. }
                | MirProjectionKind::ActiveUnionPayloadElement { variant, .. } => {
                    let held = self.premises.terms.operand_at(location, &MirOperand::Copy(around));

                    let inactive =
                        ExecutionCondition::operation(BoundOperator::LogicalNot, vec![held.matches_variant(*variant)]);

                    self.holds(location, &inactive)?
                }
                MirProjectionKind::NullableValue => self.is_absent(location, around)?,
                _ => false,
            };

            if empty {
                return Ok(true);
            }
        }

        if !matches!(self.premises.constants.type_data(part.ty()), TypeData::Nullable(_)) {
            return Ok(false);
        }

        self.is_absent(location, part.clone())
    }

    /// Returns whether a nullable is known to be `none` at a location.
    fn is_absent(&self, location: BodyLocation, part: MirPlace) -> Result<bool, SemanticValueStoreError> {
        let held = self.premises.terms.observed_at(location, &MirOperand::Copy(part.clone()));
        let absent = absent(self.premises.constants, part.ty());

        // A value that the body set to `none` itself is the literal.
        if held == absent {
            return Ok(true);
        }

        self.holds(
            location,
            &ExecutionCondition::operation(BoundOperator::Equal, vec![held, absent]),
        )
    }

    /// Returns whether a condition holds at a location, also where it holds on every path into a merge on the way.
    pub(super) fn holds(
        &self,
        location: BodyLocation,
        goal: &ExecutionCondition,
    ) -> Result<bool, SemanticValueStoreError> {
        if self.premises.prove(&mut self.facts_at(location)?, goal) {
            return Ok(true);
        }

        let holds = |known: &KnownFacts| self.premises.prove(&mut self.premises.at(known, location), goal);
        let goals = std::slice::from_ref(goal);

        // The search replaces what it starts from, and the next question starts from the same.
        let base = self.known()?.clone();

        let known = self.premises.find_with_merges(base, goals, |known| {
            if holds(known) {
                Vec::new()
            } else {
                goals.to_vec()
            }
        })?;

        Ok(holds(&known))
    }

    /// Decides the asserted checks of the body. A check without a result here stays for run time.
    pub fn decided_checks(&self) -> Result<BTreeMap<MirBlockId, bool>, SemanticValueStoreError> {
        let mut decided = BTreeMap::new();

        for block in self.premises.unit.asserted_checks() {
            // Nothing holds in a block that control never reaches.
            if self.premises.facts.position(*block).is_none() {
                continue;
            }

            let MirTerminatorKind::Branch { condition, .. } = self.premises.block(*block).terminator().kind() else {
                panic!("the asserted check of {block:?} is a branch");
            };

            let location = BodyLocation::Terminator(*block);

            if let Some(holds) = self.decide(location, &self.premises.terms.operand_at(location, condition))? {
                decided.insert(*block, holds);
            }
        }

        Ok(decided)
    }

    /// Returns what the body has to prove at the end of some blocks, where what is known there doesn't prove it.
    pub fn missing_proofs(&self) -> Result<Vec<MissingProof>, SemanticValueStoreError> {
        let mut missing = Vec::new();

        for (block, required) in self.premises.unit.required_proofs() {
            if self.premises.facts.position(*block).is_none() {
                continue;
            }

            let location = BodyLocation::Terminator(*block);

            let (goal, elements) = match required {
                // Facts that contradict each other prove `false`, and only there control never goes.
                MirRequiredProof::NoElseBody | MirRequiredProof::NoResult | MirRequiredProof::NoBreak { .. } => {
                    (ExecutionCondition::boolean(false), None)
                }
                MirRequiredProof::OneYield { yields, .. } => (self.premises.yields_once(location, *yields), None),
                MirRequiredProof::RangeFillsArray { range, array } => {
                    self.premises.range_fills_array(location, *range, *array)?
                }
                MirRequiredProof::ElementsFillArray { count, array } => {
                    self.premises.elements_fill_array(location, count, *array)?
                }
            };

            if !self.holds(location, &goal)? {
                missing.push(MissingProof {
                    source: source(self.premises.unit, location).expect("only source requires a proof"),
                    required: required.clone(),
                    elements,
                });
            }
        }

        Ok(missing)
    }

    /// Returns the execution promises that the body doesn't keep, given what could break them.
    pub fn broken_promises(&self, breaches: &[Breach]) -> Result<Vec<BrokenPromise>, SemanticValueStoreError> {
        if breaches.is_empty() {
            return Ok(Vec::new());
        }

        self.premises.broken_promises(self.known()?, breaches)
    }

    /// Returns how the sizes of the inputs change in some calls from this body, the one at `caller` among the declarations
    /// that call each other. `sizes` has the sizes of each of them. Calls that never happen while the body promises to be
    /// `total` are left out.
    pub fn call_sizes(
        &self,
        caller: usize,
        sizes: &[Vec<InputSize>],
        calls: &[RecursiveCall],
    ) -> Result<Vec<CallSizes>, SemanticValueStoreError> {
        self.premises.call_sizes(self.known()?, caller, sizes, calls)
    }

    /// Returns how what the body passes on at each of some locations compares to what the body gets itself, or
    /// `None` for a location that control never gets to while the body promises to be `total`.
    pub fn input_changes(
        &self,
        calls: &[(BodyLocation, CalledWith)],
    ) -> Result<Vec<Option<InputChanges>>, SemanticValueStoreError> {
        self.premises.input_changes(self.known()?, calls)
    }

    /// Returns a return of an element that may repeat forever, when nothing about the cursor that the body advances gets
    /// smaller on every such return. `sizes` has the sizes of the cursor's own parts.
    pub fn endless_element(
        &self,
        sizes: &[InputSize],
        progress: &CursorProgress,
    ) -> Result<Option<CallSizes>, SemanticValueStoreError> {
        let returned = self.premises.element_sizes(self.known()?, sizes, progress);
        let sizes = returned.first().map_or(0, CallSizes::callee_sizes);

        Ok(endless_call(&returned, &[sizes]).cloned())
    }

    /// Whether a finalizer's graceful step for `owner` is complete at `location`, so cleanup there skips it. Some
    /// declared domain of the finalizer must promise `pure` and `total`, its entry must hold for the owner there, and
    /// its postconditions must give a successful result.
    pub fn finalizer_completes(
        &self,
        location: BodyLocation,
        owner: &MirPlace,
        promise: &FinalizerPromise,
    ) -> Result<bool, SemanticValueStoreError> {
        self.finalizer_domain_holds(location, owner, promise, &[ExecutionProperty::Pure, ExecutionProperty::Total])
    }

    /// Whether a finalizer that runs for `owner` at `location` is known to return no error: the entry of some declared
    /// domain holds for the owner there, and its postconditions give a successful result.
    pub fn finalizer_succeeds(
        &self,
        location: BodyLocation,
        owner: &MirPlace,
        promise: &FinalizerPromise,
    ) -> Result<bool, SemanticValueStoreError> {
        self.finalizer_domain_holds(location, owner, promise, &[])
    }

    /// Whether some declared domain of a finalizer that promises `properties` applies to `owner` at `location`, and its
    /// postconditions give a successful result.
    fn finalizer_domain_holds(
        &self,
        location: BodyLocation,
        owner: &MirPlace,
        promise: &FinalizerPromise,
        properties: &[ExecutionProperty],
    ) -> Result<bool, SemanticValueStoreError> {
        let receiver = [self.premises.terms.operand_at(location, &MirOperand::Copy(owner.clone()))];

        let succeeded = promise.success.map(|variant| {
            ExecutionCondition::new(ExecutionConditionKind::VariantTest(
                variant,
                Arc::new(ExecutionCondition::result()),
            ))
        });

        let mut facts = self.facts_at(location)?;

        for domain in promise.contract.domains.iter() {
            if !properties.iter().all(|property| domain.properties.contains(property)) {
                continue;
            }

            let entry = domain
                .entry
                .iter()
                .map(|term| decode_condition(self.premises.constants, *term, &receiver))
                .collect::<Result<Vec<_>, SemanticValueStoreError>>()?;

            let holds = domain.entry.iter().zip(&entry).all(|(term, condition)| {
                promise.requires.contains(term) || self.premises.decide(&mut facts, condition) == Some(true)
            });

            if !holds {
                continue;
            }

            // The postconditions of the domain tell the result, together with its entry, which holds.
            if let Some(succeeded) = &succeeded {
                let postconditions = domain
                    .postconditions
                    .iter()
                    .map(|(_, term)| Ok((decode_condition(self.premises.constants, *term, &receiver)?, true)))
                    .collect::<Result<Vec<_>, SemanticValueStoreError>>()?;

                let mut known = Facts::new([]);

                for fact in postconditions.iter().chain(
                    entry
                        .iter()
                        .map(|condition| (condition.clone(), true))
                        .collect::<Vec<_>>()
                        .iter(),
                ) {
                    self.premises.add(&mut known, fact);
                }

                if self.premises.decide(&mut known, succeeded) != Some(true) {
                    continue;
                }
            }

            return Ok(true);
        }

        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use bray_bound_tree::BoundOperator;
    use bray_ir::{
        MirBinaryOperator, MirBlockId, MirCallReportEdge, MirEdge, MirOperand, MirStorageKind, MirSwitchCase,
        MirTerminatorKind,
    };
    use num_bigint::BigInt;

    use bray_ir::MirPatternPredicate;
    use bray_symbols::{
        BorrowKind, CallableExecutionContract, CallableExecutionDomain, CallablePhaseBehavior, CallablePhaseBehaviors,
        ConstantBinaryOperation, ConstantTermData, ConstantTermId, ConstantValueData, ConstantValueKind,
        ExecutionProperty, PredicateDomain, PredicateSemanticSummary, SemanticValueStore, SymbolId, SymbolOrdinal,
        TypeId, UnionVariantSymbolId,
    };

    use super::{BodyClauses, FinalizerPromise, Obligations};
    use crate::ExecutionCondition;
    use crate::body::dataflow::BodyLocation;
    use crate::body::facts::BodyFacts;
    use crate::body::loans::BodyLoans;
    use crate::body::terms::{BodyTerms, PredicateCondition};
    use crate::body::test_support::{Body, NO_CALLEES, NO_CLAUSES, NO_CONDITIONS, RETURN, goto, rules};
    use crate::body::types::BodyTypes;
    use crate::execution_guarantees::{Range, ScalarType, ValueTypes};

    fn branch_on(condition: bray_ir::MirValueId, then: MirBlockId, otherwise: MirBlockId) -> MirTerminatorKind {
        MirTerminatorKind::Branch {
            condition: MirOperand::Value(condition),
            then_edge: MirEdge::new(then, []),
            else_edge: MirEdge::new(otherwise, []),
        }
    }

    /// Returns types that make the values of `ty` integers from zero to `maximum`.
    fn integers_up_to(ty: TypeId, maximum: u32) -> BodyTypes {
        BodyTypes {
            values: ValueTypes {
                scalars: [(ty, ScalarType::Integer(Range::new(BigInt::ZERO, BigInt::from(maximum))))].into(),
                ..ValueTypes::default()
            },
            ..BodyTypes::default()
        }
    }

    #[test]
    fn a_branch_condition_holds_where_its_edge_dominates() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));

        let [entry, then, otherwise, join] = [body.block(), body.block(), body.block(), body.block()];

        let zero = body.constant(0);
        let read = MirOperand::Copy(parameter.clone());
        let positive = body.binary(entry, MirBinaryOperator::GreaterThan, read.clone(), zero.clone());

        body.end(entry, branch_on(positive, then, otherwise));
        body.end(then, goto(join));
        body.end(otherwise, goto(join));
        body.end(join, RETURN);

        let ty = body.ty;

        let (unit, constants) = body.finish_with_constants(entry);

        let facts = BodyFacts::new(&unit);
        let loans = BodyLoans::new(&unit, &facts, &constants, rules(&|_| false));
        let terms = BodyTerms::new(&unit, &facts, &constants, &loans, NO_CONDITIONS);

        let types = integers_up_to(ty, 1023);

        let obligations = Obligations::new(&unit, &facts, &terms, &constants, NO_CLAUSES, types, &NO_CALLEES);

        let value = terms.operand_at(BodyLocation::Terminator(entry), &read);
        let zero = terms.operand_at(BodyLocation::Terminator(entry), &zero);
        let nonzero = ExecutionCondition::operation(BoundOperator::NotEqual, vec![value.clone(), zero.clone()]);
        let positive = ExecutionCondition::operation(BoundOperator::Greater, vec![value, zero]);

        let decide = |block, goal| {
            obligations
                .decide(BodyLocation::Terminator(block), goal)
                .expect("test conditions decode")
        };

        assert_eq!(decide(then, &nonzero), Some(true));

        assert_eq!(decide(otherwise, &positive), Some(false));

        assert_eq!(decide(otherwise, &nonzero), Some(false));

        assert_eq!(decide(join, &nonzero), None);
    }

    #[test]
    fn a_chain_of_statements_that_types_keep_in_range_solves_no_facts() {
        // Each statement continues with the result of the last one, as `value ^ (value >> 1)`.
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let entry = body.block();
        let one = body.constant(1);
        let mut value = MirOperand::Copy(parameter);

        for _ in 0..16 {
            let shifted = body.binary(entry, MirBinaryOperator::ShiftRight, value.clone(), one.clone());

            value =
                MirOperand::Value(body.binary(entry, MirBinaryOperator::BitwiseXor, value, MirOperand::Value(shifted)));
        }

        body.end(entry, RETURN);

        let ty = body.ty;

        let (unit, constants) = body.finish_with_constants(entry);

        let facts = BodyFacts::new(&unit);
        let loans = BodyLoans::new(&unit, &facts, &constants, rules(&|_| false));
        let terms = BodyTerms::new(&unit, &facts, &constants, &loans, NO_CONDITIONS);
        let types = integers_up_to(ty, 1023);

        let obligations = Obligations::new(&unit, &facts, &terms, &constants, NO_CLAUSES, types, &NO_CALLEES);

        obligations.known().expect("test conditions decode");

        assert_eq!(obligations.premises.groups.facts_in_graphs(), 0);
    }

    #[test]
    fn a_switch_case_equals_its_value_and_the_otherwise_edge_equals_none() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));

        let [entry, three, other] = [body.block(), body.block(), body.block()];

        let constant = body.constant(3);

        let MirOperand::Constant { value, .. } = constant else {
            unreachable!("a test constant is a constant operand");
        };

        let read = MirOperand::Copy(parameter);

        body.end(
            entry,
            MirTerminatorKind::Switch {
                discriminant: read.clone(),
                cases: [MirSwitchCase::new(value, MirEdge::new(three, []))].into(),
                otherwise: MirEdge::new(other, []),
            },
        );

        body.end(three, RETURN);
        body.end(other, RETURN);

        let (unit, constants) = body.finish_with_constants(entry);

        let facts = BodyFacts::new(&unit);
        let loans = BodyLoans::new(&unit, &facts, &constants, rules(&|_| false));
        let terms = BodyTerms::new(&unit, &facts, &constants, &loans, NO_CONDITIONS);

        let obligations =
            Obligations::new(&unit, &facts, &terms, &constants, NO_CLAUSES, BodyTypes::default(), &NO_CALLEES);

        let is_three = ExecutionCondition::operation(
            BoundOperator::Equal,
            vec![
                terms.operand_at(BodyLocation::Terminator(entry), &read),
                terms.operand_at(BodyLocation::Terminator(entry), &constant),
            ],
        );

        assert_eq!(
            obligations
                .decide(BodyLocation::Terminator(three), &is_three)
                .expect("test conditions decode"),
            Some(true)
        );

        assert_eq!(
            obligations
                .decide(BodyLocation::Terminator(other), &is_three)
                .expect("test conditions decode"),
            Some(false)
        );
    }

    #[test]
    fn a_presence_test_says_whether_the_subject_is_absent() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));

        let [entry, present, absent] = [body.block(), body.block(), body.block()];

        let read = MirOperand::Copy(parameter);

        body.end(
            entry,
            MirTerminatorKind::PatternBranch {
                subject: read.clone(),
                predicate: MirPatternPredicate::NullablePresent,
                matched: MirEdge::new(present, []),
                unmatched: MirEdge::new(absent, []),
            },
        );

        body.end(present, RETURN);
        body.end(absent, RETURN);

        let (unit, constants) = body.finish_with_constants(entry);

        let facts = BodyFacts::new(&unit);
        let loans = BodyLoans::new(&unit, &facts, &constants, rules(&|_| false));
        let terms = BodyTerms::new(&unit, &facts, &constants, &loans, NO_CONDITIONS);

        let obligations =
            Obligations::new(&unit, &facts, &terms, &constants, NO_CLAUSES, BodyTypes::default(), &NO_CALLEES);

        let ty = constants.unborrowed_type(unit.operand_type(&read).expect("a parameter has a type"));
        let none = ConstantValueData::new(ty, ConstantValueKind::NullableAbsent);

        let is_absent = ExecutionCondition::operation(
            BoundOperator::Equal,
            vec![
                terms.operand_at(BodyLocation::Terminator(entry), &read),
                ExecutionCondition::new(crate::ExecutionConditionKind::Literal(Arc::new(none))),
            ],
        );

        let decide = |block| {
            obligations
                .decide(BodyLocation::Terminator(block), &is_absent)
                .expect("test conditions decode")
        };

        assert_eq!((decide(present), decide(absent)), (Some(false), Some(true)));
    }

    /// The predicates of `requires(first > 0)` and `ensures(result == first)`.
    fn predicates(values: &SemanticValueStore, zero: &MirOperand) -> [PredicateSemanticSummary; 2] {
        let MirOperand::Constant { value, .. } = zero else {
            unreachable!("a test constant is a constant operand");
        };

        let term = |data| values.intern_constant_term(data).expect("test term interns");
        let first = term(ConstantTermData::CallableArgument(SymbolOrdinal::new(0)));
        let result = term(ConstantTermData::CallableArgument(SymbolOrdinal::new(1)));
        let zero = term(ConstantTermData::Value(*value));

        [
            (ConstantBinaryOperation::Greater, first, zero),
            (ConstantBinaryOperation::Equal, result, first),
        ]
        .map(|(operation, left, right)| {
            let condition = term(ConstantTermData::Binary { operation, left, right });

            PredicateSemanticSummary::new().with_condition(Some(condition), PredicateDomain::Value)
        })
    }

    /// A callee with `requires(first > 0)` and `ensures(result == first)`.
    fn contract(body: &Body, zero: &MirOperand) -> Arc<CallablePhaseBehaviors> {
        let [requires, ensures] = predicates(&body.values, zero);

        Arc::new(CallablePhaseBehaviors::synchronous(
            CallablePhaseBehavior::empty().with_predicates([requires], [ensures]),
        ))
    }

    /// The condition of a body that states `requires(first > 0)`.
    fn requires(values: &SemanticValueStore, zero: &MirOperand) -> [ConstantTermId; 1] {
        let [requires, _] = predicates(values, zero);

        [requires.condition().expect("the requirement has a condition")]
    }

    #[test]
    fn a_body_starts_with_its_own_requirement_until_the_parameter_changes() {
        // The requirement names the first parameter. The body also declares one that it never uses.
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let other = body.storage(MirStorageKind::Local);
        let entry = body.block();
        let zero = body.constant(0);
        let read = MirOperand::Copy(parameter.clone());

        body.store(entry, &other, zero.clone());

        let change = body.call(entry, []);

        body.store(entry, &parameter, MirOperand::Value(change));
        body.end(entry, RETURN);

        let ty = body.ty;

        let (unit, constants) = body.finish_with_constants(entry);

        let requires = requires(&constants, &zero);
        let facts = BodyFacts::new(&unit);
        let loans = BodyLoans::new(&unit, &facts, &constants, rules(&|_| false));
        let terms = BodyTerms::new(&unit, &facts, &constants, &loans, NO_CONDITIONS);

        let own = BodyClauses {
            requires: &requires,
            inputs: &[ty, ty],
            ..NO_CLAUSES
        };

        let obligations = Obligations::new(&unit, &facts, &terms, &constants, own, BodyTypes::default(), &NO_CALLEES);

        let first = unit.block(entry).expect("the entry block exists").operations()[0];

        let positive = |at| {
            let goal = ExecutionCondition::operation(
                BoundOperator::Greater,
                vec![terms.operand_at(at, &read), terms.operand_at(at, &zero)],
            );

            obligations.decide(at, &goal).expect("test conditions decode")
        };

        assert_eq!(positive(BodyLocation::Operation(first)), Some(true));
        assert_eq!(positive(BodyLocation::Terminator(entry)), None);
    }

    #[test]
    fn an_asserted_check_is_proven_until_what_it_observes_may_have_changed() {
        // The body requires `first > 0` and asserts it three times: at the start, after a call that can't reach the
        // parameter, and after a call that may write to it.
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));

        let [entry, second, third, done, failed] = std::array::from_fn(|_| body.block());

        let zero = body.constant(0);

        let assert_positive = |body: &mut Body, block, next| {
            let observed = body.borrow(block, BorrowKind::Shared, &parameter);
            let holds = body.predicate(block, [MirOperand::Value(observed)]);

            body.end(block, branch_on(holds, next, failed));
            body.builder.mark_asserted_check(block);
        };

        assert_positive(&mut body, entry, second);

        body.call(second, []);

        assert_positive(&mut body, second, third);

        let written = body.borrow(third, BorrowKind::Mutable, &parameter);

        // Only the last block borrows the parameter for a call that can write to it.
        body.call(third, [MirOperand::Value(written)]);

        assert_positive(&mut body, third, done);

        body.end(done, RETURN);
        body.end(failed, RETURN);

        let ty = body.ty;

        let (unit, constants) = body.finish_with_constants(entry);

        let requires = requires(&constants, &zero);

        let conditions = |_: &_| {
            Some(PredicateCondition {
                condition: requires[0],
                inputs: [Some(0), None].into(),
            })
        };

        let facts = BodyFacts::new(&unit);
        let loans = BodyLoans::new(&unit, &facts, &constants, rules(&|_| true));
        let terms = BodyTerms::new(&unit, &facts, &constants, &loans, &conditions);
        let own = BodyClauses { requires: &requires, inputs: &[ty], ..NO_CLAUSES };

        let decided = Obligations::new(&unit, &facts, &terms, &constants, own, BodyTypes::default(), &NO_CALLEES)
            .decided_checks()
            .expect("test conditions decode");

        assert_eq!(decided.get(&entry), Some(&true));
        assert_eq!(decided.get(&third), None);
    }

    #[test]
    fn a_block_that_must_be_unreachable_is_reached_unless_what_is_known_on_the_way_rules_it_out() {
        // The body branches on `first > 0` and must never take the false edge. Only its requirement rules that out.
        for required in [true, false] {
            let mut body = Body::new();
            let parameter = body.storage(MirStorageKind::Parameter(0));

            let [entry, done, impossible] = [body.block(), body.block(), body.block()];

            let zero = body.constant(0);

            let positive =
                body.binary(entry, MirBinaryOperator::GreaterThan, MirOperand::Copy(parameter), zero.clone());

            body.end(entry, branch_on(positive, done, impossible));
            body.end(done, RETURN);
            body.end(impossible, MirTerminatorKind::Unreachable);

            body.builder.require_proof(impossible, bray_ir::MirRequiredProof::NoElseBody);

            let ty = body.ty;

            let (unit, constants) = body.finish_with_constants(entry);

            let requires = if required {
                requires(&constants, &zero).to_vec()
            } else {
                Vec::new()
            };

            let facts = BodyFacts::new(&unit);
            let loans = BodyLoans::new(&unit, &facts, &constants, rules(&|_| false));
            let terms = BodyTerms::new(&unit, &facts, &constants, &loans, NO_CONDITIONS);
            let own = BodyClauses { requires: &requires, inputs: &[ty], ..NO_CLAUSES };

            let missing = Obligations::new(&unit, &facts, &terms, &constants, own, BodyTypes::default(), &NO_CALLEES)
                .missing_proofs()
                .expect("test conditions decode");

            assert_eq!(missing.len(), usize::from(!required), "required: {required}");
        }
    }

    #[test]
    fn a_call_requires_its_precondition_and_establishes_its_postcondition() {
        for guarded in [true, false] {
            let mut body = Body::new();
            let parameter = body.storage(MirStorageKind::Parameter(0));

            let [entry, then, otherwise] = [body.block(), body.block(), body.block()];

            let zero = body.constant(0);
            let read = MirOperand::Copy(parameter);
            let positive = body.binary(entry, MirBinaryOperator::GreaterThan, read.clone(), zero.clone());

            let calling = if guarded {
                then
            } else {
                entry
            };

            if guarded {
                body.end(entry, branch_on(positive, then, otherwise));
            }

            let promised = contract(&body, &zero);
            let result = body.call_with_contract(calling, [read.clone()], promised);

            body.end(calling, RETURN);
            body.end(otherwise, RETURN);

            if !guarded {
                // The branch blocks stay unreachable.
                body.end(then, RETURN);
            }

            let (unit, constants) = body.finish_with_constants(entry);

            let facts = BodyFacts::new(&unit);
            let loans = BodyLoans::new(&unit, &facts, &constants, rules(&|_| false));
            let terms = BodyTerms::new(&unit, &facts, &constants, &loans, NO_CONDITIONS);

            let obligations =
                Obligations::new(&unit, &facts, &terms, &constants, NO_CLAUSES, BodyTypes::default(), &NO_CALLEES);

            let call = unit
                .block(calling)
                .expect("calling block exists")
                .operations()
                .last()
                .copied()
                .expect("the call");

            let value = terms.operand_at(BodyLocation::Operation(call), &read);
            let zero = terms.operand_at(BodyLocation::Operation(call), &zero);
            let positive = ExecutionCondition::operation(BoundOperator::Greater, vec![value.clone(), zero]);

            let unproven = obligations
                .unproven_clauses()
                .expect("test clauses decode")
                .requirements
                .iter()
                .map(|requirement| requirement.operation)
                .collect::<Vec<_>>();

            assert_eq!(
                unproven,
                if guarded {
                    vec![]
                } else {
                    vec![call]
                }
            );

            let before = obligations
                .decide(BodyLocation::Operation(call), &positive)
                .expect("test clauses decode");

            assert_eq!(before, guarded.then_some(true));

            let returned = ExecutionCondition::operation(BoundOperator::Equal, vec![terms.value(result), value]);

            let after = |goal| {
                obligations
                    .decide(BodyLocation::Terminator(calling), goal)
                    .expect("test clauses decode")
            };

            assert_eq!((after(&positive), after(&returned)), (Some(true), Some(true)));
        }
    }

    #[test]
    fn a_failed_call_establishes_no_postcondition() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let report = body.storage(MirStorageKind::Local);

        let [entry, completed, joined, panicked, cancelled] = std::array::from_fn(|_| body.block());

        let zero = body.constant(0);
        let read = MirOperand::Copy(parameter);
        let promised = contract(&body, &zero);
        let result = body.call_with_contract(entry, [read.clone()], promised);

        body.end(
            entry,
            MirTerminatorKind::CheckCallOutcome {
                completed: MirEdge::new(completed, []),
                panicked: MirCallReportEdge::new(MirEdge::new(panicked, []), report.clone()),
                cancelled: MirCallReportEdge::new(MirEdge::new(cancelled, []), report),
                returned_input: None,
            },
        );

        body.end(completed, MirTerminatorKind::Goto(MirEdge::new(joined, [])));

        for block in [joined, panicked, cancelled] {
            body.end(block, RETURN);
        }

        let (unit, constants) = body.finish_with_constants(entry);

        let facts = BodyFacts::new(&unit);
        let loans = BodyLoans::new(&unit, &facts, &constants, rules(&|_| false));
        let terms = BodyTerms::new(&unit, &facts, &constants, &loans, NO_CONDITIONS);

        let obligations =
            Obligations::new(&unit, &facts, &terms, &constants, NO_CLAUSES, BodyTypes::default(), &NO_CALLEES);

        let holds = |block, operator, left, right: &MirOperand| {
            let at = BodyLocation::Terminator(block);
            let goal = ExecutionCondition::operation(operator, vec![left, terms.operand_at(at, right)]);

            obligations.decide(at, &goal).expect("test clauses decode")
        };

        for (block, returned) in [
            (completed, Some(true)),
            (joined, Some(true)),
            (panicked, None),
            (cancelled, None),
            (entry, None),
        ] {
            assert_eq!(holds(block, BoundOperator::Equal, terms.value(result), &read), returned);

            // The requirement held when the call started, whatever came of it.
            let argument = terms.operand_at(BodyLocation::Terminator(block), &read);

            assert_eq!(holds(block, BoundOperator::Greater, argument, &zero), Some(true));
        }
    }

    #[test]
    fn a_postcondition_about_a_borrowed_place_speaks_of_what_the_call_leaves_there() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let value = body.storage(MirStorageKind::Local);
        let entry = body.block();
        let zero = body.constant(0);

        body.store(entry, &value, MirOperand::Copy(parameter.clone()));

        let borrow = body.borrow(entry, BorrowKind::Mutable, &value);
        let promised = contract(&body, &zero);
        let result = body.call_with_contract(entry, [MirOperand::Value(borrow)], promised);

        body.end(entry, RETURN);

        let (unit, constants) = body.finish_with_constants(entry);

        let facts = BodyFacts::new(&unit);
        let loans = BodyLoans::new(&unit, &facts, &constants, rules(&|_| true));
        let terms = BodyTerms::new(&unit, &facts, &constants, &loans, NO_CONDITIONS);

        let obligations =
            Obligations::new(&unit, &facts, &terms, &constants, NO_CLAUSES, BodyTypes::default(), &NO_CALLEES);

        let at = BodyLocation::Terminator(entry);

        let returned = |place| {
            let held = terms.operand_at(at, &MirOperand::Copy(place));
            let goal = ExecutionCondition::operation(BoundOperator::Equal, vec![terms.value(result), held]);

            obligations.decide(at, &goal).expect("test clauses decode")
        };

        assert_eq!(returned(value), Some(true));
        assert_eq!(returned(parameter), None);
    }

    #[test]
    fn a_finalizer_completes_where_a_pure_total_domain_holds_and_succeeds() {
        let mut body = Body::new();
        let owner = body.storage(MirStorageKind::Parameter(0));

        let [entry, then, otherwise] = [body.block(), body.block(), body.block()];

        let zero = body.constant(0);

        let positive = body.binary(
            entry,
            MirBinaryOperator::GreaterThan,
            MirOperand::Copy(owner.clone()),
            zero.clone(),
        );

        body.end(entry, branch_on(positive, then, otherwise));
        body.end(then, RETURN);
        body.end(otherwise, RETURN);

        let (unit, constants) = body.finish_with_constants(entry);

        let facts = BodyFacts::new(&unit);
        let loans = BodyLoans::new(&unit, &facts, &constants, rules(&|_| false));
        let terms = BodyTerms::new(&unit, &facts, &constants, &loans, NO_CONDITIONS);

        let obligations =
            Obligations::new(&unit, &facts, &terms, &constants, NO_CLAUSES, BodyTypes::default(), &NO_CALLEES);

        let MirOperand::Constant { value: zero, .. } = zero else {
            unreachable!("a test constant is a constant operand");
        };

        let term = |data| constants.intern_constant_term(data).expect("test term interns");
        let receiver = term(ConstantTermData::CallableArgument(SymbolOrdinal::new(0)));
        let result = term(ConstantTermData::CallableArgument(SymbolOrdinal::new(1)));
        let zero = term(ConstantTermData::Value(zero));
        let ok = UnionVariantSymbolId::from_symbol_id(SymbolId::new(1));
        let succeeds = term(ConstantTermData::VariantTest { subject: result, variant: ok });

        // `when(self > 0) { executes(...) ensures(...) }`
        let contract =
            |properties: &[ExecutionProperty], postconditions: &[ConstantTermId]| CallableExecutionContract {
                domains: Arc::new([CallableExecutionDomain {
                    ordinal: SymbolOrdinal::new(0),
                    entry: Arc::new([term(ConstantTermData::Binary {
                        operation: ConstantBinaryOperation::Greater,
                        left: receiver,
                        right: zero,
                    })]),
                    properties: properties.into(),
                    postconditions: postconditions.iter().map(|term| (SymbolOrdinal::new(1), *term)).collect(),
                }]),
                constraint_calls: None,
            };

        let completes = |block, contract: &CallableExecutionContract, success| {
            let promise = FinalizerPromise {
                contract: Arc::new(contract.clone()),
                success,
                requires: BTreeSet::new(),
                waits: false,
            };

            obligations
                .finalizer_completes(BodyLocation::Terminator(block), &owner, &promise)
                .expect("test clauses decode")
        };

        let both = [ExecutionProperty::Pure, ExecutionProperty::Total];
        let returns_unit = contract(&both, &[]);

        assert_eq!(
            (completes(then, &returns_unit, None), completes(otherwise, &returns_unit, None)),
            (true, false)
        );

        // A `Result` finalizer must also say it succeeds, and a domain must promise both properties.
        assert!(!completes(then, &returns_unit, Some(ok)));
        assert!(completes(then, &contract(&both, &[succeeds]), Some(ok)));
        assert!(!completes(then, &contract(&[ExecutionProperty::Total], &[]), None));
    }
}
