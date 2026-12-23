use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::rc::Rc;

use bray_ir::{MirOperationId, MirOperationKind, MirStorageId, MirUnit};
use bray_symbols::{
    AnySymbolId, CallFacts, CallImplementation, CallableInstanceData, ConstantBinaryOperation, ConstantProjection,
    ConstantProjectionKind, ConstantTermData, ConstantTermId, ConstantUnaryOperation, DefaultValueProvider,
    GenericSubstitutionId, ImplementationInstanceId, ImplementationRequirementKey, PredicateInstanceData,
    SemanticValueStore, SemanticValueStoreError, SymbolOrdinal, TypeData, TypeId,
};

use super::known::{ContractCall, Established};
use super::obligations::BodyClauses;
use super::terms::PredicateCondition;
use crate::execution_guarantees::{ConditionEncoder, ExecutionCallee, ValueName, before_call, decode_body_facts};
use crate::{ExecutionCondition, ExecutionConditionKind};

/// What a condition can name although only a declaration says what it means.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum ConstantCallee {
    /// The `const` function that a call selects, with what says which implementation supplies its body.
    Function(CallableInstanceData, Option<CallImplementation>),
    /// The value that a call uses for an argument it omits, with the generic arguments of the called function and what
    /// says which implementation supplies the body.
    Default(DefaultValueProvider, GenericSubstitutionId, Option<CallImplementation>),
    /// A constant that depends on generic parameters, which counts as a call without arguments.
    Constant(ConstantTermId),
    /// A trait's predicate on a type.
    Predicate(PredicateInstanceData),
}

/// What is known about the `const` functions and the constants that a body's proofs speak of, about the default values of
/// the arguments that its calls omit, and about the statics that it uses.
#[derive(Debug, Default)]
pub struct KnownCallees {
    callees: BTreeMap<ConstantCallee, KnownCallee>,
    /// The types of the constants.
    constants: BTreeMap<ValueName, TypeId>,
    /// What the default says that each of these operations evaluates.
    defaults: BTreeMap<MirOperationId, CallFacts>,
    /// What the initializer says about the static in each of these storages.
    statics: BTreeMap<MirStorageId, CallFacts>,
    viewed: ViewedTypes,
}

/// The types whose values a body turns into each trait view.
#[derive(Debug, Default)]
pub struct ViewedTypes(BTreeMap<TypeId, BTreeSet<TypeId>>);

impl ViewedTypes {
    pub fn of(values: &SemanticValueStore, unit: &MirUnit) -> Self {
        let mut viewed = BTreeMap::<_, BTreeSet<_>>::new();

        for operation in unit.operations() {
            let (MirOperationKind::TraitView { operand, .. }, Some(result)) = (operation.kind(), operation.result())
            else {
                continue;
            };

            let view = unit.value(result).expect("a result belongs to its body").ty();
            let subject = unit.operand_type(operand).expect("a viewed value belongs to its body");

            viewed
                .entry(viewed_type(values, view))
                .or_default()
                .insert(viewed_type(values, subject));
        }

        Self(viewed)
    }

    /// Returns the function of a trait that a call through a view selects when the viewed value has this type.
    fn select(&self, callee: ConstantCallee, subject: TypeId) -> Option<ConstantCallee> {
        let ConstantCallee::Function(function, Some(CallImplementation::Required(requirement))) = callee else {
            return None;
        };

        self.0.get(&requirement.subject())?.contains(&subject).then(|| {
            let requirement = ImplementationRequirementKey::new(subject, requirement.trait_application());

            ConstantCallee::Function(function, Some(CallImplementation::Required(requirement)))
        })
    }

    /// Returns the functions that a call through a view can select in this body.
    fn selected(&self, callee: ConstantCallee) -> impl Iterator<Item = ConstantCallee> {
        let subjects = match callee {
            ConstantCallee::Function(_, Some(CallImplementation::Required(requirement))) => {
                self.0.get(&requirement.subject())
            }
            _ => None,
        };

        subjects
            .into_iter()
            .flatten()
            .filter_map(move |subject| self.select(callee, *subject))
    }
}

/// Returns the type of the value that a borrow or a box gives a view of.
fn viewed_type(values: &SemanticValueStore, ty: TypeId) -> TypeId {
    match values.type_data(ty) {
        TypeData::Borrow { target, .. } | TypeData::OwnedIndirection { target, .. } => *target,
        other => panic!("a view is a borrow or a box: {other:?}"),
    }
}

/// Returns the type of what a borrow refers to, or the type itself.
fn referent(values: &SemanticValueStore, ty: TypeId) -> TypeId {
    match values.type_data(ty) {
        TypeData::Borrow { target, .. } => *target,
        _ => ty,
    }
}

#[derive(Debug)]
struct KnownCallee {
    body: ReadBody,
    facts: CallFacts,
    /// The functions that it calls and that call it again. Nothing about their bodies is available in this one.
    recursive: BTreeSet<ConstantCallee>,
}

/// A `const` function or a constant that a proof speaks of.
pub struct CalledBody {
    /// The declaration that has the body or the value.
    pub body: AnySymbolId,
    /// The type of a constant. The type of a call is part of the condition that names it.
    pub constant_type: Option<TypeId>,
    /// What holds after a call, for the arguments of the function's generic parameters.
    pub facts: CallFacts,
    /// Whether the facts only say that the call is one to the function of an implementation, which has the body.
    pub is_selection: bool,
}

/// The bodies from a proof to a call that it reads. Each one calls the next.
struct Chain {
    body: ReadBody,
    from: Option<Rc<Chain>>,
}

/// A body whose facts a proof reads.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct ReadBody {
    /// The declaration that has the body.
    declaration: AnySymbolId,
    /// The trait's predicate that the body defines, on the type that it is named on. A predicate never uses itself, but
    /// its body can name the same predicate on a type inside its own type.
    predicate: Option<PredicateInstanceData>,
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

/// How the result of a trait's function compares to the result of the function that an implementation has for it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SelectedResult {
    /// Both have the same type.
    Same,
    /// The trait's function returns `T?` and the implementation's function `T`.
    Presented,
    /// The trait's function returns `T` and the implementation's function a `T?` that always has a value.
    Unwrapped,
}

/// Returns that a call with a number of inputs is one to the function of an implementation, besides what is `declared`
/// about the function that the call names. `result` is the type of what the implementation's function returns.
pub fn selection_facts(
    values: &SemanticValueStore,
    (function, implementation): (CallableInstanceData, ImplementationInstanceId),
    inputs: usize,
    (result, compared): (TypeId, SelectedResult),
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

    let returned = values.intern_constant_term(ConstantTermData::typed(call, result))?;

    let returned = match compared {
        SelectedResult::Same => returned,
        SelectedResult::Presented => values.intern_constant_term(ConstantTermData::NullablePresent(returned))?,
        SelectedResult::Unwrapped => values.intern_constant_term(ConstantTermData::Projection(
            ConstantProjection::new(returned, ConstantProjectionKind::NullableValue),
        ))?,
    };

    let is_same = values.intern_constant_term(ConstantTermData::Binary {
        operation: ConstantBinaryOperation::Same,
        left: value(count)?,
        right: returned,
    })?;

    let conditions = declared.map(CallFacts::conditions).unwrap_or_default();

    Ok(CallFacts::new(
        conditions.iter().copied().chain([is_same]),
        inputs,
        declared.is_some_and(CallFacts::changes_inputs),
    ))
}

/// Returns that a constant, or a predicate with a number of inputs, is a value.
pub fn value_facts(
    values: &SemanticValueStore,
    value: ConstantTermId,
    inputs: usize,
) -> Result<CallFacts, SemanticValueStoreError> {
    let result = SymbolOrdinal::new(u32::try_from(inputs).expect("the inputs of a predicate fit in u32"));

    let is_same = values.intern_constant_term(ConstantTermData::Binary {
        operation: ConstantBinaryOperation::Same,
        left: values.intern_constant_term(ConstantTermData::CallableArgument(result))?,
        right: value,
    })?;

    Ok(CallFacts::new([is_same], inputs, false))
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

    conditions.extend(clauses.ensures.iter().filter_map(|promise| promise.condition));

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

/// Returns the `const` functions and the constants that the conditions name.
fn called_by(
    facts: &CallFacts,
    values: &SemanticValueStore,
) -> Result<BTreeSet<ConstantCallee>, SemanticValueStoreError> {
    let mut callees = BTreeSet::new();

    for condition in over_inputs(facts, values) {
        visit_calls(values, &condition?, &mut |_, callee| {
            callees.insert(callee);
        });
    }

    Ok(callees)
}

/// Returns the conditions with a name for each input.
pub(super) fn over_inputs(
    facts: &CallFacts,
    values: &SemanticValueStore,
) -> impl Iterator<Item = Result<ExecutionCondition, SemanticValueStoreError>> {
    let mut conditions = decode_over_inputs(facts, facts.conditions(), values);

    conditions.extend(decode_over_inputs(facts, facts.evidence(), values));

    conditions.into_iter()
}

fn decode_over_inputs(
    facts: &CallFacts,
    terms: &[ConstantTermId],
    values: &SemanticValueStore,
) -> Vec<Result<ExecutionCondition, SemanticValueStoreError>> {
    let inputs = (0..=facts.inputs())
        .map(|input| {
            ExecutionCondition::new(ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(input))))
        })
        .collect::<Vec<_>>();

    decode_body_facts(values, terms, &inputs, &inputs, None, 0).collect()
}

impl KnownCallees {
    /// Finds what is known about the `const` functions and the constants that a proof names, and about those that their
    /// facts name. `defaults` and `statics` say what is known about the values that the body gets without a call. `own` is
    /// the declaration that the proof is about. A function that calls it again says nothing about its body there.
    pub fn collect<E: From<SemanticValueStoreError>>(
        values: &SemanticValueStore,
        mut called: BTreeSet<ConstantCallee>,
        defaults: BTreeMap<MirOperationId, CallFacts>,
        statics: BTreeMap<MirStorageId, CallFacts>,
        viewed: ViewedTypes,
        own: Option<AnySymbolId>,
        mut find: impl FnMut(&ConstantCallee) -> Result<Option<CalledBody>, E>,
    ) -> Result<Self, E> {
        for facts in defaults.values().chain(statics.values()) {
            called.extend(called_by(facts, values)?);
        }

        let own = own.map(|declaration| ReadBody { declaration, predicate: None });
        let start = own.map(|body| Rc::new(Chain { body, from: None }));
        let mut found = BTreeMap::<ConstantCallee, Option<KnownCallee>>::new();
        let mut constants = BTreeMap::new();
        let mut calls = BTreeMap::<_, BTreeSet<_>>::new();

        let mut pending = called
            .into_iter()
            .map(|callee| (callee, start.clone()))
            .collect::<VecDeque<_>>();

        while let Some((callee, chain)) = pending.pop_front() {
            pending.extend(viewed.selected(callee).map(|selected| (selected, chain.clone())));

            let body = if let Some(known) = found.get(&callee) {
                known.as_ref().map(|known| known.body)
            } else if let Some(CalledBody { body, constant_type, facts, is_selection }) = find(&callee)? {
                if let (ConstantCallee::Constant(constant), Some(ty)) = (callee, constant_type) {
                    constants.insert(ValueName::constant(values, constant), ty);
                }

                let predicate = match callee {
                    ConstantCallee::Predicate(predicate) => Some(predicate),
                    _ => None,
                };

                let body = ReadBody { declaration: body, predicate };

                if !chain.as_deref().is_some_and(|chain| chain.leads_to(body, values)) {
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

        Ok(Self { callees, constants, defaults, statics, viewed })
    }

    pub(super) fn is_empty(&self) -> bool {
        self.callees.is_empty() && self.viewed.0.is_empty()
    }

    /// Returns what is known about a function.
    pub(super) fn facts(&self, callee: &ConstantCallee) -> Option<&CallFacts> {
        self.callees.get(callee).map(|known| &known.facts)
    }

    /// Returns the call to the function that a call through a trait view selects, where the body made the view from a
    /// value of a known type.
    pub(super) fn viewed_call(
        &self,
        values: &SemanticValueStore,
        call: &ExecutionCondition,
        type_of: impl FnOnce(&ExecutionCondition) -> Option<TypeId>,
    ) -> Option<ExecutionCondition> {
        let ExecutionConditionKind::Call(
            ExecutionCallee::Function(function),
            implementation,
            witnesses,
            arguments,
            result,
        ) = call.kind()
        else {
            return None;
        };

        if self.viewed.0.is_empty() {
            return None;
        }

        let subject = referent(values, type_of(arguments.first()?)?);

        let selected = self
            .viewed
            .select(ConstantCallee::Function(*function, *implementation), subject)?;

        let ConstantCallee::Function(function, implementation) = selected else {
            panic!("a trait view selects a function: {selected:?}");
        };

        Some(ExecutionCondition::new(ExecutionConditionKind::Call(
            function.into(),
            implementation,
            witnesses.clone(),
            arguments.clone(),
            *result,
        )))
    }

    /// Whether a function that another one calls also calls that one again.
    pub(super) fn is_recursive(&self, caller: &ConstantCallee, callee: &ConstantCallee) -> bool {
        self.callees.get(caller).is_some_and(|known| known.recursive.contains(callee))
    }

    /// Returns what the default says that an operation evaluates.
    pub(super) fn default_value(&self, operation: MirOperationId) -> Option<&CallFacts> {
        self.defaults.get(&operation)
    }

    /// Returns what the initializers say about the statics that the body uses.
    pub(super) const fn statics(&self) -> &BTreeMap<MirStorageId, CallFacts> {
        &self.statics
    }

    /// Returns the types of the constants that the proofs speak of.
    pub(super) const fn constant_types(&self) -> &BTreeMap<ValueName, TypeId> {
        &self.constants
    }

    pub(super) fn all_facts(&self) -> impl Iterator<Item = &CallFacts> {
        self.callees
            .values()
            .map(|known| &known.facts)
            .chain(self.defaults.values())
            .chain(self.statics.values())
    }
}

impl Chain {
    /// Whether reading `body` here can lead back to it again and again.
    fn leads_to(&self, body: ReadBody, values: &SemanticValueStore) -> bool {
        std::iter::successors(Some(self), |chain| chain.from.as_deref()).any(|chain| body.repeats(chain.body, values))
    }
}

impl ReadBody {
    /// Whether this is the body of `earlier`, unless both define a predicate and this one is for a type that isn't a
    /// larger version of the earlier one. Types can grow with each call back, so nothing else ends for certain.
    fn repeats(self, earlier: Self, values: &SemanticValueStore) -> bool {
        self.declaration == earlier.declaration
            && match (self.predicate, earlier.predicate) {
                (Some(later), Some(earlier)) => {
                    let (new, old) = (later.substitution(), earlier.substitution());

                    let same_subject = match (later.requirement(), earlier.requirement()) {
                        (Some(new), Some(old)) => values.is_or_enlarges_type(old.subject(), new.subject()),
                        _ => true,
                    };

                    (new == old || values.enlarges(old, new)) && same_subject
                }
                _ => true,
            }
    }
}

/// Whether calls lead from one body to another, or back to itself.
fn reaches(calls: &BTreeMap<ReadBody, BTreeSet<ReadBody>>, from: ReadBody, to: ReadBody) -> bool {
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

/// Returns the `const` functions and the constants that a body and the conditions in its proofs name.
pub fn called_constants<'a>(
    values: &SemanticValueStore,
    unit: &MirUnit,
    own: &BodyClauses<'_>,
    predicates: impl IntoIterator<Item = &'a PredicateCondition>,
) -> Result<BTreeSet<ConstantCallee>, SemanticValueStoreError> {
    let mut callees = BTreeSet::new();

    for call in unit.operations().iter().filter_map(ContractCall::of) {
        if let Some(constant) = call.constant() {
            callees.insert(ConstantCallee::Function(constant.callable(), constant.implementation()));
        }
    }

    let used = unit.referenced_constant_terms().into_keys().map(|term| (term, 0));

    for (condition, inputs) in used.chain(conditions_read(unit, own, predicates)) {
        visit_calls(
            values,
            &crate::execution_condition_from_type_term(values, condition, inputs)?,
            &mut |_, callee| {
                callees.insert(callee);
            },
        );
    }

    Ok(callees)
}

/// Returns the `const` functions and constants that a condition over one value calls or names.
pub fn condition_callees(
    values: &SemanticValueStore,
    condition: ConstantTermId,
) -> Result<BTreeSet<ConstantCallee>, SemanticValueStoreError> {
    let mut callees = BTreeSet::new();

    visit_calls(
        values,
        &crate::execution_condition_from_type_term(values, condition, 1)?,
        &mut |_, callee| {
            callees.insert(callee);
        },
    );

    Ok(callees)
}

/// Returns the trusted predicates that the body's declaration and its calls speak of, and those that evidence in the
/// values from `callees` speaks of.
pub fn trusted_predicates<'a>(
    values: &SemanticValueStore,
    unit: &MirUnit,
    own: &BodyClauses<'_>,
    predicates: impl IntoIterator<Item = &'a PredicateCondition>,
    callees: &KnownCallees,
) -> Result<BTreeSet<PredicateInstanceData>, SemanticValueStoreError> {
    let read = conditions_read(unit, own, predicates)
        .into_iter()
        .map(|(condition, inputs)| crate::execution_condition_from_type_term(values, condition, inputs));

    let evidence = callees
        .all_facts()
        .flat_map(|facts| decode_over_inputs(facts, facts.evidence(), values));

    let mut predicates = BTreeSet::new();

    for condition in read.chain(evidence) {
        visit_parts(&condition?, &mut |part| {
            if let ExecutionConditionKind::Trusted(claimed) = part.kind()
                && let ExecutionConditionKind::Predicate(predicate, _) = claimed.kind()
            {
                predicates.insert(*predicate);
            }
        });
    }

    Ok(predicates)
}

/// Whether a body evaluates a trusted predicate, whose call stands for the trusted condition.
pub fn evaluates_trusted<'a>(
    values: &SemanticValueStore,
    mut predicates: impl Iterator<Item = &'a PredicateCondition>,
) -> bool {
    predicates.any(|predicate| {
        matches!(
            values.constant_term_data(predicate.condition),
            ConstantTermData::Unary {
                operation: ConstantUnaryOperation::PredicateTrust,
                ..
            }
        )
    })
}

/// Returns the conditions that the proofs of a body read, each with how many inputs it speaks of: those of the body's
/// own clauses, those of its types, those of its calls and those of the predicates that it evaluates.
pub(super) fn conditions_read<'a>(
    unit: &MirUnit,
    own: &BodyClauses<'_>,
    predicates: impl IntoIterator<Item = &'a PredicateCondition>,
) -> BTreeSet<(ConstantTermId, usize)> {
    let mut conditions = own
        .requires
        .iter()
        .chain(own.constraints)
        .chain(own.promises.iter().flat_map(|promise| &promise.entry))
        .chain(own.completion.iter().flat_map(|completion| completion.established))
        .chain(own.vouched)
        .copied()
        .chain(own.ensures.iter().filter_map(|promise| promise.condition))
        .map(|condition| (condition, own.inputs.len()))
        .collect::<BTreeSet<_>>();

    let required = own
        .types
        .values()
        .flat_map(|requirement| requirement.known().chain(requirement.known_trusted()));

    conditions.extend(required.map(|condition| (condition, 1)));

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

/// Visits each call to a `const` function, each trait's predicate on a type and each constant in a condition.
pub(super) fn visit_calls(
    values: &SemanticValueStore,
    condition: &ExecutionCondition,
    visit: &mut impl FnMut(&ExecutionCondition, ConstantCallee),
) {
    visit_parts(condition, &mut |part| match part.kind() {
        ExecutionConditionKind::Call(callable, implementation, ..) => {
            let callee = match callable {
                ExecutionCallee::Function(function) => ConstantCallee::Function(*function, *implementation),
                ExecutionCallee::Default(provider, substitution) => {
                    ConstantCallee::Default(*provider, *substitution, *implementation)
                }
            };

            visit(part, callee);
        }
        ExecutionConditionKind::Predicate(predicate, _) if predicate.requirement().is_some() => {
            visit(part, ConstantCallee::Predicate(*predicate));
        }
        ExecutionConditionKind::Input(name) => {
            if let Some(constant) = name.named_constant(values) {
                // The name can be one of a part of the constant.
                let whole =
                    ExecutionCondition::new(ExecutionConditionKind::Input(ValueName::constant(values, constant)));

                visit(&whole, ConstantCallee::Constant(constant));
            }
        }
        _ => {}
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
