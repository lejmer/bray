use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::{BoundBlockId, BoundExpressionId, ExpressionTypeResult, ExpressionTypeStatus};
use bray_symbols::TypeId;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(super) struct InferenceTypeId(u32);

impl InferenceTypeId {
    fn to_index(self) -> Option<usize> {
        usize::try_from(self.0).ok()
    }
}

/// The source that gives a value its type.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(super) enum TypeSite {
    /// The end of a block that gives no value itself, so its value is `unit`.
    BlockEnd(BoundBlockId),
    /// An expression.
    Expression(BoundExpressionId),
}

impl From<BoundExpressionId> for TypeSite {
    fn from(expression: BoundExpressionId) -> Self {
        Self::Expression(expression)
    }
}

/// A type together with the source that gives it.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct SourcedType {
    pub(super) site: TypeSite,
    pub(super) ty: TypeId,
}

/// Where an expected type comes from, which decides what a mismatch is about.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(super) enum ExpectationOrigin {
    /// The place that the value goes to.
    Place,
    /// Another value that needs the same type.
    Value(TypeSite),
    /// The expression around the value, whose own type then shows a mismatch.
    Enclosing,
}

/// An expected type and where it comes from.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(super) struct ExpectedType {
    pub(super) ty: TypeId,
    pub(super) origin: ExpectationOrigin,
}

impl ExpectedType {
    /// Creates the type that a place expects.
    pub(super) const fn of_place(ty: TypeId) -> Self {
        Self { ty, origin: ExpectationOrigin::Place }
    }

    /// Creates the type that a value needs because another value has it.
    pub(super) const fn of_value(value: SourcedType) -> Self {
        Self {
            ty: value.ty,
            origin: ExpectationOrigin::Value(value.site),
        }
    }

    /// Whether another value, and not a place, needs the type.
    pub(super) const fn is_of_value(self) -> bool {
        matches!(self.origin, ExpectationOrigin::Value(_))
    }

    /// Returns what the same origin expects of a part of the value.
    pub(super) const fn part(self, ty: TypeId) -> Self {
        Self { ty, origin: self.origin }
    }
}

struct InferenceNode {
    parent: InferenceTypeId,
    rank: u8,
    evidence: Option<SourcedType>,
    expectations: Vec<ExpectedType>,
    is_recovered: bool,
    /// Whether the expression names a function, which takes the type that its context expects.
    is_function_name: bool,
    /// Whether the expression names the storage of a borrow, so that its value doesn't go anywhere.
    is_borrowed: bool,
    /// The type of the box that became a box of a trait view, which is now the type of the variable.
    viewed_box: Option<TypeId>,
}

/// A value whose type differs from the type of the place that it goes to.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct PlaceConflict {
    pub(super) value: SourcedType,
    pub(super) expected: TypeId,
}

/// Two values with different types where one type is needed.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct ValueConflict {
    pub(super) first: SourcedType,
    pub(super) second: SourcedType,
}

impl ValueConflict {
    fn new(left: SourcedType, right: SourcedType) -> Self {
        Self { first: left.min(right), second: left.max(right) }
    }
}

/// The mismatches that a unit reports.
pub(super) struct TypeConflicts {
    pub(super) places: Vec<PlaceConflict>,
    pub(super) values: Vec<ValueConflict>,
}

pub(super) struct TypeInferenceContext {
    nodes: Vec<InferenceNode>,
    error_type: TypeId,
    never_type: TypeId,
    implicit_compatibilities: BTreeSet<(TypeId, TypeId)>,
    place_conflicts: BTreeSet<PlaceConflict>,
    /// Each is the type of an expression that can take another type from its context.
    own_types: BTreeMap<BoundExpressionId, TypeId>,
    /// Whether calls already see the own types of their arguments.
    shows_own_types: bool,
    /// Whether an expression that has no type by now never gets one.
    is_final: bool,
    /// Each with the variable that needs one type, when that is not one of the values.
    value_conflicts: BTreeSet<(ValueConflict, Option<InferenceTypeId>)>,
    revision: u64,
}

impl TypeInferenceContext {
    pub(super) fn new(error_type: TypeId, never_type: TypeId) -> Self {
        Self {
            nodes: Vec::new(),
            error_type,
            never_type,
            implicit_compatibilities: BTreeSet::new(),
            place_conflicts: BTreeSet::new(),
            own_types: BTreeMap::new(),
            shows_own_types: false,
            is_final: false,
            value_conflicts: BTreeSet::new(),
            revision: 0,
        }
    }

    pub(super) fn fresh(&mut self, is_recovered: bool) -> Option<InferenceTypeId> {
        let raw = u32::try_from(self.nodes.len()).ok()?;
        let id = InferenceTypeId(raw);

        self.nodes.push(InferenceNode {
            parent: id,
            rank: 0,
            evidence: None,
            expectations: Vec::new(),
            is_recovered,
            is_function_name: false,
            is_borrowed: false,
            viewed_box: None,
        });

        self.revision = self.revision.saturating_add(1);

        Some(id)
    }

    /// Records that a variable is the type of an expression that names a function.
    pub(super) fn mark_function_name(&mut self, id: InferenceTypeId) {
        let index = id.to_index().expect("an inference variable has a host index");

        self.nodes[index].is_function_name = true;
    }

    pub(super) fn is_function_name(&self, id: InferenceTypeId) -> bool {
        let index = id.to_index().expect("an inference variable has a host index");

        self.nodes[index].is_function_name
    }

    /// Records that a variable is the type of the storage that an expression borrows.
    pub(super) fn mark_borrowed(&mut self, id: InferenceTypeId) {
        let root = self.find(id);
        let index = root.to_index().expect("an inference variable has a host index");

        self.nodes[index].is_borrowed = true;
    }

    pub(super) fn is_borrowed(&mut self, id: InferenceTypeId) -> bool {
        let root = self.find(id);
        let index = root.to_index().expect("an inference variable has a host index");

        self.nodes[index].is_borrowed
    }

    /// Gives a join the type that its place expects, in place of the types that its values had before. A value that keeps
    /// another type then conflicts with the new one.
    pub(super) fn settle_join(&mut self, id: InferenceTypeId, expected: TypeId) {
        let root = self.find(id);
        let index = root.to_index().expect("an inference variable has a host index");

        let Some(current) = self.nodes[index].evidence.filter(|current| current.ty != self.never_type) else {
            return;
        };

        self.value_conflicts.retain(|(_, variable)| *variable != Some(root));

        self.nodes[index].is_recovered = false;

        self.replace_evidence(root, expected, current.site);
    }

    /// Gives the box that a variable stands for the type of the view that its place expects.
    pub(super) fn view_box(&mut self, id: InferenceTypeId, view: TypeId) {
        let root = self.find(id);
        let index = root.to_index().expect("an inference variable has a host index");

        let node = &mut self.nodes[index];
        let evidence = node.evidence.as_mut().expect("a box has its type before it becomes a view");

        node.viewed_box = Some(std::mem::replace(&mut evidence.ty, view));

        self.revision = self.revision.saturating_add(1);
    }

    /// Returns the type that a box had before it became a box of a trait view.
    pub(super) fn viewed_box(&mut self, id: InferenceTypeId) -> Option<TypeId> {
        let root = self.find(id);
        let index = root.to_index()?;

        self.nodes.get(index)?.viewed_box
    }

    /// Adds the type that `site` gives a variable.
    pub(super) fn add_evidence(&mut self, id: InferenceTypeId, ty: TypeId, site: impl Into<TypeSite>) {
        let root = self.find(id);
        let incoming = SourcedType { site: site.into(), ty };

        let Some(index) = root.to_index() else {
            return;
        };

        // The same source gives the box its own type again.
        if self.nodes[index].viewed_box == Some(ty) {
            return;
        }

        let current = self.nodes[index].evidence;

        match current {
            None => {
                self.nodes[index].evidence = Some(incoming);
                self.revision = self.revision.saturating_add(1);
            }
            Some(current) => {
                let (merged, recovered) = self.merge_evidence(root, current, incoming);

                if merged.ty != current.ty || recovered && !self.nodes[index].is_recovered {
                    self.revision = self.revision.saturating_add(1);
                }

                self.nodes[index].evidence = Some(merged);
                self.nodes[index].is_recovered |= recovered;
            }
        }
    }

    /// Adds the type that an expression has because of its parts. It replaces the type that the expression had before one
    /// of its parts got another type.
    pub(super) fn derive_evidence(&mut self, id: InferenceTypeId, ty: TypeId, expression: BoundExpressionId) {
        let is_derived_again = self
            .sourced_evidence(id)
            .is_some_and(|current| current.site == TypeSite::Expression(expression));

        if !is_derived_again {
            self.add_evidence(id, ty, expression);
        } else if !self.is_recovered(id) {
            self.replace_evidence(id, ty, expression);
        }
    }

    /// Forgets the type that an expression has because of its parts, so that the parts give it one again.
    pub(super) fn forget_derived_evidence(&mut self, id: InferenceTypeId, expression: BoundExpressionId) {
        let root = self.find(id);
        let index = root.to_index().expect("an inference variable has a host index");
        let node = &mut self.nodes[index];

        if node
            .evidence
            .is_some_and(|current| current.site == TypeSite::Expression(expression))
        {
            node.evidence = None;
            self.revision = self.revision.saturating_add(1);
        }
    }

    /// Adds an expected type and returns whether the variable didn't have it yet.
    pub(super) fn add_expectation(&mut self, id: InferenceTypeId, expected: ExpectedType) -> bool {
        let root = self.find(id);

        let Some(index) = root.to_index() else {
            return false;
        };

        let is_new = !self.nodes[index].expectations.contains(&expected);

        if is_new {
            self.nodes[index].expectations.push(expected);
            self.revision = self.revision.saturating_add(1);
        }

        is_new
    }

    pub(super) fn replace_evidence(&mut self, id: InferenceTypeId, ty: TypeId, site: impl Into<TypeSite>) {
        let root = self.find(id);

        let Some(index) = root.to_index() else {
            return;
        };

        if self.nodes[index].viewed_box == Some(ty) {
            return;
        }

        if self.nodes[index].evidence.map(|evidence| evidence.ty) != Some(ty) {
            self.nodes[index].viewed_box = None;
            self.nodes[index].evidence = Some(SourcedType { site: site.into(), ty });
            self.revision = self.revision.saturating_add(1);
        }
    }

    /// Sets the type that an expression has unless its context expects another one that the expression can take.
    pub(super) fn set_own_type(&mut self, expression: BoundExpressionId, ty: TypeId) {
        self.own_types.insert(expression, ty);
    }

    pub(super) fn own_type(&self, expression: BoundExpressionId) -> Option<TypeId> {
        self.own_types.get(&expression).copied()
    }

    /// Lets calls see the own types of arguments that nothing gave a type, and returns whether that is new.
    pub(super) fn show_own_types(&mut self) -> bool {
        if self.shows_own_types || self.own_types.is_empty() {
            return false;
        }

        self.shows_own_types = true;
        self.revision = self.revision.saturating_add(1);

        true
    }

    /// Lets calls stop waiting for the types that their arguments don't have by now, and returns whether that is new.
    pub(super) fn make_final(&mut self) -> bool {
        if self.is_final {
            return false;
        }

        self.is_final = true;
        self.revision = self.revision.saturating_add(1);

        true
    }

    pub(super) const fn is_final(&self) -> bool {
        self.is_final
    }

    pub(super) fn shown_own_type(&self, expression: BoundExpressionId) -> Option<TypeId> {
        self.own_type(expression).filter(|_| self.shows_own_types)
    }

    pub(super) fn take_own_types(&mut self) -> BTreeMap<BoundExpressionId, TypeId> {
        std::mem::take(&mut self.own_types)
    }

    /// Gives an expression the type that its context expects in place of its own type. The first such type stays, so
    /// another expected type is a mismatch.
    pub(super) fn replace_own_type(&mut self, id: InferenceTypeId, ty: TypeId, expression: BoundExpressionId) {
        if self
            .evidence(id)
            .is_none_or(|current| self.own_type(expression) == Some(current))
        {
            self.replace_evidence(id, ty, expression);
        }
    }

    pub(super) fn add_implicit_compatibility(&mut self, expected: TypeId, actual: TypeId) {
        self.implicit_compatibilities.insert((expected, actual));
    }

    pub(super) fn unify(&mut self, left: InferenceTypeId, right: InferenceTypeId) {
        let mut left = self.find(left);
        let mut right = self.find(right);

        if left == right {
            return;
        }

        let Some(left_index) = left.to_index() else {
            return;
        };

        let Some(right_index) = right.to_index() else {
            return;
        };

        if self.nodes[left_index].rank < self.nodes[right_index].rank {
            std::mem::swap(&mut left, &mut right);
        }

        let Some(left_index) = left.to_index() else {
            return;
        };

        let Some(right_index) = right.to_index() else {
            return;
        };

        self.nodes[right_index].parent = left;
        self.revision = self.revision.saturating_add(1);

        if self.nodes[left_index].rank == self.nodes[right_index].rank {
            self.nodes[left_index].rank = self.nodes[left_index].rank.saturating_add(1);
        }

        let right_evidence = self.nodes[right_index].evidence.take();
        let right_expectations = std::mem::take(&mut self.nodes[right_index].expectations);
        let right_recovered = self.nodes[right_index].is_recovered;
        let right_borrowed = self.nodes[right_index].is_borrowed;

        self.nodes[left_index].expectations.extend(right_expectations);

        self.nodes[left_index].is_recovered |= right_recovered;
        self.nodes[left_index].is_borrowed |= right_borrowed;

        if let Some(evidence) = right_evidence {
            self.add_evidence(left, evidence.ty, evidence.site);
        }
    }

    pub(super) fn evidence(&mut self, id: InferenceTypeId) -> Option<TypeId> {
        self.sourced_evidence(id).map(|evidence| evidence.ty)
    }

    /// Returns the type of a variable with the source that gives it.
    pub(super) fn sourced_evidence(&mut self, id: InferenceTypeId) -> Option<SourcedType> {
        let root = self.find(id);
        let index = root.to_index()?;

        self.nodes.get(index)?.evidence
    }

    /// Returns the one matching type that is expected of a variable. What a place expects decides before what other
    /// values need, and the nullable type of another value decides before the type that it contains.
    pub(super) fn unique_matching_expectation(
        &mut self,
        id: InferenceTypeId,
        mut is_match: impl FnMut(TypeId) -> bool,
    ) -> Option<ExpectedType> {
        let root = self.find(id);

        let index = root.to_index()?;

        let node = self.nodes.get(index)?;

        let mut selected: Option<ExpectedType> = None;

        for &expectation in &node.expectations {
            if !is_match(expectation.ty) {
                continue;
            }

            let is_place = expectation.origin == ExpectationOrigin::Place;

            match selected {
                None => selected = Some(expectation),
                Some(current) if (current.origin == ExpectationOrigin::Place) != is_place => {
                    if is_place {
                        selected = Some(expectation);
                    }
                }
                Some(current) if current.ty == expectation.ty => {}
                Some(current) if !current.is_of_value() || !expectation.is_of_value() => return None,
                Some(current) if self.accepts(expectation.ty, current.ty) => selected = Some(expectation),
                Some(current) if self.accepts(current.ty, expectation.ty) => {}
                Some(_) => return None,
            }
        }

        selected
    }

    pub(super) fn unique_expectation(&mut self, id: InferenceTypeId) -> Option<ExpectedType> {
        self.unique_matching_expectation(id, |_| true)
    }

    pub(super) fn result(&mut self, id: InferenceTypeId) -> Option<ExpressionTypeResult> {
        let root = self.find(id);
        let index = root.to_index()?;
        let node = self.nodes.get(index)?;
        let ty = node.evidence?.ty;

        let status = if node.is_recovered || ty == self.error_type {
            ExpressionTypeStatus::Recovered
        } else {
            ExpressionTypeStatus::Valid
        };

        Some(ExpressionTypeResult::new(ty, status))
    }

    pub(super) fn is_recovered(&mut self, id: InferenceTypeId) -> bool {
        let root = self.find(id);

        let Some(index) = root.to_index() else {
            return true;
        };

        self.nodes.get(index).is_none_or(|node| node.is_recovered)
    }

    pub(super) const fn revision(&self) -> u64 {
        self.revision
    }

    pub(super) fn mark_recovered(&mut self, id: InferenceTypeId) {
        let root = self.find(id);

        let Some(index) = root.to_index() else {
            return;
        };

        if !self.nodes[index].is_recovered {
            self.nodes[index].is_recovered = true;
            self.revision = self.revision.saturating_add(1);
        }
    }

    /// Reports that a value does not have the type of the place that it goes to.
    pub(super) fn add_place_conflict(&mut self, value: SourcedType, expected: TypeId) {
        self.place_conflicts.insert(PlaceConflict { value, expected });
    }

    /// Reports that two values do not have the one type that they need.
    pub(super) fn add_value_conflict(&mut self, left: SourcedType, right: SourcedType) {
        self.value_conflicts.insert((ValueConflict::new(left, right), None));
    }

    /// Reports each value whose type is not the expected one. `contained_type` returns the type `T` that `T?` contains.
    ///
    /// The types of two values are only compared with `compares_values`, because a place can still expect a type that
    /// both of them can become.
    pub(super) fn check_expectations(
        &mut self,
        expressions: &[(BoundExpressionId, InferenceTypeId)],
        compares_values: bool,
        contained_type: impl Fn(TypeId) -> Option<TypeId>,
    ) {
        let mut checked = vec![false; self.nodes.len()];

        for &(_, id) in expressions {
            let root = self.find(id);

            let Some(index) = root.to_index() else {
                continue;
            };

            if checked[index] {
                continue;
            }

            checked[index] = true;

            let Some(actual) = self.nodes[index].evidence else {
                continue;
            };

            if self.nodes[index].is_recovered || actual.ty == self.error_type {
                self.nodes[index].is_recovered = true;
                continue;
            }

            let expectations = std::mem::take(&mut self.nodes[index].expectations);

            // A value that fits its place doesn't need the type of another value, which the place checks as well.
            let ignores_values = !compares_values
                || expectations.iter().any(|expectation| {
                    expectation.origin == ExpectationOrigin::Place && self.accepts(expectation.ty, actual.ty)
                });

            for expectation in &expectations {
                if ignores_values && expectation.is_of_value()
                    || self.compatibility(expectation.ty, actual.ty) != TypeCompatibility::Incompatible
                {
                    continue;
                }

                match expectation.origin {
                    ExpectationOrigin::Place => self.add_place_conflict(actual, expectation.ty),
                    // A value of type `T?` next to a value of type `T` makes the common type nullable.
                    ExpectationOrigin::Value(_) if contained_type(actual.ty) == Some(expectation.ty) => continue,
                    ExpectationOrigin::Value(site) => {
                        self.add_value_conflict(SourcedType { site, ty: expectation.ty }, actual);
                    }
                    ExpectationOrigin::Enclosing => continue,
                }

                self.mark_recovered(root);
            }

            self.nodes[index].expectations = expectations;
        }
    }

    pub(super) fn finish(
        mut self,
        expressions: &[(BoundExpressionId, InferenceTypeId)],
        contained_type: impl Fn(TypeId) -> Option<TypeId>,
    ) -> (
        Vec<(BoundExpressionId, ExpressionTypeResult)>,
        TypeConflicts,
        Vec<BoundExpressionId>,
    ) {
        self.check_expectations(expressions, true, contained_type);

        let conflicts = self.reported_conflicts();

        let mut unresolved = Vec::new();
        let mut unresolved_roots = vec![false; self.nodes.len()];

        for &(expression, id) in expressions {
            let root = self.find(id);

            let Some(index) = root.to_index() else {
                continue;
            };

            let Some(node) = self.nodes.get(index) else {
                continue;
            };

            if node.evidence.is_none() && !node.is_recovered && !unresolved_roots[index] {
                unresolved_roots[index] = true;
                unresolved.push(expression);
            }
        }

        let results = expressions
            .iter()
            .map(|&(expression, id)| {
                let root = self.find(id);
                let index = root.to_index();
                let node = index.and_then(|index| self.nodes.get(index));

                let ty = node
                    .and_then(|node| node.evidence)
                    .map_or(self.error_type, |evidence| evidence.ty);

                let recovered = node.is_none_or(|node| node.is_recovered || node.evidence.is_none());

                let status = if recovered {
                    ExpressionTypeStatus::Recovered
                } else {
                    ExpressionTypeStatus::Valid
                };

                (expression, ExpressionTypeResult::new(ty, status))
            })
            .collect();

        (results, conflicts, unresolved)
    }

    /// Selects the mismatches to report. When a place decides which type the values need, each value that differs from it
    /// is a mismatch with that place. A value that one error names is not part of another.
    fn reported_conflicts(&mut self) -> TypeConflicts {
        let mut remaining = Vec::new();

        for (conflict, variable) in std::mem::take(&mut self.value_conflicts) {
            let expected = variable
                .and_then(|variable| self.unique_expectation(variable))
                .filter(|expected| expected.origin == ExpectationOrigin::Place);

            let mut is_explained = false;

            for value in [conflict.first, conflict.second] {
                if let Some(expected) = expected
                    && self.compatibility(expected.ty, value.ty) == TypeCompatibility::Incompatible
                {
                    self.add_place_conflict(value, expected.ty);

                    is_explained = true;
                }
            }

            if !is_explained {
                remaining.push(conflict);
            }
        }

        let mut named = self
            .place_conflicts
            .iter()
            .map(|conflict| conflict.value.site)
            .collect::<BTreeSet<_>>();

        remaining.retain(|conflict| {
            let sites = [conflict.first.site, conflict.second.site];
            let is_new = sites.iter().all(|site| !named.contains(site));

            named.extend(sites);

            is_new
        });

        TypeConflicts {
            places: std::mem::take(&mut self.place_conflicts).into_iter().collect(),
            values: remaining,
        }
    }

    fn find(&mut self, id: InferenceTypeId) -> InferenceTypeId {
        let Some(index) = id.to_index() else {
            return id;
        };

        let Some(node) = self.nodes.get(index) else {
            return id;
        };

        if node.parent == id {
            return id;
        }

        let root = self.find(node.parent);

        if let Some(node) = self.nodes.get_mut(index) {
            node.parent = root;
        }

        root
    }

    fn merge_evidence(
        &mut self,
        root: InferenceTypeId,
        current: SourcedType,
        incoming: SourcedType,
    ) -> (SourcedType, bool) {
        if current.ty == incoming.ty {
            return (current.min(incoming), false);
        }

        if incoming.ty == self.never_type {
            return (current, false);
        }

        if current.ty == self.never_type {
            return (incoming, false);
        }

        if current.ty != self.error_type && incoming.ty != self.error_type {
            self.value_conflicts.insert((ValueConflict::new(current, incoming), Some(root)));
        }

        (SourcedType { ty: self.error_type, ..current }, true)
    }

    /// Whether a value of type `actual` can go where `expected` is expected.
    pub(super) fn accepts(&self, expected: TypeId, actual: TypeId) -> bool {
        self.compatibility(expected, actual) != TypeCompatibility::Incompatible
    }

    fn compatibility(&self, expected: TypeId, actual: TypeId) -> TypeCompatibility {
        if expected == self.error_type || actual == self.error_type {
            TypeCompatibility::Recovered
        } else if expected == actual
            || actual == self.never_type
            || self.implicit_compatibilities.contains(&(expected, actual))
        {
            TypeCompatibility::Compatible
        } else {
            TypeCompatibility::Incompatible
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum TypeCompatibility {
    Compatible,
    Recovered,
    Incompatible,
}
