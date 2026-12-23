use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use bray_bound_tree::{BoundOperator, StorageProjection};
use bray_ir::MirValueOrigin;
use bray_symbols::{AnySymbolId, ConstantTermId, PredicateDomain, SemanticValueStoreError, TypeId};
use num_bigint::BigInt;

use super::collect::{ConditionPart, without_trusted};
use super::model::{Assumption, AssumptionId, ByType, Carrier, Claim, EvidenceId, Goal, GoalValue, TrustedConditions};
use crate::body::dataflow::BodyLocation;
use crate::body::dense::DenseIndex;
use crate::body::known::changes::{MemoryChange, MemoryChangeKind};
use crate::body::known::find::BodyPremises;
use crate::body::known::inputs::BodyInput;
use crate::body::known::origins::{Extent, Origin, Origins};
use crate::body::known::promises::{compare, integer};
use crate::body::known::requirements::{ChangedValue, MayBreak, ValuePoints, ValueTerms};
use crate::body::terms::{BodyTerms, BodyValueName, NamePoint, value_name};
use crate::execution_guarantees::Facts;
use crate::execution_guarantees::parts::{original, part_of};
use crate::{ExecutionCondition, ExecutionConditionKind};

/// The trusted condition of a type that a goal says a value satisfies.
pub(super) struct ValueGoal {
    pub(super) declaration: AnySymbolId,
    /// `None` when the condition has no form that a body can read.
    pub(super) condition: Option<ConstantTermId>,
}

impl TrustedConditions<'_, '_> {
    /// Adds what the types of the body's inputs require of them as evidence at the start of the body.
    pub(super) fn add_input_requirements(&mut self, owners: &BodyTerms<'_>) -> Result<(), SemanticValueStoreError> {
        let premises = self.premises;

        if !premises.clauses.require_trusted_of_values() {
            return Ok(());
        }

        let owners = BodyInput::of(premises.unit, owners, &premises.clauses);

        for (input, owner) in premises.inputs.iter().zip(&owners) {
            let Some(ty) = premises.groups.types().type_of(&input.entry) else {
                continue;
            };

            let found =
                self.add_value_requirements(premises.constants.unborrowed_type(ty), &input.entry, &owner.entry)?;

            self.entry.extend(found);
        }

        Ok(())
    }

    /// Adds what the type of a value that the body gets requires of it, and what the types of the parts of it that the
    /// body uses require of those, as evidence. Returns the evidence.
    pub(super) fn add_value_requirements(
        &mut self,
        ty: TypeId,
        value: &ExecutionCondition,
        owner: &ExecutionCondition,
    ) -> Result<Vec<EvidenceId>, SemanticValueStoreError> {
        let parts = self.value_requirements(ty, value, owner)?;

        Ok(self.add_required_evidence(parts))
    }

    /// Returns what the type of a value requires of it, and what the types of the parts of it that the body uses require
    /// of those, with whether each part says who owns memory.
    pub(super) fn value_requirements(
        &self,
        ty: TypeId,
        value: &ExecutionCondition,
        owner: &ExecutionCondition,
    ) -> Result<Vec<(ConditionPart, ByType)>, SemanticValueStoreError> {
        let mut found = Vec::new();

        for (parts, ty) in self.premises.required_parts(ty) {
            let follow =
                |whole: &ExecutionCondition| parts.iter().fold(whole.clone(), |term, part| part_of(&term, *part));

            let (current, owner) = ([follow(value)], [follow(owner)]);

            for condition in self.premises.clauses.types[&ty].known_trusted() {
                for part in self.parts_of(condition, (&current, None), (&owner, None))? {
                    let by_type = if self.claims_ownership(&part.0) {
                        ByType::Ownership
                    } else {
                        ByType::Condition
                    };

                    found.push((part, by_type));
                }
            }
        }

        Ok(found)
    }

    /// Adds what types require of values as evidence, and returns the evidence.
    pub(super) fn add_required_evidence(&mut self, parts: Vec<(ConditionPart, ByType)>) -> Vec<EvidenceId> {
        let mut found = Vec::new();

        for (part, by_type) in parts {
            if let Some(id) = self.add_evidence(part) {
                self.evidence[id.index()].by_type = Some(by_type);
                found.push(id);
            }
        }

        found
    }

    /// Adds a goal for each trusted condition that a value has to satisfy where the body makes or changes it, and returns
    /// what the goals stand for, in the same order.
    pub(super) fn add_value_goals(
        &mut self,
        owners: &BodyTerms<'_>,
    ) -> Result<Vec<ValueGoal>, SemanticValueStoreError> {
        let premises = self.premises;
        let mut found = Vec::new();

        if !premises.clauses.require_trusted_of_values() {
            return Ok(found);
        }

        let changes = self.memory_changes();
        let shared = changes.iter().flat_map(|change| &change.shared).copied().collect();
        let may_deny = self.deny_predicates();
        let known = RefCell::new(HashMap::new());

        // What the types of the values that the body didn't change itself require holds until the body breaks it.
        let breakable = |value: &ExecutionCondition, ty| -> Rc<[(ConstantTermId, ExecutionCondition)]> {
            if let Some(found) = known.borrow().get(value) {
                return Rc::clone(found);
            }

            let requirement = premises.clauses.types.get(&ty).filter(|_| self.is_named(value));

            let found = requirement
                .into_iter()
                .flat_map(|requirement| requirement.known_trusted())
                .flat_map(|condition| {
                    self.required_of(condition, value)
                        .expect("checked conditions belong to this semantic store")
                        .into_iter()
                        .map(move |part| (condition, part))
                })
                .filter(|(_, part)| {
                    self.may_end(value, part, &changes, &shared) || may_deny && self.may_be_denied(part)
                })
                .collect::<Rc<[_]>>();

            known.borrow_mut().insert(value.clone(), Rc::clone(&found));

            found
        };

        let may_break = |value: &ExecutionCondition, ty| !breakable(value, ty).is_empty();
        let may_break = (!changes.is_empty() || may_deny).then_some(&may_break as MayBreak<'_>);

        let mut points = Vec::<(BodyLocation, ChangedValue)>::new();

        // The ordinary parts of a condition speak of what a value contains, and the trusted parts of its owners.
        for block in premises.facts.order() {
            let mut values = ValuePoints::new(premises, *block, may_break);

            premises
                .terms
                .visit_block_with_owners(owners, *block, |location, contents, owned| {
                    let terms = ValueTerms { contents, owners: Some(owned) };

                    // A goal speaks of what holds before its location, which is after what the last operation did.
                    points.extend(
                        values
                            .at(location, terms)
                            .into_iter()
                            .flat_map(|(_, changed)| changed.into_iter().map(move |value| (location, value))),
                    );
                });

            // Where paths meet, the terms of owners name the values, and each edge says what they contain.
            for target in premises.meeting_targets(*block) {
                let named = premises.owned_at(NamePoint::Meeting(target));
                let contents = Some(premises.terms);
                let changed = premises.meeting_values(owners, &named, *block, target, contents, may_break);

                points.extend(changed.into_iter().map(|value| (BodyLocation::Terminator(*block), value)));
            }
        }

        // The body can't rely on the requirement that it states itself, and trusted evidence can't prove it either.
        points.retain(|(_, value)| {
            premises.requires_of(value, PredicateDomain::Trusted) && !premises.is_own_value(&value.term)
        });

        points.dedup();

        let mut broken = Vec::new();

        for (location, value) in points.iter().filter(|(_, value)| self.is_named(&value.term)) {
            for (condition, part) in &*breakable(&value.term, value.ty) {
                broken.push((*location, value.clone(), *condition, part.clone()));
            }
        }

        points.retain(|(_, value)| !self.is_named(&value.term));

        for (location, value) in points {
            let requirement = &premises.clauses.types[&value.ty];
            let contents = std::slice::from_ref(&value.term);
            let owner = std::slice::from_ref(value.owner.as_ref().expect("the search reads the terms of owners"));

            for condition in &requirement.trusted {
                let required = match condition {
                    Some(condition) => self
                        .parts_of(*condition, (contents, None), (owner, None))?
                        .into_iter()
                        .map(|(condition, _)| condition)
                        .collect(),
                    None => vec![ExecutionCondition::unknown()],
                };

                // A term by the value's owner can't name an element at an index that the body doesn't know, but one of
                // what the value contains can.
                let original = [&owner[0], &value.term]
                    .into_iter()
                    .map(original)
                    .find(|original| self.is_named(original));

                self.goals.push(Goal {
                    location,
                    required,
                    evidence: Vec::new(),
                    value: Some(GoalValue {
                        owner: owner[0].clone(),
                        contents: value.term.clone(),
                        original,
                    }),
                    assumed: None,
                });

                found.push(ValueGoal {
                    declaration: requirement.declaration,
                    condition: *condition,
                });
            }
        }

        for (location, value, condition, required) in broken {
            let assumed = self.assume(&value.term, required.clone());

            self.checked.entry(location).or_default().push(assumed);

            self.goals.push(Goal {
                location,
                required: vec![required],
                evidence: Vec::new(),
                value: Some(GoalValue {
                    owner: value.owner.expect("the search reads the terms of owners"),
                    contents: value.term,
                    original: None,
                }),
                assumed: Some(assumed),
            });

            found.push(ValueGoal {
                declaration: premises.clauses.types[&value.ty].declaration,
                condition: Some(condition),
            });
        }

        Ok(found)
    }

    /// Returns the changes that the body makes to raw memory itself, which can break what the types of values require.
    /// Code that can't replace a value keeps it.
    fn memory_changes(&self) -> Vec<&MemoryChange> {
        self.steps
            .values()
            .flat_map(|step| &step.changes)
            .filter(|change| !matches!(change.kind, MemoryChangeKind::OtherCode { .. }))
            .collect()
    }

    /// Whether one of these changes may make a condition false, wherever the body makes it.
    fn may_end(
        &self,
        value: &ExecutionCondition,
        condition: &ExecutionCondition,
        changes: &[&MemoryChange],
        shared: &Origins,
    ) -> bool {
        // A value that owns memory shares it with nobody. The body can't tell where the memory of a value lies that it
        // doesn't name, so it needs no proof that its changes are somewhere else.
        let is_unnamed = self.premises.groups.types().is_unnamed(value);

        if is_unnamed && self.claims_ownership(condition) {
            return false;
        }

        let plain = &self.premises.trusted.plain;

        self.requirement_claims(value, condition)
            .iter()
            .filter(|claim| !(is_unnamed && claim.is_owned))
            .any(|claim| changes.iter().any(|change| claim.ends_at(change, shared, &[], plain)))
    }

    /// Whether the type of a value also requires that the value owns the memory at a pointer, wherever a claim about
    /// `count` values there says something.
    fn requires_ownership(&self, value: &ExecutionCondition, extent: &Extent) -> bool {
        let types = self.premises.groups.types();
        let ty = types.type_of(value).map(|ty| self.premises.constants.unborrowed_type(ty));

        let Some(requirement) = ty.and_then(|ty| self.premises.clauses.types.get(&ty)) else {
            return false;
        };

        let required = |condition| {
            self.required_of(condition, value)
                .expect("checked conditions belong to this semantic store")
        };

        let is_empty = |unless: &ExecutionCondition| {
            extent.count.as_ref().is_some_and(|count| {
                let Some(ty) = types.type_of(count) else {
                    return false;
                };

                let mut facts = Facts::new([&(unless.clone(), true)]);

                for part in requirement.known().flat_map(required) {
                    self.premises.add(&mut facts, &(part, true));
                }

                let empty = compare(BoundOperator::Equal, count.clone(), integer(ty, BigInt::ZERO));

                self.premises.prove(&mut facts, &empty)
            })
        };

        requirement.known_trusted().flat_map(required).any(|part| {
            let unless = without_trusted(&part);

            self.owned_pointers(&part)
                .into_iter()
                .any(|owned| leads_to(owned, &extent.pointer))
                && (unless == ExecutionCondition::boolean(false) || is_empty(&unless))
        })
    }

    /// Returns what a condition that the type of a value requires of it claims about raw memory.
    fn requirement_claims(&self, value: &ExecutionCondition, condition: &ExecutionCondition) -> Vec<Claim> {
        let paths = self.premises.facts.move_paths();
        let mut claims = Vec::new();

        self.add_claims(condition, condition, &mut claims);

        // A type requires the same of its values wherever they are, so what it requires never depends on the storage that
        // holds the value.
        if let Some(BodyValueName::Entry(path) | BodyValueName::Written(_, path) | BodyValueName::Joined(_, path)) =
            value_name(&value.without_owners())
        {
            let own = paths.root(paths.place(self.premises.unit.unit(), path).storage());

            for claim in &mut claims {
                claim.memory.remove(&Origin::Storage(own));
            }
        }

        for claim in &mut claims {
            claim.is_owned = claim
                .extent
                .as_ref()
                .is_some_and(|extent| self.requires_ownership(value, extent));

            if claim.is_owned {
                claim.memory.retain(|origin| !matches!(origin, Origin::Storage(_)));
            }
        }

        claims
    }

    /// Returns the trusted parts of what a type requires of a value.
    fn required_of(
        &self,
        condition: ConstantTermId,
        value: &ExecutionCondition,
    ) -> Result<Vec<ExecutionCondition>, SemanticValueStoreError> {
        let held = [value.without_owners()];
        let parts = self.parts_of(condition, (&held, None), (&held, None))?;

        Ok(parts.into_iter().map(|(condition, _)| condition).collect())
    }

    /// Adds what the type of a value requires of it as an assumption, unless the body has it already.
    fn assume(&mut self, value: &ExecutionCondition, condition: ExecutionCondition) -> AssumptionId {
        let known = self.assumptions.iter().position(|assumption| assumption.condition == condition);

        AssumptionId(known.unwrap_or_else(|| {
            let claims = self.requirement_claims(value, &condition);

            let named_at = value_name(&value.without_owners()).and_then(|name| match name {
                BodyValueName::Value(value) => {
                    let value = self.premises.unit.value(value).expect("a named value belongs to its body");

                    Some(match value.origin() {
                        MirValueOrigin::BlockParameter(block) => NamePoint::Meeting(block),
                        MirValueOrigin::Operation(id) => NamePoint::After(BodyLocation::Operation(id)),
                    })
                }
                _ => NamePoint::of(name),
            });

            self.assumptions.push(Assumption { condition, claims, named_at });

            self.assumptions.len() - 1
        }))
    }

    /// Finds what each goal may assume of the values that it names: what their types require of them with a trusted part.
    /// A value that the body made or changed itself is no name, so the goals about it prove its requirements instead. What
    /// it was before the body changed it satisfied them, and the body still has it, so those goals may assume that.
    pub(super) fn rely_on_types(&mut self) -> Result<(), SemanticValueStoreError> {
        let premises = self.premises;

        self.assumed.clear();

        if !premises.clauses.require_trusted_of_values() {
            return Ok(());
        }

        for number in 0..self.goals.len() {
            let mut named = Vec::new();

            for part in &self.goals[number].required {
                self.add_named_values(part, &mut named);
            }

            let original = self.goals[number]
                .value
                .as_ref()
                .and_then(|value| value.original.clone())
                .filter(|original| !named.contains(original));

            let mut assumed = Vec::new();

            let location = self.goals[number].location;

            for value in named.into_iter().chain(original.clone()) {
                let ty = premises
                    .groups
                    .types()
                    .type_of(&value)
                    .map(|ty| premises.constants.unborrowed_type(ty));

                let ty = ty.expect("a named value has a known type");
                let requirement = &premises.clauses.types[&ty];

                // A value that the body no longer has, because it moved or ended, requires nothing anymore. A copy is a
                // value of its own.
                let held = [value.without_owners()];
                let carrier = Carrier { value: held[0].clone(), parts: vec![Vec::new()] };

                let is_held = premises.trusted.copyable.contains(&ty)
                    || Some(&value) == original.as_ref()
                    || self.holds(self.held_at(location), &carrier);

                if !is_held {
                    continue;
                }

                for condition in requirement.known_trusted() {
                    for part in self.required_of(condition, &value)? {
                        if !self.claims_ownership(&part) {
                            assumed.push(self.assume(&value, part));
                        }
                    }
                }
            }

            self.assumed.push(assumed);
        }

        Ok(())
    }

    /// Whether a condition says that someone owns memory. When a type requires it, it belongs to each value, which can
    /// give it away only by moving whole. So it proves nothing else about the value or its parts, and nothing of another
    /// value.
    fn claims_ownership(&self, condition: &ExecutionCondition) -> bool {
        !self.owned_pointers(condition).is_empty()
    }

    /// Returns the pointers that a condition says someone owns memory at.
    fn owned_pointers<'a>(&self, condition: &'a ExecutionCondition) -> Vec<&'a ExecutionCondition> {
        if let ExecutionConditionKind::Trusted(claimed) = condition.kind()
            && let ExecutionConditionKind::Predicate(predicate, arguments) = claimed.kind()
        {
            let known = self.premises.groups.types().memory_predicate(predicate.definition());

            return arguments
                .first()
                .filter(|_| known.is_some_and(|known| known.is_ownership))
                .into_iter()
                .collect();
        }

        condition.children().flat_map(|child| self.owned_pointers(child)).collect()
    }

    /// Adds the values that a term names whose types require trusted conditions of them.
    fn add_named_values(&self, term: &ExecutionCondition, named: &mut Vec<ExecutionCondition>) {
        // A value that the body made or changed is no name, but what it is made of may be.
        if self.is_named(term) && !named.contains(term) {
            named.push(term.clone());
        }

        term.children().for_each(|child| self.add_named_values(child, named));
    }

    /// Whether a term names a value that the body didn't make and whose type requires something trusted.
    fn is_named(&self, term: &ExecutionCondition) -> bool {
        let premises = self.premises;

        let required = premises.groups.types().type_of(term).and_then(|ty| {
            let requirement = premises.clauses.types.get(&premises.constants.unborrowed_type(ty))?;

            requirement.known_trusted().next()
        });

        required.is_some() && premises.relies_on(&term.without_owners())
    }
}

/// Whether a pointer is another one, or made from only that one, so that both lead into the same allocation.
fn leads_to(mut pointer: &ExecutionCondition, target: &ExecutionCondition) -> bool {
    loop {
        if pointer == target {
            return true;
        }

        let mut children = pointer.children();

        match (children.next(), children.next()) {
            (Some(only), None) => pointer = only,
            _ => return false,
        }
    }
}

impl BodyPremises<'_> {
    /// Returns the parts of a value of a type whose types require trusted conditions, the value itself included, with
    /// the path to each part. Only the parts that the body uses count, and not what a reference in the value borrows.
    pub(super) fn required_parts(&self, ty: TypeId) -> Vec<(Vec<StorageProjection>, TypeId)> {
        let mut found = Vec::new();

        if self.clauses.require_trusted_of_values() {
            self.add_required_parts(ty, &mut Vec::new(), &mut Vec::new(), &mut found);
        }

        found
    }

    fn add_required_parts(
        &self,
        ty: TypeId,
        path: &mut Vec<StorageProjection>,
        owners: &mut Vec<TypeId>,
        found: &mut Vec<(Vec<StorageProjection>, TypeId)>,
    ) {
        // A type that holds itself, such as through an owned indirection, has its requirement once.
        if owners.contains(&ty) {
            return;
        }

        if self
            .clauses
            .types
            .get(&ty)
            .is_some_and(|requirement| requirement.known_trusted().next().is_some())
        {
            found.push((path.clone(), ty));
        }

        let types = self.groups.types();

        owners.push(ty);

        for (part, part_type) in types.parts_of(ty) {
            if part == StorageProjection::AnyElement || types.is_reference(ty, part) {
                continue;
            }

            path.push(part);
            self.add_required_parts(part_type, path, owners, found);
            path.pop();
        }

        owners.pop();
    }
}
