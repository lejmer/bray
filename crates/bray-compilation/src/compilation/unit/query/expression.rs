use std::collections::BTreeMap;

use bray_bound_tree::{
    AnyBoundNodeId, BoundExpression, BoundExpressionId, BoundStructuredExpressionKind, BoundUnit, BoundWalkControl,
    BoundWalkEvent, BoundWalkOutcome, CheckedExpressionSemantics, CheckedSemanticSelections, SelectedIterationSource,
    SelectedOperation, SemanticSelection, walk_bound_unit_view,
};
use bray_checker::{
    CheckerUnitView, DefaultExpressionSemanticChecker, ExpressionCheckInput, ExpressionSemanticChecker,
    PatternSubjectType, VariableOrder, VariableSource, VariableTypes,
};
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_symbols::{ConstantTermId, TypeId};

use super::super::reference::is_member_callable_value;
use super::super::support::unit_walk_failure;
use crate::compilation::Compilation;
use crate::compilation::binder::CompilationBindingContext;
use crate::compilation::checker::{CompilationCheckerContext, checker_result};
use crate::compilation::operation::{SemanticResolution, is_operation, selection_type_input, trait_view_borrows};
use crate::fact::{CancellationToken, FactQueryError, IterationSourceQueryKey};

/// Checks the types and the operations of one unit. Types and operations depend on each other, so a check is repeated
/// until it selects the same operations again. Each expression that gives variables their types gets its own checks
/// first, so that a chain of variables needs no repeated checks of the whole unit.
pub(in crate::compilation) struct ExpressionCheck<'check, 'context> {
    pub(in crate::compilation) compilation: &'check Compilation,
    pub(in crate::compilation) binding_context: &'check CompilationBindingContext<'context>,
    pub(in crate::compilation) request: CheckerUnitView<'check, CompilationCheckerContext<'context>>,
    pub(in crate::compilation) input: &'check ExpressionCheckInput,
    /// Whether the unit is a contract that a declaration query checks. Its loops, repeated arrays and references to
    /// declarations aren't selected there.
    pub(in crate::compilation) is_declared_contract: bool,
    pub(in crate::compilation) cancellation: &'check CancellationToken,
    /// How many expressions all checks went through together, which tells how the work grows with a unit.
    #[cfg(test)]
    pub(in crate::compilation) checked_expressions: std::cell::Cell<usize>,
}

/// What the checks of a unit have selected so far.
#[derive(Clone, Default, Eq, PartialEq)]
struct SelectedOperations {
    resolutions: BTreeMap<BoundExpressionId, SemanticResolution>,
    iteration_sources: BTreeMap<BoundExpressionId, SelectedIterationSource>,
    repeated_lengths: BTreeMap<BoundExpressionId, Option<ConstantTermId>>,
}

impl SelectedOperations {
    fn extend(&mut self, other: Self) {
        self.resolutions.extend(other.resolutions);
        self.iteration_sources.extend(other.iteration_sources);
        self.repeated_lengths.extend(other.repeated_lengths);
    }
}

/// The expressions of a unit, or of a part of it, that need more than a type.
#[derive(Default)]
struct ExpressionSites {
    all: Vec<BoundExpressionId>,
    operations: Vec<BoundExpressionId>,
    iterations: Vec<BoundExpressionId>,
    /// The repeated arrays and their counts.
    repetitions: Vec<(BoundExpressionId, BoundExpressionId)>,
}

impl ExpressionCheck<'_, '_> {
    /// Checks the whole unit.
    pub(in crate::compilation) fn run(&self) -> Result<DiagnosticResult<CheckedExpressionSemantics>, FactQueryError> {
        let mut variables = VariableOrder::new(self.request);
        let mut known = SelectedOperations::default();

        while let Some(source) = variables.next_source() {
            let part = self.request.with_part(source.expression());

            let (result, mut selected) = self.settle(part, variables.types(), &known)?;

            let semantics = result.into_parts().0;

            selected.extend(self.source_operations(&source, &semantics)?);

            let patterns = DefaultExpressionSemanticChecker
                .check_variables(
                    self.request,
                    self.input,
                    semantics.types(),
                    &source,
                    selected.pattern_subjects(self.request.unit()),
                )
                .map_err(FactQueryError::from)?;

            variables.add_types(&patterns);

            if source.is_self_contained() {
                known.extend(selected);
            }
        }

        Ok(self.settle(self.request, variables.types(), &known)?.0)
    }

    /// Selects the operations that turn the value of a source into what its patterns get.
    fn source_operations(
        &self,
        source: &VariableSource,
        semantics: &CheckedExpressionSemantics,
    ) -> Result<SelectedOperations, FactQueryError> {
        let (iterations, operations) = source
            .patterns()
            .iter()
            .filter_map(|source| source.selected_by())
            .partition::<Vec<_>, _>(|expression| {
                self.request
                    .view()
                    .expression(*expression)
                    .is_some_and(|expression| expression.iteration_source().is_some())
            });

        Ok(SelectedOperations {
            resolutions: self.resolutions(operations, semantics, &BTreeMap::new())?.0,
            iteration_sources: self.iteration_sources(&iterations, semantics)?.0,
            repeated_lengths: BTreeMap::new(),
        })
    }

    /// Checks a unit or a part of it until the selected operations stay the same.
    fn settle(
        &self,
        request: CheckerUnitView<'_, CompilationCheckerContext<'_>>,
        variables: &VariableTypes,
        known: &SelectedOperations,
    ) -> Result<(DiagnosticResult<CheckedExpressionSemantics>, SelectedOperations), FactQueryError> {
        let sites = self.sites(request)?;
        let mut selected = sites.select(known);

        // Resolve contextual element types before concrete extents make provisional literal defaults look like fixed
        // argument types.
        let settled_lengths = selected.repeated_lengths.clone();

        let mut applies_lengths =
            sites.repetitions.is_empty() || sites.operations.is_empty() && sites.iterations.is_empty();

        loop {
            self.cancellation.check()?;

            let input = selection_type_input(selected.resolutions.values())
                .with_own_types(self.member_function_types(&selected)?)
                .with_iteration_sources(selected.iteration_sources.values().cloned())
                .with_repeated_array_lengths(
                    selected
                        .repeated_lengths
                        .iter()
                        .map(|(expression, length)| (*expression, *length))
                        .filter(|(expression, _)| applies_lengths || settled_lengths.contains_key(expression)),
                );

            let (semantics, diagnostics) = self.check(request, variables, &input)?.into_parts();

            let operations = sites.operations.iter().copied().chain(trait_view_borrows(
                self.binding_context,
                request.unit(),
                semantics.types(),
            ));

            let (resolutions, operation_diagnostics) =
                self.resolutions(operations, &semantics, &selected.resolutions)?;

            let (iteration_sources, iteration_diagnostics) = self.iteration_sources(&sites.iterations, &semantics)?;

            let (repeated_lengths, count_diagnostics) = if sites.repetitions.is_empty() {
                Default::default()
            } else {
                self.compilation
                    .repeated_array_lengths(request, &sites.repetitions, &semantics, self.cancellation)?
            };

            let next = SelectedOperations { resolutions, iteration_sources, repeated_lengths };

            let is_context_complete =
                next.resolutions == selected.resolutions && next.iteration_sources == selected.iteration_sources;

            if applies_lengths && next == selected {
                let mut view_diagnostics = DiagnosticBag::new();

                let views = self.compilation.select_box_views(
                    self.binding_context,
                    request.unit(),
                    semantics.types(),
                    self.cancellation,
                    &mut view_diagnostics,
                )?;

                let semantics = semantics.with_box_views(request.unit(), views);

                let diagnostics = DiagnosticBag::merged_all([
                    &diagnostics,
                    &iteration_diagnostics,
                    &operation_diagnostics,
                    &count_diagnostics,
                    &view_diagnostics,
                ]);

                return Ok((DiagnosticResult::new(semantics, diagnostics), selected));
            }

            applies_lengths |= is_context_complete;
            selected = next;
        }
    }

    /// Returns the declared type of each function that a selected member path names as a value.
    fn member_function_types(
        &self,
        selected: &SelectedOperations,
    ) -> Result<Vec<(BoundExpressionId, TypeId)>, FactQueryError> {
        let mut types = Vec::new();

        for (path, resolution) in &selected.resolutions {
            let Some(SemanticSelection::Operation(SelectedOperation::Member(target))) = resolution.selection() else {
                continue;
            };

            if target.callable_instance().is_none() || self.request.view().is_callee(*path) {
                continue;
            }

            let ty = self.compilation.member_function_type(
                self.request,
                self.binding_context,
                *path,
                target,
                self.cancellation,
            )?;

            types.extend(ty.map(|ty| (*path, ty)));
        }

        Ok(types)
    }

    fn check(
        &self,
        request: CheckerUnitView<'_, CompilationCheckerContext<'_>>,
        variables: &VariableTypes,
        input: &bray_checker::ExpressionTypeInput,
    ) -> Result<DiagnosticResult<CheckedExpressionSemantics>, FactQueryError> {
        let checked = checker_result(
            DefaultExpressionSemanticChecker.check_expression_semantics(request, self.input, variables, input),
        )?;

        let ((types, selections, literals), diagnostics) = checked.into_parts();

        #[cfg(test)]
        self.checked_expressions
            .set(self.checked_expressions.get() + types.entries().len());

        if self.is_declared_contract {
            return Ok(DiagnosticResult::new(
                CheckedExpressionSemantics::new(types, selections, literals),
                diagnostics,
            ));
        }

        let (references, reference_diagnostics) = self.compilation.named_reference_selections(
            request,
            self.binding_context,
            &types,
            &selections,
            self.cancellation,
        )?;

        let selections = CheckedSemanticSelections::try_new(
            request.unit(),
            &types,
            selections
                .entries()
                .iter()
                .filter(|entry| !is_member_callable_value(request.unit(), entry))
                .cloned()
                .chain(references),
        )
        .unwrap_or_else(|error| panic!("references to declarations must fit the other selections: {error:?}"));

        Ok(DiagnosticResult::new(
            CheckedExpressionSemantics::new(types, selections, literals),
            diagnostics.merged(&reference_diagnostics),
        ))
    }

    fn resolutions(
        &self,
        operations: impl IntoIterator<Item = BoundExpressionId>,
        semantics: &CheckedExpressionSemantics,
        existing: &BTreeMap<BoundExpressionId, SemanticResolution>,
    ) -> Result<(BTreeMap<BoundExpressionId, SemanticResolution>, DiagnosticBag), FactQueryError> {
        self.compilation.semantic_selection_inputs(
            self.binding_context,
            self.request.unit(),
            semantics,
            operations,
            existing,
            self.cancellation,
        )
    }

    fn iteration_sources(
        &self,
        iterations: &[BoundExpressionId],
        semantics: &CheckedExpressionSemantics,
    ) -> Result<(BTreeMap<BoundExpressionId, SelectedIterationSource>, DiagnosticBag), FactQueryError> {
        let unit = self.request.unit();
        let mut sources = BTreeMap::new();
        let mut diagnostics = DiagnosticBag::new();

        for expression in iterations {
            let (selection, selection_diagnostics) = self
                .compilation
                .select_iteration_source(
                    &IterationSourceQueryKey::new(unit.key().clone(), *expression),
                    unit,
                    semantics,
                    self.cancellation,
                )?
                .into_parts();

            diagnostics.extend(selection_diagnostics);

            if let Some(selection) = selection {
                sources.insert(*expression, selection);
            }
        }

        Ok((sources, diagnostics))
    }

    fn sites(
        &self,
        request: CheckerUnitView<'_, CompilationCheckerContext<'_>>,
    ) -> Result<ExpressionSites, FactQueryError> {
        let unit = request.unit();
        let mut sites = ExpressionSites::default();

        let outcome = walk_bound_unit_view(unit.view(), request.outermost_node(), |event| {
            let BoundWalkEvent::Enter(AnyBoundNodeId::Expression(id)) = event else {
                return BoundWalkControl::Continue;
            };

            let expression = unit.view().expression(id).expect("a visited expression is committed");

            sites.all.push(id);

            if is_operation(self.binding_context, unit, id, expression) {
                sites.operations.push(id);
            }

            if self.is_declared_contract {
                return BoundWalkControl::Continue;
            }

            if expression.iteration_source().is_some() {
                sites.iterations.push(id);
            }

            if let BoundExpression::Structured(array) = expression
                && array.kind() == BoundStructuredExpressionKind::RepeatedArray
                && let [_, count] = array.operands()
            {
                sites.repetitions.push((id, *count));
            }

            BoundWalkControl::Continue
        });

        if outcome != BoundWalkOutcome::Completed {
            return Err(unit_walk_failure(unit.key(), outcome));
        }

        Ok(sites)
    }
}

impl ExpressionSites {
    /// Takes what is already selected for these expressions.
    fn select(&self, known: &SelectedOperations) -> SelectedOperations {
        SelectedOperations {
            resolutions: entries_of(&self.all, &known.resolutions),
            iteration_sources: entries_of(&self.all, &known.iteration_sources),
            repeated_lengths: entries_of(&self.all, &known.repeated_lengths),
        }
    }
}

fn entries_of<T: Clone>(
    expressions: &[BoundExpressionId],
    known: &BTreeMap<BoundExpressionId, T>,
) -> BTreeMap<BoundExpressionId, T> {
    // Selections share their parts.
    expressions
        .iter()
        .filter_map(|expression| Some((*expression, known.get(expression)?.clone())))
        .collect()
}

impl SelectedOperations {
    /// Returns the types of what the selected operations give to patterns.
    fn pattern_subjects(&self, unit: &BoundUnit) -> Vec<PatternSubjectType> {
        let scoped_uses = self.resolutions.values().filter_map(SemanticResolution::selection);

        selected_pattern_subjects(unit, scoped_uses)
            .chain(
                self.iteration_sources
                    .values()
                    .filter_map(|source| iterated_pattern_subject(unit, source)),
            )
            .collect()
    }
}

/// Returns the types of what loops, generators and scoped uses give to their patterns.
pub(super) fn selected_pattern_subjects<'view>(
    unit: &'view BoundUnit,
    selections: impl Iterator<Item = &'view SemanticSelection> + 'view,
) -> impl Iterator<Item = PatternSubjectType> + 'view {
    selections.flat_map(|selection| match selection {
        SemanticSelection::Iteration(source) => iterated_pattern_subject(unit, source).into_iter().collect(),
        SemanticSelection::ScopedUse(scoped) => {
            let Some(BoundExpression::Structured(expression)) = unit.view().expression(scoped.expression()) else {
                unreachable!("selected scoped use retains its actual with occurrence");
            };

            expression
                .patterns()
                .iter()
                .map(|pattern| PatternSubjectType::new(*pattern, scoped.capability_type(), false))
                .collect::<Vec<_>>()
        }
        _ => Vec::new(),
    })
}

fn iterated_pattern_subject(unit: &BoundUnit, source: &SelectedIterationSource) -> Option<PatternSubjectType> {
    let pattern = match unit.view().expression(source.expression())? {
        BoundExpression::For(iteration) => iteration.pattern(),
        BoundExpression::Generator(iteration) => iteration.pattern(),
        _ => return None,
    };

    Some(PatternSubjectType::new(pattern, source.element_type(), false))
}
