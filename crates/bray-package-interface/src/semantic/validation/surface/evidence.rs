use std::collections::BTreeSet;

use bray_symbols::{CallableExecutionObligation, CallableExecutionOrigin, ExecutionProperty, SymbolOrdinal};

use super::execution::{invalid, precondition_terms};
use super::reference::reference_owner;
use crate::{
    InterfaceCallableContract, InterfaceCallableSignature, InterfaceSemantics, InterfaceSymbolReference, InterfaceType,
    InterfaceValidationError, PackageInterfaceSurface,
};

type Obligation = CallableExecutionObligation<SymbolOrdinal>;

impl InterfaceSemantics {
    /// Checks one piece of evidence against the rules of its origin. Returns its proof-graph
    /// edges when the evidence joins this package's proof graph.
    pub(super) fn validate_evidence_origin(
        &self,
        contract: &InterfaceCallableContract,
        signature: &InterfaceCallableSignature,
        proof: &bray_symbols::CallableExecutionEvidence<crate::InterfaceIds>,
        dependencies: BTreeSet<(u32, Obligation)>,
        surface: &PackageInterfaceSurface,
    ) -> Result<Option<BTreeSet<(u32, Obligation)>>, InterfaceValidationError> {
        match proof.origin {
            CallableExecutionOrigin::CompilerIntrinsic => {
                if signature.signature().has_body()
                    || !proof.dependencies.is_empty()
                    || !matches!(
                        proof.obligation,
                        Obligation::Observation
                            | Obligation::Termination
                            | Obligation::FiniteIteration
                            | Obligation::Property(ExecutionProperty::Pure | ExecutionProperty::Total, _)
                    )
                {
                    return Err(invalid());
                }

                // The consumer resolves the exact recognized intrinsic before using this leaf.
                Ok(Some(dependencies))
            }
            CallableExecutionOrigin::Requirement => {
                if signature.signature().has_body()
                    || reference_owner(&contract.owner, surface)?.map(|owner| owner.kind())
                        != Some(bray_symbols::SymbolKind::Trait)
                    || !dependencies.is_empty()
                    || !proof.dependencies.is_empty()
                {
                    return Err(invalid());
                }

                Ok(None)
            }
            CallableExecutionOrigin::ForeignAssertion => {
                if signature.signature().has_body() || !proof.dependencies.is_empty() {
                    return Err(invalid());
                }

                let Some(InterfaceType::Callable(callable)) = signature
                    .signature()
                    .callable_type()
                    .to_index()
                    .and_then(|index| self.types.get(index))
                else {
                    return Err(invalid());
                };

                if callable.trust() != bray_symbols::CallableTrust::Trusted
                    || callable.phase_behaviors().deferred_execution().is_some()
                    || callable.abi() == bray_symbols::CallableAbi::Bray
                    || !contract.contract.invocation_behavior().trusted_capabilities().iter().any(|requirement| {
                        matches!(requirement.capability(), InterfaceSymbolReference::CompilerKnown(reference)
                            if matches!(reference.key().data(), bray_symbols::SymbolKeyData::CompilerKnownDeclaration { key, .. }
                                if key.as_str() == "ForeignCall"))
                    }) { return Err(invalid()); }

                Ok(Some(dependencies))
            }
            CallableExecutionOrigin::CheckedBody => {
                if !signature.signature().has_body() {
                    return Err(invalid());
                }

                Ok(Some(dependencies))
            }
        }
    }
}

/// Checks that every execution promise is backed by a declared domain with the same entry conditions.
pub(super) fn validate_promise_domains(
    contract: &InterfaceCallableContract,
    execution: &bray_symbols::CallableExecutionContract<crate::InterfaceIds>,
) -> Result<(), InterfaceValidationError> {
    let requirements = precondition_terms(contract);

    for promise in contract
        .contract
        .phase_behaviors()
        .phases()
        .flat_map(|behavior| behavior.execution_promises())
    {
        let mut entry = requirements.clone();

        for predicate in promise.entry() {
            entry.insert(predicate.condition().ok_or_else(invalid)?);
        }

        for property in promise.properties() {
            if !execution.domains.iter().any(|domain| {
                domain.properties.contains(property) && domain.entry.iter().copied().collect::<BTreeSet<_>>() == entry
            }) {
                return Err(invalid());
            }
        }
    }

    Ok(())
}
