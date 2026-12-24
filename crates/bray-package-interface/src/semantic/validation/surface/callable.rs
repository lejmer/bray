use std::collections::BTreeSet;

use bray_diagnostics::{DiagnosticInterfaceDeclarationRule as Rule, DiagnosticInterfaceSemanticSubject as Subject};
use bray_symbols::{
    AccessPathRoot, CallableContractClauseKind, CallablePhaseBehaviors, CheckedConstraintKind,
    PredicateSemanticSummary, SemanticIds, StaticSymbolId, SymbolKind,
};

use crate::semantic::codec::broken_declaration_rule;
use crate::semantic::model::{InterfaceCallFacts, InterfaceCallableContract, InterfaceTypeRequirements};
use crate::semantic::validation::lookup::declaration_subject;
use crate::{
    InterfaceIds, InterfaceSemanticRecordKind, InterfaceSemantics, InterfaceSymbolReference, InterfaceValidationError,
    PackageInterfaceSurface,
};

use super::context::semantic_record_error;
use super::reference::{
    local_symbol, reference_key, reference_owner, relationship_members, validate_owned_parameter, validate_symbol_kind,
};

impl InterfaceSemantics {
    pub(super) fn validate_callable_surface(
        &self,
        surface: &PackageInterfaceSurface,
        symbol_count: usize,
        dependency_count: usize,
    ) -> Result<(), InterfaceValidationError> {
        for (index, contract) in self.callable_contracts.iter().enumerate() {
            self.validate_callable_contract(contract, symbol_count, dependency_count)
                .map_err(|error| semantic_record_error(error, InterfaceSemanticRecordKind::CallableContracts, index))?;
        }

        for (index, record) in self.call_facts.iter().enumerate() {
            self.validate_call_facts(record, surface, symbol_count, dependency_count)
                .map_err(|error| semantic_record_error(error, InterfaceSemanticRecordKind::CallFacts, index))?;
        }

        for (index, record) in self.type_requirements.iter().enumerate() {
            self.validate_type_requirements(record, surface, symbol_count, dependency_count)
                .map_err(|error| semantic_record_error(error, InterfaceSemanticRecordKind::TypeRequirements, index))?;
        }

        for (index, record) in self.trait_refinements.iter().enumerate() {
            self.validate_references(record, symbol_count, dependency_count)
                .and_then(|()| validate_refinement_owner(&record.owner, surface))
                .map_err(|error| semantic_record_error(error, InterfaceSemanticRecordKind::TraitRefinement, index))?;
        }

        for (index, record) in self.generic_needs.iter().enumerate() {
            self.validate_references(record, symbol_count, dependency_count)
                .map_err(|error| semantic_record_error(error, InterfaceSemanticRecordKind::GenericNeeds, index))?;
        }

        for (index, signature) in self.callable_signatures.iter().enumerate() {
            self.validate_references(signature, symbol_count, dependency_count)
                .and_then(|()| self.validate_callable_signature(signature, surface))
                .map_err(|error| semantic_record_error(error, InterfaceSemanticRecordKind::CallableSignature, index))?;
        }

        for (index, declaration) in self.generic_declarations.iter().enumerate() {
            self.validate_generic_declaration(declaration, surface).map_err(|error| {
                semantic_record_error(error, InterfaceSemanticRecordKind::GenericDeclaration, index)
            })?;
        }

        for ty in &*self.types {
            if let crate::InterfaceType::Callable(callable) = ty {
                self.validate_phase_inputs(callable.phase_behaviors(), false, callable.parameters().len(), surface)?;
            }
        }

        self.validate_execution_contracts(surface)?;

        self.validate_callable_parameter_defaults(surface)
    }

    fn validate_callable_parameter_defaults(
        &self,
        surface: &PackageInterfaceSurface,
    ) -> Result<(), InterfaceValidationError> {
        for (index, default) in self.callable_parameter_defaults.iter().enumerate() {
            validate_callable_parameter_default(default, surface).map_err(|error| {
                semantic_record_error(error, InterfaceSemanticRecordKind::CallableParameterDefault, index)
            })?;
        }

        Ok(())
    }

    fn validate_callable_signature(
        &self,
        record: &crate::InterfaceCallableSignature,
        surface: &PackageInterfaceSurface,
    ) -> Result<(), InterfaceValidationError> {
        let signature = record.signature();
        let owner = local_symbol(&record.owner)?;
        let owner_kind = validate_symbol_kind(&record.owner, surface)?;
        let subject = Some(Subject::Declaration(owner.raw()));

        if !owner_kind.is_callable() {
            return Err(broken_declaration_rule(Rule::SignatureOwnerNotCallable, subject));
        }

        let callable_type = *signature.callable_type();

        let crate::InterfaceType::Callable(callable) = self.type_at(callable_type)? else {
            return Err(broken_declaration_rule(
                Rule::SignatureTypeNotCallable,
                Some(Subject::Type(callable_type.raw())),
            ));
        };

        if callable.parameters().len() != signature.parameters().len() {
            return Err(broken_declaration_rule(Rule::SignatureParameterCount, subject));
        }

        if callable.result() != *signature.result() {
            return Err(broken_declaration_rule(Rule::SignatureResultMismatch, subject));
        }

        if let Some(receiver) = signature.receiver() {
            validate_owned_parameter(&record.owner, &receiver.parameter(), SymbolKind::ReceiverParameter, surface)?;
        }

        for parameter in signature.parameters() {
            validate_owned_parameter(&record.owner, parameter, SymbolKind::CallableParameter, surface)?;
        }

        let relationship_parameters = relationship_members(
            surface,
            owner,
            bray_symbols::SymbolRelationshipKind::CallableParameter,
            SymbolKind::CallableParameter,
        );

        if signature.parameters() != relationship_parameters.as_slice() {
            return Err(broken_declaration_rule(Rule::SignatureParametersMismatch, subject));
        }

        let relationship_receivers = relationship_members(
            surface,
            owner,
            bray_symbols::SymbolRelationshipKind::CallableParameter,
            SymbolKind::ReceiverParameter,
        );

        let expected_receiver = match relationship_receivers.as_slice() {
            [] => None,
            [receiver] => Some(receiver.clone()),
            _ => return Err(broken_declaration_rule(Rule::ReceiverDuplicate, subject)),
        };

        if signature.receiver().map(|receiver| receiver.parameter()) != expected_receiver {
            return Err(broken_declaration_rule(Rule::ReceiverMismatch, subject));
        }

        validate_clause_roots(
            self,
            signature.clauses(),
            signature.receiver().is_some(),
            signature.parameters().len(),
            subject,
        )?;

        self.validate_execution_phase_promises(record)
    }

    fn validate_generic_declaration(
        &self,
        declaration: &crate::InterfaceGenericDeclaration,
        surface: &PackageInterfaceSurface,
    ) -> Result<(), InterfaceValidationError> {
        let owner = local_symbol(&declaration.owner)?;
        let owner_kind = validate_symbol_kind(&declaration.owner, surface)?;
        let subject = Some(Subject::Declaration(owner.raw()));

        if !owner_kind.supports_generic_substitutions() {
            return Err(broken_declaration_rule(Rule::GenericOwnerKind, subject));
        }

        if !declaration.parameters.is_empty() && !owner_kind.admits_generic_parameters() {
            return Err(broken_declaration_rule(Rule::GenericParametersNotAdmitted, subject));
        }

        for parameter in &*declaration.parameters {
            let parameter_kind = validate_symbol_kind(parameter, surface)?;
            let parameter_subject = declaration_subject(parameter);

            if !bray_symbols::SymbolRelationshipKind::GenericParameter.supports(owner_kind, parameter_kind) {
                return Err(broken_declaration_rule(Rule::GenericParameterKind, parameter_subject));
            }

            if reference_owner(parameter, surface)? != Some(reference_key(&declaration.owner, surface)?) {
                return Err(broken_declaration_rule(Rule::GenericParameterOwner, parameter_subject));
            }
        }

        let relationship_parameters = surface
            .relationships_for(owner, bray_symbols::SymbolRelationshipKind::GenericParameter)
            .iter()
            .map(|relationship| InterfaceSymbolReference::Local(relationship.member()))
            .collect::<Vec<_>>();

        if declaration.parameters.as_ref() != relationship_parameters.as_slice() {
            return Err(broken_declaration_rule(Rule::GenericParametersMismatch, subject));
        }

        Ok(())
    }

    fn validate_callable_contract(
        &self,
        contract: &InterfaceCallableContract,
        symbol_count: usize,
        dependency_count: usize,
    ) -> Result<(), InterfaceValidationError> {
        self.validate_references(contract, symbol_count, dependency_count)?;

        let subject = declaration_subject(&contract.owner);
        let mut clause_ordinals = BTreeSet::new();

        for clauses in [
            contract.contract.invocation_preconditions(),
            contract.contract.static_constraints(),
            contract.contract.normal_completion_postconditions(),
        ] {
            if !clauses.windows(2).all(|pair| pair[0].ordinal() < pair[1].ordinal()) {
                return Err(broken_declaration_rule(Rule::ClauseOrder, subject));
            }

            for clause in clauses {
                if !clause_ordinals.insert(clause.ordinal()) {
                    return Err(broken_declaration_rule(Rule::ClauseOrdinalDuplicate, subject));
                }

                match clause.predicate() {
                    Some(predicate) => self.validate_predicate_summary(predicate)?,
                    None if clause.kind() == CallableContractClauseKind::Static => {}
                    None => return Err(broken_declaration_rule(Rule::ClauseWithoutPredicate, subject)),
                }
            }
        }

        self.validate_phase_behaviors(contract.contract.phase_behaviors())
    }

    fn validate_call_facts(
        &self,
        record: &InterfaceCallFacts,
        surface: &PackageInterfaceSurface,
        symbol_count: usize,
        dependency_count: usize,
    ) -> Result<(), InterfaceValidationError> {
        self.validate_references(record, symbol_count, dependency_count)?;

        let facts = record.facts();

        let inputs = usize::try_from(facts.inputs()).expect("the number of inputs fits the address space");

        for condition in facts.conditions().iter().chain(facts.evidence()) {
            self.validate_execution_term(*condition, inputs, true, surface)?;
        }

        let borrowed = [facts.lent_inputs(), facts.handed_on_inputs()];

        if let Some(position) = borrowed
            .into_iter()
            .flatten()
            .flatten()
            .find(|position| **position >= facts.inputs())
        {
            return Err(crate::semantic::codec::broken_rule(
                bray_diagnostics::DiagnosticInterfaceSemanticRule::TermArgumentOutOfRange,
                Some(Subject::Parameter(*position)),
            ));
        }

        for entry in facts.outside_borrows() {
            let is_valid = match entry.root() {
                AccessPathRoot::Static(declaration, arguments) => {
                    has_own_arguments(self, declaration, arguments.as_ref())?
                }
                AccessPathRoot::External => entry.steps().is_empty(),
                AccessPathRoot::Receiver | AccessPathRoot::Parameter(_) => false,
            };

            if !is_valid {
                return Err(broken_declaration_rule(Rule::SignatureAccessPathRoot, None));
            }
        }

        Ok(())
    }

    fn validate_type_requirements(
        &self,
        record: &InterfaceTypeRequirements,
        surface: &PackageInterfaceSurface,
        symbol_count: usize,
        dependency_count: usize,
    ) -> Result<(), InterfaceValidationError> {
        self.validate_references(record, symbol_count, dependency_count)?;

        for requirement in &**record.requirements() {
            self.validate_predicate_summary(*requirement)?;

            if let Some(condition) = requirement.condition() {
                self.validate_execution_term(condition, 1, false, surface)?;
            }
        }

        Ok(())
    }

    pub(super) fn validate_predicate_summary(
        &self,
        predicate: PredicateSemanticSummary<InterfaceIds>,
    ) -> Result<(), InterfaceValidationError> {
        let execution = self.predicate_uses_execution(predicate.condition())?;

        // A failed check reports the assertion's explicit message, which is a string.
        if let Some(message) = predicate.assertion().flatten()
            && !super::super::template::representation_type(
                self,
                Some(self.constant_value_at(message)?.ty()),
                bray_compiler_known::RepresentationRole::String,
            )
        {
            return Err(broken_declaration_rule(
                Rule::AssertionMessageNotString,
                Some(Subject::ConstantValue(message.raw())),
            ));
        }

        let execution_domain = predicate.domain() == bray_symbols::PredicateDomain::Execution;

        // This follows the existing check: a predicate is in the execution domain exactly when
        // it uses an execution requirement.
        if execution && !execution_domain {
            return Err(broken_declaration_rule(Rule::ExecutionRequirementOutsideExecutionDomain, None));
        }

        if !execution && execution_domain {
            return Err(broken_declaration_rule(Rule::ExecutionDomainWithoutRequirement, None));
        }

        // Only an ordinary condition can be asserted. A runtime check can't establish the others.
        if predicate.assertion().is_some() && predicate.domain() != bray_symbols::PredicateDomain::Value {
            return Err(broken_declaration_rule(Rule::AssertionOutsideValueDomain, None));
        }

        Ok(())
    }

    fn predicate_uses_execution(
        &self,
        condition: Option<crate::InterfaceConstantTermId>,
    ) -> Result<bool, InterfaceValidationError> {
        let mut execution = false;

        self.visit_constant_term_graph(condition, |term, child| {
            if let crate::InterfaceConstantTerm::PredicateCall { predicate, arguments } = term {
                let predicate = predicate.definition();

                let known = match &predicate {
                    crate::InterfaceSymbolReference::CompilerKnown(reference) => match reference.key().data() {
                        bray_symbols::SymbolKeyData::CompilerKnownDeclaration { key, .. } =>
                            bray_compiler_known::COMPILER_KNOWN_CATALOG.compiler_known_declaration_by_key(key)
                                .and_then(|declaration| declaration.implementation_hook())
                                .is_some_and(bray_compiler_known::ImplementationHook::is_execution_requirement),
                        _ => false,
                    },
                    _ => false,
                };

                if known {
                    let subject = declaration_subject(&predicate);

                    if !arguments.is_empty() {
                        return Err(broken_declaration_rule(Rule::ExecutionRequirementArguments, subject));
                    }

                    if !matches!(predicate, crate::InterfaceSymbolReference::CompilerKnown(reference) if reference.kind() == SymbolKind::Predicate)
                    {
                        return Err(broken_declaration_rule(Rule::ExecutionRequirementKind, subject));
                    }

                    execution = true;
                } else if let Some(definition) = self
                    .predicate_definitions
                    .iter()
                    .find(|definition| definition.signature().owner() == predicate)
                    && let bray_symbols::PredicateDefinitionState::Defined(summary) = definition.state()
                    && let Some(condition) = summary.condition()
                {
                    child(condition);
                }
            }

            Ok(())
        })?;

        Ok(execution)
    }

    /// Checks the meaning of a callable's phases. The caller has checked their references, and
    /// decoding already ordered their sets.
    pub(in crate::semantic::validation) fn validate_phase_behaviors(
        &self,
        behaviors: &CallablePhaseBehaviors<InterfaceIds>,
    ) -> Result<(), InterfaceValidationError> {
        for behavior in behaviors.phases() {
            if behavior.execution_promises().iter().any(|promise| promise.is_empty()) {
                return Err(broken_declaration_rule(Rule::EmptyPromise, None));
            }

            if !behavior
                .trusted_capabilities()
                .windows(2)
                .all(|pair| pair[0].ordinal() < pair[1].ordinal())
            {
                return Err(broken_declaration_rule(Rule::TrustedCapabilityOrder, None));
            }

            for predicate in behavior
                .predicate_requirements()
                .iter()
                .chain(behavior.predicate_guarantees())
                .chain(
                    behavior
                        .execution_promises()
                        .iter()
                        .flat_map(|promise| promise.entry().iter().chain(promise.guarantees())),
                )
            {
                self.validate_predicate_summary(*predicate)?;
            }

            for condition in behavior.execution_promises().iter().flat_map(|promise| promise.conditions()) {
                if let CheckedConstraintKind::Predicate(predicate) = condition {
                    self.validate_predicate_summary(*predicate)?;
                }
            }
        }

        Ok(())
    }

    /// Checks that the access clauses and conditional promises of a callable speak only of its inputs.
    pub(super) fn validate_phase_inputs(
        &self,
        behaviors: &CallablePhaseBehaviors<InterfaceIds>,
        has_receiver: bool,
        parameters: usize,
        surface: &PackageInterfaceSurface,
    ) -> Result<(), InterfaceValidationError> {
        for behavior in behaviors.phases() {
            validate_clause_roots(self, behavior.clauses(), has_receiver, parameters, None)?;
        }

        let inputs = parameters + usize::from(has_receiver);

        for promise in behaviors.phases().flat_map(|behavior| behavior.execution_promises()) {
            validate_clause_roots(self, promise.clauses(), has_receiver, parameters, None)?;

            for term in promise.entry().iter().filter_map(|predicate| predicate.condition()) {
                self.validate_execution_term(term, inputs, false, surface)?;
            }

            self.validate_static_conditions(promise.conditions(), surface)?;

            for term in promise.guarantees().iter().filter_map(|predicate| predicate.condition()) {
                self.validate_execution_term(term, inputs, true, surface)?;
            }
        }

        Ok(())
    }
}

/// Checks that each entry of the access clauses of a callable starts from one of its inputs, or from a static or `external`
/// where that has a meaning.
pub(super) fn validate_clause_roots(
    semantics: &InterfaceSemantics,
    clauses: &bray_symbols::AccessClauses<InterfaceIds>,
    has_receiver: bool,
    parameters: usize,
    subject: Option<Subject>,
) -> Result<(), InterfaceValidationError> {
    let entries = [clauses.borrows(), clauses.writes()];
    let entries = entries.into_iter().flatten().flatten().map(|entry| (entry, false, false));

    // An `isolated(...)` condition names storage that an input leads to. It is isolated from such storage or from
    // `external`.
    let isolated = clauses.required().iter().chain(clauses.isolated()).flat_map(|isolation| {
        [
            (isolation.storage(), true, true),
            (isolation.from(), true, false),
        ]
    });

    for (entry, is_isolated, is_storage) in entries.chain(isolated) {
        let is_valid = match entry.root() {
            AccessPathRoot::Receiver => has_receiver,
            AccessPathRoot::Parameter(ordinal) => ordinal.to_index().is_some_and(|ordinal| ordinal < parameters),
            // Storage outside the program has no parts.
            AccessPathRoot::External => !is_storage && entry.steps().is_empty(),
            AccessPathRoot::Static(declaration, arguments) => {
                !is_isolated && has_own_arguments(semantics, declaration, arguments.as_ref())?
            }
        };

        if !is_valid {
            return Err(broken_declaration_rule(Rule::SignatureAccessPathRoot, subject));
        }
    }

    Ok(())
}

/// Returns whether the arguments that an entry gives to a static are arguments for that static.
fn has_own_arguments(
    semantics: &InterfaceSemantics,
    declaration: &<InterfaceIds as SemanticIds>::Symbol<StaticSymbolId>,
    arguments: Option<&<InterfaceIds as SemanticIds>::Substitution>,
) -> Result<bool, InterfaceValidationError> {
    Ok(match arguments {
        Some(arguments) => semantics.substitution_at(*arguments)?.owner() == *declaration,
        None => true,
    })
}

fn validate_refinement_owner(
    owner: &InterfaceSymbolReference,
    surface: &PackageInterfaceSurface,
) -> Result<(), InterfaceValidationError> {
    if validate_symbol_kind(owner, surface)? != SymbolKind::Trait {
        return Err(broken_declaration_rule(
            Rule::RefinementOwnerNotTrait,
            declaration_subject(owner),
        ));
    }

    Ok(())
}

fn validate_callable_parameter_default(
    default: &crate::InterfaceCallableParameterDefault,
    surface: &PackageInterfaceSurface,
) -> Result<(), InterfaceValidationError> {
    let subject = declaration_subject(&default.parameter);

    if validate_symbol_kind(&default.parameter, surface)? != SymbolKind::CallableParameter {
        return Err(broken_declaration_rule(Rule::DefaultParameterKind, subject));
    }

    let parameter = local_symbol(&default.parameter)?;

    let has_provider = !surface
        .relationships_for(parameter, bray_symbols::SymbolRelationshipKind::DefaultProvider)
        .is_empty();

    match (default.is_present, has_provider) {
        (true, false) => return Err(broken_declaration_rule(Rule::DefaultWithoutProvider, subject)),
        (false, true) => return Err(broken_declaration_rule(Rule::ProviderWithoutDefault, subject)),
        _ => {}
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn execution_domains_require_the_actual_compiler_predicate() {
        use crate::{InterfaceConstantTerm, InterfaceConstantTermId};

        use bray_symbols::{PredicateDomain, PredicateSemanticSummary, SymbolOrdinal};

        let key = bray_symbols::SymbolKey::compiler_known_declaration(
            bray_compiler_known::CompilerKnownDeclarationKey::try_new("MainThreadExecution")
                .expect("fixture compiler known declaration key must be valid"),
            bray_symbols::SymbolKind::Predicate,
        )
        .expect("fixture `bray_symbols::SymbolKey::compiler_known_declaration` call must succeed");

        let predicate = crate::InterfaceSymbolReference::CompilerKnown(
            crate::CompilerKnownSymbolReference::try_new(key)
                .expect("fixture compiler known symbol reference must be valid"),
        );

        let predicate =
            bray_symbols::PredicateInstanceData::new(predicate, crate::InterfaceGenericSubstitutionId::new(0));

        let semantics = crate::InterfaceSemantics::new().with_values(
            [crate::InterfaceType::Tuple([].into())],
            [],
            [
                InterfaceConstantTerm::CallableArgument(SymbolOrdinal::new(0)),
                InterfaceConstantTerm::PredicateCall { predicate: predicate.clone(), arguments: [].into() },
                InterfaceConstantTerm::Typed {
                    term: InterfaceConstantTermId::new(1),
                    ty: crate::InterfaceTypeId::new(0),
                },
                InterfaceConstantTerm::Typed {
                    term: InterfaceConstantTermId::new(3),
                    ty: crate::InterfaceTypeId::new(0),
                },
                InterfaceConstantTerm::PredicateCall {
                    predicate,
                    arguments: [InterfaceConstantTermId::new(0)].into(),
                },
                InterfaceConstantTerm::Binary {
                    operation: bray_symbols::ConstantBinaryOperation::LogicalOr,
                    left: InterfaceConstantTermId::new(0),
                    right: InterfaceConstantTermId::new(2),
                },
                InterfaceConstantTerm::Binary {
                    operation: bray_symbols::ConstantBinaryOperation::LogicalAnd,
                    left: InterfaceConstantTermId::new(2),
                    right: InterfaceConstantTermId::new(2),
                },
                InterfaceConstantTerm::Unary {
                    operation: bray_symbols::ConstantUnaryOperation::LogicalNot,
                    operand: InterfaceConstantTermId::new(4),
                },
            ],
        );

        use bray_diagnostics::{DiagnosticInterfaceDeclarationRule as Rule, DiagnosticInterfaceSemanticRule};

        let rule = |rule| Err(crate::semantic::codec::broken_declaration_rule(rule, None));
        let outside = || rule(Rule::ExecutionRequirementOutsideExecutionDomain);
        let without = || rule(Rule::ExecutionDomainWithoutRequirement);
        let arguments = || rule(Rule::ExecutionRequirementArguments);

        for (term, domain, expected) in [
            (None, PredicateDomain::Value, Ok(())),
            (None, PredicateDomain::Execution, without()),
            (Some(0), PredicateDomain::Value, Ok(())),
            (Some(0), PredicateDomain::Execution, without()),
            (Some(1), PredicateDomain::Execution, Ok(())),
            (Some(1), PredicateDomain::Value, outside()),
            (Some(1), PredicateDomain::Trusted, outside()),
            (Some(0), PredicateDomain::Trusted, Ok(())),
            (Some(2), PredicateDomain::Execution, Ok(())),
            (
                Some(3),
                PredicateDomain::Execution,
                Err(crate::semantic::codec::broken_rule(
                    DiagnosticInterfaceSemanticRule::TermCycle,
                    Some(bray_diagnostics::DiagnosticInterfaceSemanticSubject::ConstantTerm(3)),
                )),
            ),
            (Some(4), PredicateDomain::Execution, arguments()),
            (Some(5), PredicateDomain::Execution, Ok(())),
            (Some(5), PredicateDomain::Value, outside()),
            (Some(6), PredicateDomain::Execution, Ok(())),
            (Some(7), PredicateDomain::Execution, arguments()),
        ] {
            let summary =
                PredicateSemanticSummary::new().with_condition(term.map(InterfaceConstantTermId::new), domain);

            assert_eq!(semantics.validate_predicate_summary(summary), expected, "{term:?} {domain:?}");
        }
    }

    #[test]
    fn assertion_messages_are_strings() {
        use crate::{InterfaceConstantValue, InterfaceConstantValueId, InterfaceConstantValueKind, InterfaceTypeId};

        let string = bray_symbols::SymbolKey::compiler_known_declaration(
            bray_compiler_known::CompilerKnownDeclarationKey::try_new("String")
                .expect("fixture compiler known declaration key must be valid"),
            bray_symbols::SymbolKind::Struct,
        )
        .expect("fixture `bray_symbols::SymbolKey::compiler_known_declaration` call must succeed");

        let string = crate::InterfaceType::Named {
            definition: crate::InterfaceSymbolReference::CompilerKnown(
                crate::CompilerKnownSymbolReference::try_new(string)
                    .expect("fixture compiler known symbol reference must be valid"),
            ),
            substitution: crate::InterfaceGenericSubstitutionId::new(0),
        };

        let semantics = crate::InterfaceSemantics::new().with_values(
            [string, crate::InterfaceType::Tuple([].into())],
            [
                InterfaceConstantValue::new(
                    InterfaceTypeId::new(0),
                    InterfaceConstantValueKind::String("positive".into()),
                ),
                InterfaceConstantValue::new(InterfaceTypeId::new(1), InterfaceConstantValueKind::Boolean(true)),
            ],
            [],
        );

        for (assertion, expected) in [
            (None, Ok(())),
            (Some(None), Ok(())),
            (Some(Some(0)), Ok(())),
            (
                Some(Some(1)),
                Err(crate::semantic::codec::broken_declaration_rule(
                    bray_diagnostics::DiagnosticInterfaceDeclarationRule::AssertionMessageNotString,
                    Some(bray_diagnostics::DiagnosticInterfaceSemanticSubject::ConstantValue(1)),
                )),
            ),
            (
                Some(Some(2)),
                Err(crate::semantic::codec::missing_slot(
                    crate::InterfaceValidationField::ConstantValue,
                    2,
                    2,
                )),
            ),
        ] {
            let summary = bray_symbols::PredicateSemanticSummary::new()
                .with_assertion(assertion.map(|message| message.map(InterfaceConstantValueId::new)));

            assert_eq!(semantics.validate_predicate_summary(summary), expected, "{assertion:?}");
        }
    }
}
