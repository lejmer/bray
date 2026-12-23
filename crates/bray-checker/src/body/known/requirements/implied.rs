use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use bray_bound_tree::{BoundOperator, StorageProjection};
use bray_ir::{MirOperationKind, MirStorageId, MirUnitKey, MirValueOrigin};
use bray_symbols::{AnySymbolId, ConstantValueData, ConstantValueKind, SemanticValueStoreError, TypeData, TypeId};
use num_bigint::BigInt;

use super::super::find::{BodyPremises, Fact};
use super::super::paths::not;
use super::super::promises::{compare, integer};
use crate::body::callees::visit_parts;
use crate::body::dataflow::{BackwardResults, ForwardResults, solve_forward};
use crate::body::dense::DenseIndex;
use crate::body::initialization::{InitializationAnalysis, InitializationState, starts_initialized};
use crate::body::liveness::LivenessState;
use crate::body::parts::{ElementChoice, TermStep, part_of};
use crate::body::terms::{BodyValueName, NamePoint, NamedValue, indices_by_location, value_name};
use crate::execution_guarantees::decode_condition;
use crate::{ExecutionCondition, ExecutionConditionKind};

/// What the proofs of one body found out about the values that conditions name.
#[derive(Default)]
pub(in crate::body) struct ImpliedFacts {
    /// What holds because each condition names values and calls.
    conditions: RefCell<HashMap<ExecutionCondition, Rc<[Fact]>>>,
    named: RefCell<HashMap<NamePoint, Rc<[NamedValue]>>>,
    /// The same for the terms that tell owners apart.
    owned: RefCell<HashMap<NamePoint, Rc<[NamedValue]>>>,
    /// Whether a value that only the terms of owners name satisfies what its type requires.
    kept: RefCell<HashMap<BodyValueName, bool>>,
    /// Whether the body names an element of a sequence by an index that isn't a constant.
    has_indices: OnceCell<bool>,
    /// Whether the body borrows a range of a sequence.
    pub(super) borrows_slices: OnceCell<bool>,
    /// Where the references in the body's storage may still be used.
    pub(super) live: OnceCell<BackwardResults<LivenessState>>,
    /// The storages of inputs that hold the same reference all through the body.
    pub(super) kept_inputs: OnceCell<HashSet<MirStorageId>>,
    /// Whether each storage of the body can hold references.
    pub(super) hold_references: OnceCell<Vec<bool>>,
    /// Which storage of the body may hold a value, at the entry of each block.
    initialized: OnceCell<ForwardResults<InitializationState>>,
}

impl BodyPremises<'_> {
    /// Returns what holds because a condition names calls to `const` functions, values whose types require something, and
    /// elements of a slice or of a sequence that the body changed.
    pub(in crate::body::known) fn implied_by(&self, condition: &ExecutionCondition) -> Rc<[Fact]> {
        let names_elements = self.has_indices() || self.borrows_slices() || condition.names_slice();

        if self.clauses.types.is_empty() && !names_elements {
            return self.callees.named_by(condition);
        }

        if let Some(found) = self.implied.conditions.borrow().get(condition) {
            return Rc::clone(found);
        }

        let mut found = Vec::new();
        let mut seen = HashSet::new();
        let mut pending = vec![(condition.clone(), Vec::new())];

        while let Some((condition, declarations)) = pending.pop() {
            let called = self.callees.named_by(&condition);
            let called = called.iter().map(|(condition, _)| condition);

            for condition in std::iter::once(&condition).chain(called.clone()) {
                visit_parts(condition, &mut |value| {
                    if seen.contains(value) {
                        return;
                    }

                    let (declaration, required) = match self.required_of(value, &declarations) {
                        Some((declaration, required)) => (Some(declaration), required),
                        None => match self.chosen(value).or_else(|| self.known_of_slice(value)) {
                            Some(known) => (None, known),
                            None => return,
                        },
                    };

                    seen.insert(value.clone());

                    for condition in required {
                        let declarations = declarations.iter().copied().chain(declaration).collect::<Vec<_>>();

                        pending.push((condition.clone(), declarations));
                        found.push((condition, true));
                    }
                });
            }

            found.extend(called.map(|condition| (condition.clone(), true)));
        }

        let found = Rc::<[Fact]>::from(found);

        self.implied
            .conditions
            .borrow_mut()
            .insert(condition.clone(), Rc::clone(&found));

        found
    }

    /// Whether a place in the body has an index that isn't a constant.
    fn has_indices(&self) -> bool {
        *self
            .implied
            .has_indices
            .get_or_init(|| !indices_by_location(self.unit, self.facts).is_empty())
    }

    /// Returns what a part of a sequence is by which of the elements that the body changed it lies in, or `None` when a
    /// value is no such part.
    fn chosen(&self, value: &ExecutionCondition) -> Option<Vec<ExecutionCondition>> {
        let choice = ElementChoice::of(value)?;
        let mut same = Vec::new();
        let mut found = Vec::new();

        for (changed, term) in &choice.changed {
            let is_same = self.same_element(&choice.element, changed)?;

            found.push(or(
                vec![not(is_same.clone())],
                ExecutionCondition::value_alias(value.clone(), term.clone()),
            ));

            same.push(is_same);
        }

        found.push(or(same, ExecutionCondition::value_alias(value.clone(), choice.other)));
        found.retain(|condition| !condition.contains_unknown());

        Some(found)
    }

    /// Returns the condition that two steps lead to the same element of a sequence, when a proof can name it.
    fn same_element(&self, left: &TermStep, right: &TermStep) -> Option<ExecutionCondition> {
        let index = |step: &TermStep, other: &TermStep| match (step, other) {
            (TermStep::Element(index), _) => Some(index.clone()),
            (TermStep::Part(StorageProjection::ElementFromStart(position)), TermStep::Element(other)) => {
                Some(integer(self.groups.types().type_of(other)?, position.raw().into()))
            }
            _ => None,
        };

        Some(compare(BoundOperator::Equal, index(left, right)?, index(right, left)?))
    }

    /// Returns what holds for a part of a condition because it names a value whose type requires something, with the
    /// declaration of the type.
    ///
    /// The requirements of `declarations` led to that part. What one of them says about another value of its own type
    /// is left out, because a chain of such values needn't end.
    fn required_of(
        &self,
        value: &ExecutionCondition,
        declarations: &[AnySymbolId],
    ) -> Option<(AnySymbolId, Vec<ExecutionCondition>)> {
        let name = value_name(value)?;
        let ty = self.constants.unborrowed_type(self.groups.types().type_of(value)?);

        let requirement = self
            .clauses
            .types
            .get(&ty)
            .filter(|requirement| !declarations.contains(&requirement.declaration))?;

        let known_parts = self.known_parts(value, name)?;
        let missing = self.missing(value)?;

        let required = requirement
            .known()
            .flat_map(|condition| {
                let condition = decode_condition(self.constants, condition, std::slice::from_ref(value))
                    .expect("checked conditions belong to this semantic store");

                self.held(&condition).collect::<Vec<_>>()
            })
            .map(|(condition, _)| or(missing.clone(), condition))
            .chain(known_parts)
            .collect();

        Some((requirement.declaration, required))
    }

    /// Whether a proof may assume of a value what its type requires: the value has a name, and the body didn't make it.
    pub(in crate::body::known) fn relies_on(&self, value: &ExecutionCondition) -> bool {
        value_name(value).is_some_and(|name| self.known_parts(value, name).is_some())
    }

    /// Returns what the parts of a named value are, or `None` when nothing says that the value satisfies what its type
    /// requires.
    fn known_parts(&self, value: &ExecutionCondition, name: BodyValueName) -> Option<Vec<ExecutionCondition>> {
        match name {
            BodyValueName::Entry(path) => {
                let storage = self.unit.storages().get(path.index())?;

                (starts_initialized(storage.kind()) && !self.is_own_value(value)).then(Vec::new)
            }
            BodyValueName::Unused(_) => (!self.is_own_value(value)).then(Vec::new),
            BodyValueName::Value(id) => {
                let origin = self.unit.value(id).expect("a named value belongs to its body").origin();

                // The body proves the requirements of a value that it creates.
                let is_new = matches!(
                    origin,
                    MirValueOrigin::Operation(operation)
                        if matches!(self.operation(operation).kind(), MirOperationKind::Construct(_))
                );

                (!is_new).then(Vec::new)
            }
            BodyValueName::Written(..) | BodyValueName::Joined(..) => {
                let point = NamePoint::of(name)?;
                let named = self.named_at(point);

                let named = named.iter().find(|named| leads_to(&named.term, value));

                if let Some(named) = named {
                    return Some(named.known_parts().collect());
                }

                let owned = self.owned_at(point);
                let is_owned = owned.iter().any(|named| leads_to(&named.term, value));

                if !is_owned || !self.is_kept_by_owners(name) {
                    return None;
                }

                let contents = self.terms.contents_of(name).map(|contents| with_name(value, &contents));

                Some(
                    contents
                        .filter(|contents| contents != value)
                        .map(|contents| ExecutionCondition::value_alias(value.clone(), contents))
                        .into_iter()
                        .collect(),
                )
            }
            _ => None,
        }
    }

    /// Whether a value satisfies what its type requires, when only the terms that tell owners apart give it this name.
    ///
    /// They name a value again after other code got it by shared borrow. The body proved the requirements for that code,
    /// which can't break them. Where paths meet, each of them has to bring a value that satisfies its requirements.
    fn is_kept_by_owners(&self, name: BodyValueName) -> bool {
        if let Some(found) = self.implied.kept.borrow().get(&name) {
            return *found;
        }

        let owners = self.terms.of_owners();
        let mut seen = HashSet::from([name]);
        let mut pending = vec![name];
        let mut is_kept = true;

        while let Some(name) = pending.pop().filter(|_| is_kept) {
            let BodyValueName::Joined(block, _) = name else {
                continue;
            };

            for (from, met) in &*owners.met_values(block) {
                let Some((term, held)) = met.iter().find(|(term, _)| value_name(term) == Some(name)) else {
                    continue;
                };

                let contents = self.terms.entered(*from, block, std::slice::from_ref(term));

                if held.is_unknown() || contents.iter().any(|(_, contents)| self.relies_on(contents)) {
                    continue;
                }

                match value_name(held) {
                    Some(next @ (BodyValueName::Written(..) | BodyValueName::Joined(..))) => {
                        pending.extend(seen.insert(next).then_some(next));
                    }
                    _ => is_kept = false,
                }
            }
        }

        self.implied.kept.borrow_mut().insert(name, is_kept);

        is_kept
    }

    /// Whether a term is the value that the body itself is a requirement on. The body can't rely on what it states.
    pub(in crate::body::known) fn is_own_value(&self, value: &ExecutionCondition) -> bool {
        matches!(self.unit.key(), MirUnitKey::Bound(key) if key.is_type_requirement())
            && matches!(
                value.kind(),
                ExecutionConditionKind::BodyValue(BodyValueName::Entry(_) | BodyValueName::Unused(_), _)
            )
    }

    /// Returns the values that places hold at a point and that get their name there.
    pub(super) fn named_at(&self, point: NamePoint) -> Rc<[NamedValue]> {
        named_values(&self.implied.named, point, || {
            self.terms.named_values(point, |storage| self.may_hold_at(point, storage))
        })
    }

    /// Returns the values that places hold at a point and that the terms of owners give their name there.
    pub(in crate::body::known) fn owned_at(&self, point: NamePoint) -> Rc<[NamedValue]> {
        named_values(&self.implied.owned, point, || {
            self.terms
                .of_owners()
                .named_values(point, |storage| self.may_hold_at(point, storage))
        })
    }

    /// Whether a storage may hold a value where paths meet. Nothing uses a value again that ended on every path, so the
    /// body neither proves nor assumes there what its type requires. Everywhere else, each storage counts.
    fn may_hold_at(&self, point: NamePoint, storage: MirStorageId) -> bool {
        let NamePoint::Meeting(block) = point else {
            return true;
        };

        let paths = self.facts.move_paths();

        self.initialized().entry(block).may_hold(paths, paths.root(storage))
    }

    /// Returns which storage of the body may hold a value.
    pub(super) fn initialized(&self) -> &ForwardResults<InitializationState> {
        self.implied
            .initialized
            .get_or_init(|| solve_forward(self.unit, self.facts, &InitializationAnalysis::new(self.unit, self.facts)))
    }

    /// Returns what a type with requirements requires of a value.
    pub(super) fn requirements(
        &self,
        value: &ExecutionCondition,
        ty: TypeId,
    ) -> Result<Vec<ExecutionCondition>, SemanticValueStoreError> {
        self.clauses.types[&ty]
            .conditions
            .iter()
            .map(|condition| match condition {
                Some(condition) => decode_condition(self.constants, *condition, std::slice::from_ref(value)),
                None => Ok(ExecutionCondition::unknown()),
            })
            .collect()
    }

    /// Returns the conditions under which a term names no value, because it is a part that the value around it needn't
    /// have. `None` means that no condition says it.
    pub(super) fn missing(&self, value: &ExecutionCondition) -> Option<Vec<ExecutionCondition>> {
        let mut missing = Vec::new();
        let mut value = value;

        let type_of = |value| Some(self.constants.unborrowed_type(self.groups.types().type_of(value)?));

        loop {
            value = match value.kind() {
                ExecutionConditionKind::Projection(part, owner) => {
                    match part {
                        StorageProjection::ProductField(_)
                        | StorageProjection::TupleElement(_)
                        | StorageProjection::OwnedTarget => {}
                        StorageProjection::NullableValue => {
                            let absent = ConstantValueData::new(type_of(owner)?, ConstantValueKind::NullableAbsent);

                            missing.push(compare(
                                BoundOperator::Equal,
                                owner.as_ref().clone(),
                                ExecutionCondition::new(ExecutionConditionKind::Literal(absent.into())),
                            ));
                        }
                        StorageProjection::ActiveUnionPayloadField { variant, .. } => {
                            missing.push(not(owner.as_ref().clone().matches_variant(*variant)));
                        }
                        StorageProjection::ElementFromStart(position) => {
                            let ty = type_of(owner)?;

                            // An array has the element whatever its length is.
                            if !matches!(self.constants.type_data(ty), TypeData::Array { .. }) {
                                let (_, returned) = self.length?;

                                let position = integer(returned.ty, BigInt::from(position.raw()));

                                missing.push(compare(BoundOperator::GreaterEqual, position, self.length(owner, ty)?));
                            }
                        }
                        _ => return None,
                    }

                    owner
                }
                ExecutionConditionKind::Element(sequence, index) => {
                    let length = self.length(sequence, type_of(sequence)?)?;

                    missing.push(compare(BoundOperator::GreaterEqual, index.as_ref().clone(), length));

                    sequence
                }
                _ => return Some(missing),
            };
        }
    }
}

/// Whether a term is a value, or a part of it.
fn leads_to(value: &ExecutionCondition, term: &ExecutionCondition) -> bool {
    let mut term = term;

    loop {
        if term == value {
            return true;
        }

        match term.kind() {
            ExecutionConditionKind::Projection(_, owner) | ExecutionConditionKind::Element(owner, _) => term = owner,
            _ => return false,
        }
    }
}

/// Returns the values named at a point, which `find` finds the first time.
fn named_values(
    found: &RefCell<HashMap<NamePoint, Rc<[NamedValue]>>>,
    point: NamePoint,
    find: impl FnOnce() -> Vec<NamedValue>,
) -> Rc<[NamedValue]> {
    if let Some(named) = found.borrow().get(&point) {
        return Rc::clone(named);
    }

    let named = Rc::<[NamedValue]>::from(find());

    found.borrow_mut().insert(point, Rc::clone(&named));

    named
}

/// Returns the term of a value, or of a part of it, with another term in place of the value's name.
fn with_name(value: &ExecutionCondition, name: &ExecutionCondition) -> ExecutionCondition {
    match value.kind() {
        ExecutionConditionKind::Projection(part, owner) => part_of(&with_name(owner, name), *part),
        ExecutionConditionKind::Element(sequence, index) => with_name(sequence, name).element(index.as_ref().clone()),
        _ => name.clone(),
    }
}

/// Returns that one of some conditions holds, or the last one.
pub(super) fn or(mut others: Vec<ExecutionCondition>, condition: ExecutionCondition) -> ExecutionCondition {
    if others.is_empty() {
        return condition;
    }

    others.push(condition);

    ExecutionCondition::operation(BoundOperator::LogicalOr, others)
}
