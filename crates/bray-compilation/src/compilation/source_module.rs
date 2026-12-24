use bray_declarations::DeclarationRecord;
use bray_symbols::{ModuleSymbol, SymbolGraph};

use super::Compilation;
use crate::compilation::{ProductDataKind, ProductQueryContext, ProductQueryFailure};
use crate::fact::FactQueryError;

impl Compilation {
    pub(in crate::compilation) fn source_module_for_declaration<'symbols>(
        &self,
        symbols: &'symbols SymbolGraph,
        declaration: &DeclarationRecord,
    ) -> Result<&'symbols ModuleSymbol, FactQueryError> {
        if let Some(symbol) = symbols.symbol_for_declaration(declaration.id()) {
            return Ok(symbols
                .containing_module(symbol)
                .expect("source declaration symbol belongs to a logical module"));
        }

        let container_id = declaration.owning_container();

        let container = self
            .product_source_graph()?
            .declarations()
            .container(container_id)
            .ok_or_else(|| {
                ProductQueryFailure::missing(
                    ProductQueryContext::Container(container_id),
                    ProductDataKind::DeclarationContainer,
                )
            })?;

        // A module without a name has no path, but every module symbol has a part.
        container
            .module_parts()
            .first()
            .and_then(|part| symbols.module_for_part(*part))
            .ok_or_else(|| {
                ProductQueryFailure::missing(ProductQueryContext::Container(container_id), ProductDataKind::Module)
                    .into()
            })
    }
}
