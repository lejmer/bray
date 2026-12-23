use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};

use bray_bound_tree::BoundOperator;
use bray_ir::MirOperationId;
use bray_symbols::{
    CallFacts, ConstantTermData, ConstantTermId, ConstantUnaryOperation, PredicateDefinitionSymbolId, PredicateDomain,
    PredicateInstanceData, PredicateSemanticSummary, SemanticValueStore, SemanticValueStoreError, TypeData,
};

use super::find::{BodyPremises, Fact, KnownFacts, OperationFacts};
use super::inputs::BodyInput;
use super::operations::ContractCall;
use super::owners::CallInputs;
use super::requirements::{OtherChanges, UnprovenGoal, ValuePoint, or};
use super::trusted::{Completions, conjuncts};
use crate::flow::accesses::source;
use crate::flow::callees::visit_parts;
use crate::flow::dataflow::BodyLocation;
use crate::flow::facts::block_index;
use crate::flow::terms::BodyTerms;
use crate::flow::unproven::{UnprovenPostcondition, UnprovenRequirement, UnprovenValue};
use crate::flow::values::TypeRequirement;
use crate::execution_guarantees::parts::overlay;
use crate::execution_guarantees::{Facts, OwnerInputs, TrustedArguments, decode_trusted, only_type_argument};
use crate::{ExecutionCondition, ExecutionConditionKind as K};

/// The conditions about storage that a body has to prove and doesn't.
#[derive(Default)]
pub(in crate::flow) struct UnprovenStorage {
    pub(in crate::flow) requirements: Vec<UnprovenRequirement>,
    pub(in crate::flow) postconditions: Vec<UnprovenPostcondition>,
    pub(in crate::flow) values: Vec<UnprovenValue>,
}

/// Whether a condition says that two places name the same storage, or that they don't. `same` is the built-in predicate
/// that says so.
pub fn names_storage(
    values: &SemanticValueStore,
    same: PredicateDefinitionSymbolId,
    condition: ConstantTermId,
) -> bool {
    match values.constant_term_data(condition) {
        ConstantTermData::Typed { term: operand, .. } | ConstantTermData::Unary { operand, .. } => {
            names_storage(values, same, *operand)
        }
        ConstantTermData::Binary { left, right, .. } => {
            names_storage(values, same, *left) || names_storage(values, same, *right)
        }
        ConstantTermData::PredicateCall { predicate, .. } => predicate.definition() == same,
        _ => false,
    }
}

/// Finds which places of a body name the same storage.
///
/// The terms of a body stand for what its values contain, so equal terms don't show that two places are the same. Here
/// the terms name storage instead. What they say about each other comes from the body's own `requires`, from what its
/// calls promise and from the paths that meet. It never ends, because such a name always means the same storage.
struct Storages<'a, 'body> {
    premises: &'a BodyPremises<'body>,
    terms: BodyTerms<'body>,
    same: PredicateDefinitionSymbolId,
    /// The arguments of the trusted predicates in the conditions. Each of them names storage here.
    arguments: BTreeMap<PredicateInstanceData, Box<[bool]>>,
}

/// The inputs of a condition, by what they contain and by the storage that they name.
#[derive(Clone, Copy)]
pub(super) struct NamedInputs<'a> {
    pub(super) contents: &'a [ExecutionCondition],
    /// What they were when the call or the body started, when that is known apart.
    pub(super) entry: Option<&'a [ExecutionCondition]>,
    pub(super) named: &'a [ExecutionCondition],
    pub(super) named_entry: Option<&'a [ExecutionCondition]>,
}

impl BodyPremises<'_> {
    /// Whether a condition says something about which storage a place names.
    pub(super) fn names_storage(&self, condition: ConstantTermId) -> bool {
        let same = self.groups.types().same_storage;

        same.is_some_and(|same| names_storage(self.constants, same, condition))
    }

    /// Returns what the body has to prove about storage and doesn't: the requirements of its calls and the promises of
    /// its own declaration.
    pub(in crate::flow) fn unproven_storage_clauses<'known>(
        &self,
        known: impl FnOnce() -> Result<&'known KnownFacts, SemanticValueStoreError>,
    ) -> Result<UnprovenStorage, SemanticValueStoreError> {
        let mut unproven = UnprovenStorage::default();

        let calls = self.calls_that_require_storage();

        let promises = (0..)
            .zip(self.clauses.ensures)
            .filter_map(|(clause, promise)| Some((clause, promise.condition?, promise.domain)))
            .filter(|(_, condition, _)| self.names_storage(*condition))
            .collect::<Vec<_>>();

        let Some(same) = self.groups.types().same_storage else {
            return Ok(unproven);
        };

        let require_of_values = self
            .clauses
            .types
            .values()
            .any(|requirement| self.storage_conditions(requirement).next().is_some());

        if calls.is_empty() && promises.is_empty() && !require_of_values {
            return Ok(unproven);
        }

        let arguments = self.trusted.owned_arguments.iter();

        let storages = Storages {
            premises: self,
            terms: self.terms.of_storage(self.groups.types()),
            same,
            arguments: arguments
                .map(|(predicate, arguments)| (*predicate, vec![true; arguments.len()].into()))
                .collect(),
        };

        let speaks = |id: MirOperationId, operation: &bray_ir::MirOperation| {
            self.returned_borrow(id).is_some()
                || ContractCall::of(operation).is_some_and(|call| self.speaks_of_storage(&call))
        };

        let contents = self.owners_of_calls(self.terms, speaks);
        let named = self.owners_of_calls(&storages.terms, speaks);
        let known = storages.known(known()?, &contents, &named)?;

        for (operation, call) in calls {
            let location = BodyLocation::Operation(operation);
            let inputs = NamedInputs::before(&contents[&operation], &named[&operation]);
            let mut facts = self.at(&known, location);

            for requirement in self.requirements_of_storage(&call) {
                let condition = requirement.condition().expect("a condition that names storage exists");
                let goals = storages.goals(condition, requirement.domain(), inputs)?;
                let count = goals.len();

                let Some((part, _)) = goals.into_iter().find(|(_, goal)| !storages.prove(&mut facts, goal)) else {
                    continue;
                };

                unproven.requirements.push(UnprovenRequirement {
                    operation,
                    source: source(self.unit, location),
                    callable: call.callable(),
                    cleanup: call.is_cleanup(),
                    memory: call.is_memory(),
                    domain: PredicateDomain::Storage,
                    condition: Some(condition),
                    missing: (count > 1).then_some(part),
                    evidence_ends: Vec::new(),
                });
            }
        }

        if require_of_values {
            unproven.values = storages.unproven_values(&known)?;
        }

        if promises.is_empty() {
            return Ok(unproven);
        }

        let completions = Completions::of(self, &storages.terms);

        for (location, inputs) in completions.inputs() {
            let mut facts = self.at(&known, location);

            for (clause, condition, domain) in &promises {
                let goals = storages.goals(*condition, *domain, inputs)?;

                if !goals.iter().all(|(_, goal)| storages.prove(&mut facts, goal)) {
                    unproven.postconditions.push(UnprovenPostcondition {
                        clause: *clause,
                        source: source(self.unit, location),
                        evidence_ends: Vec::new(),
                    });
                }
            }
        }

        Ok(unproven)
    }

    /// Returns the conditions about storage that a type requires of its values, with the domain of each. The search for
    /// what an ordinary condition says of the contents leaves out a condition about storage, so all of it counts here.
    fn storage_conditions<'a>(
        &'a self,
        requirement: &'a TypeRequirement,
    ) -> impl Iterator<Item = (ConstantTermId, PredicateDomain)> + 'a {
        [
            (PredicateDomain::Value, PredicateDomain::Storage),
            (PredicateDomain::Trusted, PredicateDomain::Trusted),
        ]
        .into_iter()
        .flat_map(|(stated, domain)| {
            let conditions = requirement.of(stated).iter().flatten();

            conditions.map(move |condition| (*condition, domain))
        })
        .filter(|(condition, _)| self.names_storage(*condition))
    }

    /// Returns the calls that need two places to be the same storage, or to be apart.
    fn calls_that_require_storage(&self) -> Vec<(MirOperationId, ContractCall<'_>)> {
        self.facts
            .order()
            .iter()
            .flat_map(|block| self.block(*block).operations())
            .filter_map(|id| Some((*id, ContractCall::of(self.operation(*id))?)))
            .filter(|(_, call)| self.requirements_of_storage(call).next().is_some())
            .collect()
    }

    fn requirements_of_storage<'a>(
        &self,
        call: &ContractCall<'a>,
    ) -> impl Iterator<Item = &'a PredicateSemanticSummary> {
        let requirements = call.behaviors.invocation().predicate_requirements().iter();

        requirements.filter(|requirement| requirement.condition().is_some_and(|term| self.names_storage(term)))
    }

    /// Returns what the body of a `const` function establishes, when a call of it returns a borrow. A value that isn't a
    /// borrow is a copy with storage of its own, also when it has the same owner as an input.
    fn returned_borrow(&self, id: MirOperationId) -> Option<&CallFacts> {
        let operation = self.operation(id);

        self.callees
            .body_of(id, operation)
            .filter(|_| self.is_borrow(operation.result()))
    }

    fn speaks_of_storage(&self, call: &ContractCall<'_>) -> bool {
        self.requirements_of_storage(call).next().is_some()
            || call
                .behaviors
                .body()
                .predicate_guarantees()
                .iter()
                .any(|promise| promise.condition().is_some_and(|term| self.names_storage(term)))
    }
}

impl Storages<'_, '_> {
    /// Returns what the body knows, with what it knows about storage.
    fn known(
        &self,
        known: &KnownFacts,
        contents: &HashMap<MirOperationId, CallInputs>,
        named: &HashMap<MirOperationId, CallInputs>,
    ) -> Result<KnownFacts, SemanticValueStoreError> {
        let premises = self.premises;

        let edges = premises
            .facts
            .order()
            .iter()
            .filter(|block| premises.facts.entry_count(**block) > 1)
            .filter_map(|block| Some((*block, premises.owner_edges(&self.terms, *block)?)))
            .collect();

        let mut completed = HashMap::<MirOperationId, Vec<Fact>>::new();

        for (operation, named) in named {
            let contents = &contents[operation];
            let call = ContractCall::of(premises.operation(*operation));

            let (Some(call), Some(completion)) = (call, named.completion) else {
                continue;
            };

            let inputs = NamedInputs {
                contents: &contents.after,
                entry: Some(&contents.before),
                named: &named.after,
                named_entry: Some(&named.before),
            };

            if let Some(body) = premises.returned_borrow(*operation) {
                let owners = OwnerInputs {
                    current: &named.after,
                    entry: Some(&named.before),
                    trusted: None,
                };

                let said =
                    premises
                        .callees
                        .of_operation(*operation, body, &contents.before, &contents.after, Some(owners))?;

                let said = said.into_iter().filter(|(condition, _)| condition.names_owner());

                completed
                    .entry(completion)
                    .or_default()
                    .extend(said.map(|fact| premises.cleanups.promised(*operation, fact)));
            }

            let promises = call.behaviors.body().predicate_guarantees().iter();

            for condition in promises.filter_map(|summary| summary.condition()) {
                let fact = self.fact(condition, inputs)?;

                completed
                    .entry(completion)
                    .or_default()
                    .extend(fact.map(|fact| premises.cleanups.promised(*operation, fact)));
            }
        }

        let mut known = premises.with_met_owners(known, &edges, |block| {
            let operations = premises.block(block).operations().iter();

            let mut facts = Vec::new();

            for operation in operations {
                let started = match (contents.get(operation), named.get(operation)) {
                    (Some(contents), Some(named)) => {
                        let call = ContractCall::of(premises.operation(*operation));
                        let requirements = call.iter().flat_map(|call| premises.requirements_of_storage(call));
                        let inputs = NamedInputs::before(contents, named);

                        requirements
                            .filter_map(|summary| summary.condition())
                            .filter_map(|condition| self.fact(condition, inputs).transpose())
                            .collect::<Result<Vec<_>, _>>()?
                    }
                    _ => Vec::new(),
                };

                let completed = completed.get(operation).cloned().unwrap_or_default();

                if !started.is_empty() || !completed.is_empty() {
                    facts.push(OperationFacts { operation: *operation, started, completed });
                }
            }

            Ok(facts)
        })?;

        let named = BodyInput::of(premises.unit, &self.terms, &premises.clauses);
        let entry = &mut known.blocks[block_index(premises.unit.entry())].start;

        for clause in premises.entry_clauses() {
            let (contents, contents_entry) = premises.clause_inputs(&clause, &premises.inputs);

            let (named, named_entry) = premises.clause_inputs(&clause, &named);

            let inputs = NamedInputs {
                contents: &contents,
                entry: contents_entry.as_deref(),
                named: &named,
                named_entry: named_entry.as_deref(),
            };

            entry.extend(self.fact(clause.condition, inputs)?);
        }

        Ok(known)
    }

    /// Returns the conditions about storage that the types of values require and that the body doesn't prove where it makes
    /// or changes the values.
    fn unproven_values(&self, known: &KnownFacts) -> Result<Vec<UnprovenValue>, SemanticValueStoreError> {
        let premises = self.premises;

        let named = |point| {
            self.terms
                .named_values(point, |storage| premises.may_hold_at(point, storage))
                .into()
        };

        let mut unproven = Vec::new();
        let mut reported = Vec::new();

        for (at, ValuePoint { value, is_released }) in
            premises.changed_values(&self.terms, named, OtherChanges::Storage)
        {
            if premises.is_own_value(&value.term) {
                continue;
            }

            let requirement = &premises.clauses.types[&value.ty];
            let owner = value.owner.as_ref().expect("the search reads the terms of storage");
            let before = overlay(&value.term).0;
            let mut facts = premises.at(known, at);

            // What the value was before the body changed it satisfied the requirements too, and a value that isn't there
            // needs to satisfy nothing.
            premises.add_implied(&mut facts, before);

            let missing = premises.missing(before).unwrap_or_default();

            for (condition, domain) in premises.storage_conditions(requirement) {
                let goals = self.goals(condition, domain, NamedInputs::value(&value.term, owner))?;

                // The first place where a value lacks what its type requires says all there is to say, also when the value
                // then moves.
                if goals
                    .iter()
                    .all(|(_, goal)| self.prove(&mut facts, &or(missing.clone(), goal.clone())))
                    || reported.contains(&(value.term.clone(), condition))
                {
                    continue;
                }

                reported.push((value.term.clone(), condition));

                let goal = UnprovenGoal {
                    value: value.clone(),
                    condition: Some(condition),
                    at,
                    is_released,
                };

                // What an earlier value contains doesn't say which storage its parts name.
                let value = premises.unproven_value(&goal, None, |_, _| false)?;

                if !value.adds_to(&mut unproven) {
                    unproven.push(value);
                }
            }
        }

        Ok(unproven)
    }

    /// Whether facts prove a condition about storage, with what the types of the values that it names require.
    fn prove(&self, facts: &mut Facts, goal: &ExecutionCondition) -> bool {
        let premises = self.premises;
        let mut named = Vec::new();

        visit_parts(goal, &mut |part| {
            let value = part.without_owners();

            if let Some(ty) = premises.groups.types().type_of(&value)
                && let Some(requirement) = premises.clauses.types.get(&premises.constants.unborrowed_type(ty))
                && premises.relies_on(&value)
            {
                named.push((value, requirement));
            }
        });

        for (value, requirement) in named {
            let conditions = premises.storage_conditions(requirement);

            // Other parts of a condition can depend on what the value contains, which its name here doesn't tell.
            let relations = conditions
                .flat_map(|(condition, _)| conjuncts(premises.constants, condition))
                .filter(|part| self.is_relation(*part));

            for relation in relations {
                let fact = self
                    .fact(relation, NamedInputs::value(&value, &value))
                    .expect("checked conditions belong to this semantic store");

                if let Some((condition, _)) = fact {
                    facts.add(&(condition, true));
                }
            }
        }

        premises.prove(facts, goal)
    }

    /// Whether a condition only says that two places name the same storage.
    fn is_relation(&self, condition: ConstantTermId) -> bool {
        match self.premises.constants.constant_term_data(condition) {
            ConstantTermData::Typed { term, .. } => self.is_relation(*term),
            ConstantTermData::Unary {
                operation: ConstantUnaryOperation::PredicateTrust,
                operand,
            } => self.is_relation(*operand),
            ConstantTermData::PredicateCall { predicate, .. } => predicate.definition() == self.same,
            _ => false,
        }
    }

    /// Returns what a condition that holds says about storage.
    fn fact(
        &self,
        condition: ConstantTermId,
        inputs: NamedInputs<'_>,
    ) -> Result<Option<Fact>, SemanticValueStoreError> {
        if !self.premises.names_storage(condition) {
            return Ok(None);
        }

        let condition = self.decode(condition, inputs)?;

        let said = self.read(&condition, &mut |left, right| {
            ExecutionCondition::value_alias(left.clone(), right.clone())
        });

        Ok(Some((said.ordinary_part(true), true)))
    }

    /// Returns the parts of a condition that have to follow from what is known about storage, and what each of them says.
    /// Trusted evidence proves the other parts of a trusted condition.
    fn goals(
        &self,
        condition: ConstantTermId,
        domain: PredicateDomain,
        inputs: NamedInputs<'_>,
    ) -> Result<Vec<(ConstantTermId, ExecutionCondition)>, SemanticValueStoreError> {
        conjuncts(self.premises.constants, condition)
            .into_iter()
            .filter(|part| domain == PredicateDomain::Storage || self.premises.names_storage(*part))
            .map(|part| {
                let condition = self.decode(part, inputs)?;

                // Where the references in a place lead now makes no difference for which place it is.
                let goal = self.read(&condition, &mut |left, right| {
                    let whole = ExecutionCondition::value_alias(left.clone(), right.clone());
                    let place = ExecutionCondition::value_alias(overlay(left).0.clone(), overlay(right).0.clone());

                    if whole.is_unknown() || whole == place {
                        place
                    } else {
                        ExecutionCondition::operation(BoundOperator::LogicalOr, vec![whole, place])
                    }
                });

                Ok((part, goal))
            })
            .collect()
    }

    fn decode(
        &self,
        condition: ConstantTermId,
        inputs: NamedInputs<'_>,
    ) -> Result<ExecutionCondition, SemanticValueStoreError> {
        let others = RefCell::default();

        let owners = OwnerInputs {
            current: inputs.named,
            entry: inputs.named_entry,
            trusted: Some(TrustedArguments { owned_arguments: &self.arguments, others: &others }),
        };

        decode_trusted(self.premises.constants, condition, inputs.contents, inputs.entry, owners)
    }

    /// Returns a condition with `same` for each place where it says that two terms name the same storage. Nothing else
    /// that is trusted has a meaning here.
    fn read(
        &self,
        condition: &ExecutionCondition,
        same: &mut impl FnMut(&ExecutionCondition, &ExecutionCondition) -> ExecutionCondition,
    ) -> ExecutionCondition {
        if !condition.contains_trusted() {
            return condition.clone();
        }

        let K::Trusted(trusted) = condition.kind() else {
            return condition.map_children(|part| self.read(part, same));
        };

        if let K::Predicate(predicate, places) = trusted.kind()
            && predicate.definition() == self.same
            && let [left, right] = &places[..]
            && names_place(left)
            && names_place(right)
            // A term stands for what a reference reaches, and not for the storage of the reference itself.
            && only_type_argument(self.premises.constants, predicate.substitution())
                .is_some_and(|ty| !matches!(self.premises.constants.type_data(ty), TypeData::Borrow { .. }))
        {
            same(left, right)
        } else {
            ExecutionCondition::unknown()
        }
    }
}

impl<'a> NamedInputs<'a> {
    fn before(contents: &'a CallInputs, named: &'a CallInputs) -> Self {
        Self {
            contents: &contents.before,
            entry: None,
            named: &named.before,
            named_entry: None,
        }
    }

    /// Returns the inputs of a condition over one value.
    const fn value(contents: &'a ExecutionCondition, named: &'a ExecutionCondition) -> Self {
        Self {
            contents: std::slice::from_ref(contents),
            entry: None,
            named: std::slice::from_ref(named),
            named_entry: None,
        }
    }
}

/// Whether a term is a place of the body, and not a value that has no storage.
fn names_place(term: &ExecutionCondition) -> bool {
    match term.kind() {
        K::BodyOwner(..) => true,
        K::Constructed(whole, _)
        | K::Projection(_, whole)
        | K::Element(whole, _)
        | K::Slice { sequence: whole, .. } => names_place(whole),
        _ => false,
    }
}
