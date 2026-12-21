use bray_bound_tree::StorageProjection;
use bray_symbols::{AnySymbolId, ConstantTermId, PredicateDomain, SemanticValueStoreError, TypeId};

use super::collect::ConditionPart;
use super::model::{ByType, Carrier, EvidenceId, Goal, GoalValue, TrustedConditions};
use crate::body::dataflow::BodyLocation;
use crate::body::dense::DenseIndex;
use crate::body::known::find::BodyPremises;
use crate::body::known::inputs::BodyInput;
use crate::body::known::requirements::{ChangedValue, ValuePoints, ValueTerms};
use crate::body::parts::{original, part_of};
use crate::body::terms::{BodyTerms, NamePoint};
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

        let mut points = Vec::<(BodyLocation, ChangedValue)>::new();

        // The ordinary parts of a condition speak of what a value contains, and the trusted parts of its owners.
        for block in premises.facts.order() {
            let mut values = ValuePoints::new(premises, *block);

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
                let named = owners.named_values(NamePoint::Meeting(target));
                let changed = premises.meeting_values(owners, &named, *block, target, Some(premises.terms));

                points.extend(changed.into_iter().map(|value| (BodyLocation::Terminator(*block), value)));
            }
        }

        // The body can't rely on the requirement that it states itself, and trusted evidence can't prove it either.
        points.retain(|(_, value)| {
            premises.requires_of(value, PredicateDomain::Trusted) && !premises.is_own_value(&value.term)
        });

        points.dedup();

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
                });

                found.push(ValueGoal {
                    declaration: requirement.declaration,
                    condition: *condition,
                });
            }
        }

        Ok(found)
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
                    let parts = self.parts_of(condition, (&held, None), (&held, None))?;

                    assumed.extend(
                        parts
                            .into_iter()
                            .map(|(condition, _)| condition)
                            .filter(|condition| !self.claims_ownership(condition)),
                    );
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
        match condition.kind() {
            ExecutionConditionKind::Trusted(claimed) => match claimed.kind() {
                ExecutionConditionKind::Predicate(predicate, ..) => self
                    .premises
                    .groups
                    .types()
                    .memory_predicate(*predicate)
                    .is_some_and(|known| known.is_ownership),
                _ => self.claims_ownership(claimed),
            },
            _ => condition.children().any(|child| self.claims_ownership(child)),
        }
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
