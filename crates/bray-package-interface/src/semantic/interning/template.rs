use bray_bound_tree::CheckedTemplate;

use crate::{InterfaceCheckedTemplate, InterfaceSemantics};

use super::common::invalid_symbol;
use super::{InterfaceSemanticInternError, InterfaceSymbolResolver, InternState};
use crate::semantic::model::ImportedDeclarationTemplate;

impl InternState<'_> {
    pub(super) fn convert_declaration_templates(
        &self,
        semantics: &InterfaceSemantics,
        symbols: &impl InterfaceSymbolResolver,
    ) -> Result<Vec<ImportedDeclarationTemplate>, InterfaceSemanticInternError> {
        semantics
            .declaration_templates
            .iter()
            .map(|declaration| {
                let record = self.convert_record(declaration, symbols)?;

                if !record.kind().accepts_owner(record.owner.kind()) {
                    return Err(invalid_symbol(&declaration.owner));
                }

                Ok(record)
            })
            .collect()
    }

    pub(super) fn convert_template(
        &self,
        template: &InterfaceCheckedTemplate,
        symbols: &impl InterfaceSymbolResolver,
    ) -> Result<CheckedTemplate, InterfaceSemanticInternError> {
        self.convert_record(template, symbols)
    }
}
