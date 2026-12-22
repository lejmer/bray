use std::sync::Arc;

use bray_bound_tree::StorageProjection;
use bray_ir::{MirBlockId, MirStorageId};

use super::analysis::TermState;
use super::borrowing::leads_to_borrow;
use super::names::BodyValueName;
use super::solved::{BodyTerms, TermsAt};
use crate::body::dataflow::{BodyLocation, ForwardAnalysis};
use crate::{ExecutionCondition, ExecutionConditionKind};

/// Where values of a body get a new name.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(in crate::body) enum NamePoint {
    /// After a location that changes them.
    After(BodyLocation),
    /// At the start of a block where paths meet.
    Meeting(MirBlockId),
}

/// A value that a place holds at the point that names it.
///
/// A name can stand for more than that. When a location changes one part of a value, the part is what it would be in a
/// new value of the whole, and no place ever holds that whole.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::body) struct NamedValue {
    pub(in crate::body) term: ExecutionCondition,
    /// The parts that another term says too.
    pub(in crate::body) parts: Arc<[(StorageProjection, ExecutionCondition)]>,
}

impl NamePoint {
    /// Returns the point where a name starts to stand for a value, when the value changes there or paths meet.
    pub(in crate::body) const fn of(name: BodyValueName) -> Option<Self> {
        match name {
            BodyValueName::Written(location, _) => Some(Self::After(location)),
            BodyValueName::Joined(block, _) => Some(Self::Meeting(block)),
            _ => None,
        }
    }

    /// Adds the values inside a term that this point names.
    fn collect(self, term: &ExecutionCondition, found: &mut Vec<NamedValue>) {
        let mut add = |term: &ExecutionCondition, parts: &Arc<[_]>| {
            let is_named = value_name(term).is_some_and(|name| Self::of(name) == Some(self));
            let named = NamedValue { term: term.clone(), parts: Arc::clone(parts) };

            if is_named && !found.contains(&named) {
                found.push(named);
            }
        };

        match term.kind() {
            ExecutionConditionKind::Constructed(base, parts) => {
                add(base, parts);

                for (_, held) in parts.iter() {
                    self.collect(held, found);
                }
            }
            ExecutionConditionKind::Present(held) => self.collect(held, found),
            ExecutionConditionKind::Updated { sequence, element, .. } => {
                self.collect(sequence, found);
                self.collect(element, found);
            }
            _ => add(term, &Arc::default()),
        }
    }
}

/// Returns the name of the value that a term is a part of, when the term is a name or a part of one.
pub(in crate::body) fn value_name(term: &ExecutionCondition) -> Option<BodyValueName> {
    let mut term = term;

    loop {
        match term.kind() {
            ExecutionConditionKind::BodyValue(name, _) => return Some(*name),
            ExecutionConditionKind::Projection(_, owner) | ExecutionConditionKind::Element(owner, _) => term = owner,
            _ => return None,
        }
    }
}

impl NamedValue {
    /// Returns that the parts of the value are what the other terms say.
    pub(in crate::body) fn known_parts(&self) -> impl Iterator<Item = ExecutionCondition> {
        self.parts
            .iter()
            .filter(|(part, held)| part.names_component() && !leads_to_borrow(held) && !held.contains_unknown())
            .map(|(part, held)| ExecutionCondition::value_alias(self.term.clone().project(*part), held.clone()))
    }
}

impl BodyTerms<'_> {
    /// Returns the values that places hold at a point and that get their name there. Only a storage that `may_hold` a
    /// value there counts, because the terms still know what a storage held whose value moved or ended.
    pub(in crate::body) fn named_values(
        &self,
        point: NamePoint,
        may_hold: impl Fn(MirStorageId) -> bool,
    ) -> Vec<NamedValue> {
        let mut found = Vec::new();

        self.visit_point(point, |terms| {
            let storages = self.analysis.unit.storages_with_ids().zip(terms.state.storages.iter());
            let held = storages.filter(|((id, _), _)| may_hold(*id)).map(|(_, term)| term);

            for term in held.chain(terms.state.values.iter()).flatten() {
                point.collect(term, &mut found);
            }
        });

        found
    }

    /// Returns what a value contains that has its name only among the terms that tell owners apart, or `None` when the
    /// paths from the point where it gets the name differ in that.
    ///
    /// Those terms name a value again where other code may have changed it through a shared borrow. No condition can read
    /// what such code changes, so for the other terms the value stays the same.
    pub(in crate::body) fn contents_of(&self, owned: BodyValueName) -> Option<ExecutionCondition> {
        let (BodyValueName::Written(_, path) | BodyValueName::Joined(_, path)) = owned else {
            return None;
        };

        let mut contents = Vec::new();

        self.visit_point(NamePoint::of(owned)?, |terms| {
            let held = terms.analysis.read(terms.state, path);

            if !contents.contains(&held) {
                contents.push(held);
            }
        });

        contents.pop().filter(|_| contents.is_empty())
    }

    /// Visits the terms at a point where values get a new name. A terminator has them on each edge out of its block.
    fn visit_point(&self, point: NamePoint, mut visit: impl FnMut(&TermsAt<'_>)) {
        let analysis = &self.analysis;

        match point {
            NamePoint::After(location @ BodyLocation::Operation(id)) => {
                let mut state = self.state_at(location, TermState::clone);
                let operation = analysis.unit.operation(id).expect("a location lies in its body");

                analysis.apply_operation(&mut state, id, operation);

                visit(&TermsAt { analysis, state: &state });
            }
            NamePoint::After(BodyLocation::Terminator(block)) => self.visit_edges(block, |_, terms| visit(terms)),
            NamePoint::Meeting(block) => visit(&TermsAt { analysis, state: self.results().entry(block) }),
        }
    }
}
