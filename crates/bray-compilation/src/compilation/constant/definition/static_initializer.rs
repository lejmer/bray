use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_bound_tree::CheckedTemplateKind;
use bray_checker::{
    ConstantEvaluationLimits, EvaluatedConstantCall, TemplateSource, evaluate_static_initializer_template,
};
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_source::SourceSpan;
use bray_symbols::{
    GenericSubstitutionId, StaticInstanceTemplateQuery, StaticStorageDuration, StaticSymbolId, SymbolQueryRequest,
};

use crate::compilation::Compilation;
use crate::compilation::binder::{
    binding_query_error, has_visible_generic_parameters, imported_declaration_template, visible_generic_parameters,
};
use crate::compilation::checker::checker_result;
use crate::compilation::constant::call::CompilationConstantTemplateResolver;
use crate::compilation::substitution::empty_substitution;
use crate::compilation::template::generic_template_inputs;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Returns why a non-generic static has no initial value. A generic static gets its value where it's used.
    pub(in crate::compilation) fn static_initial_value_diagnostics(
        &self,
        declaration: StaticSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let template = self.static_instance_template(declaration)?;

        if template.diagnostics().has_errors()
            || has_visible_generic_parameters(self.symbol_graph()?, declaration.into())
        {
            return Ok(DiagnosticBag::new());
        }

        // A syntax error in the initializer has its own report.
        if self
            .static_initializer_key(declaration)?
            .is_some_and(|key| key.source().syntax().is_recovered())
        {
            return Ok(DiagnosticBag::new());
        }

        let Some(ty) = self.resolve_declared_type(template.value().declared_type(), cancellation)? else {
            return Ok(DiagnosticBag::new());
        };

        let substitution = empty_substitution(self.semantic_value_store()?, declaration.into())?;

        let evaluated = self.evaluate_static_initializer(
            declaration,
            substitution,
            template.value().duration(),
            ty,
            ConstantEvaluationLimits::default(),
            cancellation,
        )?;

        Ok(evaluated.diagnostics().clone())
    }

    /// Returns the value of a static. An initializer that needs code with an error has none, and that code has the report.
    pub(in crate::compilation) fn evaluate_static_initializer(
        &self,
        declaration: StaticSymbolId,
        substitution: GenericSubstitutionId,
        duration: StaticStorageDuration,
        result_type: bray_symbols::TypeId,
        limits: ConstantEvaluationLimits,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<Option<EvaluatedConstantCall>>, FactQueryError> {
        let binding = self.binding_context(cancellation)?;

        let kind = match duration {
            StaticStorageDuration::Product => CheckedTemplateKind::ProductStaticInitializer,
            StaticStorageDuration::ExactThread => CheckedTemplateKind::ThreadLocalStaticInitializer,
        };

        let mut sources: Box<[SourceSpan]> = Box::new([]);

        let (template, span) = if let Some(key) = self.static_initializer_key(declaration)? {
            let declared = binding
                .resolve_symbol_query(SymbolQueryRequest::<StaticInstanceTemplateQuery>::new(declaration))
                .map_err(binding_query_error)?;

            let span = SourceSpan::new(key.source().syntax().source_id(), key.source().syntax().range());

            let template = if declared.diagnostics().has_errors() {
                DiagnosticResult::new(None, declared.diagnostics().clone())
            } else {
                let inputs =
                    generic_template_inputs(self, visible_generic_parameters(binding.symbols(), declaration.into()))?;

                let expression = key.source().syntax();

                self.checked_source_template(key, kind, expression, inputs, cancellation)?
                    .map(|built| {
                        built.map(|built| {
                            sources = built.sources;

                            built.template
                        })
                    })
            };

            (template, Some(span))
        } else {
            let address = binding
                .imported_semantic_address(declaration.into())
                .map_err(binding_query_error)?
                .expect("imported static initialization retains its checked semantic address");

            let template = imported_declaration_template(&binding, address, kind)
                .map_err(binding_query_error)?
                .map(|template| template.map(|template| template.template().clone()));

            let span = self
                .dependency_interface_input(address.interface())
                .and_then(crate::request::DependencyInterfaceInput::dependency_span);

            (template, span)
        };

        let (template, mut diagnostics) = template.into_parts();

        let Some(template) = template.filter(|_| !diagnostics.has_errors()) else {
            return Ok(DiagnosticResult::new(None, diagnostics));
        };

        let context = self.checker_context(cancellation)?;
        let resolver = CompilationConstantTemplateResolver::new(self, cancellation);

        let (value, errors) = checker_result(evaluate_static_initializer_template(
            &context,
            &template,
            kind,
            substitution,
            result_type,
            &resolver,
            span.map_or_else(TemplateSource::default, |span| TemplateSource::new(span, &sources)),
            limits,
        ))?
        .into_parts();

        diagnostics.add_range(errors);

        Ok(DiagnosticResult::new(value, diagnostics))
    }
}
