//! Checks one declaration without the rest of its package.

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::BoundUnitKey;
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{AnySymbolId, CallableContractsQuery, CallableSymbolId, ImplementationSymbolId, SymbolQueryRequest};

use super::publication::ordered_diagnostic_collections;
use crate::compilation::Compilation;
use crate::fact::{FactQueryError, publish_diagnostics};

impl Compilation {
    /// Returns the diagnostics of the declaration that owns a unit, and of the declarations inside it.
    ///
    /// A check of the package also checks every other declaration. For the production sources that takes minutes, so
    /// this checks only the one declaration. It leaves out what concerns several declarations at once: overload
    /// families, overlapping implementations, names shared with foreign code, and unused `using` declarations.
    pub(crate) fn declaration_check_diagnostics(&self, unit: &BoundUnitKey) -> Result<DiagnosticBag, FactQueryError> {
        let cancellation = &self.state.cancellation;
        let symbols = self.symbol_graph()?;

        let owner = symbols
            .symbol_for_key(unit.declared_owner())
            .expect("a unit belongs to a declared symbol");

        let declaration = symbols
            .declaration_syntax_anchor(owner)
            .expect("a source unit belongs to a source declaration");

        let is_inside =
            |source, range| source == declaration.source_id() && declaration.full_range().contains_range(range);

        let mut bags = vec![
            self.source_diagnostics().clone(),
            self.syntax_tree_result().diagnostics().clone(),
        ];

        if self.admits_semantic_analysis() {
            let recursive = self.recursive_conditions(cancellation)?;

            if recursive.is_empty() {
                let units = self
                    .declared_unit_keys()?
                    .iter()
                    .filter(|key| {
                        let source = key.source().syntax();

                        is_inside(source.source_id(), source.range())
                    })
                    .cloned()
                    .collect::<Vec<_>>();

                let declarations = self
                    .product_source_graph()?
                    .declarations()
                    .declarations()
                    .iter()
                    .filter(|declaration| {
                        let source = declaration.syntax_anchor();

                        is_inside(source.source_id(), source.range())
                    })
                    .filter_map(|declaration| symbols.symbol_for_declaration(declaration.id()));

                for declaration in declarations {
                    bags.extend(self.surface_diagnostics(declaration)?);
                }

                if let Some(implementation) = symbols
                    .containing_symbol(owner)
                    .and_then(ImplementationSymbolId::try_from_any)
                    .filter(|implementation| !matches!(implementation, ImplementationSymbolId::Inherent(_)))
                {
                    bags.push(self.trait_implementation_conformance(implementation)?.diagnostics().clone());
                }

                let mut pending = units.clone();

                while let Some(key) = pending.pop() {
                    let (sources, nested) = self.semantic_unit_diagnostic_work(&key, cancellation)?;

                    bags.extend(sources);
                    pending.extend(nested.into_iter().map(|(_, _, _, key)| key));
                }

                for unit in &units {
                    bags.push(self.execution_root_diagnostics(unit, cancellation)?);
                }

                bags.push(self.recursion_errors(&units, cancellation)?);
            } else {
                bags.push(recursive);
            }
        }

        let published = publish_diagnostics(self.state.fact_runtime.profile(), ordered_diagnostic_collections(&bags));

        let mut found = DiagnosticBag::new();

        for diagnostic in published.iter() {
            if diagnostic
                .primary_span()
                .is_some_and(|span| is_inside(span.source_id(), span.range()))
            {
                found.add(diagnostic.clone());
            }
        }

        Ok(found)
    }

    /// Checks what a declaration writes outside its body.
    fn surface_diagnostics(&self, declaration: AnySymbolId) -> Result<Vec<DiagnosticBag>, FactQueryError> {
        let cancellation = &self.state.cancellation;

        let mut bags = vec![
            self.declared_type_diagnostics(declaration, cancellation)?,
            self.constraint_type_diagnostics(declaration, cancellation)?,
        ];

        if let Some(callable) = CallableSymbolId::try_from_any(declaration) {
            let contracts = self
                .binding_context(cancellation)?
                .resolve_symbol_query(SymbolQueryRequest::<CallableContractsQuery>::new(callable))
                .map_err(crate::compilation::binder::binding_query_error)?;

            bags.push(contracts.diagnostics().clone());
            bags.push(self.signature_type_diagnostics(callable, cancellation)?);
        }

        Ok(bags)
    }
}
