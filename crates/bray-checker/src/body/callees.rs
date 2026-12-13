use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::rc::Rc;

use bray_ir::{MirOperationId, MirUnit};
use bray_symbols::{
    CallFacts, CallImplementation, CallableDefinitionId, CallableInstanceData, ConstantBinaryOperation,
    ConstantTermData, ConstantTermId, ConstantUnaryOperation, ImplementationInstanceId, SemanticValueStore,
    SemanticValueStoreError, SymbolOrdinal, TypeId,
};

use super::known::{ContractCall, Established};
use super::obligations::BodyClauses;
use super::terms::PredicateCondition;
use crate::execution_guarantees::{ConditionEncoder, ValueName, before_call, decode_body_facts};
use crate::{ExecutionCondition, ExecutionConditionKind};

/// The `const` function that a call selects, with what says which implementation supplies its body.
pub type ConstantCallee = (CallableInstanceData, Option<CallImplementation>);

/// What is known about the `const` functions that a body's proofs speak of, and about the default values of the arguments
/// that its calls omit.
#[derive(Debug, Default)]
pub struct KnownCallees {
    callees: BTreeMap<ConstantCallee, KnownCallee>,
    /// What the default says that each of these operations evaluates.
    defaults: BTreeMap<MirOperationId, CallFacts>,
}

#[derive(Debug)]
struct KnownCallee {
    /// The declaration that has the body.
    body: CallableDefinitionId,
    facts: CallFacts,
    /// The functions that it calls and that call it again. Nothing about their bodies is available in this one.
    recursive: BTreeSet<ConstantCallee>,
}

/// A `const` function that a proof speaks of.
pub struct CalledBody {
    /// The declaration that has the body.
    pub body: CallableDefinitionId,
    /// What holds after a call, for the arguments of the function's generic parameters.
    pub facts: CallFacts,
    /// Whether the facts only say that the call is one to the function of an implementation, which has the body.
    pub is_selection: bool,
}

/// The bodies from a proof to a call that it reads. Each one calls the next.
struct Chain {
    body: CallableDefinitionId,
    from: Option<Rc<Chain>>,
}

/// Returns what a declaration without a visible body says: where its `requires` hold, its `ensures` do.
pub fn declared_facts(
    values: &SemanticValueStore,
    boolean_type: TypeId,
    clauses: &BodyClauses<'_>,
    changes_inputs: bool,
) -> Result<CallFacts, SemanticValueStoreError> {
    let mut encoder = ConditionEncoder::for_body(values, boolean_type, []);

    promised_facts(
        values,
        &mut encoder,
        clauses,
        Established { conditions: Vec::new(), changes_inputs },
    )
}

/// Returns that a call with a number of inputs is one to the function of an implementation, besides what is `declared`
/// about the function that the call names.
pub fn selection_facts(
    values: &SemanticValueStore,
    (function, implementation): (CallableInstanceData, ImplementationInstanceId),
    inputs: usize,
    result: TypeId,
    declared: Option<&CallFacts>,
) -> Result<CallFacts, SemanticValueStoreError> {
    let count = u32::try_from(inputs).expect("the inputs of a callable fit in u32");
    let value = |ordinal| values.intern_constant_term(ConstantTermData::CallableArgument(SymbolOrdinal::new(ordinal)));

    let arguments = (0..count)
        .map(|input| before_call(values, value(input)?))
        .collect::<Result<Vec<_>, _>>()?;

    let call = values.intern_constant_term(ConstantTermData::call(
        values.intern_callable_instance(function)?,
        Some(CallImplementation::Selected(implementation)),
        [implementation],
        arguments,
    ))?;

    let is_same = values.intern_constant_term(ConstantTermData::Binary {
        operation: ConstantBinaryOperation::Same,
        left: value(count)?,
        right: values.intern_constant_term(ConstantTermData::typed(call, result))?,
    })?;

    let conditions = declared.map(CallFacts::conditions).unwrap_or_default();

    Ok(CallFacts::new(
        conditions.iter().copied().chain([is_same]),
        inputs,
        declared.is_some_and(CallFacts::changes_inputs),
    ))
}

/// Returns what the body and the declaration of a function say where its `requires` hold. A condition can name a call
/// that never runs, so it doesn't show that they do.
pub(super) fn promised_facts(
    values: &SemanticValueStore,
    encoder: &mut ConditionEncoder<'_>,
    clauses: &BodyClauses<'_>,
    established: Established,
) -> Result<CallFacts, SemanticValueStoreError> {
    let either = |left, right| {
        values.intern_constant_term(ConstantTermData::Binary {
            operation: ConstantBinaryOperation::LogicalOr,
            left,
            right,
        })
    };

    let not = |operand| {
        values.intern_constant_term(ConstantTermData::Unary {
            operation: ConstantUnaryOperation::LogicalNot,
            operand,
        })
    };

    let mut conditions = established.conditions;

    conditions.extend(clauses.ensures.iter().flatten());

    if !clauses.requires.is_empty() && !conditions.is_empty() {
        // One name for all requirements keeps the conditions small.
        let valid = encoder.unnamed(encoder.boolean_type())?;
        let invalid = not(valid)?;

        for condition in &mut conditions {
            *condition = either(invalid, *condition)?;
        }

        let mut enters = valid;

        for required in clauses.requires {
            enters = either(not(before_call(values, *required)?)?, enters)?;
        }

        conditions.push(enters);
    }

    Ok(CallFacts::new(conditions, clauses.inputs.len(), established.changes_inputs))
}

/// Returns the `const` functions that the conditions call.
fn called_by(
    facts: &CallFacts,
    values: &SemanticValueStore,
) -> Result<BTreeSet<ConstantCallee>, SemanticValueStoreError> {
    let mut callees = BTreeSet::new();

    for condition in over_inputs(facts, values) {
        visit_calls(&condition?, &mut |_, callee| {
            callees.insert(callee);
        });
    }

    Ok(callees)
}

/// Returns the conditions with a name for each input.
pub(super) fn over_inputs<'a>(
    facts: &'a CallFacts,
    values: &'a SemanticValueStore,
) -> impl Iterator<Item = Result<ExecutionCondition, SemanticValueStoreError>> {
    let inputs = (0..=facts.inputs())
        .map(|input| {
            ExecutionCondition::new(ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(input))))
        })
        .collect::<Vec<_>>();

    decode_body_facts(values, facts.conditions(), &inputs, &inputs, 0)
        .collect::<Vec<_>>()
        .into_iter()
}

impl KnownCallees {
    /// Returns that nothing is known but default values. Calls that their facts name say nothing more.
    pub const fn of_defaults(defaults: BTreeMap<MirOperationId, CallFacts>) -> Self {
        Self { callees: BTreeMap::new(), defaults }
    }

    /// Finds what is known about the `const` functions that a proof calls, and about those that their facts call. `own` is
    /// the declaration that the proof is about. A function that calls it again says nothing about its body there.
    pub fn collect<E: From<SemanticValueStoreError>>(
        values: &SemanticValueStore,
        mut called: BTreeSet<ConstantCallee>,
        defaults: BTreeMap<MirOperationId, CallFacts>,
        own: Option<CallableDefinitionId>,
        mut find: impl FnMut(&ConstantCallee) -> Result<Option<CalledBody>, E>,
    ) -> Result<Self, E> {
        for facts in defaults.values() {
            called.extend(called_by(facts, values)?);
        }

        let start = own.map(|body| Rc::new(Chain { body, from: None }));
        let mut found = BTreeMap::<ConstantCallee, Option<KnownCallee>>::new();
        let mut calls = BTreeMap::<_, BTreeSet<_>>::new();

        let mut pending = called
            .into_iter()
            .map(|callee| (callee, start.clone()))
            .collect::<VecDeque<_>>();

        while let Some((callee, chain)) = pending.pop_front() {
            let body = if let Some(known) = found.get(&callee) {
                known.as_ref().map(|known| known.body)
            } else if let Some(CalledBody { body, facts, is_selection }) = find(&callee)? {
                // Types can grow with each call back, so a body that is being read isn't read for other types.
                if !chain.as_deref().is_some_and(|chain| chain.contains(body)) {
                    let callees = called_by(&facts, values)?;

                    let chain = if is_selection {
                        chain.clone()
                    } else {
                        Some(Rc::new(Chain { body, from: chain.clone() }))
                    };

                    pending.extend(callees.iter().map(|callee| (*callee, chain.clone())));

                    // Naming the function of the implementation doesn't read its body.
                    let recursive = if is_selection {
                        BTreeSet::new()
                    } else {
                        callees
                    };

                    found.insert(callee, Some(KnownCallee { body, facts, recursive }));
                }

                Some(body)
            } else {
                found.insert(callee, None);

                None
            };

            if let (Some(chain), Some(body)) = (chain, body) {
                calls.entry(chain.body).or_default().insert(body);
            }
        }

        let mut callees = found
            .into_iter()
            .filter_map(|(callee, known)| Some((callee, known?)))
            .filter(|(_, known)| !own.is_some_and(|own| reaches(&calls, known.body, own)))
            .collect::<BTreeMap<_, _>>();

        let bodies = callees
            .iter()
            .map(|(callee, known)| (*callee, known.body))
            .collect::<BTreeMap<_, _>>();

        for known in callees.values_mut() {
            let body = known.body;

            known
                .recursive
                .retain(|callee| bodies.get(callee).is_some_and(|callee| reaches(&calls, *callee, body)));
        }

        Ok(Self { callees, defaults })
    }

    pub(super) fn is_empty(&self) -> bool {
        self.callees.is_empty()
    }

    /// Returns what is known about a function.
    pub(super) fn facts(&self, callee: &ConstantCallee) -> Option<&CallFacts> {
        self.callees.get(callee).map(|known| &known.facts)
    }

    /// Whether a function that another one calls also calls that one again.
    pub(super) fn is_recursive(&self, caller: &ConstantCallee, callee: &ConstantCallee) -> bool {
        self.callees.get(caller).is_some_and(|known| known.recursive.contains(callee))
    }

    /// Returns what the default says that an operation evaluates.
    pub(super) fn default_value(&self, operation: MirOperationId) -> Option<&CallFacts> {
        self.defaults.get(&operation)
    }

    pub(super) fn all_facts(&self) -> impl Iterator<Item = &CallFacts> {
        self.callees.values().map(|known| &known.facts).chain(self.defaults.values())
    }
}

impl Chain {
    fn contains(&self, body: CallableDefinitionId) -> bool {
        std::iter::successors(Some(self), |chain| chain.from.as_deref()).any(|chain| chain.body == body)
    }
}

/// Whether calls lead from one body to another, or back to itself.
fn reaches(
    calls: &BTreeMap<CallableDefinitionId, BTreeSet<CallableDefinitionId>>,
    from: CallableDefinitionId,
    to: CallableDefinitionId,
) -> bool {
    let mut seen = BTreeSet::new();
    let mut pending = vec![from];

    while let Some(body) = pending.pop() {
        if body == to {
            return true;
        }

        if seen.insert(body) {
            pending.extend(calls.get(&body).into_iter().flatten());
        }
    }

    false
}

/// Returns the `const` functions that a body calls and that the conditions in its proofs call.
pub fn called_constants<'a>(
    values: &SemanticValueStore,
    unit: &MirUnit,
    own: &BodyClauses<'_>,
    predicates: impl IntoIterator<Item = &'a PredicateCondition>,
) -> Result<BTreeSet<ConstantCallee>, SemanticValueStoreError> {
    let mut callees = BTreeSet::new();

    for call in unit.operations().iter().filter_map(ContractCall::of) {
        if let Some(constant) = call.constant() {
            callees.insert((constant.callable(), constant.implementation()));
        }
    }

    for (condition, inputs) in conditions_read(unit, own, predicates) {
        visit_calls(
            &crate::execution_condition_from_type_term(values, condition, inputs)?,
            &mut |_, callee| {
                callees.insert(callee);
            },
        );
    }

    Ok(callees)
}

/// Returns the conditions that the proofs of a body read, each with how many inputs it speaks of: those of the body's
/// own clauses, those of its calls and those of the predicates that it evaluates.
pub(super) fn conditions_read<'a>(
    unit: &MirUnit,
    own: &BodyClauses<'_>,
    predicates: impl IntoIterator<Item = &'a PredicateCondition>,
) -> BTreeSet<(ConstantTermId, usize)> {
    let mut conditions = own
        .requires
        .iter()
        .chain(own.ensures.iter().flatten())
        .chain(own.constraints)
        .chain(own.completion.iter().flat_map(|completion| completion.established))
        .map(|condition| (*condition, own.inputs.len()))
        .collect::<BTreeSet<_>>();

    conditions.extend(
        predicates
            .into_iter()
            .map(|predicate| (predicate.condition, predicate.inputs.len())),
    );

    for call in unit.operations().iter().filter_map(ContractCall::of) {
        conditions.extend(
            call.behaviors
                .invocation()
                .predicate_requirements()
                .iter()
                .chain(call.behaviors.body().predicate_guarantees())
                .filter_map(|predicate| Some((predicate.condition()?, call.inputs()))),
        );
    }

    conditions
}

/// Visits each call to a `const` function in a condition once.
pub(super) fn visit_calls(condition: &ExecutionCondition, visit: &mut impl FnMut(&ExecutionCondition, ConstantCallee)) {
    visit_parts(condition, &mut |part| {
        if let ExecutionConditionKind::Call(callable, implementation, ..) = part.kind() {
            visit(part, (*callable, *implementation));
        }
    });
}

/// Visits each part of a condition once, from the whole condition on.
pub(super) fn visit_parts(condition: &ExecutionCondition, visit: &mut impl FnMut(&ExecutionCondition)) {
    let mut seen = HashSet::new();
    let mut pending = vec![condition];

    while let Some(condition) = pending.pop() {
        if seen.insert(condition) {
            visit(condition);
            pending.extend(condition.children());
        }
    }
}
