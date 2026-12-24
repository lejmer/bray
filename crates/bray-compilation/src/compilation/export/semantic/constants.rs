use bray_package_interface::{
    DependencyInterfaceId, InterfaceConstantTermId, InterfaceConstantValueId, InterfaceSymbolReference,
};
use bray_symbols::{AnySymbolId, ConstantTermData, ConstantTermId, ConstantValueId, ConstantValueKind, SymbolKeyData};

use super::super::PackageInterfaceExportError;

use super::context::{SemanticExporter, export_acyclic_semantic_value};
use super::implementation::incomplete_type;
use super::templates::{incomplete, index};

impl<'a> SemanticExporter<'a> {
    pub(in crate::compilation::export) fn constant_term_id(
        &mut self,
        id: ConstantTermId,
    ) -> Result<InterfaceConstantTermId, PackageInterfaceExportError> {
        if let Some(id) = self.constant_term_ids.get(&id) {
            return Ok(*id);
        }

        export_acyclic_semantic_value!(
            self,
            active_constant_terms,
            id,
            bray_package_interface::InterfaceSemanticTableKind::ConstantTerm,
            {
                let term = match self.borrowed_term(id)? {
                    Some(term) => self.value(&term)?,
                    None => self.value(self.values.constant_term_data(id))?,
                };

                let exported = InterfaceConstantTermId::new(index(self.constant_terms.len())?);

                self.constant_terms.push(term);
                self.constant_term_ids.insert(id, exported);

                Ok(exported)
            }
        )
    }

    /// Returns a term for a borrow of a closed value, such as the argument of `equals(&2)`. An interface keeps no
    /// borrowed values, so the term states the value that the borrow reaches and the type of the borrow.
    fn borrowed_term(&self, id: ConstantTermId) -> Result<Option<ConstantTermData>, PackageInterfaceExportError> {
        let ConstantTermData::Value(value) = self.values.constant_term_data(id) else {
            return Ok(None);
        };

        let value = self.values.constant_value_data(*value);

        let ConstantValueKind::Borrowed(reached) = value.kind() else {
            return Ok(None);
        };

        let reached = self
            .values
            .intern_constant_term(ConstantTermData::Value(*reached))
            .map_err(|cause| super::super::fact_query_export_error(cause.into()))?;

        Ok(Some(ConstantTermData::typed(reached, value.ty())))
    }

    pub(in crate::compilation::export) fn constant_value_id(
        &mut self,
        id: ConstantValueId,
    ) -> Result<InterfaceConstantValueId, PackageInterfaceExportError> {
        if let Some(id) = self.constant_value_ids.get(&id) {
            return Ok(*id);
        }

        export_acyclic_semantic_value!(
            self,
            active_constant_values,
            id,
            bray_package_interface::InterfaceSemanticTableKind::ConstantValue,
            {
                let data = self.values.constant_value_data(id);

                assert!(
                    !matches!(data.kind(), ConstantValueKind::Borrowed(_) | ConstantValueKind::Place { .. }),
                    "constant observation reached materialized output"
                );

                if !data.kind().is_portable() {
                    return Err(incomplete_type());
                }

                let value = self.value(data)?;
                let exported = InterfaceConstantValueId::new(index(self.constant_values.len())?);

                self.constant_values.push(value);
                self.constant_value_ids.insert(id, exported);

                Ok(exported)
            }
        )
    }

    pub(in crate::compilation::export) fn symbol_reference(
        &self,
        symbol: AnySymbolId,
    ) -> Result<InterfaceSymbolReference, PackageInterfaceExportError> {
        if let Some(key) = self.keys.get(&symbol) {
            let id = self
                .surface
                .symbols()
                .symbol_by_external_key(key)
                .ok_or_else(|| incomplete(symbol))?;

            return Ok(InterfaceSymbolReference::Local(id));
        }

        let imported = if self.graph.symbol_key(symbol).is_none() {
            Some(
                self.compilation
                    .imported_symbol_skeleton_result()
                    .map_err(super::super::fact_query_export_error)?,
            )
        } else {
            None
        };

        let key = self.graph.symbol_key(symbol).or_else(|| {
            imported
                .and_then(|result| result.value().as_deref())
                .and_then(|symbols| symbols.symbol_key(symbol))
        });

        match key.map(|key| key.data()) {
            Some(SymbolKeyData::CompilerKnownDeclaration { .. }) | Some(SymbolKeyData::Synthesized(_)) => {
                let key = key.cloned().ok_or_else(|| incomplete(symbol))?;

                let reference =
                    bray_package_interface::CompilerKnownSymbolReference::try_new(key).unwrap_or_else(|error| {
                        panic!(
                            "export IncompletePublicDeclarationSemantics contract failed: declaration={:?}, cause={error:?}",
                            symbol.kind()
                        )
                    });

                Ok(InterfaceSymbolReference::CompilerKnown(reference))
            }
            Some(SymbolKeyData::External(key)) => {
                let dependency = self
                    .surface
                    .dependencies()
                    .iter()
                    .position(|dependency| dependency.package() == key.package_identity())
                    .and_then(|index| u32::try_from(index).ok())
                    .map(DependencyInterfaceId::new)
                    .ok_or_else(|| incomplete(symbol))?;

                Ok(InterfaceSymbolReference::Dependency { dependency, key: key.clone() })
            }
            _ => Err(incomplete(symbol)),
        }
    }
}
