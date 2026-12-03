use bray_symbols::SemanticValueStore;

use crate::InterfaceSemantics;

use super::{InterfaceSemanticInternError, InterfaceSymbolResolver, InternState};

impl InternState<'_> {
    pub(super) fn intern_types(
        &mut self,
        semantics: &InterfaceSemantics,
        store: &SemanticValueStore,
        symbols: &impl InterfaceSymbolResolver,
    ) -> Result<(), InterfaceSemanticInternError> {
        for (index, input) in semantics.types.iter().enumerate() {
            if self.types[index].is_some() {
                continue;
            }

            if let Some(data) = self.convert_value(input, symbols)? {
                self.types[index] = Some(store.intern_type(data)?);
            }
        }

        Ok(())
    }
}
