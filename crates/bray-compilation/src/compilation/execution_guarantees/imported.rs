use bray_binder::SymbolQueryProvider;
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{CallableContractsQuery, CallableExecutionContract, CallableInstanceData, SymbolQueryRequest};

use crate::compilation::Compilation;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    pub(in crate::compilation) fn imported_execution_contract(
        &self,
        callable: CallableInstanceData,
        diagnostics: &mut DiagnosticBag,
        cancellation: &CancellationToken,
    ) -> Result<CallableExecutionContract, FactQueryError> {
        let context = self.binding_context(cancellation)?;

        let contract = context
            .resolve_symbol_query(SymbolQueryRequest::<CallableContractsQuery>::new(
                callable.definition().callable_symbol(),
            ))
            .map_err(crate::compilation::binder::binding_query_error)?;

        diagnostics.add_range(contract.diagnostics().iter().cloned());

        let values = self.semantic_value_store()?;

        values
            .substitute_value(contract.value().execution_contract(), callable.substitution())
            .map_err(FactQueryError::SemanticValueStore)
    }
}
