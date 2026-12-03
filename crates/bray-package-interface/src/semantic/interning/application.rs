use bray_symbols::SemanticValueStore;

use crate::InterfaceSemantics;

use super::{InterfaceSemanticInternError, InterfaceSymbolResolver, InternState};

impl InternState<'_> {
    pub(super) fn intern_substitutions(
        &mut self,
        semantics: &InterfaceSemantics,
        store: &SemanticValueStore,
        symbols: &impl InterfaceSymbolResolver,
    ) -> Result<(), InterfaceSemanticInternError> {
        for (index, input) in semantics.substitutions.iter().enumerate() {
            if self.substitutions[index].is_some() {
                continue;
            }

            if let Some(data) = self.convert_value(input, symbols)? {
                let data = data.checked().map_err(|_| InterfaceSemanticInternError::UnresolvedValueGraph)?;

                self.substitutions[index] = Some(store.intern_generic_substitution(data)?);
            }
        }

        Ok(())
    }

    pub(super) fn intern_trait_applications(
        &mut self,
        semantics: &InterfaceSemantics,
        store: &SemanticValueStore,
        symbols: &impl InterfaceSymbolResolver,
    ) -> Result<(), InterfaceSemanticInternError> {
        for (index, input) in semantics.trait_applications.iter().enumerate() {
            if self.trait_applications[index].is_some() {
                continue;
            }

            if let Some(data) = self.convert_value(input, symbols)? {
                self.trait_applications[index] = Some(store.intern_trait_application(data)?);
            }
        }

        Ok(())
    }

    pub(super) fn intern_callable_instances(
        &mut self,
        semantics: &InterfaceSemantics,
        store: &SemanticValueStore,
        symbols: &impl InterfaceSymbolResolver,
    ) -> Result<(), InterfaceSemanticInternError> {
        for (index, input) in semantics.callable_instances.iter().enumerate() {
            if self.callable_instances[index].is_some() {
                continue;
            }

            if let Some(data) = self.convert_value(input, symbols)? {
                self.callable_instances[index] = Some(store.intern_callable_instance(data)?);
            }
        }

        Ok(())
    }

    pub(super) fn intern_implementation_instances(
        &mut self,
        semantics: &InterfaceSemantics,
        store: &SemanticValueStore,
        symbols: &impl InterfaceSymbolResolver,
    ) -> Result<(), InterfaceSemanticInternError> {
        for (index, input) in semantics.implementation_instances.iter().enumerate() {
            if self.implementation_instances[index].is_some() {
                continue;
            }

            if let Some(data) = self.convert_value(input, symbols)? {
                self.implementation_instances[index] = Some(store.intern_implementation_instance(data)?);
            }
        }

        Ok(())
    }
}
