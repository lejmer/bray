use bray_bound_tree::{AnyBoundNodeId, BoundExpressionId, BoundReferenceTarget, BoundUnit, CheckedSemanticSelections};
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{AnyConstantDefinitionId, AnyLocalSymbolId, AnySymbolId, ConstantTermData, ConstantTermId};

use crate::compilation::Compilation;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Resolves the constants that an expression names to their terms, with the errors of the constants around it.
    pub(in crate::compilation) fn symbolic_references(
        &self,
        bound: &BoundUnit,
        selections: &CheckedSemanticSelections,
        root: impl Into<AnyBoundNodeId>,
        cancellation: &CancellationToken,
    ) -> Result<(Vec<(BoundExpressionId, ConstantTermId)>, DiagnosticBag), FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut diagnostics = DiagnosticBag::new();

        let references =
            super::super::support::collect_constant_references_from(bound, selections, root, |_, target, instance| {
                if let Some(reference) = instance {
                    return Ok(Some(reference));
                }

                match target {
                    BoundReferenceTarget::Surface(AnySymbolId::GenericConstParameter(parameter)) => values
                        .intern_constant_term(ConstantTermData::Parameter(parameter))
                        .map(Some)
                        .map_err(FactQueryError::SemanticValueStore),
                    BoundReferenceTarget::Surface(symbol) => {
                        let Some(definition) = AnyConstantDefinitionId::try_from_any(symbol) else {
                            return Ok(None);
                        };

                        self.constant_reference_term(definition.into_any()).map(Some)
                    }
                    BoundReferenceTarget::Local(AnyLocalSymbolId::Constant(constant)) => self
                        .block_constant_term(bound, constant, cancellation, &mut diagnostics)
                        .map(Some),
                    BoundReferenceTarget::Local(_) => Ok(None),
                    BoundReferenceTarget::Entry(_) => panic!("a constant reference names a declaration, not `old`"),
                }
            })?;

        Ok((references, diagnostics))
    }
}
