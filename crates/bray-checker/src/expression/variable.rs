use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::{
    AnyBoundNodeId, BoundControlTransferKind, BoundExpression, BoundExpressionId, BoundPatternId, BoundWalkControl,
    BoundWalkEvent, BoundWalkOutcome, CheckedPatterns, PatternBindingTypeEntry, PatternCheckEntry,
    walk_bound_unit_view,
};
use bray_symbols::LocalBindingSymbolId;

use super::pattern_reference::pattern_binding_reference;
use crate::pattern::pattern_sources;
use crate::{CheckerRequestContext, CheckerUnitView, PatternSource};

/// An expression that gives variables their types, such as the initializer of a `let`.
pub struct VariableSource {
    expression: BoundExpressionId,
    patterns: Vec<PatternSource>,
    is_self_contained: bool,
}

impl VariableSource {
    /// Returns the expression.
    pub const fn expression(&self) -> BoundExpressionId {
        self.expression
    }

    /// Returns the patterns that hold the variables.
    pub fn patterns(&self) -> &[PatternSource] {
        &self.patterns
    }

    /// Returns whether the rest of the unit can't change what the expression means. It can when a `yield` or a `break`
    /// inside gives a value to something outside.
    pub const fn is_self_contained(&self) -> bool {
        self.is_self_contained
    }
}

/// The types that the variables of a unit have so far.
#[derive(Default)]
pub struct VariableTypes {
    variables: BTreeMap<LocalBindingSymbolId, PatternBindingTypeEntry>,
    patterns: BTreeMap<BoundPatternId, PatternCheckEntry>,
}

impl VariableTypes {
    pub(super) fn variable(&self, variable: LocalBindingSymbolId) -> Option<PatternBindingTypeEntry> {
        self.variables.get(&variable).copied()
    }

    pub(super) fn pattern(&self, pattern: BoundPatternId) -> Option<PatternCheckEntry> {
        self.patterns.get(&pattern).copied()
    }
}

/// Gives the variables of a unit their types, one after another. Every expression comes after the ones that give types
/// to the variables that it uses, so it needs only one check.
pub struct VariableOrder {
    sources: Vec<Option<VariableSource>>,
    /// How many variables without a type each source still uses.
    missing: Vec<usize>,
    /// The sources that use each variable without a type.
    uses: BTreeMap<LocalBindingSymbolId, Vec<usize>>,
    ready: BTreeSet<usize>,
    types: VariableTypes,
}

impl VariableOrder {
    /// Collects the expressions of a unit that give variables their types.
    pub fn new<C>(request: CheckerUnitView<'_, C>) -> Self
    where
        C: CheckerRequestContext + ?Sized,
    {
        let mut patterns = BTreeMap::<_, Vec<_>>::new();

        for source in pattern_sources(request) {
            patterns.entry(source.value).or_default().push(source);
        }

        let mut order = Self {
            sources: Vec::with_capacity(patterns.len()),
            missing: Vec::with_capacity(patterns.len()),
            uses: BTreeMap::new(),
            ready: BTreeSet::new(),
            types: VariableTypes::default(),
        };

        for (index, (expression, patterns)) in patterns.into_iter().enumerate() {
            let (variables, is_self_contained) = inspect_expression(request, expression);

            order.missing.push(variables.len());

            order
                .sources
                .push(Some(VariableSource { expression, patterns, is_self_contained }));

            if variables.is_empty() {
                order.ready.insert(index);
            }

            for variable in variables {
                order.uses.entry(variable).or_default().push(index);
            }
        }

        order
    }

    /// Takes the next expression to check. An expression whose variables never get a type comes last.
    pub fn next_source(&mut self) -> Option<VariableSource> {
        if let Some(index) = self.ready.pop_first() {
            return self.sources[index].take();
        }

        self.sources.iter_mut().find_map(Option::take)
    }

    /// Adds the types that the patterns of one source give to their variables.
    pub fn add_types(&mut self, patterns: &CheckedPatterns) {
        self.types
            .patterns
            .extend(patterns.patterns().iter().map(|entry| (entry.pattern(), *entry)));

        for entry in patterns.binding_types() {
            self.types.variables.insert(entry.binding(), *entry);

            for index in self.uses.remove(&entry.binding()).unwrap_or_default() {
                self.missing[index] -= 1;

                if self.missing[index] == 0 && self.sources[index].is_some() {
                    self.ready.insert(index);
                }
            }
        }
    }

    /// Returns the types that the variables have so far.
    pub const fn types(&self) -> &VariableTypes {
        &self.types
    }
}

/// Returns the variables that an expression uses, and whether it is self-contained.
fn inspect_expression<C>(
    request: CheckerUnitView<'_, C>,
    expression: BoundExpressionId,
) -> (BTreeSet<LocalBindingSymbolId>, bool)
where
    C: CheckerRequestContext + ?Sized,
{
    let view = request.view();
    let mut variables = BTreeSet::new();
    let mut inner_targets = BTreeSet::new();
    let mut is_self_contained = true;

    let outcome = walk_bound_unit_view(view, expression, |event| {
        let BoundWalkEvent::Enter(node) = event else {
            return BoundWalkControl::Continue;
        };

        match node {
            AnyBoundNodeId::Block(block) => {
                let block = view.block(block).expect("a visited block is committed");

                inner_targets.insert(block.origin().source_anchor().syntax());
            }
            AnyBoundNodeId::Expression(id) => {
                variables.extend(pattern_binding_reference(request, id));

                match view.expression(id).expect("a visited expression is committed") {
                    BoundExpression::Generator(generator) => {
                        inner_targets.insert(generator.region());
                    }
                    BoundExpression::ControlTransfer(transfer)
                        if transfer.operand().is_some()
                            && matches!(
                                transfer.kind(),
                                BoundControlTransferKind::Yield | BoundControlTransferKind::Break
                            ) =>
                    {
                        is_self_contained &= transfer.target().is_some_and(|target| inner_targets.contains(&target));
                    }
                    bound => {
                        inner_targets.insert(bound.origin().source_anchor().syntax());
                    }
                }
            }
            AnyBoundNodeId::Pattern(_) | AnyBoundNodeId::CallableBody(_) => {}
        }

        BoundWalkControl::Continue
    });

    assert_eq!(
        outcome,
        BoundWalkOutcome::Completed,
        "the expression {expression:?} must be committed"
    );

    (variables, is_self_contained)
}
