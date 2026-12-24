use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundOperator, BoundStructuredExpressionKind, SelectedOperation,
    SemanticSelection,
};
use bray_compiler_known::{IntegerRepresentation, NumericRepresentationKind};
use bray_diagnostics::{Diagnostic, DiagnosticBag};
use bray_symbols::{
    ConstantTermData, ConstantTermId, ConstantValueId, ConstantValueKind, RealConstantBits, TargetSizedIntegerType,
    TypeData, TypeId,
};

use crate::constant::diagnostic::ConstantDiagnostic;
use crate::constant::integer::integer_to_usize;
use crate::constant::limits::EvaluationBudget;
use crate::constant::literal::{check_byte_string_literal, normalize_integer_literal, parse_literal};
use crate::diagnostic::{expression_category, expression_span};
use crate::representation::type_representation;
use crate::unit::assert_unit_inputs;

use super::support::TermFailure;

use crate::{
    CheckerOutcome, CheckerQueryError, CheckerRequestContext, CheckerUnitRoot, CheckerUnitView, ConstantTermInput,
};

/// The form that gives a checked constant expression its value.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum ConstantForm {
    /// A term stands for the value.
    Term(ConstantTermId),
    /// No term stands for the value, so the code of the expression has to run. The diagnostic says which part of the
    /// expression a term can't express.
    Code(Diagnostic),
}

/// Builds the term of the request's constant expression, or explains why no term expresses it.
pub(crate) fn check_constant_term<C>(
    request: CheckerUnitView<'_, C>,
    input: &ConstantTermInput<'_, C::UpstreamError>,
) -> CheckerOutcome<ConstantForm, C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
{
    if request.is_cancelled() {
        return CheckerOutcome::Cancelled;
    }

    let root = match (input.root(), request.root()) {
        (Some(root), _) | (None, CheckerUnitRoot::Expression(root)) => root,
        (None, _) => panic!("constant evaluation requires an expression root"),
    };

    assert!(
        request.view().expression(root).is_some(),
        "The requested expression root is absent from the unit. in check_constant_term, expression: {root:?}"
    );

    assert_unit_inputs(
        request,
        [
            (
                "expression types",
                (input.expression_types().unit(), input.expression_types().kind()),
            ),
            (
                "semantic selections",
                (input.semantic_selections().unit(), input.semantic_selections().kind()),
            ),
        ],
    );

    let mut builder = TermBuilder::new(request, input);

    let result_type = input
        .expression_types()
        .expression(root)
        .map(|result| result.ty())
        .unwrap_or_else(|| {
            panic!("check_constant_term requires checked expression type or node, expression: {root:?}")
        });

    let mut diagnostics = DiagnosticBag::new();

    let term = builder.build(root).and_then(|term| match input.result_type() {
        Some(target) if request.semantic_values().type_data(target) == &TypeData::Nullable(result_type) => {
            builder.adapt_nullable_present(term, result_type, target)
        }
        _ => Ok(term),
    });

    let failure = match term {
        Ok(term) => {
            // The evaluation of a closed term checks its value.
            let depends_on_arguments =
                input.is_definition() && !request.semantic_values().constant_term_is_closed(term);

            let checked = if depends_on_arguments {
                crate::constant::materialization::nonmaterializable_type(
                    request.context(),
                    result_type,
                    &mut diagnostics,
                )
            } else {
                Ok(None)
            };

            match checked {
                Ok(None) => return CheckerOutcome::complete(ConstantForm::Term(term), diagnostics),
                Ok(Some(ty)) => TermFailure::Source {
                    expression: root,
                    diagnostic: ConstantDiagnostic::NonMaterializable(ty),
                },
                Err(error) => builder.record_query_failure(error),
            }
        }
        Err(failure) => failure,
    };

    let (expression, problem) = match failure {
        TermFailure::Cancelled => return CheckerOutcome::Cancelled,
        TermFailure::Upstream => return CheckerOutcome::UpstreamFailure(builder.take_upstream_failure()),
        TermFailure::Source { expression, diagnostic } => (expression, diagnostic),
    };

    let diagnostic = match source_failure_diagnostic(request, input, expression, problem) {
        Ok(diagnostic) => diagnostic,
        Err(CheckerQueryError::Cancelled) => return CheckerOutcome::Cancelled,
        Err(CheckerQueryError::Upstream(error)) => return CheckerOutcome::UpstreamFailure(error),
    };

    // Running the code may still give the expression a value.
    if matches!(problem, ConstantDiagnostic::InvalidExpression(None)) {
        return CheckerOutcome::complete(ConstantForm::Code(diagnostic), diagnostics);
    }

    diagnostics.add(diagnostic);

    CheckerOutcome::complete(ConstantForm::Term(builder.recovery_term(result_type)), diagnostics)
}

fn source_failure_diagnostic<C>(
    request: CheckerUnitView<'_, C>,
    input: &ConstantTermInput<'_, C::UpstreamError>,
    expression: BoundExpressionId,
    problem: ConstantDiagnostic,
) -> Result<Diagnostic, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let Some(bound) = request.view().expression(expression) else {
        panic!("Constant-evaluation inputs do not describe the requested bound unit. in source_failure_diagnostic");
    };

    let span = expression_span(request, expression);

    let problem = match problem {
        ConstantDiagnostic::InvalidExpression(None)
        | ConstantDiagnostic::Literal(crate::ConstantLiteralError::Invalid) => {
            ConstantDiagnostic::InvalidExpression(Some(expression_category(bound)))
        }
        problem => problem,
    };

    problem.render(request.context(), Some(span), || {
        Ok(input
            .expression_types()
            .expression(expression)
            .map(|result| result.ty())
            .unwrap_or_else(|| panic!("constant diagnostic expression {expression:?} must retain its checked type")))
    })
}

pub(super) struct TermBuilder<'view, 'input, 'types, C>
where
    C: CheckerRequestContext + ?Sized,
{
    pub(super) request: CheckerUnitView<'view, C>,
    pub(super) input: &'input ConstantTermInput<'types, C::UpstreamError>,
    pub(super) budget: EvaluationBudget,
    pub(super) upstream_failure: Option<C::UpstreamError>,
}

impl<'view, 'input, 'types, C> TermBuilder<'view, 'input, 'types, C>
where
    C: CheckerRequestContext + ?Sized,
{
    pub(super) fn new(
        request: CheckerUnitView<'view, C>,
        input: &'input ConstantTermInput<'types, C::UpstreamError>,
    ) -> Self {
        Self {
            request,
            input,
            budget: EvaluationBudget::new(input),
            upstream_failure: None,
        }
    }

    fn take_upstream_failure(&mut self) -> C::UpstreamError {
        let Some(error) = self.upstream_failure.take() else {
            unreachable!("an upstream evaluation marker must retain its exact cause");
        };

        error
    }

    pub(super) fn record_query_failure(&mut self, error: CheckerQueryError<C::UpstreamError>) -> TermFailure {
        match error {
            CheckerQueryError::Cancelled => TermFailure::Cancelled,
            CheckerQueryError::Upstream(error) => {
                self.upstream_failure = Some(error);

                TermFailure::Upstream
            }
        }
    }

    pub(super) fn build(&mut self, expression: BoundExpressionId) -> Result<ConstantTermId, TermFailure> {
        self.observe_cancellation()?;
        self.budget.charge_step(expression)?;

        let Some(bound) = self.request.view().expression(expression) else {
            panic!("expression {:?} must have a committed node and inference input", expression);
        };

        let ty = self.expression_type(expression);

        if let Some(bray_bound_tree::SemanticSelection::Operation(bray_bound_tree::SelectedOperation::Member(target))) =
            self.input.semantic_selections().expression(expression)
            && target.constant_reference().is_some()
        {
            return self.reference_term(expression);
        }

        match bound {
            BoundExpression::Literal(literal) => self.build_literal(expression, *literal, ty?),
            BoundExpression::Name(_) => self.reference_term(expression),
            BoundExpression::Unary(unary) => self.build_operator(expression, unary.operator(), unary.operands(), ty?),
            BoundExpression::Binary(binary) if self.request.view().complex_literal_components(expression).is_some() => {
                self.build_complex_literal(expression, binary, ty?)
            }
            BoundExpression::Binary(binary) => {
                self.build_operator(expression, binary.operator(), binary.operands(), ty?)
            }
            BoundExpression::Conversion(conversion) => self.build_conversion(expression, *conversion, ty?),
            BoundExpression::Structured(structured) => self.build_structured(expression, structured, ty?),
            BoundExpression::MemberAccess(member) => self.build_member_projection(expression, member, ty?),
            BoundExpression::Call(_)
                if matches!(
                    self.input.semantic_selections().expression(expression),
                    Some(SemanticSelection::Operation(SelectedOperation::Construction(_)))
                ) =>
            {
                self.build_construction(expression, ty?)
            }
            BoundExpression::Call(_) => self.build_selected_call(expression),
            BoundExpression::StructConstruction(_)
            | BoundExpression::BoxConstruction(_)
            | BoundExpression::LeadingDotVariant(_)
            | BoundExpression::UnqualifiedVariant(_) => self.build_construction(expression, ty?),
            BoundExpression::Block(_)
            | BoundExpression::PatternReference(_)
            | BoundExpression::UnresolvedReference(_)
            | BoundExpression::Assignment(_)
            | BoundExpression::ErrorCall(_)
            | BoundExpression::ErrorConversion(_)
            | BoundExpression::AnonymousCallable(_)
            | BoundExpression::Await(_)
            | BoundExpression::TraitQualifiedMember(_)
            | BoundExpression::ControlTransfer(_)
            | BoundExpression::For(_)
            | BoundExpression::Match(_)
            | BoundExpression::Generator(_)
            | BoundExpression::Error(_) => Err(TermFailure::invalid_expression(expression)),
        }
    }

    pub(super) fn build_literal(
        &mut self,
        expression: BoundExpressionId,
        literal: bray_bound_tree::BoundLiteralExpression,
        ty: TypeId,
    ) -> Result<ConstantTermId, TermFailure> {
        let source = self.request.source(literal.origin().source_anchor());

        let Some(spelling) = source.text_for_range(literal.spelling_range()) else {
            panic!(
                "A bound anchor does not cover a valid UTF-8 range in its source revision. in build_literal, span: {:?}",
                literal.spelling_range()
            );
        };

        self.budget.charge_literal(expression, spelling.len())?;

        if literal.kind() == bray_bound_tree::BoundLiteralKind::ByteString {
            let kind = check_byte_string_literal(self.request.semantic_values(), ty, spelling)
                .unwrap_or_else(|error| {
                    panic!("build_literal must satisfy its checked construction contract: {error:?}")
                })
                .map_err(|error| TermFailure::literal(expression, error))?;

            return Ok(self.intern_value_term(ty, kind));
        }

        let representation =
            type_representation(self.request, ty).ok_or_else(|| TermFailure::invalid_expression(expression))?;

        if literal.kind() == bray_bound_tree::BoundLiteralKind::Integer {
            let target_type = match representation.integer_representation() {
                Some(IntegerRepresentation::TargetSigned) => Some(TargetSizedIntegerType::Isize),
                Some(IntegerRepresentation::TargetUnsigned) => Some(TargetSizedIntegerType::Usize),
                _ => None,
            };

            if let Some(target_type) = target_type {
                let value =
                    normalize_integer_literal(spelling).map_err(|error| TermFailure::literal(expression, error))?;

                return Ok(self.intern_term(ConstantTermData::IntegerLiteral { ty: target_type, value }));
            }
        }

        let kind = parse_literal(literal.kind(), spelling, representation, || self.pointer_width_bits())
            .map_err(|error| TermFailure::literal(expression, error))?;

        Ok(self.intern_value_term(ty, kind))
    }

    /// Returns the term of the constant that an expression names.
    fn reference_term(&self, expression: BoundExpressionId) -> Result<ConstantTermId, TermFailure> {
        self.input
            .reference(expression)
            .ok_or_else(|| TermFailure::invalid_expression(expression))
    }

    pub(super) fn build_structured(
        &mut self,
        expression: BoundExpressionId,
        structured: &bray_bound_tree::BoundStructuredExpression,
        ty: TypeId,
    ) -> Result<ConstantTermId, TermFailure> {
        let operands = structured.operands();

        match structured.kind() {
            BoundStructuredExpressionKind::Condition | BoundStructuredExpressionKind::TrustBoundary => {
                let [operand] = operands else {
                    return Err(TermFailure::invalid_expression(expression));
                };

                self.build(*operand)
            }
            BoundStructuredExpressionKind::Unit => Ok(self.intern_value_term(ty, ConstantValueKind::Unit)),
            BoundStructuredExpressionKind::Absence => Ok(self.intern_value_term(ty, ConstantValueKind::NullableAbsent)),
            BoundStructuredExpressionKind::Tuple | BoundStructuredExpressionKind::Range => {
                let terms = self.build_elements(expression, operands, ty)?;

                match self.closed_elements(&terms)? {
                    Some(values) => Ok(self.intern_value_term(ty, ConstantValueKind::tuple(values))),
                    None => Ok(self.intern_term(ConstantTermData::tuple(terms))),
                }
            }
            BoundStructuredExpressionKind::Array => {
                let terms = self.build_elements(expression, operands, ty)?;

                match self.closed_elements(&terms)? {
                    Some(values) => Ok(self.intern_value_term(ty, ConstantValueKind::array(values))),
                    None => Ok(self.intern_term(ConstantTermData::array(terms))),
                }
            }
            BoundStructuredExpressionKind::RepeatedArray => self.build_repeated_array(expression, operands, ty),
            BoundStructuredExpressionKind::ElementIndex => self.build_index(expression, structured, ty),
            BoundStructuredExpressionKind::SliceIndex => self.build_index(expression, structured, ty),
            BoundStructuredExpressionKind::Borrow
                if structured.borrow_kind() == Some(bray_symbols::BorrowKind::Shared) =>
            {
                let [operand] = operands else {
                    panic!("checked shared borrow has one operand");
                };

                let operand = self.build(*operand)?;

                match self.term_value(operand) {
                    Some(value) => Ok(self.intern_value_term(ty, ConstantValueKind::Borrowed(value))),
                    None => Ok(self.intern_term(ConstantTermData::typed(operand, ty))),
                }
            }
            BoundStructuredExpressionKind::PatternTest
            | BoundStructuredExpressionKind::PatternBinding
            | BoundStructuredExpressionKind::ResultPropagation
            | BoundStructuredExpressionKind::NullablePropagation
            | BoundStructuredExpressionKind::ArrayGenerator
            | BoundStructuredExpressionKind::GeneralGenerator
            | BoundStructuredExpressionKind::Conditional
            | BoundStructuredExpressionKind::While
            | BoundStructuredExpressionKind::Loop
            | BoundStructuredExpressionKind::With
            | BoundStructuredExpressionKind::Borrow
            | BoundStructuredExpressionKind::Assertion
            | BoundStructuredExpressionKind::Catch
            | BoundStructuredExpressionKind::BooleanAllFold
            | BoundStructuredExpressionKind::BooleanAnyFold
            | BoundStructuredExpressionKind::Panic => Err(TermFailure::invalid_expression(expression)),
        }
    }

    pub(super) fn build_elements(
        &mut self,
        owner: BoundExpressionId,
        operands: &[BoundExpressionId],
        ty: TypeId,
    ) -> Result<Vec<ConstantTermId>, TermFailure> {
        self.budget.charge_elements(owner, operands.len())?;

        (0..)
            .zip(operands)
            .map(|(position, operand)| self.build_element(*operand, ty, position))
            .collect()
    }

    /// Builds the element at a position of a tuple or an array of type `ty`, where a nullable place makes a plain value
    /// a present one.
    fn build_element(
        &mut self,
        operand: BoundExpressionId,
        ty: TypeId,
        position: usize,
    ) -> Result<ConstantTermId, TermFailure> {
        let term = self.build(operand)?;
        let own_type = self.expression_type(operand)?;
        let values = self.request.semantic_values();

        match values.type_data(ty).element(position) {
            Some(place) if values.type_data(place) == &TypeData::Nullable(own_type) => {
                self.adapt_nullable_present(term, own_type, place)
            }
            _ => Ok(term),
        }
    }

    fn closed_elements(&self, terms: &[ConstantTermId]) -> Result<Option<Vec<ConstantValueId>>, TermFailure> {
        let mut values = Vec::with_capacity(terms.len());

        for term in terms {
            let Some(value) = self.term_value(*term) else {
                return Ok(None);
            };

            values.push(value);
        }

        Ok(Some(values))
    }

    pub(super) fn build_repeated_array(
        &mut self,
        expression: BoundExpressionId,
        operands: &[BoundExpressionId],
        ty: TypeId,
    ) -> Result<ConstantTermId, TermFailure> {
        let [value, count] = operands else {
            return Err(TermFailure::invalid_expression(expression));
        };

        let value = self.build_element(*value, ty, 0)?;
        let count = self.build(*count)?;

        let (Some(closed_value), Some(closed_count)) = (self.term_value(value), self.term_value(count)) else {
            return Ok(self.intern_term(ConstantTermData::RepeatedArray { value, count }));
        };

        let count = self.array_count(expression, closed_count)?;

        self.budget.charge_elements(expression, count)?;
        self.budget.charge_expansion(expression, count)?;

        Ok(self.intern_value_term(ty, ConstantValueKind::array(std::iter::repeat_n(closed_value, count))))
    }

    pub(super) fn array_count(
        &self,
        expression: BoundExpressionId,
        value: ConstantValueId,
    ) -> Result<usize, TermFailure> {
        let data = self.request.semantic_values().constant_value_data(value);

        let ConstantValueKind::Integer(integer) = data.kind() else {
            return Err(TermFailure::invalid_expression(expression));
        };

        integer_to_usize(integer).ok_or_else(|| TermFailure::invalid_expression(expression))
    }

    pub(super) fn build_complex_literal(
        &mut self,
        expression: BoundExpressionId,
        binary: &bray_bound_tree::BoundBinaryExpression,
        ty: TypeId,
    ) -> Result<ConstantTermId, TermFailure> {
        if !matches!(binary.operator(), BoundOperator::Add | BoundOperator::Subtract) {
            return Err(TermFailure::invalid_expression(expression));
        }

        let Some(representation) = type_representation(self.request, ty) else {
            return Err(TermFailure::invalid_expression(expression));
        };

        if representation.numeric_kind() != Some(NumericRepresentationKind::Complex) {
            return Err(TermFailure::invalid_expression(expression));
        }

        let [real, imaginary] = binary.operands() else {
            return Err(TermFailure::invalid_expression(expression));
        };

        let real = self.build(*real)?;
        let real = self.closed_value(real, expression)?;
        let imaginary = self.build(*imaginary)?;
        let imaginary = self.closed_value(imaginary, expression)?;
        let real = self.real_component(expression, real)?;
        let mut imaginary = self.real_component(expression, imaginary)?;

        if binary.operator() == BoundOperator::Subtract {
            imaginary = imaginary.negated();
        }

        Ok(self.intern_value_term(ty, ConstantValueKind::Complex { real, imaginary }))
    }

    pub(super) fn real_component(
        &self,
        expression: BoundExpressionId,
        value: ConstantValueId,
    ) -> Result<RealConstantBits, TermFailure> {
        let data = self.request.semantic_values().constant_value_data(value);

        match data.kind() {
            ConstantValueKind::Real(value) => Ok(*value),
            _ => Err(TermFailure::invalid_expression(expression)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ConstantForm, ConstantTermId};
    use std::num::{NonZeroU16, NonZeroU32};

    use bray_bound_tree::{
        BoundBinaryExpression, BoundConversionExpression, BoundExpression, BoundExpressionId, BoundLiteralExpression,
        BoundLiteralKind, BoundNameExpression, BoundNodeOrigin, BoundOperator, BoundReferenceTarget,
        BoundStructConstructionExpression, BoundStructFieldInitializer, BoundStructuredExpression,
        BoundStructuredExpressionKind, BoundTreeBuilder, BoundUnaryExpression, BoundUnit, BoundUnitId, BoundUnitKey,
        BoundUnitRoot, ConstructionInputId, ConstructionTarget, ConversionTarget, OperatorTarget, SelectedConstruction,
        SelectedConstructionInput, SelectedConversion, SelectedOperation, SemanticSelection, SemanticSelectionEntry,
    };
    use bray_compiler_known::RepresentationRole;
    use bray_declarations::{DeclarationId, SyntaxAnchor, discover_source_unit_declarations};
    use bray_diagnostics::DiagnosticKind;
    use bray_parser::parse_source_unit;
    use bray_source::{SourceId, SourceIdentity, SourceOrigin, SourceSnapshot, SourceVersion};
    use bray_symbols::{
        AnySymbolId, ConstantSymbolId, ConstantTermData, ConstantValueData, ConstantValueKind,
        GenericConstParameterSymbolId, LocalScopeBoundary, LocalSymbolRegionId, LocalSymbolRegionKey,
        LocalSymbolRegionRole, LocalSymbolSnapshotBuilder, ModulePathKey, PackageIdentity, RealConstantBits,
        StructFieldSymbolId, StructSymbolId, SymbolId, SymbolKey, SymbolKind, SymbolQueryKind, SymbolRootKey,
        TargetSizedIntegerType, TraitCallableFulfillmentSymbolId, TraitCallableMemberSymbolId, TraitSymbolId, TypeId,
    };
    use bray_syntax::LiteralExpressionSyntax;
    use bray_target::{
        Endianness, ObjectFormat, TargetArchitecture, TargetIdentity, TargetMachineProperties, TargetProfile,
    };
    use bray_testing::assert_goal_state_diagnostic_kind;

    use crate::representation::representation_type;
    use crate::test_support::{
        TestCheckerContext, UnusedTemplateResolver, callable_instance, compiler_known_symbol, push_expression,
        semantic_values, trait_callable_instance, tuple_type,
    };
    use crate::{
        CheckerOutcome, CheckerQueryResult, CheckerUnitView, ConstantCallRequest, ConstantCallResolution,
        ConstantCallResolver, ConstantChecker, ConstantEvaluationLimits, ConstantTermInput, DeclaredUnitContext,
        DefaultConstantChecker, ExpressionTypeExpectation, ExpressionTypeInput, SemanticUnitContext,
    };

    #[test]
    fn evaluation_publishes_canonical_typed_literal_values() {
        let (unit, root, context) = literal_unit(
            BoundUnitId::new(90),
            "module example;\nconst value: u16 = 0x00_ff;\n",
            BoundLiteralKind::Integer,
        );

        let expected = representation(&unit, &context, RepresentationRole::ScalarU16);

        let (types, result) = build(&unit, root, &context, expected, None);

        let value = constant_value(*result.value());

        assert!(!types.is_recovered());

        assert!(result.diagnostics().is_empty(), "{:?}", result.diagnostics());

        let ConstantValueKind::Integer(integer) = value.kind() else {
            panic!("integer literal must publish an integer constant");
        };

        assert_eq!(value.ty(), expected);
        assert_eq!(integer.magnitude(), &[0xff]);
        assert_eq!(context.target_observations(), 0);
    }

    #[test]
    fn evaluation_uses_the_selected_target_integer_width() {
        let (unit, root, context) = literal_unit(
            BoundUnitId::new(101),
            "module example;\nconst value: usize = 4294967296;\n",
            BoundLiteralKind::Integer,
        );

        let context = context.with_selected_target(target_profile_32());
        let expected = representation(&unit, &context, RepresentationRole::ScalarUsize);

        let (_, result) = build(&unit, root, &context, expected, None);

        assert_goal_state_diagnostic_kind(
            result.diagnostics(),
            DiagnosticKind::CheckingConstantLiteralNotRepresentable,
        );

        assert_eq!(
            result
                .diagnostics()
                .by_kind(DiagnosticKind::CheckingConstantLiteralNotRepresentable)
                .count(),
            1
        );

        assert_eq!(context.target_observations(), 1);
    }

    #[test]
    fn open_checking_retains_target_sized_literals_without_demanding_target_properties() {
        let (unit, root, context) = literal_unit(
            BoundUnitId::new(104),
            "module example;\nconst value: usize = 4294967296;\n",
            BoundLiteralKind::Integer,
        );

        let expected = representation(&unit, &context, RepresentationRole::ScalarUsize);
        let term = check_term(&unit, root, &context, expected);
        let data = semantic_values().constant_term_data(*term.value());

        assert!(term.diagnostics().is_empty());

        assert!(matches!(
            data,
            ConstantTermData::IntegerLiteral { ty: TargetSizedIntegerType::Usize, .. }
        ));

        assert_eq!(context.target_observations(), 0);
    }

    #[test]
    fn exact_integer_intermediates_can_return_to_the_selected_range() {
        let (seed, _, seed_context) = literal_unit(
            BoundUnitId::new(105),
            "module example;\nconst value: u8 = 0;\n",
            BoundLiteralKind::Integer,
        );

        let expected = representation(&seed, &seed_context, RepresentationRole::ScalarU8);
        let mut addition = None;

        let (unit, root, context) = expression_unit(
            BoundUnitId::new(106),
            "module example;\nconst value: u8 = 255 + 1 - 1;\n",
            |tree, origins, origin| {
                let literals = origins
                    .iter()
                    .map(|literal| {
                        push_expression(
                            tree,
                            BoundExpression::Literal(BoundLiteralExpression::new(
                                literal.origin,
                                literal.spelling_range,
                                BoundLiteralKind::Integer,
                                Some(expected),
                                false,
                            )),
                        )
                    })
                    .collect::<Vec<_>>();

                let [left, middle, right] = literals.as_slice() else {
                    panic!("regression source must contain three literals");
                };

                let add = push_expression(
                    tree,
                    BoundExpression::Binary(BoundBinaryExpression::new(
                        origin,
                        BoundOperator::Add,
                        [*left, *middle],
                        Some(expected),
                        false,
                    )),
                );

                addition = Some(add);

                push_expression(
                    tree,
                    BoundExpression::Binary(BoundBinaryExpression::new(
                        origin,
                        BoundOperator::Subtract,
                        [add, *right],
                        Some(expected),
                        false,
                    )),
                )
            },
        );

        let Some(addition) = addition else {
            panic!("regression unit must contain the addition");
        };

        let types = checked_types(&unit, root, &context, expected);

        let selections = bray_bound_tree::CheckedSemanticSelections::try_new(
            &unit,
            &types,
            [
                SemanticSelectionEntry::new(
                    addition,
                    SemanticSelection::Operation(SelectedOperation::Operator {
                        target: OperatorTarget::BuiltIn(BoundOperator::Add),
                        result_type: expected,
                    }),
                ),
                SemanticSelectionEntry::new(
                    root,
                    SemanticSelection::Operation(SelectedOperation::Operator {
                        target: OperatorTarget::BuiltIn(BoundOperator::Subtract),
                        result_type: expected,
                    }),
                ),
            ],
        );

        let Ok(selections) = selections else {
            panic!("regression selections must be valid");
        };

        let input = ConstantTermInput::new(&types, &selections);
        let entry = checker_entry(&unit);

        let request = CheckerUnitView::new(&unit, &entry, &context);

        let Some(result) = evaluate_constant(request, &input).into_result() else {
            panic!("regression evaluation must complete");
        };

        assert!(result.diagnostics().is_empty(), "{:?}", result.diagnostics());

        let value = constant_value(*result.value());

        assert_eq!(
            value.kind(),
            &ConstantValueKind::Integer(bray_symbols::IntegerConstant::new(
                bray_symbols::IntegerSign::NonNegative,
                [0xff],
            ))
        );
    }

    #[test]
    fn operation_failures_publish_exact_constant_diagnostics() {
        let division = build_binary_failure(
            BoundUnitId::new(114),
            "module example;\nconst value: u16 = 1 / 0;\n",
            BoundOperator::Divide,
            ConstantEvaluationLimits::default(),
        );

        assert_goal_state_diagnostic_kind(division.diagnostics(), DiagnosticKind::CheckingConstantDivisionByZero);

        let oversized = build_binary_failure(
            BoundUnitId::new(115),
            "module example;\nconst value: u16 = 255 + 1;\n",
            BoundOperator::Add,
            ConstantEvaluationLimits::default().with_integer_bits(8),
        );

        assert_goal_state_diagnostic_kind(
            oversized.diagnostics(),
            DiagnosticKind::CheckingConstantIntegerSizeLimitExceeded,
        );

        let invalid = build_unary_failure(
            BoundUnitId::new(116),
            "module example;\nconst value: u16 = !1;\n",
            BoundOperator::LogicalNot,
            ConstantEvaluationLimits::default(),
        );

        assert_goal_state_diagnostic_kind(invalid.diagnostics(), DiagnosticKind::CheckingInvalidConstantOperation);
    }

    #[test]
    fn scalar_conversion_failure_publishes_the_exact_target_type() {
        let (seed, _, seed_context) = literal_unit(
            BoundUnitId::new(117),
            "module example;\nconst value: u16 = 0;\n",
            BoundLiteralKind::Integer,
        );

        let source_type = representation(&seed, &seed_context, RepresentationRole::ScalarU16);
        let target_type = representation(&seed, &seed_context, RepresentationRole::ScalarU8);
        let mut operand = None;

        let (unit, root, context) = expression_unit(
            BoundUnitId::new(118),
            "module example;\nconst value: u8 = 256;\n",
            |tree, origins, origin| {
                let literal = first_literal(origins);

                let value = push_expression(
                    tree,
                    BoundExpression::Literal(BoundLiteralExpression::new(
                        literal.origin,
                        literal.spelling_range,
                        BoundLiteralKind::Integer,
                        Some(source_type),
                        false,
                    )),
                );

                operand = Some(value);

                push_expression(
                    tree,
                    BoundExpression::Conversion(BoundConversionExpression::new(
                        origin,
                        value,
                        origin.source_anchor(),
                        Some(target_type),
                        Some(target_type),
                        false,
                    )),
                )
            },
        );

        let operand = operand.unwrap_or_else(|| panic!("conversion unit must contain an operand"));

        let types = checked_expression_types(&unit, [(operand, source_type), (root, target_type)]);

        let selections = bray_bound_tree::CheckedSemanticSelections::try_new(
            &unit,
            &types,
            [SemanticSelectionEntry::new(
                root,
                SemanticSelection::Operation(SelectedOperation::Conversion(SelectedConversion::new(
                    source_type,
                    target_type,
                    ConversionTarget::BuiltInScalar,
                ))),
            )],
        )
        .unwrap_or_else(|error| panic!("conversion selection must be valid: {error:?}"));

        let input = ConstantTermInput::new(&types, &selections);
        let entry = checker_entry(&unit);

        let request = CheckerUnitView::new(&unit, &entry, &context);

        let result = evaluate_constant(request, &input)
            .into_result()
            .unwrap_or_else(|| panic!("conversion evaluation must complete"));

        assert_goal_state_diagnostic_kind(result.diagnostics(), DiagnosticKind::CheckingConstantValueNotRepresentable);
    }

    #[test]
    fn selected_trait_operations_preserve_the_exact_fulfillment() {
        let (seed, _, seed_context) = literal_unit(
            BoundUnitId::new(109),
            "module example;\nconst value: i32 = 0;\n",
            BoundLiteralKind::Integer,
        );

        let expected = representation(&seed, &seed_context, RepresentationRole::ScalarI32);

        let (unit, root, context) = expression_unit(
            BoundUnitId::new(110),
            "module example;\nconst value: i32 = 1 + 2;\n",
            |tree, origins, origin| {
                let operands = origins
                    .iter()
                    .map(|literal| {
                        push_expression(
                            tree,
                            BoundExpression::Literal(BoundLiteralExpression::new(
                                literal.origin,
                                literal.spelling_range,
                                BoundLiteralKind::Integer,
                                Some(expected),
                                false,
                            )),
                        )
                    })
                    .collect::<Vec<_>>();

                push_expression(
                    tree,
                    BoundExpression::Binary(BoundBinaryExpression::new(
                        origin,
                        BoundOperator::Add,
                        operands,
                        Some(expected),
                        false,
                    )),
                )
            },
        );

        let member = trait_callable_instance(compiler_known_symbol::<TraitCallableMemberSymbolId>("AddCall"));

        let fulfillment = callable_instance(TraitCallableFulfillmentSymbolId::from_symbol_id(SymbolId::new(75)).into());

        let requirement = bray_symbols::testing::implementation_requirement(
            semantic_values(),
            compiler_known_symbol::<TraitSymbolId>("Add"),
            expected,
            expected,
        );

        let witness = bray_symbols::testing::implementation_instance(semantic_values(), 76);
        let types = checked_types(&unit, root, &context, expected);

        let selections = bray_bound_tree::CheckedSemanticSelections::try_new(
            &unit,
            &types,
            [SemanticSelectionEntry::new(
                root,
                SemanticSelection::Operation(SelectedOperation::Operator {
                    target: OperatorTarget::Trait {
                        operator: BoundOperator::Add,
                        member,
                        fulfillment,
                        requirement,
                        witness,
                        present_right: false,
                    },
                    result_type: expected,
                }),
            )],
        )
        .unwrap_or_else(|error| panic!("trait operation selection must be valid: {error:?}"));

        let entry = checker_entry(&unit);
        let request = CheckerUnitView::new(&unit, &entry, &context);
        let resolver = ConstantCallables(true);
        let input = ConstantTermInput::new(&types, &selections).with_call_resolver(&resolver);

        let checked = DefaultConstantChecker
            .check_constant_term(request, &input)
            .into_result()
            .unwrap_or_else(|| panic!("selected trait operation must have a term"));

        assert!(checked.diagnostics().is_empty());

        let term = held_term(checked.value());
        let values = semantic_values();

        let ConstantTermData::Call { callable, implementation, arguments, .. } = values.constant_term_data(term) else {
            panic!("a selected trait operation is a call");
        };

        assert_eq!(*values.callable_instance_data(*callable), fulfillment);
        assert_eq!(*implementation, Some(bray_symbols::CallImplementation::Selected(witness)));
        assert_eq!(arguments.len(), 2);

        let resolver = ConstantCallables(false);
        let input = ConstantTermInput::new(&types, &selections).with_call_resolver(&resolver);
        let request = CheckerUnitView::new(&unit, &entry, &context);

        let ineligible = DefaultConstantChecker
            .check_constant_term(request, &input)
            .into_result()
            .unwrap_or_else(|| panic!("ineligible selected call must recover"));

        assert!(ineligible.diagnostics().is_empty());

        let ConstantForm::Code(diagnostic) = ineligible.value() else {
            panic!("no term stands for a call of an ordinary function");
        };

        assert_eq!(diagnostic.kind(), DiagnosticKind::CheckingInvalidConstantExpression);
    }

    /// Says for every function whether it is `const`.
    struct ConstantCallables(bool);

    impl ConstantCallResolver for ConstantCallables {
        type UpstreamError = std::convert::Infallible;

        fn contract(
            &self,
            _target: &crate::ConstantCallTarget,
            _selected_implementation: Option<bray_symbols::ImplementationInstanceId>,
            _implementation_witnesses: &[bray_symbols::ImplementationInstanceId],
        ) -> crate::CheckerQueryResult<bray_diagnostics::DiagnosticResult<Option<crate::ConstantCallContract>>>
        {
            panic!("building a term reads no contract")
        }

        fn is_constant_callable(&self, _callable: bray_symbols::CallableInstanceData) -> CheckerQueryResult<bool> {
            Ok(self.0)
        }

        fn resolve(&self, _request: &ConstantCallRequest) -> CheckerQueryResult<ConstantCallResolution> {
            panic!("building a term evaluates no call")
        }
    }

    #[test]
    fn complex_literals_publish_selected_component_bits() {
        let source = "module example;\nconst value: c64 = 1.5 + 2.0i;\n";

        let (unit, root, context) = expression_unit(BoundUnitId::new(91), source, |tree, origins, _| {
            let [real, imaginary] = origins else {
                panic!("complex source must contain two literals");
            };

            let real = push_expression(
                tree,
                BoundExpression::Literal(BoundLiteralExpression::new(
                    real.origin,
                    real.spelling_range,
                    BoundLiteralKind::Real,
                    None,
                    false,
                )),
            );

            let imaginary = push_expression(
                tree,
                BoundExpression::Literal(BoundLiteralExpression::new(
                    imaginary.origin,
                    imaginary.spelling_range,
                    BoundLiteralKind::Imaginary,
                    None,
                    false,
                )),
            );

            push_expression(
                tree,
                BoundExpression::Binary(BoundBinaryExpression::new(
                    first_origin(origins),
                    BoundOperator::Add,
                    [real, imaginary],
                    None,
                    false,
                )),
            )
        });

        let expected = representation(&unit, &context, RepresentationRole::ScalarC64);

        let (_, result) = build(&unit, root, &context, expected, None);

        let value = constant_value(*result.value());

        assert!(result.diagnostics().is_empty(), "{:?}", result.diagnostics());

        assert_eq!(
            value.kind(),
            &ConstantValueKind::Complex {
                real: RealConstantBits::Binary32(0x3fc0_0000),
                imaginary: RealConstantBits::Binary32(0x4000_0000),
            }
        );
    }

    #[test]
    fn aggregate_evaluation_is_bounded_and_recovers_with_a_typed_error_value() {
        let source = "module example;\nconst value: (u16, u16) = (1, 2);\n";

        let (unit, root, context) = expression_unit(BoundUnitId::new(92), source, |tree, origins, _| {
            let elements = origins
                .iter()
                .map(|origin| {
                    push_expression(
                        tree,
                        BoundExpression::Literal(BoundLiteralExpression::new(
                            origin.origin,
                            origin.spelling_range,
                            BoundLiteralKind::Integer,
                            None,
                            false,
                        )),
                    )
                })
                .collect::<Vec<_>>();

            push_expression(
                tree,
                BoundExpression::Structured(BoundStructuredExpression::new(
                    first_origin(origins),
                    BoundStructuredExpressionKind::Tuple,
                    elements,
                    [],
                    [],
                    None,
                    false,
                )),
            )
        });

        let element = representation(&unit, &context, RepresentationRole::ScalarU16);
        let expected = tuple_type([element, element]);

        let limits = ConstantEvaluationLimits::new(16, 1, 64);

        let (_, result) = build(&unit, root, &context, expected, Some(limits));

        assert_goal_state_diagnostic_kind(result.diagnostics(), DiagnosticKind::CheckingConstantAggregateLimitExceeded);

        let value = constant_value(*result.value());

        assert_eq!(
            result
                .diagnostics()
                .by_kind(DiagnosticKind::CheckingConstantAggregateLimitExceeded)
                .count(),
            1
        );

        assert_eq!(value.ty(), expected);
        assert_eq!(value.kind(), &ConstantValueKind::Error);
    }

    #[test]
    fn operation_and_literal_budgets_produce_distinct_diagnostics() {
        let (unit, root, context) = literal_unit(
            BoundUnitId::new(93),
            "module example;\nconst value: u16 = 255;\n",
            BoundLiteralKind::Integer,
        );

        let expected = representation(&unit, &context, RepresentationRole::ScalarU16);

        let cases = [
            (
                ConstantEvaluationLimits::new(0, 16, 16),
                DiagnosticKind::CheckingConstantEvaluationStepLimitExceeded,
            ),
            (
                ConstantEvaluationLimits::new(16, 16, 2),
                DiagnosticKind::CheckingConstantLiteralSizeLimitExceeded,
            ),
        ];

        for (limits, diagnostic_kind) in cases {
            let (_, result) = build(&unit, root, &context, expected, Some(limits));

            let value = constant_value(*result.value());

            match diagnostic_kind {
                DiagnosticKind::CheckingConstantEvaluationStepLimitExceeded => {
                    assert_goal_state_diagnostic_kind(
                        result.diagnostics(),
                        DiagnosticKind::CheckingConstantEvaluationStepLimitExceeded,
                    );
                }
                DiagnosticKind::CheckingConstantLiteralSizeLimitExceeded => {
                    assert_goal_state_diagnostic_kind(
                        result.diagnostics(),
                        DiagnosticKind::CheckingConstantLiteralSizeLimitExceeded,
                    );
                }
                _ => panic!("test case must name one constant-evaluation budget"),
            }

            assert_eq!(result.diagnostics().by_kind(diagnostic_kind).count(), 1);
            assert_eq!(value.kind(), &ConstantValueKind::Error);
        }
    }

    #[test]
    fn cancellation_publishes_neither_a_value_nor_diagnostics() {
        let (unit, root, context) = literal_unit(
            BoundUnitId::new(94),
            "module example;\nconst value: u16 = 1;\n",
            BoundLiteralKind::Integer,
        );

        let expected = representation(&unit, &context, RepresentationRole::ScalarU16);
        let types = checked_types(&unit, root, &context, expected);
        let selections = empty_selections(&unit, &types);

        let input = ConstantTermInput::new(&types, &selections);
        let cancelled = TestCheckerContext::new(true);

        let entry = checker_entry(&unit);

        let request = CheckerUnitView::new(&unit, &entry, &cancelled);

        let outcome = evaluate_constant(request, &input);

        assert!(matches!(outcome, CheckerOutcome::Cancelled));
    }

    #[test]
    fn target_properties_are_open_terms() {
        let (seed, _, seed_context) = literal_unit(
            BoundUnitId::new(102),
            "module example;\nconst value: u16 = 1;\n",
            BoundLiteralKind::Integer,
        );

        let expected = representation(&seed, &seed_context, RepresentationRole::ScalarU16);

        let (unit, root, context) = reference_unit(BoundUnitId::new(103), expected);

        let target_property = match semantic_values().intern_constant_term(ConstantTermData::TargetProperty(
            ConstantSymbolId::from_symbol_id(SymbolId::new(2)),
        )) {
            Ok(term) => term,
            Err(error) => panic!("target-property term must intern: {error:?}"),
        };

        let types = checked_types(&unit, root, &context, expected);
        let selections = empty_selections(&unit, &types);

        let input = ConstantTermInput::new(&types, &selections).with_references([(root, target_property)]);

        let entry = checker_entry(&unit);

        let request = CheckerUnitView::new(&unit, &entry, &context);

        let Some(checked) = DefaultConstantChecker.check_constant_term(request, &input).into_result() else {
            panic!("open constant checking must complete");
        };

        assert_eq!(checked.value(), &ConstantForm::Term(target_property));
        assert!(checked.diagnostics().is_empty());
    }

    #[test]
    fn open_aggregate_terms_preserve_source_order_and_closed_children() {
        let source = "module example;\nconst value: (u16, u16) = (other, 1);\n";
        let mut reference = None;
        let mut literal_expression = None;

        let (unit, root, context) = expression_unit(BoundUnitId::new(111), source, |tree, origins, origin| {
            let target =
                BoundReferenceTarget::Surface(AnySymbolId::from(ConstantSymbolId::from_symbol_id(SymbolId::new(1))));

            let name = push_expression(
                tree,
                BoundExpression::Name(BoundNameExpression::new(
                    origin,
                    target,
                    None,
                    false,
                    bray_symbols::NameAccess::Local,
                )),
            );

            reference = Some(name);

            let literal = first_literal(origins);

            let literal = push_expression(
                tree,
                BoundExpression::Literal(BoundLiteralExpression::new(
                    literal.origin,
                    literal.spelling_range,
                    BoundLiteralKind::Integer,
                    None,
                    false,
                )),
            );

            literal_expression = Some(literal);

            push_expression(
                tree,
                BoundExpression::Structured(BoundStructuredExpression::new(
                    origin,
                    BoundStructuredExpressionKind::Tuple,
                    [name, literal],
                    [],
                    [],
                    None,
                    false,
                )),
            )
        });

        let element = representation(&unit, &context, RepresentationRole::ScalarU16);
        let expected = tuple_type([element, element]);

        let reference = reference.unwrap_or_else(|| panic!("test expression must retain its reference"));

        let literal_expression =
            literal_expression.unwrap_or_else(|| panic!("test expression must retain its literal"));

        let types = bray_bound_tree::CheckedExpressionTypes::new(
            unit.unit(),
            unit.key().kind(),
            [reference, literal_expression]
                .into_iter()
                .map(|expression| {
                    bray_bound_tree::ExpressionTypeEntry::new(
                        expression,
                        bray_bound_tree::ExpressionTypeResult::new(
                            element,
                            bray_bound_tree::ExpressionTypeStatus::Valid,
                        ),
                    )
                })
                .chain([bray_bound_tree::ExpressionTypeEntry::new(
                    root,
                    bray_bound_tree::ExpressionTypeResult::new(expected, bray_bound_tree::ExpressionTypeStatus::Valid),
                )]),
        );

        let selections = empty_selections(&unit, &types);

        let parameter = GenericConstParameterSymbolId::from_symbol_id(SymbolId::new(2));

        let parameter = semantic_values()
            .intern_constant_term(ConstantTermData::Parameter(parameter))
            .unwrap_or_else(|error| panic!("parameter term must intern: {error:?}"));

        let input = ConstantTermInput::new(&types, &selections).with_references([(reference, parameter)]);

        let entry = checker_entry(&unit);

        let request = CheckerUnitView::new(&unit, &entry, &context);

        let result = DefaultConstantChecker
            .check_constant_term(request, &input)
            .into_result()
            .unwrap_or_else(|| panic!("open aggregate checking must complete"));

        let term = held_term(result.value());
        let term = semantic_values().constant_term_data(term);

        let ConstantTermData::Tuple(elements) = term else {
            panic!("open tuple must remain an aggregate term");
        };

        let [first, second] = elements.as_ref() else {
            panic!("the open tuple must preserve its two elements");
        };

        assert_eq!(*first, parameter);

        let second = semantic_values().constant_term_data(*second);

        let ConstantTermData::Value(second) = second else {
            panic!("the second tuple element must remain a closed integer");
        };

        let second = constant_value(*second);

        assert_eq!(second.ty(), element);

        assert_eq!(
            second.kind(),
            &ConstantValueKind::Integer(bray_symbols::IntegerConstant::new(
                bray_symbols::IntegerSign::NonNegative,
                [1],
            ))
        );
    }

    #[test]
    fn product_construction_preserves_selected_field_identity() {
        let source = "module example;\nconst value: Item = Item { value = 1 };\n";

        let (unit, root, context) = expression_unit(BoundUnitId::new(112), source, |tree, origins, origin| {
            let literal = first_literal(origins);

            let value = push_expression(
                tree,
                BoundExpression::Literal(BoundLiteralExpression::new(
                    literal.origin,
                    literal.spelling_range,
                    BoundLiteralKind::Integer,
                    None,
                    false,
                )),
            );

            push_expression(
                tree,
                BoundExpression::StructConstruction(BoundStructConstructionExpression::new(
                    origin,
                    None,
                    [BoundStructFieldInitializer::new(None, value, false)],
                    None,
                    false,
                )),
            )
        });

        let field_type = representation(&unit, &context, RepresentationRole::ScalarU16);
        let expected = tuple_type([]);
        let field = StructFieldSymbolId::from_symbol_id(SymbolId::new(2));
        let structure = StructSymbolId::from_symbol_id(SymbolId::new(3));

        let value = unit
            .view()
            .expression(root)
            .and_then(|expression| match expression {
                BoundExpression::StructConstruction(construction) => {
                    construction.fields().first().map(|field| field.expression())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("test construction must retain its field expression"));

        let types = bray_bound_tree::CheckedExpressionTypes::new(
            unit.unit(),
            unit.key().kind(),
            [
                bray_bound_tree::ExpressionTypeEntry::new(
                    value,
                    bray_bound_tree::ExpressionTypeResult::new(
                        field_type,
                        bray_bound_tree::ExpressionTypeStatus::Valid,
                    ),
                ),
                bray_bound_tree::ExpressionTypeEntry::new(
                    root,
                    bray_bound_tree::ExpressionTypeResult::new(expected, bray_bound_tree::ExpressionTypeStatus::Valid),
                ),
            ],
        );

        let construction = SelectedConstruction::new(
            ConstructionTarget::Struct(structure),
            expected,
            [SelectedConstructionInput::Explicit {
                expression: value,
                input: ConstructionInputId::StructField(field),
                conversion: bray_bound_tree::SelectedConversion::new(
                    field_type,
                    field_type,
                    bray_bound_tree::ConversionTarget::Identity,
                ),
                ordinal: 0,
            }],
        );

        let selections = bray_bound_tree::CheckedSemanticSelections::try_new(
            &unit,
            &types,
            [SemanticSelectionEntry::new(
                root,
                SemanticSelection::Operation(SelectedOperation::Construction(construction)),
            )],
        )
        .unwrap_or_else(|error| panic!("construction selection must be valid: {error:?}"));

        let input = ConstantTermInput::new(&types, &selections);
        let entry = checker_entry(&unit);

        let request = CheckerUnitView::new(&unit, &entry, &context);

        let result = evaluate_constant(request, &input)
            .into_result()
            .unwrap_or_else(|| panic!("product evaluation must complete"));

        let value = constant_value(*result.value());

        assert!(matches!(
            value.kind(),
            ConstantValueKind::Product(fields)
                if matches!(fields.as_ref(), [entry] if entry.0 == field)
        ));
    }

    #[test]
    fn open_scalar_conversions_publish_selected_conversion_terms() {
        let (seed, _, seed_context) = literal_unit(
            BoundUnitId::new(107),
            "module example;\nconst value: u32 = 1;\n",
            BoundLiteralKind::Integer,
        );

        let source_type = representation(&seed, &seed_context, RepresentationRole::ScalarU32);
        let target_type = representation(&seed, &seed_context, RepresentationRole::ScalarU64);

        let mut operand = None;

        let (unit, root, context) = expression_unit(
            BoundUnitId::new(108),
            "module example;\nconst value: u64 = 1;\n",
            |tree, _, origin| {
                let reference = push_expression(
                    tree,
                    BoundExpression::Name(BoundNameExpression::new(
                        origin,
                        BoundReferenceTarget::Surface(AnySymbolId::from(ConstantSymbolId::from_symbol_id(
                            SymbolId::new(1),
                        ))),
                        Some(source_type),
                        false,
                        bray_symbols::NameAccess::Local,
                    )),
                );

                operand = Some(reference);

                push_expression(
                    tree,
                    BoundExpression::Conversion(BoundConversionExpression::new(
                        origin,
                        reference,
                        origin.source_anchor(),
                        Some(target_type),
                        Some(target_type),
                        false,
                    )),
                )
            },
        );

        let Some(operand) = operand else {
            panic!("conversion unit must contain its operand");
        };

        let types = checked_types(&unit, root, &context, target_type);

        let selections = bray_bound_tree::CheckedSemanticSelections::try_new(
            &unit,
            &types,
            [SemanticSelectionEntry::new(
                root,
                SemanticSelection::Operation(SelectedOperation::Conversion(SelectedConversion::new(
                    source_type,
                    target_type,
                    ConversionTarget::BuiltInScalar,
                ))),
            )],
        )
        .unwrap_or_else(|error| panic!("conversion selection must be valid: {error:?}"));

        let parameter = GenericConstParameterSymbolId::from_symbol_id(SymbolId::new(2));

        let parameter = semantic_values()
            .intern_constant_term(ConstantTermData::Parameter(parameter))
            .unwrap_or_else(|error| panic!("parameter term must intern: {error:?}"));

        let input = ConstantTermInput::new(&types, &selections).with_references([(operand, parameter)]);

        let entry = checker_entry(&unit);

        let request = CheckerUnitView::new(&unit, &entry, &context);

        let result = DefaultConstantChecker
            .check_constant_term(request, &input)
            .into_result()
            .unwrap_or_else(|| panic!("open conversion checking must complete"));

        let term = held_term(result.value());
        let data = semantic_values().constant_term_data(term);

        assert!(result.diagnostics().is_empty());

        assert_eq!(data, &ConstantTermData::Conversion { operand: parameter, target: target_type });
    }

    fn reference_unit(unit: BoundUnitId, expected: TypeId) -> (BoundUnit, BoundExpressionId, TestCheckerContext) {
        let source = "module example;\nconst value: u16 = other;\n";

        expression_unit(unit, source, |tree, _, origin| {
            let target =
                BoundReferenceTarget::Surface(AnySymbolId::from(ConstantSymbolId::from_symbol_id(SymbolId::new(1))));

            push_expression(
                tree,
                BoundExpression::Name(BoundNameExpression::new(
                    origin,
                    target,
                    Some(expected),
                    false,
                    bray_symbols::NameAccess::Local,
                )),
            )
        })
    }

    fn held_term(form: &ConstantForm) -> ConstantTermId {
        match form {
            ConstantForm::Term(term) => *term,
            ConstantForm::Code(diagnostic) => panic!("a term stands for the checked expression: {diagnostic:?}"),
        }
    }

    /// Evaluates the term of the request's expression.
    fn evaluate_constant(
        request: CheckerUnitView<'_, TestCheckerContext>,
        input: &ConstantTermInput<'_, std::convert::Infallible>,
    ) -> CheckerOutcome<bray_symbols::ConstantValueId, std::convert::Infallible> {
        let term = match DefaultConstantChecker.check_constant_term(request, input) {
            CheckerOutcome::Complete(term) => term,
            CheckerOutcome::Cancelled => return CheckerOutcome::Cancelled,
            CheckerOutcome::UpstreamFailure(error) => match error {},
        };

        let root = input.root().unwrap_or_else(|| match request.root() {
            crate::CheckerUnitRoot::Expression(root) => root,
            root => panic!("a constant has one expression, found {root:?}"),
        });

        let ty = input.expression_types().expression(root).expect("the constant is checked").ty();

        let (term, mut diagnostics) = term.into_parts();

        let value = match term {
            _ if diagnostics.has_errors() => None,
            ConstantForm::Code(inexpressible) => {
                diagnostics.add(inexpressible);

                None
            }
            ConstantForm::Term(term) => {
                let resolver = UnusedTemplateResolver;
                let span = crate::diagnostic::expression_span(request, root);

                match crate::evaluate_constant_term(request.context(), term, ty, &resolver, Some(span)) {
                    CheckerOutcome::Complete(evaluated) => {
                        let (value, problems) = evaluated.into_parts();

                        diagnostics = diagnostics.merged(&problems);

                        value.map(|value| value.value())
                    }
                    CheckerOutcome::Cancelled => return CheckerOutcome::Cancelled,
                    CheckerOutcome::UpstreamFailure(error) => match error {},
                }
            }
        };

        let value = value.unwrap_or_else(|| {
            semantic_values()
                .intern_constant_value(ConstantValueData::new(ty, ConstantValueKind::Error))
                .expect("a failed constant has a recovery value")
        });

        CheckerOutcome::complete(value, diagnostics)
    }

    fn literal_unit(
        unit: BoundUnitId,
        source: &str,
        kind: BoundLiteralKind,
    ) -> (BoundUnit, BoundExpressionId, TestCheckerContext) {
        expression_unit(unit, source, |tree, origins, _| {
            let literal = first_literal(origins);

            push_expression(
                tree,
                BoundExpression::Literal(BoundLiteralExpression::new(
                    literal.origin,
                    literal.spelling_range,
                    kind,
                    None,
                    false,
                )),
            )
        })
    }

    fn expression_unit(
        unit: BoundUnitId,
        source_text: &str,
        build: impl FnOnce(&mut BoundTreeBuilder, &[LiteralSource], BoundNodeOrigin) -> BoundExpressionId,
    ) -> (BoundUnit, BoundExpressionId, TestCheckerContext) {
        let source = snapshot(source_text);
        let parsed = parse_source_unit(&source);

        assert!(parsed.diagnostics().is_empty());

        let literals = bray_testing::syntax_descendants::<LiteralExpressionSyntax>(parsed.source_unit());

        let origins = literals
            .iter()
            .map(|literal| {
                let origin = BoundNodeOrigin::source(SyntaxAnchor::from_node(literal));

                let Some(token) = literal.literal_token() else {
                    panic!("parsed literal expression must contain its token");
                };

                LiteralSource {
                    origin,
                    spelling_range: source.layout().stable_range(token.range()),
                }
            })
            .collect::<Vec<_>>();

        let key = constant_key(parsed.source_unit());

        let mut tree = BoundTreeBuilder::new(unit);

        let root = build(&mut tree, &origins, BoundNodeOrigin::source(key.source()));
        let local_symbols = local_symbols(unit, &key);

        let unit = BoundUnit::new(key, tree.finish(), local_symbols, [], BoundUnitRoot::Expression(root));

        (unit, root, TestCheckerContext::with_source(source))
    }

    fn snapshot(text: &str) -> SourceSnapshot {
        let source = SourceSnapshot::new(
            SourceId::new(0),
            SourceIdentity::new(0),
            SourceOrigin::virtual_source("constant-evaluation-test"),
            SourceVersion::new(1),
            text,
        );

        match source {
            Ok(source) => source,
            Err(error) => panic!("test source must fit: {error:?}"),
        }
    }

    fn constant_key(source_unit: &bray_syntax::SourceUnitSyntax) -> BoundUnitKey {
        let declarations = discover_source_unit_declarations(source_unit);

        assert!(declarations.diagnostics().is_empty());

        let [part] = declarations.chunk().module_parts() else {
            panic!("test source must contain one module part");
        };

        let source_anchor = part.syntax_anchor();

        let Some(package) = PackageIdentity::try_new("example.package") else {
            panic!("test package identity must be non-empty");
        };

        let Ok(path) = ModulePathKey::try_new(["example"]) else {
            panic!("test module path must be non-empty");
        };

        let module = SymbolKey::module(SymbolRootKey::Package(package), path);

        let Some(owner) = SymbolKey::source_declaration(module, SymbolKind::Constant, DeclarationId::new(0)) else {
            panic!("constant symbols must be source-declared");
        };

        let Some(key) = BoundUnitKey::constant_template(owner, source_anchor) else {
            panic!("constants must support constant-template units");
        };

        key
    }

    fn local_symbols(unit: BoundUnitId, key: &BoundUnitKey) -> bray_symbols::LocalSymbolSnapshot {
        let region = LocalSymbolRegionId::new(unit.raw());

        let region_key = LocalSymbolRegionKey::try_new(
            key.declared_owner().clone(),
            LocalSymbolRegionRole::DeclarationQuery(SymbolQueryKind::ConstantDefinition),
            [key.source()],
            None,
        );

        let Some(region_key) = region_key else {
            panic!("constant test key must form a local symbol region");
        };

        let mut symbols = LocalSymbolSnapshotBuilder::new(region, region_key);

        if let Err(error) = symbols.push_scope(None, LocalScopeBoundary::Root, key.source()) {
            panic!("constant test root scope must validate: {error:?}");
        }

        symbols.finish()
    }

    fn build(
        unit: &BoundUnit,
        root: BoundExpressionId,
        context: &TestCheckerContext,
        expected: TypeId,
        limits: Option<ConstantEvaluationLimits>,
    ) -> (
        bray_bound_tree::CheckedExpressionTypes,
        bray_diagnostics::DiagnosticResult<bray_symbols::ConstantValueId>,
    ) {
        let types = checked_types(unit, root, context, expected);
        let selections = empty_selections(unit, &types);

        let mut input = ConstantTermInput::new(&types, &selections);

        if let Some(limits) = limits {
            input = input.with_limits(limits);
        }

        let entry = checker_entry(unit);

        let request = CheckerUnitView::new(unit, &entry, context);

        let outcome = evaluate_constant(request, &input);

        let Some(result) = outcome.into_result() else {
            panic!("constant evaluation must complete");
        };

        (types, result)
    }

    fn build_binary_failure(
        unit_id: BoundUnitId,
        source: &str,
        operator: BoundOperator,
        limits: ConstantEvaluationLimits,
    ) -> bray_diagnostics::DiagnosticResult<bray_symbols::ConstantValueId> {
        let (unit, root, context) = expression_unit(unit_id, source, |tree, origins, origin| {
            let operands = origins
                .iter()
                .map(|literal| {
                    push_expression(
                        tree,
                        BoundExpression::Literal(BoundLiteralExpression::new(
                            literal.origin,
                            literal.spelling_range,
                            BoundLiteralKind::Integer,
                            None,
                            false,
                        )),
                    )
                })
                .collect::<Vec<_>>();

            push_expression(
                tree,
                BoundExpression::Binary(BoundBinaryExpression::new(origin, operator, operands, None, false)),
            )
        });

        let expected = representation(&unit, &context, RepresentationRole::ScalarU16);

        let BoundExpression::Binary(binary) =
            unit.view().expression(root).unwrap_or_else(|| panic!("binary root must exist"))
        else {
            panic!("test root must be binary");
        };

        let mut entries = binary
            .operands()
            .iter()
            .copied()
            .map(|expression| (expression, expected))
            .collect::<Vec<_>>();

        entries.push((root, expected));

        let types = checked_expression_types(&unit, entries);

        let selections = bray_bound_tree::CheckedSemanticSelections::try_new(
            &unit,
            &types,
            [SemanticSelectionEntry::new(
                root,
                SemanticSelection::Operation(SelectedOperation::Operator {
                    target: OperatorTarget::BuiltIn(operator),
                    result_type: expected,
                }),
            )],
        )
        .unwrap_or_else(|error| panic!("binary selection must be valid: {error:?}"));

        let input = ConstantTermInput::new(&types, &selections).with_limits(limits);
        let entry = checker_entry(&unit);

        let request = CheckerUnitView::new(&unit, &entry, &context);

        evaluate_constant(request, &input)
            .into_result()
            .unwrap_or_else(|| panic!("binary evaluation must complete"))
    }

    fn build_unary_failure(
        unit_id: BoundUnitId,
        source: &str,
        operator: BoundOperator,
        limits: ConstantEvaluationLimits,
    ) -> bray_diagnostics::DiagnosticResult<bray_symbols::ConstantValueId> {
        let (unit, root, context) = expression_unit(unit_id, source, |tree, origins, origin| {
            let literal = first_literal(origins);

            let operand = push_expression(
                tree,
                BoundExpression::Literal(BoundLiteralExpression::new(
                    literal.origin,
                    literal.spelling_range,
                    BoundLiteralKind::Integer,
                    None,
                    false,
                )),
            );

            push_expression(
                tree,
                BoundExpression::Unary(BoundUnaryExpression::new(origin, operator, [operand], None, false)),
            )
        });

        let expected = representation(&unit, &context, RepresentationRole::ScalarU16);

        let BoundExpression::Unary(unary) =
            unit.view().expression(root).unwrap_or_else(|| panic!("unary root must exist"))
        else {
            panic!("test root must be unary");
        };

        let operand = unary
            .operands()
            .first()
            .copied()
            .unwrap_or_else(|| panic!("unary test must contain an operand"));

        let types = checked_expression_types(&unit, [(operand, expected), (root, expected)]);

        let selections = bray_bound_tree::CheckedSemanticSelections::try_new(
            &unit,
            &types,
            [SemanticSelectionEntry::new(
                root,
                SemanticSelection::Operation(SelectedOperation::Operator {
                    target: OperatorTarget::BuiltIn(operator),
                    result_type: expected,
                }),
            )],
        )
        .unwrap_or_else(|error| panic!("unary selection must be valid: {error:?}"));

        let input = ConstantTermInput::new(&types, &selections).with_limits(limits);
        let entry = checker_entry(&unit);

        let request = CheckerUnitView::new(&unit, &entry, &context);

        evaluate_constant(request, &input)
            .into_result()
            .unwrap_or_else(|| panic!("unary evaluation must complete"))
    }

    fn checked_expression_types(
        unit: &BoundUnit,
        entries: impl IntoIterator<Item = (BoundExpressionId, TypeId)>,
    ) -> bray_bound_tree::CheckedExpressionTypes {
        bray_bound_tree::CheckedExpressionTypes::new(
            unit.unit(),
            unit.key().kind(),
            entries.into_iter().map(|(expression, ty)| {
                bray_bound_tree::ExpressionTypeEntry::new(
                    expression,
                    bray_bound_tree::ExpressionTypeResult::new(ty, bray_bound_tree::ExpressionTypeStatus::Valid),
                )
            }),
        )
    }

    fn check_term(
        unit: &BoundUnit,
        root: BoundExpressionId,
        context: &TestCheckerContext,
        expected: TypeId,
    ) -> bray_diagnostics::DiagnosticResult<bray_symbols::ConstantTermId> {
        let types = checked_types(unit, root, context, expected);
        let selections = empty_selections(unit, &types);
        let input = ConstantTermInput::new(&types, &selections);
        let entry = checker_entry(unit);

        let request = CheckerUnitView::new(unit, &entry, context);

        let outcome = DefaultConstantChecker.check_constant_term(request, &input);

        let Some(result) = outcome.into_result() else {
            panic!("constant checking must complete");
        };

        result.map(|form| held_term(&form))
    }

    fn empty_selections(
        unit: &BoundUnit,
        types: &bray_bound_tree::CheckedExpressionTypes,
    ) -> bray_bound_tree::CheckedSemanticSelections {
        match bray_bound_tree::CheckedSemanticSelections::try_new(unit, types, []) {
            Ok(selections) => selections,
            Err(error) => panic!("empty semantic selections must be valid: {error:?}"),
        }
    }

    fn checked_types(
        unit: &BoundUnit,
        root: BoundExpressionId,
        context: &TestCheckerContext,
        expected: TypeId,
    ) -> bray_bound_tree::CheckedExpressionTypes {
        let input = ExpressionTypeInput::new().with_expectations([ExpressionTypeExpectation::new(root, expected)]);

        let entry = checker_entry(unit);

        let request = CheckerUnitView::new(unit, &entry, context);

        let outcome = crate::typing::inference::check_expression_types(request, &input);

        let Some(result) = outcome.into_result() else {
            panic!("constant expression typing must complete");
        };

        assert!(result.diagnostics().is_empty());

        result.into_parts().0
    }

    fn checker_entry(unit: &BoundUnit) -> SemanticUnitContext {
        let owner = AnySymbolId::from(ConstantSymbolId::from_symbol_id(SymbolId::new(0)));

        SemanticUnitContext::ConstantTemplate(DeclaredUnitContext::new(unit.key().clone(), owner, owner))
    }

    fn representation(unit: &BoundUnit, context: &TestCheckerContext, role: RepresentationRole) -> TypeId {
        let entry = checker_entry(unit);

        let request = CheckerUnitView::new(unit, &entry, context);

        representation_type(request, role)
    }

    fn constant_value(id: bray_symbols::ConstantValueId) -> std::sync::Arc<ConstantValueData> {
        semantic_values().shared_constant_value_data(id)
    }

    fn first_literal(origins: &[LiteralSource]) -> LiteralSource {
        let Some(origin) = origins.first() else {
            panic!("test source must contain a literal origin");
        };

        *origin
    }

    fn first_origin(origins: &[LiteralSource]) -> BoundNodeOrigin {
        first_literal(origins).origin
    }

    fn target_profile_32() -> TargetProfile {
        let Some(identity) = TargetIdentity::try_new("i686-unknown-linux-gnu") else {
            panic!("test target identity must be valid");
        };

        let pointer_width = NonZeroU16::new(32).unwrap_or(NonZeroU16::MIN);

        let Ok(machine) = TargetMachineProperties::try_new(
            TargetArchitecture::X86,
            ObjectFormat::Elf,
            Endianness::Little,
            pointer_width,
            NonZeroU32::new(4).unwrap_or(NonZeroU32::MIN),
            NonZeroU32::new(16).unwrap_or(NonZeroU32::MIN),
        ) else {
            panic!("test target machine must be valid");
        };

        match TargetProfile::try_new(
            identity,
            machine,
            match bray_target::TargetProperties::try_portable(
                "unknown",
                "linux",
                "gnu",
                "gnu",
                bray_target::TargetCDataModel::try_native(
                    bray_target::TargetScalarKind::I8,
                    bray_target::TargetScalarKind::I64,
                    bray_target::TargetScalarKind::U64,
                    bray_target::TargetScalarKind::I32,
                    None,
                )
                .unwrap_or_else(|| panic!("constant-evaluation test C data model must be valid")),
            ) {
                Some(data_model) => data_model,
                None => panic!("constant-evaluation test target properties must be valid"),
            },
        ) {
            Ok(profile) => profile,
            Err(error) => panic!("constant-evaluation test target must be valid: {error:?}"),
        }
    }

    #[derive(Clone, Copy)]
    struct LiteralSource {
        origin: BoundNodeOrigin,
        spelling_range: bray_source::StableRange,
    }
}
