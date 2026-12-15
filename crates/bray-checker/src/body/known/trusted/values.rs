use std::collections::BTreeSet;

use bray_bound_tree::StorageProjection;
use bray_ir::{MirProjection, MirProjectionKind, MirStorage, MirStorageKind, MirUnit};
use bray_symbols::{AnySymbolId, ConstantTermId, PredicateDomain, SemanticValueStoreError, TypeId};

use super::model::{Carrier, Goal, InputRequirement, TrustedConditions};
use crate::body::dataflow::BodyLocation;
use crate::body::dense::DenseIndex;
use crate::body::known::inputs::BodyInput;
use crate::body::known::requirements::{ChangedValue, ValuePoints, ValueTerms};
use crate::body::parts::{component, part_of};
use crate::body::terms::{BodyTerms, NamePoint};
use crate::{ExecutionCondition, ExecutionConditionKind};

/// The trusted condition of a type that a goal says a value satisfies.
pub(super) struct ValueGoal {
    pub(super) declaration: AnySymbolId,
    /// `None` when the condition has no form that a body can read.
    pub(super) condition: Option<ConstantTermId>,
}

impl TrustedConditions<'_, '_> {
    /// Adds what the types of the body's inputs require of them as evidence at the start of the body, and what the
    /// types of the fields that the body uses require of those.
    pub(super) fn add_input_requirements(&mut self, owners: &BodyTerms<'_>) -> Result<(), SemanticValueStoreError> {
        let premises = self.premises;

        if !premises.requires_of_values(PredicateDomain::Trusted) {
            return Ok(());
        }

        let owners = BodyInput::of(premises.unit, owners, &premises.clauses);

        for (input, owner) in premises.inputs.iter().zip(&owners) {
            let Some(ty) = premises.groups.types().type_of(&input.entry) else {
                continue;
            };

            self.add_value_requirements(premises.constants.unborrowed_type(ty), &input.entry, &owner.entry)?;
        }

        for (position, parts, ty) in used_input_fields(premises.unit) {
            let (Some(input), Some(owner)) = (premises.inputs.get(position), owners.get(position)) else {
                continue;
            };

            let follow = |whole: &ExecutionCondition| parts.iter().fold(whole.clone(), |term, part| part_of(&term, *part));

            self.add_value_requirements(ty, &follow(&input.entry), &follow(&owner.entry))?;
        }

        Ok(())
    }

    /// Adds what the type of a value requires of it as evidence at the start of the body.
    fn add_value_requirements(
        &mut self,
        ty: TypeId,
        value: &ExecutionCondition,
        owner: &ExecutionCondition,
    ) -> Result<(), SemanticValueStoreError> {
        let Some(requirement) = self.premises.clauses.types.get(&ty) else {
            return Ok(());
        };

        let (current, owner) = (std::slice::from_ref(value), std::slice::from_ref(owner));

        for condition in requirement.trusted.iter().flatten() {
            for part in self.parts_of(*condition, (current, None), (owner, None))? {
                let of_input = if self.claims_ownership(&part.0) {
                    InputRequirement::Ownership
                } else {
                    InputRequirement::Condition
                };

                if let Some(id) = self.add_evidence(part) {
                    self.evidence[id.index()].of_input = Some(of_input);
                    self.entry.push(id);
                }
            }
        }

        Ok(())
    }

    /// Adds a goal for each trusted condition that a value has to satisfy where the body makes or changes it, and returns
    /// what the goals stand for, in the same order.
    pub(super) fn add_value_goals(
        &mut self,
        owners: &BodyTerms<'_>,
    ) -> Result<Vec<ValueGoal>, SemanticValueStoreError> {
        let premises = self.premises;
        let mut found = Vec::new();

        if !premises.requires_of_values(PredicateDomain::Trusted) {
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

                self.goals.push(Goal {
                    location,
                    required,
                    evidence: Vec::new(),
                    value: Some(owner[0].clone()),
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
    /// A value that the body made or changed itself is no name, so the goals about it prove its requirements instead.
    pub(super) fn rely_on_types(&mut self) -> Result<(), SemanticValueStoreError> {
        let premises = self.premises;

        self.assumed.clear();

        if !premises.requires_of_values(PredicateDomain::Trusted) {
            return Ok(());
        }

        for number in 0..self.goals.len() {
            let mut named = Vec::new();

            for part in &self.goals[number].required {
                self.add_named_values(part, &mut named);
            }

            let mut assumed = Vec::new();

            let location = self.goals[number].location;

            for value in named {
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

                if !premises.trusted.copyable.contains(&ty) && !self.holds(self.held_at(location), &carrier) {
                    continue;
                }

                for condition in requirement.trusted.iter().flatten() {
                    let parts = self.parts_of(*condition, (&held, None), (&held, None))?;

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
        let premises = self.premises;

        let required = premises.groups.types().type_of(term).and_then(|ty| {
            let requirement = premises.clauses.types.get(&premises.constants.unborrowed_type(ty))?;

            (!requirement.trusted.is_empty()).then_some(())
        });

        // A value that the body made or changed is no name, but what it is made of may be.
        if required.is_some() && premises.relies_on(&term.without_owners()) && !named.contains(term) {
            named.push(term.clone());
        }

        term.children().for_each(|child| self.add_named_values(child, named));
    }
}

/// Returns the fields of the inputs that a body uses, with the input's position, the parts on the way to the field, and
/// the field's type.
fn used_input_fields(unit: &MirUnit) -> BTreeSet<(usize, Vec<StorageProjection>, TypeId)> {
    let mut fields = BTreeSet::new();

    let mut visit = |storage, projections: &[MirProjection], _| {
        let position = match unit.storage(storage).map(MirStorage::kind) {
            Some(MirStorageKind::Parameter(position) | MirStorageKind::BorrowedParameter(position)) => *position,
            _ => return,
        };

        let Ok(position) = usize::try_from(position) else {
            return;
        };

        // The term of an input that is a reference stands for what it borrows.
        let projections = match projections.split_first() {
            Some((first, rest)) if first.kind() == &MirProjectionKind::Dereference => rest,
            _ => projections,
        };

        let mut parts = Vec::new();

        for projection in projections {
            let Some(part @ (StorageProjection::ProductField(_) | StorageProjection::TupleElement(_))) =
                component(projection.kind())
            else {
                break;
            };

            parts.push(part);
            fields.insert((position, parts.clone(), projection.result_type()));
        }
    };

    for operation in unit.operations() {
        operation.kind().for_each_place_effect(&mut visit);
    }

    for block in unit.blocks() {
        block.terminator().kind().for_each_place_effect(&mut visit);
    }

    fields
}
