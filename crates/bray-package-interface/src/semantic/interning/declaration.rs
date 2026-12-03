use bray_symbols::{GenericConstraintTemplate, GenericDeclarationTemplate};

use super::{
    ImportedGenericDeclaration, InterfaceSemanticInternError, InterfaceSymbolResolver, InternState,
};
use crate::InterfaceSemantics;
use crate::semantic::model::ImportedConstraint;

impl InternState<'_> {
    pub(super) fn convert_generic_declarations(
        &self,
        semantics: &InterfaceSemantics,
        symbols: &impl InterfaceSymbolResolver,
        constraints: &[ImportedConstraint],
    ) -> Result<Vec<ImportedGenericDeclaration>, InterfaceSemanticInternError> {
        let declarations = self.convert_records(&semantics.generic_declarations, symbols)?;

        Ok(declarations
            .into_iter()
            .map(|input| {
                let constraints = constraints
                    .iter()
                    .filter(|constraint| constraint.owner == input.owner)
                    .map(|constraint| GenericConstraintTemplate::Resolved(constraint.constraint));

                ImportedGenericDeclaration {
                    owner: input.owner,
                    declaration: GenericDeclarationTemplate::new(
                        input.owner,
                        input.parameters.iter().copied(),
                        constraints,
                    ),
                }
            })
            .collect())
    }
}
