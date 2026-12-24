use std::collections::BTreeSet;

use bray_symbols::{CheckedConstraintKind, SemanticReference, SemanticValue};

use bray_diagnostics::{DiagnosticInterfaceSemanticRule as Rule, DiagnosticInterfaceSemanticSubject as Subject};

use super::callable::validate_clause_roots;
use super::reference::{local_symbol, validate_symbol_kind};
use crate::semantic::codec::broken_rule;
use crate::semantic::validation::lookup::declaration_subject;
use crate::{
    InterfaceCallableContract, InterfaceCallableSignature, InterfaceConstantTerm, InterfaceConstantTermId,
    InterfaceSemantics, InterfaceType, InterfaceValidationError, PackageInterfaceSurface,
};

impl InterfaceSemantics {
    pub(super) fn validate_execution_contracts(
        &self,
        surface: &PackageInterfaceSurface,
    ) -> Result<(), InterfaceValidationError> {
        for (index, contract) in self.callable_contracts.iter().enumerate() {
            self.validate_execution_contract(contract, surface).map_err(|error| {
                super::context::semantic_record_error(
                    error,
                    crate::InterfaceSemanticRecordKind::CallableContracts,
                    index,
                )
            })?;
        }

        Ok(())
    }

    fn validate_execution_contract(
        &self,
        contract: &InterfaceCallableContract,
        surface: &PackageInterfaceSurface,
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

        let has_receiver = signature.signature().receiver().is_some();
        let parameters = signature.signature().parameters().len();

        self.validate_phase_inputs(contract.contract.phase_behaviors(), has_receiver, parameters, surface)?;

        let execution = contract.contract.execution_contract();

        let conditional = execution.conditional.iter().map(|contract| &contract.domains);

        for domains in std::iter::once(&execution.domains).chain(conditional) {
            for domain in domains.iter() {
                validate_clause_roots(self, &domain.clauses, has_receiver, parameters, subject)?;
            }

            self.validate_execution_domains(domains, signature.input_count(), surface)?;
        }

        for contract in execution.conditional.iter() {
            self.validate_static_conditions(&contract.conditions, surface)?;
        }

        for clause in execution.conditional.iter().flat_map(|contract| contract.postconditions.iter()) {
            let predicate = clause
                .predicate()
                .filter(|_| clause.kind() == bray_symbols::CallableContractClauseKind::Ensures)
                .ok_or_else(|| broken_rule(Rule::ConditionalClauseRole, subject))?;

            self.validate_predicate_summary(predicate)?;
        }

        validate_promise_domains(contract, execution, subject)
    }

    /// Checks that the conditions of a group with static guards speak of no input and no result.
    pub(super) fn validate_static_conditions(
        &self,
        conditions: &[CheckedConstraintKind<crate::InterfaceIds>],
        surface: &PackageInterfaceSurface,
    ) -> Result<(), InterfaceValidationError> {
        for condition in conditions {
            let CheckedConstraintKind::Predicate(predicate) = condition else {
                continue;
            };

            self.validate_predicate_summary(*predicate)?;

            if let Some(term) = predicate.condition() {
                self.validate_execution_term(term, 0, false, surface)?;
            }
        }

        Ok(())
    }

    /// Validates the declared domains in ordinal order.
    fn validate_execution_domains(
        &self,
        domains: &[bray_symbols::CallableExecutionDomain<crate::InterfaceIds>],
        input_count: usize,
        surface: &PackageInterfaceSurface,
    ) -> Result<(), InterfaceValidationError> {
        let mut posts = BTreeSet::new();

        for (index, domain) in domains.iter().enumerate() {
            if usize::try_from(domain.ordinal.raw()).ok() != Some(index) {
                return Err(broken_rule(Rule::DomainOrdinalOrder, None));
            }

            for term in &*domain.entry {
                self.validate_execution_term(*term, input_count, false, surface)?;
            }

            for (ordinal, term) in &*domain.postconditions {
                // A consecutive ordinal is also a new one.
                if usize::try_from(ordinal.raw()).ok() != Some(posts.len()) || !posts.insert(*ordinal) {
                    return Err(broken_rule(Rule::PostconditionOrdinalOrder, None));
                }

                self.validate_execution_term(*term, input_count, true, surface)?;
            }
        }

        Ok(())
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
                | InterfaceConstantTerm::IntegerLiteral { .. }
                | InterfaceConstantTerm::Unnamed { .. }
                | InterfaceConstantTerm::Every { .. }
                | InterfaceConstantTerm::Position { .. }
                | InterfaceConstantTerm::DefinitionApplication { .. }
                | InterfaceConstantTerm::TraitConstant { .. }
                | InterfaceConstantTerm::Code(_) => {}
                InterfaceConstantTerm::Parameter(parameter) => {
                    if validate_symbol_kind(parameter, surface)? != bray_symbols::SymbolKind::GenericConstParameter {
                        return Err(broken_rule(Rule::TermParameterKind, declaration_subject(parameter)));
                    }
                }
                InterfaceConstantTerm::CallableArgument(ordinal) => {
                    let in_range =
                        usize::try_from(ordinal.raw()).is_ok_and(|index| index < inputs || (result && index == inputs));

                    if !in_range {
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
                InterfaceConstantTerm::DefaultValue { provider, .. } => {
                    if validate_symbol_kind(provider, surface)?
                        != bray_symbols::SymbolKind::CallableParameterDefaultProvider
                    {
                        return Err(broken_rule(Rule::TermDefaultKind, declaration_subject(provider)));
                    }
                }
                InterfaceConstantTerm::Projection(projection) => validate_projection(&projection.kind(), surface)?,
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
        | crate::InterfaceConstantProjection::ArrayElement(_)
        | crate::InterfaceConstantProjection::ArrayElementOrdinal(_)
        | crate::InterfaceConstantProjection::ArraySlice { .. } => {}
    }

    Ok(())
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

        let domains = execution
            .domains
            .iter()
            .filter(|domain| domain.entry.iter().copied().collect::<BTreeSet<_>>() == entry)
            .collect::<Vec<_>>();

        let provides_properties = promise
            .properties()
            .iter()
            .all(|property| domains.iter().any(|domain| domain.properties.contains(property)));

        let provides_clauses =
            promise.clauses().is_empty() || domains.iter().any(|domain| domain.clauses == *promise.clauses());

        if !provides_properties || !provides_clauses {
            return Err(broken_rule(Rule::PromiseWithoutDomain, subject));
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Rule, Subject, broken_rule, declaration_subject};
    use crate::{InterfaceConstantTerm, InterfaceConstantTermId, InterfaceSemantics};
    use bray_symbols::{ConstantBinaryOperation, SymbolOrdinal};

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
        let accepted = InterfaceSemantics::new().with_values([], [], terms.clone());

        assert_eq!(accepted.validate_execution_term(root, 1, false, bundle.surface()), Ok(()));

        assert_eq!(
            accepted.validate_execution_term(root, 0, false, bundle.surface()),
            Err(broken_rule(Rule::TermArgumentOutOfRange, Some(Subject::Parameter(0)))),
        );

        terms[0] = InterfaceConstantTerm::NullablePresent(root);

        let cyclic = InterfaceSemantics::new().with_values([], [], terms);

        assert_eq!(
            cyclic.validate_execution_term(root, 1, false, bundle.surface()),
            Err(broken_rule(Rule::TermCycle, Some(Subject::ConstantTerm(8)))),
        );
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
                surface
                    .symbols()
                    .symbol_by_external_key(key)
                    .expect("fixture symbol is exported"),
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
