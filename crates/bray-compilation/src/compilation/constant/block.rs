use bray_bound_tree::{BoundUnit, BoundUnitKey};
use bray_checker::ConstantReferenceResolution;
use bray_diagnostics::DiagnosticBag;
use bray_source::SourceSpan;
use bray_symbols::{ConstantTermId, GenericSubstitutionId, LocalConstantSymbolId, SelfTypeContext, TypeId};

use super::CompilationConstantTemplateResolver;
use crate::compilation::Compilation;
use crate::compilation::checker::checker_result;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Returns the checked symbolic term of a constant that a block declares.
    pub(in crate::compilation) fn block_constant_term(
        &self,
        unit: &BoundUnit,
        constant: LocalConstantSymbolId,
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<ConstantTermId, FactQueryError> {
        let (term, found) = self
            .embedded_unit_term(block_constant_key(unit, constant), cancellation)?
            .into_parts();

        diagnostics.extend(found.iter().cloned());

        Ok(term)
    }

    /// Returns the type of a constant that a block declares.
    pub(in crate::compilation) fn block_constant_type(
        &self,
        unit: &BoundUnit,
        constant: LocalConstantSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<TypeId, FactQueryError> {
        self.initializer_type(&block_constant_key(unit, constant), cancellation)
    }

    /// Resolves a constant that a block declares to its value, or to its term while it depends on a generic parameter.
    pub(in crate::compilation) fn block_constant_reference(
        &self,
        unit: &BoundUnit,
        constant: LocalConstantSymbolId,
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<ConstantReferenceResolution, FactQueryError> {
        let key = block_constant_key(unit, constant);

        let resolved = self.embedded_unit_term(key.clone(), cancellation).and_then(|term| {
            if !term.diagnostics().has_errors() && !self.semantic_value_store()?.constant_term_is_closed(*term.value())
            {
                return Ok(ConstantReferenceResolution::Term(*term.value()));
            }

            // Published query keys share the Arc-backed unit identity.
            let evaluated = self.embedded_constant_evaluation(key.clone(), cancellation)?;

            *diagnostics = diagnostics.merged(evaluated.result().diagnostics());

            Ok(ConstantReferenceResolution::Evaluated(evaluated.result().value().clone()))
        });

        match resolved {
            Err(FactQueryError::Cycle(_)) => {
                let syntax = key.source();

                Ok(ConstantReferenceResolution::Cycle { definition: Some(syntax.span()) })
            }
            resolved => resolved,
        }
    }

    /// Evaluates an open constant expression for the generic arguments of one instance and returns the errors.
    pub(in crate::compilation) fn instantiated_constant_diagnostics(
        &self,
        term: ConstantTermId,
        ty: TypeId,
        written_at: Option<SourceSpan>,
        substitution: GenericSubstitutionId,
        contextual_self: Option<(SelfTypeContext, TypeId)>,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let values = self.semantic_value_store()?;

        let mut term = values
            .substitute_constant_term(term, substitution)
            .map_err(FactQueryError::SemanticValueStore)?;

        let mut ty = values
            .substitute_type(ty, substitution)
            .map_err(FactQueryError::SemanticValueStore)?;

        if let Some((context, subject)) = contextual_self {
            term = values
                .substitute_contextual_self_in_constant_term(term, context, subject)
                .map_err(FactQueryError::SemanticValueStore)?;

            ty = values
                .substitute_contextual_self(ty, context, subject)
                .map_err(FactQueryError::SemanticValueStore)?;
        }

        if !values.constant_term_is_closed(term) {
            return Ok(DiagnosticBag::new());
        }

        let checker = self.checker_context(cancellation)?;
        let mut normalizer = bray_checker::TypeNormalizer::new(&checker, None);
        let ty = normalizer.normalize_type(ty).map_err(FactQueryError::from)?;
        let mut diagnostics = normalizer.take_diagnostics();

        let resolver = CompilationConstantTemplateResolver::new(self, cancellation);

        let evaluated =
            checker_result(bray_checker::evaluate_constant_term(&checker, term, ty, &resolver, written_at))?;

        diagnostics.extend(evaluated.diagnostics().iter().cloned());

        Ok(diagnostics)
    }
}

/// Returns the unit that holds the initializer of a constant visible in `unit`.
pub(in crate::compilation) fn block_constant_key(unit: &BoundUnit, constant: LocalConstantSymbolId) -> BoundUnitKey {
    let declaration = unit
        .local_symbols()
        .syntax_anchor(constant.into())
        .expect("a block constant retains its declaration");

    unit.key().block_constant(declaration)
}
