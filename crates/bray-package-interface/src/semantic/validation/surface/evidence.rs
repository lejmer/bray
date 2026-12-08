use std::collections::BTreeSet;

use bray_symbols::{CallableExecutionObligation, CallableExecutionOrigin, ExecutionProperty, SymbolOrdinal};

use bray_diagnostics::{DiagnosticInterfaceSemanticRule as Rule, DiagnosticInterfaceSemanticSubject as Subject};

use super::execution::precondition_terms;
use super::reference::reference_owner;
use crate::semantic::codec::broken_rule;
use crate::semantic::validation::lookup::declaration_subject;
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
        let subject = declaration_subject(&contract.owner);
        let broken = |rule| Err(broken_rule(rule, subject));
        let has_body = signature.signature().has_body();

        match proof.origin {
            CallableExecutionOrigin::CompilerIntrinsic => {
                if has_body {
                    return broken(Rule::IntrinsicEvidenceWithBody);
                }

                if !proof.dependencies.is_empty() {
                    return broken(Rule::IntrinsicEvidenceWithDependencies);
                }

                if !matches!(
                    proof.obligation,
                    Obligation::Observation
                        | Obligation::Termination
                        | Obligation::FiniteIteration
                        | Obligation::Property(ExecutionProperty::Pure | ExecutionProperty::Total, _)
                ) {
                    return broken(Rule::IntrinsicEvidenceObligation);
                }

                // The consumer resolves the exact recognized intrinsic before using this leaf.
                Ok(Some(dependencies))
            }
            CallableExecutionOrigin::Requirement => {
                if has_body {
                    return broken(Rule::RequirementOriginWithBody);
                }

                if reference_owner(&contract.owner, surface)?.map(|owner| owner.kind())
                    != Some(bray_symbols::SymbolKind::Trait)
                {
                    return broken(Rule::RequirementOriginOwnerNotTrait);
                }

                if !dependencies.is_empty() || !proof.dependencies.is_empty() {
                    return broken(Rule::RequirementOriginWithDependencies);
                }

                Ok(None)
            }
            CallableExecutionOrigin::ForeignAssertion => {
                if has_body {
                    return broken(Rule::ForeignAssertionWithBody);
                }

                if !proof.dependencies.is_empty() {
                    return broken(Rule::ForeignAssertionWithDependencies);
                }

                let callable_type = *signature.signature().callable_type();

                // Every signature is validated before any execution contract.
                let InterfaceType::Callable(callable) =
                    self.type_at(callable_type).expect("signature types are in range")
                else {
                    panic!("signature validation establishes that type {callable_type:?} is a callable type");
                };

                if callable.trust() != bray_symbols::CallableTrust::Trusted {
                    return broken(Rule::ForeignAssertionUntrusted);
                }

                if callable.phase_behaviors().deferred_execution().is_some() {
                    return broken(Rule::ForeignAssertionDeferred);
                }

                if callable.abi() == bray_symbols::CallableAbi::Bray {
                    return broken(Rule::ForeignAssertionBrayAbi);
                }

                if !contract
                    .contract
                    .invocation_behavior()
                    .trusted_capabilities()
                    .iter()
                    .any(|requirement| is_foreign_call(requirement.capability()))
                {
                    return broken(Rule::ForeignAssertionWithoutForeignCall);
                }

                Ok(Some(dependencies))
            }
            CallableExecutionOrigin::CheckedBody => {
                if !has_body {
                    return broken(Rule::CheckedBodyWithoutBody);
                }

                Ok(Some(dependencies))
            }
        }
    }
}

/// Returns whether a capability is the compiler-known foreign call capability.
fn is_foreign_call(capability: &InterfaceSymbolReference) -> bool {
    matches!(capability, InterfaceSymbolReference::CompilerKnown(reference)
        if matches!(reference.key().data(), bray_symbols::SymbolKeyData::CompilerKnownDeclaration { key, .. }
            if key.as_str() == "ForeignCall"))
}

/// Checks that every execution promise is backed by a declared domain with the same entry conditions.
pub(super) fn validate_promise_domains(
    contract: &InterfaceCallableContract,
    execution: &bray_symbols::CallableExecutionContract<crate::InterfaceIds>,
    subject: Option<Subject>,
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
            let condition = predicate
                .condition()
                .ok_or_else(|| broken_rule(Rule::PromiseEntryWithoutCondition, subject))?;

            entry.insert(condition);
        }

        for property in promise.properties() {
            if !execution.domains.iter().any(|domain| {
                domain.properties.contains(property) && domain.entry.iter().copied().collect::<BTreeSet<_>>() == entry
            }) {
                return Err(broken_rule(Rule::PromiseWithoutDomain, subject));
            }
        }
    }

    Ok(())
}
