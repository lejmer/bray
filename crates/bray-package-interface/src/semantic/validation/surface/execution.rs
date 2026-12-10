use std::collections::{BTreeMap, BTreeSet};

use bray_symbols::{
    CallableExecutionObligation, CallableExecutionOrigin, CallableExecutionTarget, ExecutionProperty,
    SemanticReference, SemanticValue, SymbolOrdinal, check_execution_proof_dependencies,
};

use bray_diagnostics::{DiagnosticInterfaceSemanticRule as Rule, DiagnosticInterfaceSemanticSubject as Subject};

use super::evidence::validate_promise_domains;
use super::reference::{local_symbol, validate_symbol_kind};
use crate::semantic::codec::broken_rule;
use crate::semantic::validation::lookup::declaration_subject;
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
        let subject = Some(Subject::Declaration(owner));

        let signature = self
            .callable_signatures
            .binary_search_by(|signature| signature.owner.cmp(&contract.owner))
            .ok()
            .map(|index| &self.callable_signatures[index])
            .ok_or_else(|| broken_rule(Rule::ExecutionContractWithoutSignature, subject))?;

        let input_count = signature.input_count();

        self.validate_promise_terms(contract.contract.phase_behaviors(), input_count, surface)?;

        let execution = contract.contract.execution_contract();
        let declared = self.validate_execution_domains(execution, input_count, surface)?;

        if !execution
            .evidence
            .windows(2)
            .all(|pair| pair[0].obligation < pair[1].obligation)
        {
            return Err(broken_rule(Rule::EvidenceOrder, subject));
        }

        let mut supplied = BTreeSet::new();

        for proof in &*execution.evidence {
            let internal = proof.obligation.is_internal()
                && matches!(
                    proof.origin,
                    CallableExecutionOrigin::CheckedBody | CallableExecutionOrigin::CompilerIntrinsic
                );

            if !internal && !declared.contains(&proof.obligation) {
                return Err(broken_rule(Rule::EvidenceUndeclared, subject));
            }

            if !supplied.insert(proof.obligation) {
                return Err(broken_rule(Rule::EvidenceDuplicate, subject));
            }

            let dependencies = self.validate_evidence_dependencies(proof, internal, surface)?;

            if let Some(dependencies) =
                self.validate_evidence_origin(contract, signature, proof, dependencies, surface)?
            {
                graph.insert((owner, proof.obligation), dependencies);
            }
        }

        validate_promise_domains(contract, execution, subject)?;

        let public = supplied.into_iter().filter(|obligation| !obligation.is_internal()).collect();

        if declared != public {
            return Err(broken_rule(Rule::EvidenceMissing, subject));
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
                return Err(broken_rule(Rule::DomainOrdinalOrder, None));
            }

            for term in &*domain.entry {
                self.validate_execution_term(*term, input_count, false, surface)?;
            }

            for property in &*domain.properties {
                declared.insert(Obligation::Property(*property, Some(domain.ordinal)));
            }

            for (ordinal, term) in &*domain.postconditions {
                // A consecutive ordinal is also a new one.
                if usize::try_from(ordinal.raw()).ok() != Some(posts.len()) || !posts.insert(*ordinal) {
                    return Err(broken_rule(Rule::PostconditionOrdinalOrder, None));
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
                    self.validate_callable_instance(*instance, surface)?;

                    match self.callable_instance_at(*instance)?.definition() {
                        InterfaceSymbolReference::Local(target) => {
                            dependencies.insert((target.raw(), *required));
                        }
                        InterfaceSymbolReference::Dependency { .. } | InterfaceSymbolReference::CompilerKnown(_) => {
                            // The consumer validates provider evidence against its exact loaded dependency.
                        }
                    }
                }
                CallableExecutionTarget::Requirement { callable, requirement: (subject, application) } => {
                    if proof.origin != CallableExecutionOrigin::CheckedBody {
                        return Err(broken_rule(Rule::RequirementEvidenceOrigin, None));
                    }

                    if !(internal && required.is_internal() || matches!(required, Obligation::Property(_, None))) {
                        return Err(broken_rule(Rule::RequirementEvidenceObligation, None));
                    }

                    self.type_at(*subject)?;

                    let application = self.trait_application_at(*application)?;

                    self.validate_callable_instance(*callable, surface)?;

                    let definition = self.callable_instance_at(*callable)?.definition();

                    if !super::reference::reference_is_owned_by(&definition, &application.definition(), surface)? {
                        return Err(broken_rule(
                            Rule::RequirementNotOwnedByApplication,
                            declaration_subject(&definition),
                        ));
                    }

                    // This is a premise, not evidence for the abstract member. Its exact selected
                    // implementation is discharged when the checked provider is instantiated.
                }
                CallableExecutionTarget::Indirect(ty) => {
                    let subject = Some(Subject::Type(ty.raw()));

                    let InterfaceType::Callable(callable) = self.type_at(*ty)? else {
                        return Err(broken_rule(Rule::IndirectEvidenceNotCallable, subject));
                    };

                    if *required != Obligation::Property(ExecutionProperty::Pure, None) {
                        return Err(broken_rule(Rule::IndirectEvidenceObligation, subject));
                    }

                    let invocation = callable.phase_behaviors().invocation();

                    if !(invocation.execution_properties().contains(&ExecutionProperty::Pure)
                        || invocation
                            .execution_promises()
                            .iter()
                            .any(|promise| promise.properties().contains(&ExecutionProperty::Pure)))
                    {
                        return Err(broken_rule(Rule::IndirectCallableNotPure, subject));
                    }
                }
            }
        }

        Ok(dependencies)
    }

    pub(super) fn validate_execution_phase_promises(
        &self,
        signature: &InterfaceCallableSignature,
    ) -> Result<(), InterfaceValidationError> {
        let subject = declaration_subject(&signature.owner);
        let callable_type = *signature.signature().callable_type();

        // Signature validation checks the callable type before it checks the phase promises.
        let InterfaceType::Callable(callable) = self.type_at(callable_type).expect("signature types are in range")
        else {
            panic!("signature validation establishes that type {callable_type:?} is a callable type");
        };

        let phase_behaviors = callable.phase_behaviors();

        let Some(contract) = self
            .callable_contracts
            .binary_search_by(|contract| contract.owner.cmp(&signature.owner))
            .ok()
            .map(|index| &self.callable_contracts[index])
        else {
            return if phase_behaviors.promises_execution() {
                Err(broken_rule(Rule::PromisesWithoutContract, subject))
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
            return Err(broken_rule(Rule::PhasePropertiesMismatch, subject));
        }

        for (signature_phase, contract_phase) in phase_behaviors.phases().zip(declared.phases()) {
            if signature_phase
                .execution_promises()
                .iter()
                .any(|promise| !contract_phase.execution_promises().contains(promise))
            {
                return Err(broken_rule(Rule::PhasePromiseUndeclared, subject));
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
                return Err(broken_rule(Rule::PropertyWithoutDomain, subject));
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
        self.validate_returned_input(transfer.input(), inputs, false, surface)?;

        if transfer.output().len() > bray_symbols::EXECUTION_CONDITION_WORK_LIMIT {
            return Err(broken_rule(Rule::ExecutionConditionWorkExceeded, None));
        }

        for projection in transfer.output() {
            validate_projection(projection, surface)?;
        }

        Ok(())
    }

    /// Validates a term that names an input, or with `outputs` also the value of an input when the callable exits.
    pub(in crate::semantic::validation) fn validate_returned_input(
        &self,
        mut term: InterfaceConstantTermId,
        inputs: usize,
        outputs: bool,
        surface: &PackageInterfaceSurface,
    ) -> Result<(), InterfaceValidationError> {
        for _ in 0..bray_symbols::EXECUTION_CONDITION_WORK_LIMIT {
            match self.constant_term_at(term)? {
                InterfaceConstantTerm::CallableArgument(ordinal) => {
                    let admitted = usize::try_from(ordinal.raw())
                        .is_ok_and(|index| index < inputs || (outputs && is_output(index, inputs)));

                    return if admitted {
                        Ok(())
                    } else {
                        Err(broken_rule(
                            Rule::ReturnedInputOutOfRange,
                            Some(Subject::Parameter(ordinal.raw())),
                        ))
                    };
                }
                InterfaceConstantTerm::Projection(projection) => {
                    validate_projection(&projection.kind(), surface)?;
                    term = projection.subject();
                }
                _ => {
                    return Err(broken_rule(Rule::ReturnedInputShape, Some(Subject::ConstantTerm(term.raw()))));
                }
            }
        }

        Err(broken_rule(Rule::ExecutionConditionWorkExceeded, None))
    }

    pub(in crate::semantic::validation) fn validate_execution_term(
        &self,
        term: InterfaceConstantTermId,
        inputs: usize,
        result: bool,
        surface: &PackageInterfaceSurface,
    ) -> Result<(), InterfaceValidationError> {
        self.validate_term(term, |index| index < inputs || (result && index == inputs), surface)
    }

    /// Validates a term at an exit, which may also name the value of each input when the callable exits.
    pub(in crate::semantic::validation) fn validate_exit_term(
        &self,
        term: InterfaceConstantTermId,
        inputs: usize,
        result: bool,
        surface: &PackageInterfaceSurface,
    ) -> Result<(), InterfaceValidationError> {
        self.validate_term(
            term,
            |index| index < inputs || (result && index == inputs) || is_output(index, inputs),
            surface,
        )
    }

    fn validate_term(
        &self,
        term: InterfaceConstantTermId,
        admits_argument: impl Fn(usize) -> bool,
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
                        return Err(broken_rule(Rule::TermParameterKind, declaration_subject(parameter)));
                    }
                }
                InterfaceConstantTerm::CallableArgument(ordinal) => {
                    if !usize::try_from(ordinal.raw()).is_ok_and(&admits_argument) {
                        return Err(broken_rule(
                            Rule::TermArgumentOutOfRange,
                            Some(Subject::Parameter(ordinal.raw())),
                        ));
                    }
                }
                InterfaceConstantTerm::VariantTest { variant, .. } => {
                    if validate_symbol_kind(variant, surface)? != bray_symbols::SymbolKind::UnionVariant {
                        return Err(broken_rule(Rule::TermVariantKind, declaration_subject(variant)));
                    }
                }
                InterfaceConstantTerm::Call { callable, .. } => self.validate_callable_instance(*callable, surface)?,
                InterfaceConstantTerm::PredicateCall { predicate, .. } => {
                    let definition = predicate.definition();
                    let subject = declaration_subject(&definition);

                    if !matches!(
                        validate_symbol_kind(&definition, surface)?,
                        bray_symbols::SymbolKind::Predicate
                            | bray_symbols::SymbolKind::TraitPredicateMember
                            | bray_symbols::SymbolKind::TraitPredicateFulfillment
                    ) {
                        return Err(broken_rule(Rule::TermPredicateKind, subject));
                    }

                    if self.substitution_at(predicate.substitution())?.owner() != definition {
                        return Err(broken_rule(Rule::SubstitutionOwner, subject));
                    }
                }
                InterfaceConstantTerm::Projection(projection) => validate_projection(&projection.kind(), surface)?,
                InterfaceConstantTerm::PathCondition(path) => {
                    if *path == 0 {
                        return Err(broken_rule(Rule::TermPathNumber, None));
                    }
                }
                _ => return Err(broken_rule(Rule::TermKindUnsupported, None)),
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
                return Err(broken_rule(Rule::TermCycle, Some(Subject::ConstantTerm(id.raw()))));
            }

            let term = self.constant_term_at(id)?;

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
/// Output ordinals follow the result, one for each input in order.
fn is_output(index: usize, inputs: usize) -> bool {
    index > inputs && index <= 2 * inputs
}

pub(super) fn precondition_terms(contract: &InterfaceCallableContract) -> BTreeSet<InterfaceConstantTermId> {
    contract
        .contract
        .invocation_preconditions()
        .iter()
        .filter_map(|clause| clause.predicate()?.condition())
        .collect()
}

pub(super) fn validate_projection(
    kind: &crate::InterfaceConstantProjection,
    surface: &PackageInterfaceSurface,
) -> Result<(), InterfaceValidationError> {
    match kind {
        crate::InterfaceConstantProjection::ProductField(field) => {
            if validate_symbol_kind(field, surface)? != bray_symbols::SymbolKind::StructField {
                return Err(broken_rule(Rule::ProjectionFieldKind, declaration_subject(field)));
            }
        }
        crate::InterfaceConstantProjection::UnionPayloadField { variant, field } => {
            if validate_symbol_kind(field, surface)? != bray_symbols::SymbolKind::UnionPayloadField {
                return Err(broken_rule(Rule::ProjectionPayloadFieldKind, declaration_subject(field)));
            }

            if !super::reference_has_owner(field, variant, surface)? {
                return Err(broken_rule(Rule::ProjectionPayloadFieldOwner, declaration_subject(field)));
            }
        }
        crate::InterfaceConstantProjection::NullableValue
        | crate::InterfaceConstantProjection::TupleElement(_)
        | crate::InterfaceConstantProjection::ArrayElementOrdinal(_) => {}
        _ => return Err(broken_rule(Rule::ProjectionKindUnsupported, None)),
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Rule, Subject, broken_rule, declaration_subject};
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

        assert_eq!(accepted.validate_execution_term(root, 1, false, bundle.surface()), Ok(()));

        assert_eq!(
            accepted.validate_execution_term(root, 0, false, bundle.surface()),
            Err(broken_rule(Rule::TermArgumentOutOfRange, Some(Subject::Parameter(0)))),
        );

        for (path, expected) in [
            (1, Ok(())),
            (0, Err(broken_rule(Rule::TermPathNumber, None))),
        ] {
            terms[0] = InterfaceConstantTerm::PathCondition(path);

            let guarded = InterfaceSemantics::new().with_values([], [], [], terms.clone());

            assert_eq!(guarded.validate_execution_term(root, 0, false, bundle.surface()), expected);
        }

        terms[0] = InterfaceConstantTerm::NullablePresent(root);

        let cyclic = InterfaceSemantics::new().with_values([], [], [], terms);

        assert_eq!(
            cyclic.validate_execution_term(root, 1, false, bundle.surface()),
            Err(broken_rule(Rule::TermCycle, Some(Subject::ConstantTerm(8)))),
        );
    }

    #[test]
    fn returned_input_metadata_rejects_computation_results_and_cycles() {
        let bundle = crate::test_support::package_interface_export_bundle();
        let first = InterfaceConstantTermId::new(0);
        let second = InterfaceConstantTermId::new(1);
        let input = InterfaceConstantTerm::CallableArgument(SymbolOrdinal::new(0));

        for (term, expected) in [
            (input.clone(), Ok(())),
            (
                InterfaceConstantTerm::CallableArgument(SymbolOrdinal::new(1)),
                Err(broken_rule(Rule::ReturnedInputOutOfRange, Some(Subject::Parameter(1)))),
            ),
            (
                InterfaceConstantTerm::Projection(ConstantProjection::new(
                    first,
                    crate::InterfaceConstantProjection::NullableValue,
                )),
                Ok(()),
            ),
            (
                InterfaceConstantTerm::Projection(ConstantProjection::new(
                    second,
                    crate::InterfaceConstantProjection::NullableValue,
                )),
                Err(broken_rule(Rule::ExecutionConditionWorkExceeded, None)),
            ),
            (
                InterfaceConstantTerm::Binary {
                    operation: ConstantBinaryOperation::Equal,
                    left: first,
                    right: first,
                },
                Err(broken_rule(Rule::ReturnedInputShape, Some(Subject::ConstantTerm(1)))),
            ),
        ] {
            let semantics = InterfaceSemantics::new().with_values([], [], [], [input.clone(), term]);

            assert_eq!(semantics.validate_returned_input(second, 1, false, bundle.surface()), expected);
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

        let field = symbol(&body);

        for (variant, expected) in [
            (&text, Ok(())),
            (
                &empty,
                Err(broken_rule(Rule::ProjectionPayloadFieldOwner, declaration_subject(&field))),
            ),
        ] {
            let projection = crate::InterfaceConstantProjection::UnionPayloadField {
                variant: symbol(variant),
                field: field.clone(),
            };

            assert_eq!(super::validate_projection(&projection, &surface), expected);
        }
    }
}
