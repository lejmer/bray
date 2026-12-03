use bray_symbols::SemanticValueStore;

use crate::InterfaceSemantics;

use super::{InterfaceSemanticInternError, InterfaceSymbolResolver, InternState};

impl InternState<'_> {
    pub(super) fn intern_constant_values(
        &mut self,
        semantics: &InterfaceSemantics,
        store: &SemanticValueStore,
        symbols: &impl InterfaceSymbolResolver,
    ) -> Result<(), InterfaceSemanticInternError> {
        for (index, input) in semantics.constant_values.iter().enumerate() {
            if self.constant_values[index].is_some() {
                continue;
            }

            if let Some(data) = self.convert_value(input, symbols)? {
                self.constant_values[index] = Some(store.intern_constant_value(data)?);
            }
        }

        Ok(())
    }

    pub(super) fn intern_constant_terms(
        &mut self,
        semantics: &InterfaceSemantics,
        store: &SemanticValueStore,
        symbols: &impl InterfaceSymbolResolver,
    ) -> Result<(), InterfaceSemanticInternError> {
        for (index, input) in semantics.constant_terms.iter().enumerate() {
            if self.constant_terms[index].is_some() {
                continue;
            }

            if let Some(data) = self.convert_value(input, symbols)? {
                self.constant_terms[index] = Some(store.intern_constant_term(data)?);
            }
        }

        Ok(())
    }
}
