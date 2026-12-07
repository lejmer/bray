use std::collections::{BTreeMap, BTreeSet};

use bray_symbols::{
    CallableExecutionObligation, CallableExecutionOrigin, CallableExecutionTarget, ExecutionProperty,
    SemanticReference, SemanticValue, SymbolOrdinal, check_execution_proof_dependencies,
};

use super::reference::{local_symbol, reference_owner, validate_symbol_kind};
use crate::{
    InterfaceCallableContract, InterfaceCallableSignature, InterfaceConstantTerm, InterfaceConstantTermId,
    InterfaceSemantics, InterfaceSymbolReference, InterfaceType, InterfaceValidationError, InterfaceValidationField,
    PackageInterfaceSurface,
};

type Obligation = CallableExecutionObligation<SymbolOrdinal>;

impl InterfaceSemantics {
    pub(super) fn validate_execution_contracts(
        &self,
        surface: &PackageInterfaceSurface,
    ) -> Result<(), InterfaceValidationError> {
        let mut graph = BTreeMap::new();

        for (index, contract) in self.callable_contracts.iter().enumerate() {
            self.validate_execution_contract(contract, surface, &mut graph)
                .map_err(|error| {
                    super::context::semantic_record_error(
                        error,
                        crate::InterfaceSemanticRecordKind::CallableContracts,
                        index,
                    )
                })?;
        }

        if let Some(((owner, _), failure)) = check_execution_proof_dependencies(&graph).into_iter().next() {
            let cause = match failure {
                bray_symbols::ExecutionProofFailure::CircularCompletion(target) => {
                    crate::InterfaceMalformedCause::Cycle {
                        field: InterfaceValidationField::Dependency,
                        index: u64::from(target),
                    }
                }
                bray_symbols::ExecutionProofFailure::MissingCandidate(_) => {
                    crate::InterfaceMalformedCause::Missing { field: InterfaceValidationField::Dependency }
                }
            };

            let error = crate::InterfaceValidationError::Malformed {
                context: crate::InterfaceValidationContext::Section(
                    crate::InterfaceSectionTag::SemanticRecordDirectory,
                ),
                cause,
            };

            let error = match self.callable_contracts.iter().position(
                |contract| matches!(&contract.owner, InterfaceSymbolReference::Local(symbol) if symbol.raw() == owner),
            ) {
                Some(index) => super::context::semantic_record_error(
                    error,
                    crate::InterfaceSemanticRecordKind::CallableContracts,
                    index,
                ),
                None => error,
            };

            return Err(error);
        }

        Ok(())
    }

    fn validate_execution_contract(
        &self,
        contract: &InterfaceCallableContract,
        surface: &PackageInterfaceSurface,
        graph: &mut BTreeMap<(u32, Obligation), BTreeSet<(u32, Obligation)>>,
    ) -> Result<(), InterfaceValidationError> {
        if !contract.has_execution_semantics() {
            return Ok(());
        }

        let owner = local_symbol(&contract.owner)?.raw();

        let signature = self
            .callable_signatures
            .binary_search_by(|signature| signature.owner.cmp(&contract.owner))
            .ok()
            .map(|index| &self.callable_signatures[index])
            .ok_or_else(invalid)?;

        let input_count = signature.input_count();

        self.validate_promise_terms(contract.contract.phase_behaviors(), input_count, surface)?;

        let execution = contract.contract.execution_contract();
        let declared = self.validate_execution_domains(execution, input_count, surface)?;

        if !execution
            .evidence
            .windows(2)
            .all(|pair| pair[0].obligation < pair[1].obligation)
        {
            return Err(invalid());
        }

        let mut supplied = BTreeSet::new();

        for proof in &*execution.evidence {
            let internal = proof.obligation.is_internal()
                && matches!(
                    proof.origin,
                    CallableExecutionOrigin::CheckedBody | CallableExecutionOrigin::CompilerIntrinsic
                );

            if (!internal && !declared.contains(&proof.obligation)) || !supplied.insert(proof.obligation) {
                return Err(invalid());
            }

            let dependencies = self.validate_evidence_dependencies(proof, internal, surface)?;

            if let Some(dependencies) =
                self.validate_evidence_origin(contract, signature, proof, dependencies, surface)?
            {
                graph.insert((owner, proof.obligation), dependencies);
            }
        }

        validate_promise_domains(contract, execution)?;

        let public = supplied.into_iter().filter(|obligation| !obligation.is_internal()).collect();

        if declared != public {
            return Err(invalid());
        }

        Ok(())
    }

    /// Validates the declared domains in ordinal order and returns the obligations they declare.
    fn validate_execution_domains(
        &self,
        execution: &bray_symbols::CallableExecutionContract<crate::InterfaceIds>,
        input_count: usize,
        surface: &PackageInterfaceSurface,
    ) -> Result<BTreeSet<Obligation>, InterfaceValidationError> {
        let mut declared = BTreeSet::new();
        let mut posts = BTreeSet::new();

        for (index, domain) in execution.domains.iter().enumerate() {
            if usize::try_from(domain.ordinal.raw()).ok() != Some(index) {
                return Err(invalid());
            }

            for term in &*domain.entry {
                self.validate_execution_term(*term, input_count, false, surface)?;
            }

            for property in &*domain.properties {
                declared.insert(Obligation::Property(*property, Some(domain.ordinal)));
            }

            for (ordinal, term) in &*domain.postconditions {
                if usize::try_from(ordinal.raw()).ok() != Some(posts.len()) || !posts.insert(*ordinal) {
                    return Err(invalid());
                }

                self.validate_execution_term(*term, input_count, true, surface)?;
                declared.insert(Obligation::Postcondition(*ordinal));
            }
        }

        Ok(declared)
    }

    /// Validates the targets one piece of evidence depends on and returns its local proof-graph edges.
    fn validate_evidence_dependencies(
        &self,
        proof: &bray_symbols::CallableExecutionEvidence<crate::InterfaceIds>,
        internal: bool,
        surface: &PackageInterfaceSurface,
    ) -> Result<BTreeSet<(u32, Obligation)>, InterfaceValidationError> {
        let mut dependencies = BTreeSet::new();

        for (target, required) in &*proof.dependencies {
            match target {
                CallableExecutionTarget::Callable(instance) => {
                    let instance = instance
                        .to_index()
                        .and_then(|index| self.callable_instances.get(index))
                        .ok_or_else(invalid)?;

                    if !validate_symbol_kind(&instance.definition(), surface)?.is_callable() {
                        return Err(invalid());
                    }

                    let substitution = instance
                        .substitution()
                        .to_index()
                        .and_then(|index| self.substitutions.get(index))
                        .ok_or_else(invalid)?;

                    if substitution.owner() != instance.definition() {
                        return Err(invalid());
                    }

                    match instance.definition() {
                        InterfaceSymbolReference::Local(target) => {
                            dependencies.insert((target.raw(), *required));
                        }
                        InterfaceSymbolReference::Dependency { .. }
                        | InterfaceSymbolReference::CompilerKnown(_) => {
                            // The consumer validates provider evidence against its exact loaded dependency.
                        }
                    }
                }
                CallableExecutionTarget::Requirement { callable, requirement: (subject, application) } => {
                    if proof.origin != CallableExecutionOrigin::CheckedBody
                        || !(internal && required.is_internal()
                            || matches!(required, Obligation::Property(_, None)))
                        || subject.to_index().is_none_or(|index| index >= self.types.len())
                    {
                        return Err(invalid());
                    }

                    let instance = callable
                        .to_index()
                        .and_then(|index| self.callable_instances.get(index))
                        .ok_or_else(invalid)?;

                    let application = application
                        .to_index()
                        .and_then(|index| self.trait_applications.get(index))
                        .ok_or_else(invalid)?;

                    if !validate_symbol_kind(&instance.definition(), surface)?.is_callable()
                        || !super::reference::reference_is_owned_by(
                            &instance.definition(),
                            &application.definition(),
                            surface,
                        )?
                    {
                        return Err(invalid());
                    }

                    let substitution = instance
                        .substitution()
                        .to_index()
                        .and_then(|index| self.substitutions.get(index))
                        .ok_or_else(invalid)?;

                    if substitution.owner() != instance.definition() {
                        return Err(invalid());
                    }

                    // This is a premise, not evidence for the abstract member. Its exact selected
                    // implementation is discharged when the checked provider is instantiated.
                }
                CallableExecutionTarget::Indirect(ty) => {
                    let Some(InterfaceType::Callable(callable)) =
                        ty.to_index().and_then(|index| self.types.get(index))
                    else {
                        return Err(invalid());
                    };

                    let invocation = callable.phase_behaviors().invocation();

                    if *required != Obligation::Property(ExecutionProperty::Pure, None)
                        || !(invocation.execution_properties().contains(&ExecutionProperty::Pure)
                            || invocation
                                .execution_promises()
                                .iter()
                                .any(|promise| promise.properties().contains(&ExecutionProperty::Pure)))
                    {
                        return Err(invalid());
                    }
                }
            }
        }

        Ok(dependencies)
    }

    /// Checks one piece of evidence against the rules of its origin. Returns its proof-graph
    /// edges when the evidence joins this package's proof graph.
    fn validate_evidence_origin(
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

    pub(super) fn validate_execution_phase_promises(
        &self,
        signature: &InterfaceCallableSignature,
    ) -> Result<(), InterfaceValidationError> {
        let Some(InterfaceType::Callable(callable)) = signature
            .signature()
            .callable_type()
            .to_index()
            .and_then(|index| self.types.get(index))
        else {
            return Err(invalid());
        };

        let phase_behaviors = callable.phase_behaviors();

        let Some(contract) = self
            .callable_contracts
            .binary_search_by(|contract| contract.owner.cmp(&signature.owner))
            .ok()
            .map(|index| &self.callable_contracts[index])
        else {
            return if phase_behaviors.promises_execution() {
                Err(invalid())
            } else {
                Ok(())
            };
        };

        let declared = contract.contract.phase_behaviors();

        if !phase_behaviors
            .phases()
            .map(|behavior| behavior.execution_properties())
            .eq(declared.phases().map(|behavior| behavior.execution_properties()))
        {
            return Err(invalid());
        }

        for (signature_phase, contract_phase) in phase_behaviors.phases().zip(declared.phases()) {
            if signature_phase
                .execution_promises()
                .iter()
                .any(|promise| !contract_phase.execution_promises().contains(promise))
            {
                return Err(invalid());
            }
        }

        let behavior = declared.deferred_execution().unwrap_or(declared.invocation());
        let requirements = precondition_terms(contract);

        for property in behavior.execution_properties() {
            if !contract
                .contract
                .execution_contract()
                .domains
                .iter()
                .any(|domain| domain.properties.contains(property) && domain.requires_only(&requirements))
            {
                return Err(invalid());
            }
        }

        Ok(())
    }

    pub(in crate::semantic::validation) fn validate_owned_transfer(
        &self,
        transfer: &bray_symbols::DependencyOwnedTransfer<crate::InterfaceConstantProjection, InterfaceConstantTermId>,
        inputs: usize,
        surface: &PackageInterfaceSurface,
    ) -> Result<(), InterfaceValidationError> {
        self.validate_returned_input(transfer.input(), inputs, surface)?;

        if transfer.output().len() > bray_symbols::EXECUTION_CONDITION_WORK_LIMIT {
            return Err(invalid());
        }

        for projection in transfer.output() {
            validate_projection(projection, surface)?;
        }

        Ok(())
    }

    pub(in crate::semantic::validation) fn validate_returned_input(
        &self,
        mut term: InterfaceConstantTermId,
        inputs: usize,
        surface: &PackageInterfaceSurface,
    ) -> Result<(), InterfaceValidationError> {
        for _ in 0..bray_symbols::EXECUTION_CONDITION_WORK_LIMIT {
            match term
                .to_index()
                .and_then(|index| self.constant_terms.get(index))
                .ok_or_else(invalid)?
            {
                InterfaceConstantTerm::CallableArgument(ordinal) => {
                    return if usize::try_from(ordinal.raw()).is_ok_and(|index| index < inputs) {
                        Ok(())
                    } else {
                        Err(invalid())
                    };
                }
                InterfaceConstantTerm::Projection(projection) => {
                    validate_projection(&projection.kind(), surface)?;
                    term = projection.subject();
                }
                _ => return Err(invalid()),
            }
        }

        Err(invalid())
    }

    pub(in crate::semantic::validation) fn validate_execution_term(
        &self,
        term: InterfaceConstantTermId,
        inputs: usize,
        result: bool,
        surface: &PackageInterfaceSurface,
    ) -> Result<(), InterfaceValidationError> {
        self.visit_constant_term_graph([term], |term, _| {
            match term {
                InterfaceConstantTerm::Typed { .. }
                | InterfaceConstantTerm::NullablePresent(_)
                | InterfaceConstantTerm::Unary { .. }
                | InterfaceConstantTerm::Binary { .. }
                | InterfaceConstantTerm::Value(_)
                | InterfaceConstantTerm::DefinitionApplication { .. }
                | InterfaceConstantTerm::TraitConstant { .. } => {}
                InterfaceConstantTerm::Parameter(parameter) => {
                    if validate_symbol_kind(parameter, surface)? != bray_symbols::SymbolKind::GenericConstParameter {
                        return Err(invalid());
                    }
                }
                InterfaceConstantTerm::CallableArgument(ordinal) => {
                    let index = usize::try_from(ordinal.raw()).map_err(|_| invalid())?;

                    if index >= inputs && !(result && index == inputs) {
                        return Err(invalid());
                    }
                }
                InterfaceConstantTerm::VariantTest { variant, .. } => {
                    if validate_symbol_kind(variant, surface)? != bray_symbols::SymbolKind::UnionVariant {
                        return Err(invalid());
                    }
                }
                InterfaceConstantTerm::Call { callable, .. } => {
                    let instance = callable
                        .to_index()
                        .and_then(|index| self.callable_instances.get(index))
                        .ok_or_else(invalid)?;

                    let substitution = instance
                        .substitution()
                        .to_index()
                        .and_then(|index| self.substitutions.get(index))
                        .ok_or_else(invalid)?;

                    if !validate_symbol_kind(&instance.definition(), surface)?.is_callable()
                        || substitution.owner() != instance.definition()
                    {
                        return Err(invalid());
                    }
                }
                InterfaceConstantTerm::PredicateCall { predicate, .. } => {
                    let definition = predicate.definition();

                    if !matches!(
                        validate_symbol_kind(&definition, surface)?,
                        bray_symbols::SymbolKind::Predicate
                            | bray_symbols::SymbolKind::TraitPredicateMember
                            | bray_symbols::SymbolKind::TraitPredicateFulfillment
                    ) {
                        return Err(invalid());
                    }

                    let substitution = predicate
                        .substitution()
                        .to_index()
                        .and_then(|index| self.substitutions.get(index))
                        .ok_or_else(invalid)?;

                    if substitution.owner() != definition {
                        return Err(invalid());
                    }
                }
                InterfaceConstantTerm::Projection(projection) => validate_projection(&projection.kind(), surface)?,
                _ => return Err(invalid()),
            }

            Ok(())
        })
    }

    pub(super) fn visit_constant_term_graph(
        &self,
        roots: impl IntoIterator<Item = InterfaceConstantTermId>,
        mut visit: impl FnMut(
            &InterfaceConstantTerm,
            &mut dyn FnMut(InterfaceConstantTermId),
        ) -> Result<(), InterfaceValidationError>,
    ) -> Result<(), InterfaceValidationError> {
        let mut pending = roots.into_iter().map(|term| (term, false)).collect::<Vec<_>>();
        let mut active = BTreeSet::new();
        let mut complete = BTreeSet::new();

        // Portable guards share interned terms. Validate each reachable node once
        // and reject cycles independently of the proof engine's evaluation budget.
        while let Some((id, exit)) = pending.pop() {
            if exit {
                active.remove(&id);
                complete.insert(id);
                continue;
            }

            if complete.contains(&id) {
                continue;
            }

            if !active.insert(id) {
                return Err(invalid());
            }

            let term = id
                .to_index()
                .and_then(|index| self.constant_terms.get(index))
                .ok_or_else(invalid)?;

            pending.push((id, true));
            visit(term, &mut |child| pending.push((child, false)))?;

            term.references(|reference| {
                if let SemanticReference::ConstantTerm(child) = reference {
                    pending.push((child, false));
                }
            });
        }

        Ok(())
    }
}

/// Returns the terms a caller establishes before every invocation.
fn precondition_terms(contract: &InterfaceCallableContract) -> BTreeSet<InterfaceConstantTermId> {
    contract
        .contract
        .invocation_preconditions()
        .iter()
        .filter_map(|clause| clause.predicate()?.condition())
        .collect()
}

fn invalid() -> InterfaceValidationError {
    crate::semantic::codec::invalid_value(InterfaceValidationField::Reference)
}

pub(super) fn validate_projection(
    kind: &crate::InterfaceConstantProjection,
    surface: &PackageInterfaceSurface,
) -> Result<(), InterfaceValidationError> {
    match kind {
        crate::InterfaceConstantProjection::ProductField(field) => {
            if validate_symbol_kind(field, surface)? != bray_symbols::SymbolKind::StructField {
                return Err(invalid());
            }
        }
        crate::InterfaceConstantProjection::UnionPayloadField { variant, field } => {
            if validate_symbol_kind(field, surface)? != bray_symbols::SymbolKind::UnionPayloadField
                || !super::reference_has_owner(field, variant, surface)?
            {
                return Err(invalid());
            }
        }
        crate::InterfaceConstantProjection::NullableValue
        | crate::InterfaceConstantProjection::TupleElement(_)
        | crate::InterfaceConstantProjection::ArrayElementOrdinal(_) => {}
        _ => return Err(invalid()),
    }

    Ok(())
}

/// Checks that every execution promise is backed by a declared domain with the same entry conditions.
fn validate_promise_domains(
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
                domain.properties.contains(property)
                    && domain.entry.iter().copied().collect::<BTreeSet<_>>() == entry
            }) {
                return Err(invalid());
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::{InterfaceConstantTerm, InterfaceConstantTermId, InterfaceSemantics};
    use bray_symbols::{ConstantBinaryOperation, ConstantProjection, SymbolOrdinal};

    #[test]
    fn execution_guards_visit_shared_terms_once_and_reject_cycles() {
        let bundle = crate::test_support::package_interface_export_bundle();

        let mut terms = vec![InterfaceConstantTerm::CallableArgument(SymbolOrdinal::new(
            0,
        ))];

        for index in 0..8 {
            let previous = InterfaceConstantTermId::new(index);

            terms.push(InterfaceConstantTerm::Binary {
                operation: ConstantBinaryOperation::LogicalAnd,
                left: previous,
                right: previous,
            });
        }

        let root = InterfaceConstantTermId::new(8);
        let accepted = InterfaceSemantics::new().with_values([], [], [], terms.clone());

        assert!(accepted.validate_execution_term(root, 1, false, bundle.surface()).is_ok());
        assert!(accepted.validate_execution_term(root, 0, false, bundle.surface()).is_err());

        terms[0] = InterfaceConstantTerm::NullablePresent(root);

        let cyclic = InterfaceSemantics::new().with_values([], [], [], terms);

        assert!(cyclic.validate_execution_term(root, 1, false, bundle.surface()).is_err());
    }

    #[test]
    fn returned_input_metadata_rejects_computation_results_and_cycles() {
        let bundle = crate::test_support::package_interface_export_bundle();
        let first = InterfaceConstantTermId::new(0);
        let second = InterfaceConstantTermId::new(1);
        let input = InterfaceConstantTerm::CallableArgument(SymbolOrdinal::new(0));

        for (term, valid) in [
            (input.clone(), true),
            (InterfaceConstantTerm::CallableArgument(SymbolOrdinal::new(1)), false),
            (
                InterfaceConstantTerm::Projection(ConstantProjection::new(
                    first,
                    crate::InterfaceConstantProjection::NullableValue,
                )),
                true,
            ),
            (
                InterfaceConstantTerm::Projection(ConstantProjection::new(
                    second,
                    crate::InterfaceConstantProjection::NullableValue,
                )),
                false,
            ),
            (
                InterfaceConstantTerm::Binary {
                    operation: ConstantBinaryOperation::Equal,
                    left: first,
                    right: first,
                },
                false,
            ),
        ] {
            let semantics = InterfaceSemantics::new().with_values([], [], [], [input.clone(), term]);

            assert_eq!(semantics.validate_returned_input(second, 1, bundle.surface()).is_ok(), valid);
        }
    }
    #[test]
    fn payload_projections_name_the_variant_that_declares_the_field() {
        use bray_symbols::{PackageIdentity, SymbolKind};

        let package = PackageIdentity::try_new("example.payloads").expect("fixture package is valid");
        let module = crate::test_support::module_key(package.clone(), "api");
        let union = crate::test_support::named_key(module, SymbolKind::Union, "Message");
        let text = crate::test_support::named_key(union.clone(), SymbolKind::UnionVariant, "Text");
        let empty = crate::test_support::named_key(union.clone(), SymbolKind::UnionVariant, "Empty");
        let body = crate::test_support::named_key(text.clone(), SymbolKind::UnionPayloadField, "body");

        let surface = crate::test_support::identity_surface(
            package,
            crate::InterfaceProductIdentity::try_new("library").expect("fixture product is valid"),
            [union, text.clone(), empty.clone(), body.clone()],
            [],
        );

        let symbol = |key| {
            crate::InterfaceSymbolReference::Local(
                surface.symbol_by_external_key(key).expect("fixture symbol is exported"),
            )
        };

        for (variant, valid) in [(&text, true), (&empty, false)] {
            let projection = crate::InterfaceConstantProjection::UnionPayloadField {
                variant: symbol(variant),
                field: symbol(&body),
            };

            assert_eq!(super::validate_projection(&projection, &surface).is_ok(), valid);
        }
    }
}
