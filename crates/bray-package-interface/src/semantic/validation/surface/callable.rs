use std::collections::BTreeSet;

use bray_symbols::{
    CallableContractClauseKind, CallablePhaseBehaviors, PredicateSemanticSummary, SymbolKind,
};

use crate::semantic::model::InterfaceCallableContract;
use crate::{
    InterfaceIds, InterfaceSemanticRecordKind, InterfaceSemantics, InterfaceSymbolReference,
    InterfaceValidationError, PackageInterfaceSurface,
};

use super::context::semantic_record_error;
use super::reference::{
    local_symbol, reference_key, reference_owner, relationship_members, validate_index,
    validate_owned_parameter, validate_symbol, validate_symbol_kind,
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
                .map_err(|error| {
                    semantic_record_error(
                        error,
                        InterfaceSemanticRecordKind::CallableContracts,
                        index,
                    )
                })?;
        }

        for (index, signature) in self.callable_signatures.iter().enumerate() {
            self.validate_callable_signature(signature, surface)
                .map_err(|error| {
                    semantic_record_error(
                        error,
                        InterfaceSemanticRecordKind::CallableSignature,
                        index,
                    )
                })?;
        }

        for (index, declaration) in self.generic_declarations.iter().enumerate() {
            self.validate_generic_declaration(declaration, surface)
                .map_err(|error| {
                    semantic_record_error(
                        error,
                        InterfaceSemanticRecordKind::GenericDeclaration,
                        index,
                    )
                })?;
        }

        for ty in &*self.types {
            if let crate::InterfaceType::Callable {
                parameters,
                phase_behaviors,
                ..
            } = ty
            {
                self.validate_promise_terms(phase_behaviors, parameters.len(), surface)?;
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
                semantic_record_error(
                    error,
                    InterfaceSemanticRecordKind::CallableParameterDefault,
                    index,
                )
            })?;
        }

        Ok(())
    }

    fn validate_callable_signature(
        &self,
        signature: &crate::InterfaceCallableSignature,
        surface: &PackageInterfaceSurface,
    ) -> Result<(), InterfaceValidationError> {
        let owner = local_symbol(&signature.owner)?;
        let owner_kind = validate_symbol_kind(&signature.owner, surface)?;

        if !owner_kind.is_callable() {
            return Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Reference,
            ));
        }

        validate_index(signature.callable_type.to_index(), self.types.len())?;
        validate_index(signature.result.to_index(), self.types.len())?;

        validate_index(
            signature.result_dependencies.to_index(),
            self.dependency_contracts.len(),
        )?;

        let result_dependencies = &self.dependency_contracts[signature
            .result_dependencies
            .to_index()
            .expect("validated dependency index")];

        self.validate_captured_execution(result_dependencies,
            signature.parameters.len() + usize::from(signature.receiver.is_some()), surface)?;

        for condition in result_dependencies.captured_values().iter().flat_map(|row| row.ownership.conditions()) {
            self.validate_execution_term(
                *condition,
                signature.parameters.len() + usize::from(signature.receiver.is_some()),
                true,
                surface,
            )?;
        }

        for transfer in result_dependencies.captured_values().iter().flat_map(|row| row.ownership.transfers()) {
            self.validate_owned_transfer(
                transfer,
                signature.parameters.len() + usize::from(signature.receiver.is_some()),
                surface,
            )?;
        }

        for carrier in result_dependencies.captured_values().iter().flat_map(|row| row.carriers.iter()) {
            self.validate_execution_term(
                carrier.guarantee(),
                signature.parameters.len() + usize::from(signature.receiver.is_some()),
                true,
                surface,
            )?;
        }

        let Some(crate::InterfaceType::Callable {
            parameters, result, ..
        }) = signature
            .callable_type
            .to_index()
            .and_then(|index| self.types.get(index))
        else {
            return Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Reference,
            ));
        };

        if parameters.len() != signature.parameters.len() || *result != signature.result {
            return Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Reference,
            ));
        }

        let input_types = signature.receiver.iter().map(|receiver| receiver.ty)
            .chain(parameters.iter().map(|parameter| parameter.ty)).collect::<Vec<_>>();

        for transfer in result_dependencies.captured_values().iter().flat_map(|row| row.ownership.transfers()) {
            self.validate_owned_preservation(transfer, &input_types, surface)?;
        }

        if let Some(receiver) = &signature.receiver {
            validate_owned_parameter(
                &signature.owner,
                &receiver.parameter,
                SymbolKind::ReceiverParameter,
                surface,
            )?;

            validate_index(receiver.ty.to_index(), self.types.len())?;
        }

        for parameter in &*signature.parameters {
            validate_owned_parameter(
                &signature.owner,
                parameter,
                SymbolKind::CallableParameter,
                surface,
            )?;
        }

        let relationship_parameters = relationship_members(
            surface,
            owner,
            bray_symbols::SymbolRelationshipKind::CallableParameter,
            SymbolKind::CallableParameter,
        );

        if signature.parameters.as_ref() != relationship_parameters.as_slice() {
            return Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Reference,
            ));
        }

        let relationship_receivers = relationship_members(
            surface,
            owner,
            bray_symbols::SymbolRelationshipKind::CallableParameter,
            SymbolKind::ReceiverParameter,
        );

        let expected_receiver = match relationship_receivers.as_slice() {
            [] => None,
            [receiver] => Some(receiver),
            _ => {
                return Err(crate::semantic::codec::invalid_value(
                    crate::InterfaceValidationField::Reference,
                ));
            }
        };

        if signature
            .receiver
            .as_ref()
            .map(|receiver| &receiver.parameter)
            != expected_receiver
        {
            return Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Reference,
            ));
        }

        self.validate_execution_phase_promises(signature)
    }

    fn validate_generic_declaration(
        &self,
        declaration: &crate::InterfaceGenericDeclaration,
        surface: &PackageInterfaceSurface,
    ) -> Result<(), InterfaceValidationError> {
        let owner = local_symbol(&declaration.owner)?;
        let owner_kind = validate_symbol_kind(&declaration.owner, surface)?;

        if !owner_kind.supports_generic_substitutions()
            || !declaration.parameters.is_empty() && !owner_kind.admits_generic_parameters()
        {
            return Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Reference,
            ));
        }

        for parameter in &*declaration.parameters {
            let parameter_kind = validate_symbol_kind(parameter, surface)?;

            if !bray_symbols::SymbolRelationshipKind::GenericParameter
                .supports(owner_kind, parameter_kind)
                || reference_owner(parameter, surface)?
                    != Some(reference_key(&declaration.owner, surface)?)
            {
                return Err(crate::semantic::codec::invalid_value(
                    crate::InterfaceValidationField::Reference,
                ));
            }
        }

        let relationship_parameters = surface
            .relationships_for(
                owner,
                bray_symbols::SymbolRelationshipKind::GenericParameter,
            )
            .iter()
            .map(|relationship| InterfaceSymbolReference::Local(relationship.member()))
            .collect::<Vec<_>>();

        if declaration.parameters.as_ref() != relationship_parameters.as_slice() {
            return Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Reference,
            ));
        }

        Ok(())
    }

    fn validate_callable_contract(
        &self,
        contract: &InterfaceCallableContract,
        symbol_count: usize,
        dependency_count: usize,
    ) -> Result<(), InterfaceValidationError> {
        validate_symbol(&contract.owner, symbol_count, dependency_count)?;
        self.validate_references(&contract.contract, symbol_count, dependency_count)?;

        let mut clause_ordinals = BTreeSet::new();

        for clauses in [
            contract.contract.invocation_preconditions(),
            contract.contract.static_constraints(),
            contract.contract.normal_completion_postconditions(),
        ] {
            if !clauses.windows(2).all(|pair| pair[0].ordinal() < pair[1].ordinal()) {
                return Err(invalid_reference());
            }

            for clause in clauses {
                if !clause_ordinals.insert(clause.ordinal()) {
                    return Err(invalid_reference());
                }

                match clause.predicate() {
                    Some(predicate) => self.validate_predicate_summary(predicate)?,
                    None if clause.kind() == CallableContractClauseKind::Static => {}
                    None => return Err(invalid_reference()),
                }
            }
        }

        self.validate_phase_behaviors(contract.contract.phase_behaviors(), symbol_count, dependency_count)
    }

    pub(super) fn validate_predicate_summary(
        &self,
        predicate: PredicateSemanticSummary<InterfaceIds>,
    ) -> Result<(), InterfaceValidationError> {
        let execution = self.predicate_uses_execution(predicate.condition())?;

        if execution == (predicate.domain() == bray_symbols::PredicateDomain::Execution) {
            Ok(())
        } else {
            Err(invalid_reference())
        }
    }

    fn predicate_uses_execution(
        &self,
        condition: Option<crate::InterfaceConstantTermId>,
    ) -> Result<bool, InterfaceValidationError> {
        use crate::InterfaceConstantTerm as Term;

        let invalid =
            || crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Reference);

        let mut execution = false;

        self.visit_constant_term_graph(condition, |term, child| {
            match term {
                Term::Typed { term, .. } => child(*term),
                Term::Unary { operand, .. } | Term::Conversion { operand, .. } => child(*operand),
                Term::NullablePresent(value) => child(*value),
                Term::RepeatedArray {
                    value: left,
                    count: right,
                }
                | Term::Binary { left, right, .. } => {
                    child(*left);
                    child(*right);
                }
                Term::VariantTest { subject, .. } => child(*subject),
                Term::Tuple(values) | Term::Array(values) => values.iter().copied().for_each(&mut *child),
                Term::Product(fields) | Term::Union { fields, .. } => {
                    fields.iter().map(|field| *field.value()).for_each(&mut *child);
                }
                Term::Call { arguments, .. } => arguments.iter().copied().for_each(&mut *child),
                Term::PredicateCall {
                    predicate,
                    arguments,
                    ..
                } => {
                    let known = match predicate {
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
                        if !arguments.is_empty()
                            || !matches!(predicate, crate::InterfaceSymbolReference::CompilerKnown(reference) if reference.kind() == SymbolKind::Predicate)
                        {
                            return Err(invalid());
                        }

                        execution = true;
                    } else if let Some(definition) = self
                        .predicate_definitions
                        .iter()
                        .find(|definition| &definition.owner == predicate)
                        && let Some(condition) = definition.condition
                    {
                        child(condition);
                    }

                    arguments.iter().copied().for_each(&mut *child);
                }
                Term::Projection { subject, kind } => {
                    child(*subject);
                    kind.term_references().for_each(&mut *child);
                }
                Term::Value(_)
                | Term::IntegerLiteral { .. }
                | Term::CallableArgument(_)
                | Term::Parameter(_)
                | Term::TargetProperty(_)
                | Term::DefinitionApplication { .. } => {}
                Term::TraitConstant { .. } => {}
            }

            Ok(())
        })?;

        Ok(execution)
    }

    /// Checks the references and meaning of a callable's phases. Decoding already ordered their sets.
    pub(in crate::semantic::validation) fn validate_phase_behaviors(
        &self,
        behaviors: &CallablePhaseBehaviors<InterfaceIds>,
        symbol_count: usize,
        dependency_count: usize,
    ) -> Result<(), InterfaceValidationError> {
        self.validate_references(behaviors, symbol_count, dependency_count)?;

        for behavior in behaviors.phases() {
            if behavior.execution_promises().iter().any(|promise| promise.properties().is_empty())
                || !behavior.trusted_capabilities().windows(2).all(|pair| pair[0].ordinal() < pair[1].ordinal())
            {
                return Err(invalid_reference());
            }

            for predicate in behavior
                .predicate_requirements()
                .iter()
                .chain(behavior.predicate_guarantees())
                .chain(behavior.execution_promises().iter().flat_map(|promise| promise.entry()))
            {
                self.validate_predicate_summary(*predicate)?;
            }
        }

        Ok(())
    }

    /// Checks that conditional promises only constrain the callable's inputs.
    pub(super) fn validate_promise_terms(
        &self,
        behaviors: &CallablePhaseBehaviors<InterfaceIds>,
        inputs: usize,
        surface: &PackageInterfaceSurface,
    ) -> Result<(), InterfaceValidationError> {
        for promise in behaviors.phases().flat_map(|behavior| behavior.execution_promises()) {
            for term in promise.entry().iter().filter_map(|predicate| predicate.condition()) {
                self.validate_execution_term(term, inputs, false, surface)?;
            }
        }

        Ok(())
    }
}

fn invalid_reference() -> InterfaceValidationError {
    crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Reference)
}

fn validate_callable_parameter_default(
    default: &crate::InterfaceCallableParameterDefault,
    surface: &PackageInterfaceSurface,
) -> Result<(), InterfaceValidationError> {
    if validate_symbol_kind(&default.parameter, surface)? != SymbolKind::CallableParameter {
        return Err(crate::semantic::codec::invalid_value(
            crate::InterfaceValidationField::Reference,
        ));
    }

    let parameter = local_symbol(&default.parameter)?;

    let has_provider = !surface
        .relationships_for(
            parameter,
            bray_symbols::SymbolRelationshipKind::DefaultProvider,
        )
        .is_empty();

    if default.is_present != has_provider {
        return Err(crate::semantic::codec::invalid_value(
            crate::InterfaceValidationField::Reference,
        ));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn execution_domains_require_the_actual_compiler_predicate() {
        use crate::{
            InterfaceConstantTerm, InterfaceConstantTermId, InterfaceDependencyContract,
            InterfaceDependencyContractId,
        };

        use bray_symbols::{PredicateDomain, PredicateSemanticSummary, SymbolOrdinal};

        let key = bray_symbols::SymbolKey::compiler_known_declaration(
            bray_compiler_known::CompilerKnownDeclarationKey::try_new("BlockingExecution")
                .expect("fixture compiler known declaration key must be valid"),
            bray_symbols::SymbolKind::Predicate,
        )
        .expect("fixture `bray_symbols::SymbolKey::compiler_known_declaration` call must succeed");

        let predicate = crate::InterfaceSymbolReference::CompilerKnown(
            crate::CompilerKnownSymbolReference::try_new(key)
                .expect("fixture compiler known symbol reference must be valid"),
        );

        let semantics = crate::InterfaceSemantics::new().with_values(
            [InterfaceDependencyContract::new([])],
            [crate::InterfaceType::Tuple([].into())],
            [],
            [
                InterfaceConstantTerm::CallableArgument(SymbolOrdinal::new(0)),
                InterfaceConstantTerm::PredicateCall {
                    predicate: predicate.clone(),
                    substitution: crate::InterfaceGenericSubstitutionId::new(0),
                    arguments: [].into(),
                },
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
                    substitution: crate::InterfaceGenericSubstitutionId::new(0),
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

        for (term, domain, valid) in [
            (None, PredicateDomain::Value, true),
            (None, PredicateDomain::Execution, false),
            (Some(0), PredicateDomain::Value, true),
            (Some(0), PredicateDomain::Execution, false),
            (Some(1), PredicateDomain::Execution, true),
            (Some(1), PredicateDomain::Value, false),
            (Some(1), PredicateDomain::Trusted, false),
            (Some(0), PredicateDomain::Trusted, true),
            (Some(2), PredicateDomain::Execution, true),
            (Some(3), PredicateDomain::Execution, false),
            (Some(4), PredicateDomain::Execution, false),
            (Some(5), PredicateDomain::Execution, true),
            (Some(5), PredicateDomain::Value, false),
            (Some(6), PredicateDomain::Execution, true),
            (Some(7), PredicateDomain::Execution, false),
        ] {
            let summary = PredicateSemanticSummary::new(InterfaceDependencyContractId::new(0))
                .with_condition(term.map(InterfaceConstantTermId::new), domain);

            assert_eq!(
                semantics.validate_predicate_summary(summary).is_ok(),
                valid,
                "{term:?} {domain:?}"
            );
        }
    }
}
