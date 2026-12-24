//! Walks through the types of a value's parts, and finds types that contain ever larger versions of themselves.

use std::collections::HashSet;

use super::{
    CallImplementation, ConstantTermData, GenericArgument, GenericSubstitutionId, SemanticReference, SemanticValue,
    SemanticValueStore, TypeData, TypeId,
};
use crate::NamedTypeSymbolId;

/// How often a type may contain a larger version of itself before it counts as endless. A trait implementation can
/// select the type of a part, so a type that grew a few times can still end.
const ENDLESS_REPETITIONS: usize = 256;

/// Visits a type and the types of its parts, each once and before the types of its own parts.
///
/// The caller says which parts a visited type has. The walk keeps its own list of what is left, so the call stack doesn't
/// limit how deep types nest.
///
/// A type can also contain a larger version of itself at every level, and the walk notices that and ends. Most such types,
/// such as a struct `Node<T>` that owns a `Node<(T,)>`, are already rejected where they are declared. The declaration
/// doesn't show it when only a constant grows, as in `Node<N + 1>`, or when a trait implementation selects the type of a
/// part.
pub struct TypeWalk<'values> {
    values: &'values SemanticValueStore,
    visited: HashSet<TypeId>,
    steps: Vec<Step>,
    pending: Vec<Step>,
    endless: bool,
}

#[derive(Clone, Copy)]
struct Step {
    ty: TypeId,
    /// The step whose type has this part.
    parent: Option<usize>,
    depth: usize,
}

impl<'values> TypeWalk<'values> {
    /// Starts a walk that visits `types`.
    pub fn new(values: &'values SemanticValueStore, types: impl IntoIterator<Item = TypeId>) -> Self {
        let mut walk = Self {
            values,
            visited: HashSet::new(),
            steps: Vec::new(),
            pending: Vec::new(),
            endless: false,
        };

        walk.add(types, None, 0);

        walk
    }

    /// Returns the next type, or nothing when the walk visited all of them or found an endless one.
    pub fn next_type(&mut self) -> Option<TypeId> {
        while let Some(step) = self.pending.pop() {
            if !self.visited.insert(step.ty) {
                continue;
            }

            self.steps.push(step);

            // An endless type passes this depth again and again, so checking every level finds nothing more.
            if step.depth > 0 && step.depth.is_multiple_of(ENDLESS_REPETITIONS) && self.grows_endlessly() {
                self.endless = true;

                return None;
            }

            return Some(step.ty);
        }

        None
    }

    /// Adds the types of the parts of the type that the walk returned last.
    pub fn add_parts(&mut self, parts: impl IntoIterator<Item = TypeId>) {
        let parent = self
            .steps
            .len()
            .checked_sub(1)
            .expect("a walk returns a type before it has parts");

        self.add(parts, Some(parent), self.steps[parent].depth + 1);
    }

    /// Whether the walk ended because a type contains ever larger versions of itself.
    pub const fn is_endless(&self) -> bool {
        self.endless
    }

    fn add(&mut self, types: impl IntoIterator<Item = TypeId>, parent: Option<usize>, depth: usize) {
        let first = self.pending.len();

        self.pending.extend(types.into_iter().map(|ty| Step { ty, parent, depth }));

        // The walk takes the last one first.
        self.pending[first..].reverse();
    }

    /// Whether the types around the current one keep growing.
    fn grows_endlessly(&self) -> bool {
        self.repeats(ENDLESS_REPETITIONS)
    }

    /// Whether the type that the walk returned last lies in at least `count` smaller versions of itself.
    pub fn repeats(&self, count: usize) -> bool {
        let mut named = std::iter::successors(self.steps.last(), |step| step.parent.map(|parent| &self.steps[parent]))
            .filter_map(|step| self.named(step.ty));

        let Some((definition, substitution)) = named.next() else {
            return false;
        };

        named
            .filter(|(earlier, _)| *earlier == definition)
            .filter(|(_, earlier)| self.values.enlarges(*earlier, substitution))
            .take(count)
            .count()
            == count
    }

    /// Returns the named type that a type is, or that it borrows.
    fn named(&self, mut ty: TypeId) -> Option<(NamedTypeSymbolId, GenericSubstitutionId)> {
        loop {
            match self.values.type_data(ty) {
                TypeData::Borrow { target, .. } => ty = *target,
                TypeData::Named { definition, substitution } => return Some((*definition, *substitution)),
                _ => return None,
            }
        }
    }
}

impl SemanticValueStore {
    /// Whether every generic argument of `later` contains the argument of `earlier` at its place, and one of them is
    /// larger.
    pub fn grows_from(&self, earlier: GenericSubstitutionId, later: GenericSubstitutionId) -> bool {
        earlier != later
            && self.arguments_match(earlier, later, |earlier, later| match (earlier, later) {
                (GenericArgument::Type(earlier), GenericArgument::Type(later)) => self.contains_type(later, earlier),
                (earlier, later) => earlier == later,
            })
    }

    /// Whether two substitutions have the same types and differ in a constant.
    pub fn differs_only_in_constants(&self, left: GenericSubstitutionId, right: GenericSubstitutionId) -> bool {
        left != right
            && self.arguments_match(left, right, |left, right| match (left, right) {
                (GenericArgument::Constant(_), GenericArgument::Constant(_)) => true,
                (left, right) => left == right,
            })
    }

    /// Whether `later` grows from `earlier` or differs from it only in constants, which can grow without a sign of it.
    pub fn enlarges(&self, earlier: GenericSubstitutionId, later: GenericSubstitutionId) -> bool {
        self.grows_from(earlier, later) || self.differs_only_in_constants(earlier, later)
    }

    /// Whether `later` is `earlier`, is written with it, or is a larger version of the same named type.
    pub fn is_or_enlarges_type(&self, earlier: TypeId, later: TypeId) -> bool {
        let is_larger_version = match (self.type_data(earlier), self.type_data(later)) {
            (
                TypeData::Named { definition: earlier, substitution: old },
                TypeData::Named { definition: later, substitution: new },
            ) => earlier == later && self.enlarges(*old, *new),
            _ => false,
        };

        is_larger_version || self.contains_type(later, earlier)
    }

    fn arguments_match(
        &self,
        left: GenericSubstitutionId,
        right: GenericSubstitutionId,
        matches: impl Fn(GenericArgument, GenericArgument) -> bool,
    ) -> bool {
        let left = self.generic_substitution_data(left).bindings();
        let right = self.generic_substitution_data(right).bindings();

        left.len() == right.len()
            && left
                .iter()
                .zip(right)
                .all(|(left, right)| matches(left.argument(), right.argument()))
    }

    /// Whether `outer` is `inner` or is written with it.
    pub fn contains_type(&self, outer: TypeId, inner: TypeId) -> bool {
        self.reaches_type(outer, inner, |reference, report| self.written_references(reference, report))
    }

    /// Whether `outer` is `inner` or names it, also in the clauses of a callable type. A condition doesn't name the type of
    /// a value that it speaks of, or of a value whose method it calls.
    pub fn names_type(&self, outer: TypeId, inner: TypeId) -> bool {
        self.reaches_type(outer, inner, |reference, report| {
            let term = match reference {
                SemanticReference::Type(ty) => return self.type_data(ty).references(report),
                SemanticReference::ConstantTerm(term) => term,
                _ => return self.written_references(reference, report),
            };

            match self.constant_term_data(term) {
                ConstantTermData::Typed { term, .. } => report(SemanticReference::ConstantTerm(*term)),
                ConstantTermData::Unnamed { .. } => {}
                ConstantTermData::Call {
                    callable,
                    implementation: Some(CallImplementation::Required(requirement)),
                    arguments,
                    ..
                } if requirement.subject() == inner => {
                    report(SemanticReference::CallableInstance(*callable));
                    report(SemanticReference::TraitApplication(requirement.trait_application()));

                    for argument in arguments.iter() {
                        report(SemanticReference::ConstantTerm(*argument));
                    }
                }
                ConstantTermData::DefaultValue {
                    substitution,
                    implementation: Some(CallImplementation::Required(requirement)),
                    arguments,
                    ..
                } if requirement.subject() == inner => {
                    report(SemanticReference::Substitution(*substitution));
                    report(SemanticReference::TraitApplication(requirement.trait_application()));

                    for argument in arguments.iter() {
                        report(SemanticReference::ConstantTerm(*argument));
                    }
                }
                _ => self.written_references(reference, report),
            }
        })
    }

    fn reaches_type(
        &self,
        outer: TypeId,
        inner: TypeId,
        references: impl Fn(SemanticReference, &mut dyn FnMut(SemanticReference)),
    ) -> bool {
        let mut seen = HashSet::new();
        let mut pending = vec![SemanticReference::Type(outer)];

        while let Some(reference) = pending.pop() {
            if reference == SemanticReference::Type(inner) {
                return true;
            }

            if seen.insert(reference.clone()) {
                references(reference, &mut |part| pending.push(part));
            }
        }

        false
    }
}
