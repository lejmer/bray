use bray_binder::BindingQueryContext;
use bray_checker::CheckerRequestContext;
use bray_diagnostics::DiagnosticResult;
use bray_symbols::TypeId;

use super::context::{CheckerQueryResult, CompilationCheckerContext, checker_query_error, checker_result};

impl CompilationCheckerContext<'_> {
    /// Evaluates the length of an array to an integer, if it is closed.
    pub(super) fn normalized_array_length(
        &self,
        term: bray_symbols::ConstantTermId,
        span: Option<bray_source::SourceSpan>,
    ) -> CheckerQueryResult<DiagnosticResult<bray_symbols::ConstantTermId>> {
        let values = self.semantic_values();

        let term = self
            .binding_context
            .compilation()
            .with_fixed_constants(term, self.binding_context.cancellation())
            .map_err(checker_query_error)?;

        if matches!(
            values.constant_term_data(term),
            bray_symbols::ConstantTermData::IntegerLiteral {
                ty: bray_symbols::TargetSizedIntegerType::Usize,
                ..
            }
        ) || !values.constant_term_is_closed(term)
        {
            return Ok(DiagnosticResult::without_diagnostics(term));
        }

        let resolver = crate::compilation::constant::CompilationConstantTemplateResolver::new(
            self.binding_context.compilation(),
            self.binding_context.cancellation(),
        )
        .with_implementation_witnesses(&self.implementation_witnesses);

        let result_type =
            bray_checker::representation_type_for_context(self, bray_compiler_known::RepresentationRole::ScalarUsize);

        let evaluated = checker_result(bray_checker::evaluate_constant_term(self, term, result_type, &resolver, span))
            .map_err(checker_query_error)?;

        Ok(evaluated.map(|evaluated| {
            let Some(evaluated) = evaluated else {
                return term;
            };

            let data = values.constant_value_data(evaluated.value());

            let bray_symbols::ConstantValueKind::Integer(value) = data.kind() else {
                panic!("checked array extent must retain its integer value: {term:?}");
            };

            // IntegerConstant shares its immutable arbitrary-precision value.
            values
                .intern_constant_term(bray_symbols::ConstantTermData::IntegerLiteral {
                    ty: bray_symbols::TargetSizedIntegerType::Usize,
                    value: value.clone(),
                })
                .expect("checked array extent retains a valid semantic value")
        }))
    }

    /// Evaluates the argument of a constant parameter to a value of the parameter's type, if both are closed.
    pub(super) fn normalized_constant_argument(
        &self,
        parameter: bray_symbols::GenericConstParameterSymbolId,
        substitution: bray_symbols::GenericSubstitutionId,
        contextual_self: Option<(bray_symbols::SelfTypeContext, TypeId)>,
        term: bray_symbols::ConstantTermId,
    ) -> CheckerQueryResult<DiagnosticResult<bray_symbols::ConstantTermId>> {
        let values = self.semantic_values();

        let term = self
            .binding_context
            .compilation()
            .with_fixed_constants(term, self.binding_context.cancellation())
            .map_err(checker_query_error)?;

        if matches!(values.constant_term_data(term), bray_symbols::ConstantTermData::Value(_))
            || !values.constant_term_is_closed(term)
        {
            return Ok(DiagnosticResult::without_diagnostics(term));
        }

        let compilation = self.binding_context.compilation();

        let (declared, mut diagnostics) = compilation
            .declared_constant_type(&self.binding_context, parameter.into(), self.binding_context.cancellation())
            .map_err(checker_query_error)?
            .into_parts();

        if diagnostics.has_errors() {
            return Ok(DiagnosticResult::new(term, diagnostics));
        }

        let ty = declared.expect("checked constant parameter retains its declared type");

        let ty = values
            .substitute_type(ty, substitution)
            .expect("constant parameter type uses established generic bindings");

        let ty = match contextual_self {
            Some((context, subject)) => values
                .substitute_contextual_self(ty, context, subject)
                .expect("constant parameter type retains selected Self"),
            None => ty,
        };

        let mut normalizer = bray_checker::TypeNormalizer::new(self, Some(substitution));
        let ty = normalizer.normalize_type(ty)?;

        diagnostics.extend(normalizer.take_diagnostics());

        if diagnostics.has_errors() || !values.type_is_concrete(ty) {
            return Ok(DiagnosticResult::new(term, diagnostics));
        }

        let resolver = crate::compilation::constant::CompilationConstantTemplateResolver::new(
            compilation,
            self.binding_context.cancellation(),
        );

        let evaluated = checker_result(bray_checker::evaluate_constant_term(self, term, ty, &resolver, None))
            .map_err(checker_query_error)?;

        diagnostics.extend(evaluated.diagnostics().iter().cloned());

        let normalized = evaluated.value().as_ref().map_or(term, |evaluated| {
            values
                .intern_constant_term(bray_symbols::ConstantTermData::Value(evaluated.value()))
                .expect("evaluated generic constant retains its materialized value")
        });

        Ok(DiagnosticResult::new(normalized, diagnostics))
    }
}
