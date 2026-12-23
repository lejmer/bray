use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::{
    AnyBoundNodeId, BoundBlockId, BoundExpression, BoundExpressionId, BoundReferenceTarget,
    BoundStructuredExpressionKind, BoundWalkControl, BoundWalkEvent, BoundWalkOutcome, CheckedExpressionTypes,
    ExpressionTypeEntry, ExpressionTypeResult, ExpressionTypeStatus, SelectedOperation, SemanticSelection,
    walk_bound_unit_view,
};
use bray_symbols::{TypeData, TypeId};

use crate::constant::parse_byte_string;
use crate::representation::representation_type;
use crate::{CheckerRequestContext, CheckerUnitView};

use super::array::array_length;
use super::box_view::box_views;
use super::constraints::{
    add_expectations, add_intrinsic_constraints, add_relationship_constraints, add_semantic_context_constraints,
    contained_type, is_callable_name,
};
use super::dependencies::ExpressionTypeDependencies;
use super::inference::{InferenceTypeId, SourcedType, TypeConflicts, TypeInferenceContext};
use super::literal::{adapt_contextual_literals, apply_defaults, takes_default};
use super::open_call::innermost_open_call_contents;
use super::propagation::propagate_dynamic_constraints;
use super::region::{ExpressionTypeRegions, initialize_expression_type_regions};
use super::values::given_values;
use super::{ExpressionTypeEvidence, ExpressionTypeExpectation, ExpressionTypeInput};

pub(crate) enum SessionProgress<T> {
    Complete(T),
    Cancelled,
}

impl<T> SessionProgress<T> {
    pub(crate) const fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled)
    }

    pub(crate) fn into_value(self) -> Option<T> {
        match self {
            Self::Complete(value) => Some(value),
            Self::Cancelled => None,
        }
    }
}

pub(super) struct FinishedExpressionTypes {
    pub(super) results: Vec<(BoundExpressionId, ExpressionTypeResult)>,
    /// The expressions whose box becomes a box of a trait view in its place, each with the type of that view.
    pub(super) box_views: Vec<(BoundExpressionId, TypeId)>,
    pub(super) conflicts: TypeConflicts,
    pub(super) unresolved: Vec<BoundExpressionId>,
    pub(super) callable_result_type: Option<TypeId>,
    /// Each `none` with the type of its place, which has no `?`.
    pub(super) absences: Vec<(BoundExpressionId, TypeId)>,
    /// The types that lambdas have by themselves, which can differ from their results.
    pub(super) lambda_types: BTreeMap<BoundExpressionId, TypeId>,
}

/// Mutable checker-local state shared with operation selection before publication.
pub(crate) struct ExpressionTypeSession<'view, C>
where
    C: CheckerRequestContext + ?Sized,
{
    request: CheckerUnitView<'view, C>,
    expressions: Vec<BoundExpressionId>,
    variables: BTreeMap<BoundExpressionId, InferenceTypeId>,
    block_variables: BTreeMap<BoundBlockId, InferenceTypeId>,
    regions: ExpressionTypeRegions,
    types: ExpressionTypeDependencies,
    inference: TypeInferenceContext,
    callable_result_type: Option<TypeId>,
}

impl<'view, C> ExpressionTypeSession<'view, C>
where
    C: CheckerRequestContext + ?Sized,
{
    pub(crate) fn begin(
        request: CheckerUnitView<'view, C>,
        selections: &[bray_bound_tree::SemanticSelectionEntry],
    ) -> SessionProgress<Self> {
        if request.is_cancelled() {
            return SessionProgress::Cancelled;
        }

        let Some(nodes) = collect_nodes(request) else {
            return SessionProgress::Cancelled;
        };

        let types = ExpressionTypeDependencies::new(request, selections);
        let mut inference = TypeInferenceContext::new(types.error, types.never);
        let mut variables = BTreeMap::new();
        let mut block_variables = BTreeMap::new();

        initialize_expression_variables(request, &nodes.expressions, &types, &mut variables, &mut inference);

        for entry in selections {
            if let Some(variable) = variables.get(&entry.expression())
                && matches!(
                    entry.selection(),
                    SemanticSelection::Operation(SelectedOperation::Member(target)) if target.is_callable_declaration()
                )
            {
                inference.mark_function_name(*variable);
            }
        }

        initialize_non_value_expressions(&nodes.non_value_expressions, &variables, types.error, &mut inference);

        if request.is_cancelled() {
            return SessionProgress::Cancelled;
        }

        initialize_block_variables(request, &nodes.blocks, &mut block_variables, &mut inference);

        let block_owners = crate::unit::expression_block_owners(request, nodes.expressions.iter().copied());

        if request.is_cancelled() {
            return SessionProgress::Cancelled;
        }

        let regions = initialize_expression_type_regions(
            request,
            &nodes.expressions,
            &nodes.blocks,
            &variables,
            &block_variables,
            block_owners,
            &mut inference,
        );

        if !add_relationship_constraints(
            request,
            &nodes.expressions,
            &variables,
            &block_variables,
            &regions,
            &types,
            &mut inference,
        ) {
            return SessionProgress::Cancelled;
        }

        add_semantic_context_constraints(request, &variables, types.boolean, &mut inference);

        SessionProgress::Complete(Self {
            request,
            expressions: nodes.expressions,
            variables,
            block_variables,
            regions,
            types,
            inference,
            callable_result_type: None,
        })
    }

    pub(crate) fn apply_input(&mut self, input: &ExpressionTypeInput) {
        self.apply_input_replacing_evidence(input, &BTreeSet::new())
    }

    pub(crate) fn apply_input_replacing_evidence(
        &mut self,
        input: &ExpressionTypeInput,
        replacements: &BTreeSet<BoundExpressionId>,
    ) {
        for &(expression, policy) in input.box_storage_policies() {
            assert!(
                matches!(self.request.view().expression(expression), Some(BoundExpression::BoxConstruction(construction)) if construction.policy().is_some()),
                "box policy input must describe an explicit box policy at {expression:?}"
            );

            let previous = self.types.box_storage_policies.insert(expression, policy);

            assert!(
                previous.is_none_or(|previous| previous == policy),
                "box policy for {expression:?} must not change during type inference"
            );
        }

        for &(expression, ty) in input.own_types() {
            self.inference.set_own_type(expression, ty);
        }

        self.types
            .repeated_array_lengths
            .extend(input.repeated_array_lengths().iter().copied());

        let mut applied_replacements = BTreeSet::new();

        for evidence in input.evidence() {
            if replacements.contains(&evidence.expression()) && applied_replacements.insert(evidence.expression()) {
                self.replace_evidence(evidence.expression(), evidence.ty());
            } else {
                self.apply_evidence(*evidence);
            }
        }

        for expectation in input.expectations() {
            self.add_expectation(expectation.expression(), expectation.ty());
        }

        if let Some(result_type) = input.callable_result_type() {
            self.add_return_expectations(result_type);
            self.callable_result_type = Some(result_type);
        }
    }

    pub(crate) fn add_evidence(&mut self, expression: BoundExpressionId, ty: TypeId) {
        let Some(variable) = self.variables.get(&expression).copied() else {
            panic!("expression {:?} must have a committed node and inference input", expression);
        };

        self.inference.add_evidence(variable, ty, expression);
    }

    fn replace_evidence(&mut self, expression: BoundExpressionId, ty: TypeId) {
        let Some(variable) = self.variables.get(&expression).copied() else {
            panic!("expression {:?} must have a committed node and inference input", expression);
        };

        self.inference.replace_evidence(variable, ty, expression);
    }

    fn apply_evidence(&mut self, evidence: ExpressionTypeEvidence) {
        if self
            .expression_type(evidence.expression())
            .is_some_and(|current| current.ty() == evidence.ty() && !current.is_recovered())
        {
            return;
        }

        self.add_evidence(evidence.expression(), evidence.ty())
    }

    pub(crate) fn add_expectation(&mut self, expression: BoundExpressionId, ty: TypeId) {
        if let Some(()) = add_expectations(
            self.request,
            [ExpressionTypeExpectation::new(expression, ty)],
            &self.variables,
            &mut self.inference,
        ) {}
    }

    pub(crate) fn expression_type(&mut self, expression: BoundExpressionId) -> Option<ExpressionTypeResult> {
        let variable = self.variables.get(&expression).copied()?;

        self.inference.result(variable)
    }

    pub(crate) fn unique_matching_expectation(
        &mut self,
        expression: BoundExpressionId,
        is_match: impl FnMut(TypeId) -> bool,
    ) -> Option<TypeId> {
        let variable = self.variables.get(&expression).copied()?;

        self.inference
            .unique_matching_expectation(variable, is_match)
            .map(|expected| expected.ty)
    }

    pub(crate) fn preview(&mut self) -> CheckedExpressionTypes {
        let views = box_views(self.request, &self.variables, &mut self.inference);

        let entries = self.expressions.iter().map(|expression| {
            let result = self
                .variables
                .get(expression)
                .copied()
                .and_then(|variable| self.inference.result(variable))
                .or_else(|| {
                    let own = self.inference.shown_own_type(*expression)?;

                    Some(ExpressionTypeResult::new(own, ExpressionTypeStatus::Valid))
                })
                .unwrap_or_else(|| ExpressionTypeResult::new(self.types.error, ExpressionTypeStatus::Recovered));

            let result = views
                .get(expression)
                .map_or(result, |(viewed, _)| ExpressionTypeResult::new(*viewed, result.status()));

            ExpressionTypeEntry::new(*expression, result)
        });

        let types = CheckedExpressionTypes::new(self.request.view().unit(), self.request.view().kind(), entries)
            .with_box_views(views.iter().map(|(expression, (_, view))| (*expression, *view)));

        match self.callable_result_type {
            Some(ty) => types.with_callable_result_type(ty),
            None => types,
        }
    }

    pub(crate) const fn revision(&self) -> u64 {
        self.inference.revision()
    }

    /// Whether an expression that has no type by now never gets one.
    pub(crate) const fn is_final(&self) -> bool {
        self.inference.is_final()
    }

    pub(crate) fn expressions(&self) -> &[BoundExpressionId] {
        &self.expressions
    }

    pub(crate) fn propagate(&mut self) -> SessionProgress<()> {
        loop {
            if self.request.is_cancelled() {
                return SessionProgress::Cancelled;
            }

            let Some(propagated) = propagate_dynamic_constraints(
                self.request,
                &self.expressions,
                &self.variables,
                &self.block_variables,
                &self.regions,
                &self.types,
                &mut self.inference,
            ) else {
                return SessionProgress::Cancelled;
            };

            let Some(adapted) =
                adapt_contextual_literals(self.request, &self.expressions, &self.variables, &mut self.inference)
            else {
                return SessionProgress::Cancelled;
            };

            if propagated || adapted {
                continue;
            }

            return SessionProgress::Complete(());
        }
    }

    /// Gives the next expressions that nothing expects a type for their default types.
    ///
    /// The caller propagates the new types and asks again until the revision stays the same.
    pub(crate) fn apply_next_defaults(&mut self) -> SessionProgress<()> {
        // A call can choose its candidate and its generic arguments from what its arguments are by themselves. It then
        // gives them their types, which can differ from their own, and can give a literal its type.
        if self.inference.show_own_types() || self.apply_own_lambda_types() {
            return SessionProgress::Complete(());
        }

        let mut open_calls = BTreeSet::new();
        let mut defaults = BTreeSet::new();

        for &expression in &self.expressions {
            if takes_default(self.request, expression, &self.variables, &mut self.inference) {
                defaults.insert(expression);
            } else if matches!(self.request.view().expression(expression), Some(BoundExpression::Call(_)))
                && let Some(variable) = self.variables.get(&expression)
                && self.inference.evidence(*variable).is_none()
            {
                open_calls.insert(expression);
            }
        }

        if defaults.is_empty() {
            if open_calls.is_empty() || !self.inference.make_final() {
                self.apply_own_argument_types();
            }

            return SessionProgress::Complete(());
        }

        let call_contents = if open_calls.is_empty() {
            Vec::new()
        } else {
            let root = self.request.outermost_node();

            let Some(contents) = innermost_open_call_contents(self.request, root, &open_calls, &defaults) else {
                return SessionProgress::Cancelled;
            };

            contents
        };

        let expressions = if call_contents.is_empty() {
            &self.expressions
        } else {
            &call_contents
        };

        match apply_defaults(self.request, expressions, &self.variables, &self.types, &mut self.inference) {
            Some(_) => SessionProgress::Complete(()),
            None => SessionProgress::Cancelled,
        }
    }

    fn apply_own_lambda_types(&mut self) -> bool {
        let request = self.request;

        self.apply_own_types(|expression| !is_callable_name(request, expression))
    }

    /// Gives each function name among the arguments of calls its own type when no parameter gave it one, so that an error
    /// is about the call. Elsewhere a function name needs an expected type.
    fn apply_own_argument_types(&mut self) {
        let arguments = self
            .expressions
            .iter()
            .filter_map(|expression| match self.request.view().expression(*expression) {
                Some(BoundExpression::Call(call)) => Some(call.arguments()),
                _ => None,
            })
            .flatten()
            .flat_map(|argument| given_values(self.request.view(), argument.expression()))
            .collect::<BTreeSet<_>>();

        self.apply_own_types(|expression| arguments.contains(&expression));
    }

    /// Gives each selected expression that still has no type its own type, and returns whether there was one.
    fn apply_own_types(&mut self, is_selected: impl Fn(BoundExpressionId) -> bool) -> bool {
        let before = self.inference.revision();

        for (expression, variable) in &self.variables {
            if let Some(own) = self.inference.own_type(*expression)
                && self.inference.evidence(*variable).is_none()
                && is_selected(*expression)
            {
                self.inference.add_evidence(*variable, own, *expression);
            }
        }

        self.inference.revision() != before
    }

    /// Ends the inference with a type or an error for each expression.
    pub(super) fn finish(mut self) -> SessionProgress<FinishedExpressionTypes> {
        let absences = self.reject_absences();

        // The error of a `none` explains why the expressions around it have no type.
        if self.propagate().is_cancelled() {
            return SessionProgress::Cancelled;
        }

        let ordered_variables = self
            .expressions
            .iter()
            .filter_map(|expression| self.variables.get(expression).copied().map(|variable| (*expression, variable)))
            .collect::<Vec<_>>();

        // The check of a reference to a function compares the contract of the function.
        let mut lambda_types = self.inference.take_own_types();

        lambda_types.retain(|expression, _| !is_callable_name(self.request, *expression));

        let views = box_views(self.request, &self.variables, &mut self.inference);

        let (mut results, conflicts, unresolved) =
            self.inference.finish(&ordered_variables, |ty| contained_type(self.request, ty));

        for (expression, result) in &mut results {
            if let Some((viewed, _)) = views.get(expression) {
                *result = ExpressionTypeResult::new(*viewed, result.status());
            }
        }

        SessionProgress::Complete(FinishedExpressionTypes {
            results,
            box_views: views.into_iter().map(|(expression, (_, view))| (expression, view)).collect(),
            conflicts,
            unresolved,
            absences,
            callable_result_type: self.callable_result_type,
            lambda_types,
        })
    }

    /// Gives each `none` whose place has a type without `?` the error type, and returns it with the type of the place.
    fn reject_absences(&mut self) -> Vec<(BoundExpressionId, TypeId)> {
        let mut absences = Vec::new();

        for &expression in &self.expressions {
            let is_absence = matches!(
                self.request.view().expression(expression),
                Some(BoundExpression::Structured(structured))
                    if structured.kind() == BoundStructuredExpressionKind::Absence
            );

            if !is_absence {
                continue;
            }

            let Some(variable) = self.variables.get(&expression).copied() else {
                continue;
            };

            if self.inference.evidence(variable).is_some() {
                continue;
            }

            let Some(expected) = self.inference.unique_expectation(variable) else {
                continue;
            };

            // A type with an error was reported where it is written.
            if expected.ty != self.types.error {
                absences.push((expression, expected.ty));
            }

            self.inference.add_evidence(variable, self.types.error, expression);
        }

        absences
    }

    fn add_return_expectations(&mut self, result_type: TypeId) {
        for index in 0..self.expressions.len() {
            if self.request.is_cancelled() {
                return;
            }

            let expression = self.expressions[index];

            let Some(bray_bound_tree::BoundExpression::ControlTransfer(transfer)) =
                self.request.view().expression(expression)
            else {
                continue;
            };

            if transfer.kind() != bray_bound_tree::BoundControlTransferKind::Return {
                continue;
            }

            match transfer.operand() {
                Some(operand) => self.add_expectation(operand, result_type),
                None if result_type != self.types.unit => {
                    let Some(variable) = self.variables.get(&expression).copied() else {
                        continue;
                    };

                    let unit = SourcedType { site: expression.into(), ty: self.types.unit };

                    self.inference.add_place_conflict(unit, result_type);

                    self.inference.mark_recovered(variable);
                }
                None => {}
            }
        }
    }
}

struct CollectedNodes {
    expressions: Vec<BoundExpressionId>,
    non_value_expressions: Vec<BoundExpressionId>,
    blocks: Vec<BoundBlockId>,
}

fn collect_nodes<C>(request: CheckerUnitView<'_, C>) -> Option<CollectedNodes>
where
    C: CheckerRequestContext + ?Sized,
{
    let mut expressions = BTreeSet::new();
    let mut non_value_expressions = BTreeSet::new();
    let mut blocks = BTreeSet::new();

    let outcome = walk_bound_unit_view(request.view(), request.outermost_node(), |event| {
        if request.is_cancelled() {
            return BoundWalkControl::Stop;
        }

        if let BoundWalkEvent::Enter(node) = event {
            match node {
                AnyBoundNodeId::Expression(id) => {
                    expressions.insert(id);

                    if let Some(bray_bound_tree::BoundExpression::StructConstruction(construction)) =
                        request.view().expression(id)
                        && let Some(head) = construction.head()
                    {
                        non_value_expressions.insert(head);
                    }
                }
                AnyBoundNodeId::Block(id) => {
                    blocks.insert(id);
                }
                AnyBoundNodeId::Pattern(_) | AnyBoundNodeId::CallableBody(_) => {}
            }
        }

        BoundWalkControl::Continue
    });

    match outcome {
        BoundWalkOutcome::Completed => {}
        BoundWalkOutcome::Stopped => return None,
        BoundWalkOutcome::MissingNode(node) => {
            panic!("bound node {:?} must belong to the committed tree and checked inputs", node);
        }
    }

    Some(CollectedNodes {
        expressions: expressions.into_iter().collect(),
        non_value_expressions: non_value_expressions.into_iter().collect(),
        blocks: blocks.into_iter().collect(),
    })
}

fn initialize_non_value_expressions(
    expressions: &[BoundExpressionId],
    variables: &BTreeMap<BoundExpressionId, InferenceTypeId>,
    error: TypeId,
    inference: &mut TypeInferenceContext,
) {
    for expression in expressions {
        let Some(variable) = variables.get(expression).copied() else {
            continue;
        };

        inference.add_evidence(variable, error, *expression);
        inference.mark_recovered(variable);
    }
}

fn initialize_expression_variables<C>(
    request: CheckerUnitView<'_, C>,
    expressions: &[BoundExpressionId],
    types: &ExpressionTypeDependencies,
    variables: &mut BTreeMap<BoundExpressionId, InferenceTypeId>,
    inference: &mut TypeInferenceContext,
) where
    C: CheckerRequestContext + ?Sized,
{
    for &expression in expressions {
        if request.is_cancelled() {
            return;
        }

        let Some(bound) = request.view().expression(expression) else {
            panic!("expression {:?} must have a committed node and inference input", expression);
        };

        let Some(variable) = inference.fresh(bound.is_recovered()) else {
            panic!(
                "One unit contains more expression variables than the checker can identify compactly. in initialize_expression_variables"
            );
        };

        variables.insert(expression, variable);

        if names_function(bound) {
            inference.mark_function_name(variable);
        }

        if let Some(ty) = intrinsic_expression_type(bound) {
            inference.add_evidence(variable, ty, expression);
        }

        add_intrinsic_constraints(bound, expression, variable, types, inference);

        if let BoundExpression::Literal(literal) = bound
            && literal.kind() == bray_bound_tree::BoundLiteralKind::ByteString
            && !bound.is_recovered()
        {
            let source = request.source(literal.origin().source_anchor());

            let spelling = source.text_for_range(literal.spelling_range()).unwrap_or_else(|| {
                panic!(
                    "byte literal {:?} has an invalid source range {:?}",
                    expression,
                    literal.spelling_range()
                )
            });

            let bytes = parse_byte_string(spelling)
                .unwrap_or_else(|error| panic!("lexed byte literal {:?} must decode: {error:?}", expression));

            let element = representation_type(request, bray_compiler_known::RepresentationRole::ScalarU8);

            let length = array_length(request, bytes.len());

            let ty = request
                .semantic_values()
                .intern_type(TypeData::Array { element, length }).unwrap_or_else(|error| panic!("The canonical semantic value store rejected a construction or lookup operation. in initialize_expression_variables: {error:?}"));

            inference.add_evidence(variable, ty, expression);
        }
    }
}

fn names_function(expression: &BoundExpression) -> bool {
    let BoundExpression::Name(name) = expression else {
        return false;
    };

    let BoundReferenceTarget::Surface(symbol) = name.target() else {
        return false;
    };

    bray_symbols::CallableDefinitionId::try_new(symbol).is_some()
        || matches!(symbol, bray_symbols::AnySymbolId::CallableOverload(_))
}

fn intrinsic_expression_type(expression: &BoundExpression) -> Option<TypeId> {
    match expression {
        // The declared types of the unit say what `Self` stands for in the type of a parameter.
        BoundExpression::Name(name)
            if matches!(
                name.target(),
                bray_bound_tree::BoundReferenceTarget::Entry(_)
                    | bray_bound_tree::BoundReferenceTarget::Surface(
                        bray_symbols::AnySymbolId::ReceiverParameter(_)
                            | bray_symbols::AnySymbolId::CallableParameter(_)
                            | bray_symbols::AnySymbolId::PredicateParameter(_)
                    )
            ) =>
        {
            None
        }
        _ => expression.ty(),
    }
}

fn initialize_block_variables<C>(
    request: CheckerUnitView<'_, C>,
    blocks: &[BoundBlockId],
    variables: &mut BTreeMap<BoundBlockId, InferenceTypeId>,
    inference: &mut TypeInferenceContext,
) where
    C: CheckerRequestContext + ?Sized,
{
    for &block in blocks {
        if request.is_cancelled() {
            return;
        }

        let Some(bound) = request.view().block(block) else {
            panic!(
                "bound node {:?} must belong to the committed tree and checked inputs",
                AnyBoundNodeId::from(block)
            );
        };

        let Some(variable) = inference.fresh(bound.is_recovered()) else {
            panic!(
                "One unit contains more expression variables than the checker can identify compactly. in initialize_block_variables"
            );
        };

        variables.insert(block, variable);
    }
}
