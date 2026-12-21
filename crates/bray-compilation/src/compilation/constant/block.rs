use bray_bound_tree::{BoundUnit, BoundUnitKey};
use bray_checker::ConstantReferenceResolution;
use bray_diagnostics::DiagnosticBag;
use bray_source::SourceSpan;
use bray_symbols::{ConstantTermId, GenericSubstitutionId, LocalConstantSymbolId, SelfTypeContext, TypeId};

use super::CompilationConstantTemplateResolver;
use super::definition::expression_root;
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
    ) -> Result<ConstantTermId, FactQueryError> {
        let published =
            self.symbolic_constant_term_with_cancellation(block_constant_key(unit, constant), cancellation)?;

        Ok(*published.result().value())
    }

    /// Returns the type of a constant that a block declares.
    pub(in crate::compilation) fn block_constant_type(
        &self,
        unit: &BoundUnit,
        constant: LocalConstantSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<TypeId, FactQueryError> {
        let key = block_constant_key(unit, constant);

        // Independently cached results retain the same Arc-backed unit identity.
        let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;
        let semantics = self.expression_semantics_with_cancellation(key, cancellation)?;

        Ok(semantics
            .result()
            .value()
            .types()
            .expression(expression_root(bound.result().value())?)
            .expect("a checked constant initializer retains its type")
            .ty())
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

        let resolved = self
            .symbolic_constant_term_with_cancellation(key.clone(), cancellation)
            .and_then(|term| {
                let term = term.result();

                if !term.diagnostics().has_errors()
                    && !self.semantic_value_store()?.constant_term_is_closed(*term.value())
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
                let syntax = key.source().syntax();

                Ok(ConstantReferenceResolution::Cycle {
                    definition: Some(SourceSpan::new(syntax.source_id(), syntax.range())),
                })
            }
            resolved => resolved,
        }
    }

    /// Resolves a constant that a block declares for the generic arguments of one instance.
    pub(in crate::compilation) fn instantiated_block_constant_reference(
        &self,
        unit: &BoundUnit,
        constant: LocalConstantSymbolId,
        substitution: GenericSubstitutionId,
        contextual_self: Option<(SelfTypeContext, TypeId)>,
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<ConstantReferenceResolution, FactQueryError> {
        let resolution = self.block_constant_reference(unit, constant, cancellation, diagnostics)?;

        let ConstantReferenceResolution::Term(term) = resolution else {
            return Ok(resolution);
        };

        let values = self.semantic_value_store()?;
        let syntax = block_constant_key(unit, constant).source().syntax();
        let ty = self.block_constant_type(unit, constant, cancellation)?;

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
            return Ok(ConstantReferenceResolution::Term(term));
        }

        let checker = self.checker_context(cancellation)?;
        let mut normalizer = bray_checker::TypeNormalizer::new(&checker, None);
        let ty = normalizer.normalize_type(ty).map_err(FactQueryError::from)?;

        diagnostics.extend(normalizer.take_diagnostics());

        let resolver = CompilationConstantTemplateResolver::new(self, cancellation);

        let evaluated = checker_result(bray_checker::evaluate_constant_term(
            &checker,
            term,
            ty,
            &resolver,
            Some(SourceSpan::new(syntax.source_id(), syntax.range())),
        ))?;

        diagnostics.extend(evaluated.diagnostics().iter().cloned());

        Ok(match evaluated.into_parts().0 {
            Some(evaluated) => ConstantReferenceResolution::Evaluated(evaluated),
            None => ConstantReferenceResolution::Term(term),
        })
    }
}

/// Returns the unit that holds the initializer of a constant visible in `unit`.
fn block_constant_key(unit: &BoundUnit, constant: LocalConstantSymbolId) -> BoundUnitKey {
    let declaration = unit
        .local_symbols()
        .syntax_anchor(constant.into())
        .expect("a block constant retains its declaration");

    unit.key().block_constant(declaration)
}
