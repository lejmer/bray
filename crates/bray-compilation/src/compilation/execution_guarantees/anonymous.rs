use bray_bound_tree::{BoundReferenceTarget, BoundUnit, BoundUnitKey, BoundUnitRoot};

use crate::compilation::Compilation;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    pub(in crate::compilation) fn execution_unit_inputs(
        &self,
        owner: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Vec<BoundReferenceTarget>, FactQueryError> {
        if owner.has_local_inputs() {
            let bound = self.bound_unit_with_cancellation(owner.clone(), cancellation)?;

            return Ok(local_unit_inputs(bound.result().value()));
        }

        if owner.kind() == bray_bound_tree::BoundUnitKind::RuntimeDefault {
            return Ok(self
                .default_template_inputs(owner, cancellation)?
                .into_iter()
                .filter_map(|input| input.target)
                .collect());
        }

        if owner.kind() != bray_bound_tree::BoundUnitKind::AnonymousCallable {
            let symbol = self
                .symbol_graph()?
                .symbol_for_key(owner.declared_owner())
                .expect("checked unit retains its declaration owner");

            return self.execution_callable_inputs(symbol, cancellation);
        }

        let bound = self.bound_unit_with_cancellation(owner.clone(), cancellation)?;

        let BoundUnitRoot::AnonymousCallable { callable, .. } = bound.result().value().root() else {
            panic!("anonymous contract owner retains its own callable root");
        };

        Ok(bound
            .result()
            .value()
            .local_symbols()
            .anonymous_callable(callable)
            .expect("anonymous body owns its parameter identities")
            .parameters()
            .iter()
            .map(|parameter| BoundReferenceTarget::Local((*parameter).into()))
            .collect())
    }
}

/// Returns the inputs of a unit whose inputs are its own local symbols, in order.
pub(in crate::compilation) fn local_unit_inputs(unit: &BoundUnit) -> Vec<BoundReferenceTarget> {
    unit.local_symbols()
        .contract_inputs()
        .into_iter()
        .map(|input| BoundReferenceTarget::Local(input.id().into()))
        .collect()
}
