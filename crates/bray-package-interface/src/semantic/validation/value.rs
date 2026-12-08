use bray_symbols::{
    DependencyCallOutput, DependencyRequirement, DependencySubjectRoot, SemanticReference, SemanticValue,
};

use crate::{
    InterfaceDependencyContract, InterfaceIds, InterfaceLimit, InterfaceSemantics, InterfaceTypeId,
    InterfaceValidationContext, InterfaceValidationError, InterfaceValidationLimits,
};

use bray_diagnostics::DiagnosticInterfaceSemanticRule as Rule;

use super::saturating_u64;
use super::surface::{validate_index, validate_symbol};
use crate::InterfaceValidationField as Field;
use crate::semantic::codec::broken_rule;
use crate::semantic::model::{
    InterfaceConstantProjection, InterfaceConstantTerm, InterfaceConstantValueKind, InterfaceType,
};

impl InterfaceSemantics {
    pub(super) fn validate_value_graph(
        &self,
        symbol_count: usize,
        dependency_count: usize,
        limits: InterfaceValidationLimits,
    ) -> Result<(), InterfaceValidationError> {
        self.validate_all_references(&self.substitutions, symbol_count, dependency_count)?;
        self.validate_all_references(&self.trait_applications, symbol_count, dependency_count)?;
        self.validate_all_references(&self.callable_instances, symbol_count, dependency_count)?;
        self.validate_all_references(&self.implementation_instances, symbol_count, dependency_count)?;
        self.validate_all_references(&self.types, symbol_count, dependency_count)?;

        for ty in &*self.types {
            if let InterfaceType::Callable(callable) = ty {
                for parameter in callable.parameters() {
                    limits.check(InterfaceLimit::StringLength, saturating_u64(parameter.name().as_str().len()))?;
                }

                self.validate_phase_behaviors(callable.phase_behaviors())?;
            }
        }

        validate_type_depth(self, limits)?;

        self.validate_all_references(&self.constant_values, symbol_count, dependency_count)?;
        self.validate_all_references(&self.constant_terms, symbol_count, dependency_count)?;

        for value in &*self.constant_values {
            if let InterfaceConstantValueKind::String(value) = value.kind() {
                limits.check(InterfaceLimit::StringLength, saturating_u64(value.len()))?;
            }
        }

        for term in &*self.constant_terms {
            if let InterfaceConstantTerm::IntegerLiteral { value, .. } = term {
                limits.check(InterfaceLimit::BlobLength, saturating_u64(value.magnitude().len()))?;
            }
        }

        for (index, contract) in self.dependency_contracts.iter().enumerate() {
            self.validate_dependency_contract(contract, symbol_count, dependency_count, limits)
                .map_err(|error| {
                    super::surface::with_context(
                        error,
                        InterfaceValidationContext::DependencyContract { index: saturating_u64(index) },
                    )
                })?;
        }

        Ok(())
    }

    /// Validates the meaning of one dependency contract.
    fn validate_dependency_contract(
        &self,
        contract: &InterfaceDependencyContract,
        symbol_count: usize,
        dependency_count: usize,
        limits: InterfaceValidationLimits,
    ) -> Result<(), InterfaceValidationError> {
        for requirement in contract.lifetime_requirements() {
            validate_dependency_requirement(requirement, 0, limits, &mut Vec::new())?;
        }

        for requirement in contract.synchronous_cleanup() {
            validate_cleanup_requirement(requirement)?;
        }

        self.validate_references(contract, symbol_count, dependency_count)?;
        self.validate_captured_value_graph(contract, limits)?;

        for outcome in contract.captured_values() {
            outcome.ownership.check_canonical().map_err(invalid_dependency_value)?;

            validate_owned_result(&outcome.ownership, limits)?;
        }

        let storage_rows = contract
            .captured_values()
            .iter()
            .map(|outcome| (outcome.references.as_ref(), outcome.stored_values.as_ref()))
            .chain(
                contract
                    .failure_outcomes()
                    .into_iter()
                    .flatten()
                    .map(|outcome| (outcome.references.as_ref(), outcome.stored_values.as_ref())),
            );

        // Decoding sorts these sets but does not merge them, so a repeated destination or a
        // relation repeated with another provenance is a contradiction.
        for (references, stored_values) in storage_rows.clone() {
            let origin = |relation: &bray_symbols::DependencyBorrowRelation<_, _>| {
                relation
                    .clone()
                    .with_provenance(bray_symbols::DependencyReferenceProvenance::Alternatives)
            };

            if stored_values
                .windows(2)
                .any(|pair| pair[0].destination() == pair[1].destination())
            {
                return Err(broken_rule(Rule::StoredValueDestinationDuplicate, None));
            }

            if references.windows(2).any(|pair| origin(&pair[0]) == origin(&pair[1])) {
                return Err(broken_rule(Rule::ReferenceRelationDuplicate, None));
            }
        }

        for stored in storage_rows.clone().flat_map(|(_, stored)| stored) {
            for (endpoint, destination) in std::iter::once((stored.destination(), true))
                .chain(stored.sources().iter().map(|source| (source, false)))
            {
                let root = endpoint.subject().subject_root();

                if !(matches!(
                    root,
                    DependencySubjectRoot::Receiver
                        | DependencySubjectRoot::Parameter(_)
                        | DependencySubjectRoot::ProductStatic(_)
                        | DependencySubjectRoot::ExactThreadStatic(_)
                        | DependencySubjectRoot::StaticInstance(..)
                ) || destination && matches!(root, DependencySubjectRoot::Result))
                {
                    let rule = if destination {
                        Rule::StoredValueDestinationRoot
                    } else {
                        Rule::StoredValueSourceRoot
                    };

                    return Err(broken_rule(rule, None));
                }

                limits.check(InterfaceLimit::SemanticTypeDepth, u64::from(endpoint.dereferences()))?;

                if u64::from(endpoint.dereferences()) > bray_symbols::EXECUTION_CONDITION_WORK_LIMIT as u64 {
                    return Err(broken_rule(Rule::StoredValueDereferenceLimit, None));
                }
            }
        }

        contract
            .check_storage_effects()
            .map_err(|(defect, _)| invalid_dependency_value(defect))?;

        Ok(())
    }

    /// Checks that every ID in a semantic value names a record or symbol of this interface.
    pub(in crate::semantic::validation) fn validate_references<T: SemanticValue<InterfaceIds>>(
        &self,
        value: &T,
        symbol_count: usize,
        dependency_count: usize,
    ) -> Result<(), InterfaceValidationError> {
        let mut result = Ok(());

        value.references(|reference| {
            if result.is_ok() {
                result = self.validate_reference(reference, symbol_count, dependency_count);
            }
        });

        result
    }

    fn validate_reference(
        &self,
        reference: SemanticReference<InterfaceIds>,
        symbol_count: usize,
        dependency_count: usize,
    ) -> Result<(), InterfaceValidationError> {
        match reference {
            SemanticReference::Type(id) => validate_index(Field::Type, id.raw(), self.types.len()),
            SemanticReference::ConstantValue(id) => {
                validate_index(Field::ConstantValue, id.raw(), self.constant_values.len())
            }
            SemanticReference::ConstantTerm(id) => {
                validate_index(Field::ConstantTerm, id.raw(), self.constant_terms.len())
            }
            SemanticReference::Substitution(id) => {
                validate_index(Field::Substitution, id.raw(), self.substitutions.len())
            }
            SemanticReference::TraitApplication(id) => {
                validate_index(Field::TraitApplication, id.raw(), self.trait_applications.len())
            }
            SemanticReference::DependencyContract(id) => {
                validate_index(Field::DependencyContract, id.raw(), self.dependency_contracts.len())
            }
            SemanticReference::CallableInstance(id) => {
                validate_index(Field::CallableInstance, id.raw(), self.callable_instances.len())
            }
            SemanticReference::ImplementationInstance(id) => {
                validate_index(Field::ImplementationInstance, id.raw(), self.implementation_instances.len())
            }
            SemanticReference::ImplementationRequirement((subject, application)) => {
                validate_index(Field::Type, subject.raw(), self.types.len())?;

                validate_index(Field::TraitApplication, application.raw(), self.trait_applications.len())
            }
            SemanticReference::StaticReference(id) => self.validate_references(&id, symbol_count, dependency_count),
            SemanticReference::Symbol(id) => validate_symbol(&id, symbol_count, dependency_count),
        }
    }

    pub(in crate::semantic::validation) fn validate_all_references<T: SemanticValue<InterfaceIds>>(
        &self,
        values: &[T],
        symbol_count: usize,
        dependency_count: usize,
    ) -> Result<(), InterfaceValidationError> {
        values
            .iter()
            .try_for_each(|value| self.validate_references(value, symbol_count, dependency_count))
    }
}

/// Requirements a synchronous body imposes on its callers: type cleanup and closed cleanup calls.
fn validate_cleanup_requirement(
    requirement: &DependencyRequirement<InterfaceIds>,
) -> Result<(), InterfaceValidationError> {
    match requirement {
        DependencyRequirement::SynchronousCleanup(_)
        | DependencyRequirement::SynchronousInputCleanup { .. }
        | DependencyRequirement::FinalizerBodyCleanup(_)
        | DependencyRequirement::DefaultCleanup { .. } => Ok(()),
        DependencyRequirement::ResultCall {
            output: DependencyCallOutput::SynchronousCleanup,
            inputs,
            ..
        } if inputs.is_empty() => Ok(()),
        DependencyRequirement::ResultCall {
            output: DependencyCallOutput::SynchronousCleanup, ..
        } => Err(broken_rule(Rule::CleanupCallWithInputs, None)),
        _ => Err(broken_rule(Rule::CleanupRequirementKind, None)),
    }
}

/// Checks the meaning of an output requirement. Its references are checked separately.
fn validate_dependency_requirement(
    requirement: &DependencyRequirement<InterfaceIds>,
    depth: u64,
    limits: InterfaceValidationLimits,
    scopes: &mut Vec<usize>,
) -> Result<(), InterfaceValidationError> {
    limits.check(InterfaceLimit::SemanticTypeDepth, depth)?;

    let nested = |requirements: &[DependencyRequirement<InterfaceIds>], scopes: &mut Vec<usize>| {
        requirements
            .iter()
            .try_for_each(|nested| validate_dependency_requirement(nested, depth.saturating_add(1), limits, scopes))
    };

    match requirement {
        DependencyRequirement::CleanupDependencies { requirements, .. } => nested(requirements, scopes),
        DependencyRequirement::SynchronousCleanup(_)
        | DependencyRequirement::SynchronousInputCleanup { .. }
        | DependencyRequirement::FinalizerBodyCleanup(_)
        | DependencyRequirement::DefaultCleanup { .. } => {
            Err(broken_rule(Rule::CleanupRequirementOutsideCleanup, None))
        }
        DependencyRequirement::Variable { depth, ordinal } => {
            let count = usize::try_from(*depth)
                .ok()
                .and_then(|depth| scopes.iter().rev().nth(depth))
                .copied();

            if count.is_some_and(|count| u64::from(ordinal.raw()) < count as u64) {
                Ok(())
            } else {
                Err(broken_rule(Rule::DependencyVariableUnbound, None))
            }
        }
        DependencyRequirement::FixedPoint { definitions, result } => {
            scopes.push(definitions.len());

            for definition in definitions.iter() {
                nested(definition, scopes)?;
            }

            nested(result, scopes)?;
            scopes.pop();

            Ok(())
        }
        DependencyRequirement::ResultCall { output, inputs, .. } => {
            if *output == DependencyCallOutput::SynchronousCleanup {
                return Err(broken_rule(Rule::CleanupCallOutsideCleanup, None));
            }

            if inputs.windows(2).any(|pair| pair[0].root() >= pair[1].root()) {
                return Err(broken_rule(Rule::ResultCallInputOrder, None));
            }

            for input in inputs.iter() {
                if !matches!(
                    input.root(),
                    DependencySubjectRoot::Receiver | DependencySubjectRoot::Parameter(_)
                ) {
                    return Err(broken_rule(Rule::ResultCallInputRoot, None));
                }

                nested(input.values(), scopes)?;
                nested(input.storage(), scopes)?;
            }

            Ok(())
        }
        DependencyRequirement::Direct { .. } => Ok(()),
        DependencyRequirement::Guarded(guarded) => nested(guarded.requirements(), scopes),
    }
}

const fn invalid_dependency_value(defect: bray_diagnostics::DiagnosticSemanticValueDefect) -> InterfaceValidationError {
    crate::semantic::codec::invalid_semantic_value(crate::InterfaceValidationField::Dependency, defect)
}

fn validate_type_depth(
    semantics: &InterfaceSemantics,
    limits: InterfaceValidationLimits,
) -> Result<(), InterfaceValidationError> {
    let field = crate::InterfaceValidationField::Type;

    let depth = interface_type_graph_depth(&semantics.types).map_err(|error| match error {
        InterfaceTypeGraphError::MissingReference(index) => {
            crate::semantic::codec::malformed(crate::InterfaceMalformedCause::InvalidReference {
                field,
                index: u64::from(index),
                available: semantics.types.len() as u64,
            })
        }
        InterfaceTypeGraphError::Cycle(index) => {
            crate::semantic::codec::malformed(crate::InterfaceMalformedCause::Cycle { field, index: index as u64 })
        }
    })?;

    limits.check(InterfaceLimit::SemanticTypeDepth, depth)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::semantic) enum InterfaceTypeGraphError {
    MissingReference(u32),
    /// The type at this index reaches itself.
    Cycle(usize),
}

pub(in crate::semantic) fn interface_type_graph_depth(types: &[InterfaceType]) -> Result<u64, InterfaceTypeGraphError> {
    #[derive(Clone, Copy)]
    enum VisitState {
        Unvisited,
        Visiting,
        Complete(u64),
    }

    let mut states = vec![VisitState::Unvisited; types.len()];
    let mut maximum = 0_u64;

    for root in 0..types.len() {
        if matches!(states[root], VisitState::Complete(_)) {
            continue;
        }

        let mut pending = vec![(root, false)];

        while let Some((index, exiting)) = pending.pop() {
            let Some(ty) = types.get(index) else {
                return Err(InterfaceTypeGraphError::MissingReference(
                    u32::try_from(index).unwrap_or(u32::MAX),
                ));
            };

            if exiting {
                let mut depth = 1_u64;

                for child in direct_type_children(ty) {
                    let Some(child) = child.to_index() else {
                        return Err(InterfaceTypeGraphError::MissingReference(child.raw()));
                    };

                    let Some(VisitState::Complete(child_depth)) = states.get(child).copied() else {
                        return Err(InterfaceTypeGraphError::Cycle(child));
                    };

                    depth = depth.max(child_depth.saturating_add(1));
                }

                states[index] = VisitState::Complete(depth);
                maximum = maximum.max(depth);

                continue;
            }

            match states[index] {
                VisitState::Complete(_) => continue,
                VisitState::Visiting => return Err(InterfaceTypeGraphError::Cycle(index)),
                VisitState::Unvisited => states[index] = VisitState::Visiting,
            }

            pending.push((index, true));

            for child in direct_type_children(ty).into_iter().rev() {
                let Some(index) = child.to_index() else {
                    return Err(InterfaceTypeGraphError::MissingReference(child.raw()));
                };

                match states.get(index).copied() {
                    Some(VisitState::Unvisited) => pending.push((index, false)),
                    Some(VisitState::Visiting) => {
                        return Err(InterfaceTypeGraphError::Cycle(index));
                    }
                    Some(VisitState::Complete(_)) => {}
                    None => {
                        return Err(InterfaceTypeGraphError::MissingReference(child.raw()));
                    }
                }
            }
        }
    }

    Ok(maximum)
}

fn direct_type_children(ty: &InterfaceType) -> Vec<InterfaceTypeId> {
    match ty {
        InterfaceType::Tuple(elements) => elements.to_vec(),
        InterfaceType::Array { element, .. }
        | InterfaceType::FlexibleArray(element)
        | InterfaceType::Slice(element)
        | InterfaceType::Generator(element)
        | InterfaceType::Nullable(element)
        | InterfaceType::Borrow { target: element, .. } => vec![*element],
        InterfaceType::OwnedIndirection { storage, target } => vec![*storage, *target],
        InterfaceType::Callable(callable) => callable
            .parameters()
            .iter()
            .map(|parameter| parameter.ty())
            .chain([callable.result()])
            .collect(),
        InterfaceType::Error
        | InterfaceType::ExactInteger { .. }
        | InterfaceType::Named { .. }
        | InterfaceType::TypeParameter(_)
        | InterfaceType::ContextualSelf(_)
        | InterfaceType::TraitView(_) => Vec::new(),
        InterfaceType::TypeValuedMemberProjection { subject, .. } => vec![*subject],
    }
}

/// Checks an ownership layout's nesting and that its paths select owned storage, not elements.
fn validate_owned_result(
    result: &bray_symbols::DependencyOwnedResult<InterfaceConstantProjection, crate::InterfaceConstantTermId>,
    limits: InterfaceValidationLimits,
) -> Result<(), InterfaceValidationError> {
    let mut pending = vec![(result, 1_u64)];

    while let Some((result, depth)) = pending.pop() {
        limits.check(InterfaceLimit::SemanticTypeDepth, depth)?;

        match result {
            bray_symbols::DependencyOwnedResult::Transfer(transfer) => {
                if transfer.output().iter().any(selects_element) {
                    return Err(broken_rule(Rule::TransferOutputSelectsElement, None));
                }

                let mut masks = vec![(transfer.preservation(), depth.saturating_add(1))];

                while let Some((mask, depth)) = masks.pop() {
                    limits.check(InterfaceLimit::SemanticTypeDepth, depth)?;
                    limits.check(InterfaceLimit::RecordCount, saturating_u64(mask.children().len()))?;

                    for (projection, child) in mask.children() {
                        if selects_element(projection) {
                            return Err(broken_rule(Rule::PreservationMaskSelectsElement, None));
                        }

                        masks.push((child, depth.saturating_add(1)));
                    }
                }
            }
            bray_symbols::DependencyOwnedResult::Case { result, .. } => pending.push((result, depth.saturating_add(1))),
            bray_symbols::DependencyOwnedResult::All(values) | bray_symbols::DependencyOwnedResult::Choice(values) => {
                pending.extend(values.iter().map(|value| (value, depth.saturating_add(1))))
            }
        }
    }

    Ok(())
}

const fn selects_element(projection: &InterfaceConstantProjection) -> bool {
    matches!(
        projection,
        InterfaceConstantProjection::ArrayElement(_) | InterfaceConstantProjection::ArraySlice { .. }
    )
}

#[cfg(test)]
mod tests {
    use crate::{
        InterfaceConstantProjection, InterfaceConstantTerm, InterfaceConstantTermId, InterfaceConstantValue,
        InterfaceConstantValueId, InterfaceConstantValueKind, InterfaceType, InterfaceTypeId,
    };
    use crate::{InterfaceDependencyContract, InterfaceSemantics, InterfaceValidationLimits};
    use bray_diagnostics::DiagnosticInterfaceSemanticRule;
    use bray_symbols::{DependencyProjection, DependencyRequirement, DependencySubject, DependencySubjectRoot as Root};
    use bray_symbols::{DependencyStoredValue, DependencyStoredValuePath, SymbolOrdinal};
    use bray_symbols::{DependencyWitnessCarrier, IntegerConstant};

    /// Places a failure inside the first dependency contract, as value-graph validation reports it.
    fn in_first_contract(error: crate::InterfaceValidationError) -> crate::InterfaceValidationError {
        super::super::surface::with_context(error, crate::InterfaceValidationContext::DependencyContract { index: 0 })
    }

    #[test]
    fn stored_values_require_physical_input_and_output_roots() {
        for (destination, source, broken) in [
            (Root::Result, Root::Parameter(SymbolOrdinal::new(0)), None),
            (
                Root::EvaluationStorage,
                Root::Parameter(SymbolOrdinal::new(0)),
                Some(DiagnosticInterfaceSemanticRule::StoredValueDestinationRoot),
            ),
            (
                Root::Result,
                Root::ScopedCapability(SymbolOrdinal::new(0)),
                Some(DiagnosticInterfaceSemanticRule::StoredValueSourceRoot),
            ),
            (
                Root::Result,
                Root::Result,
                Some(DiagnosticInterfaceSemanticRule::StoredValueSourceRoot),
            ),
        ] {
            let path = |root| DependencyStoredValuePath::new(DependencySubject::new(root, []), 0);

            let semantics = InterfaceSemantics {
                dependency_contracts: vec![InterfaceDependencyContract::new([]).with_captured_values([
                    crate::InterfaceNormalOutcome::new(None, []).with_storage(
                        [],
                        [DependencyStoredValue::new(
                            path(destination),
                            [path(source)],
                            true,
                        )],
                    ),
                ])]
                .into(),
                ..InterfaceSemantics::default()
            };

            assert_eq!(
                semantics.validate_value_graph(0, 0, InterfaceValidationLimits::default()),
                broken.map_or(Ok(()), |rule| Err(in_first_contract(crate::semantic::codec::broken_rule(
                    rule, None
                )))),
            );
        }
    }

    #[test]
    fn outcomes_reject_contradictory_duplicates() {
        use bray_symbols::{
            CapturedReportPayload, CapturedValueTemplate, DependencyBorrowRelation, DependencyOwnedResult,
            DependencyReferenceKind, DependencyReferenceProvenance,
        };

        let parameter = |ordinal| DependencySubject::new(Root::Parameter(SymbolOrdinal::new(ordinal)), []);
        let result = DependencySubject::new(Root::Result, []);
        let path = |subject| DependencyStoredValuePath::new(subject, 0);
        let stored = |source| DependencyStoredValue::new(path(result.clone()), [path(parameter(source))], true);

        let relation =
            DependencyBorrowRelation::new(Some(parameter(0)), result.clone(), DependencyReferenceKind::Borrow);

        let payload = |complete| CapturedReportPayload {
            destination: result.clone(),
            requirements: [].into(),
            complete,
        };

        let validate = |outcome: crate::InterfaceNormalOutcome| {
            InterfaceSemantics {
                dependency_contracts: vec![InterfaceDependencyContract::new([]).with_captured_values([outcome])].into(),
                ..InterfaceSemantics::default()
            }
            .validate_value_graph(0, 0, InterfaceValidationLimits::default())
        };

        let valid = crate::InterfaceNormalOutcome::new(None, [])
            .with_report_payloads([payload(true)])
            .with_storage([relation.clone()], [stored(0)]);

        assert_eq!(validate(valid.clone()), Ok(()));

        let mut writes = valid.clone();

        writes.bindings = [
            (parameter(0), CapturedValueTemplate::Unknown),
            (
                parameter(0),
                CapturedValueTemplate::Deferred { alternatives: [].into(), unknown: true },
            ),
        ]
        .into();

        let mut payloads = valid.clone();

        payloads.report_payloads = [payload(false), payload(true)].into();

        let mut stored_values = valid.clone();

        stored_values.stored_values = [stored(0), stored(1)].into();

        let mut references = valid.clone();

        references.references = [
            relation.clone().with_provenance(DependencyReferenceProvenance::Exact),
            relation,
        ]
        .into();

        let mut ownership = valid;

        ownership.ownership = DependencyOwnedResult::Choice([].into());

        let rule = |rule| Err(in_first_contract(crate::semantic::codec::broken_rule(rule, None)));

        for (outcome, expected) in [
            (writes, rule(DiagnosticInterfaceSemanticRule::CapturedBindingOrder)),
            (payloads, rule(DiagnosticInterfaceSemanticRule::ReportPayloadOrder)),
            (
                stored_values,
                rule(DiagnosticInterfaceSemanticRule::StoredValueDestinationDuplicate),
            ),
            (references, rule(DiagnosticInterfaceSemanticRule::ReferenceRelationDuplicate)),
            (
                ownership,
                Err(in_first_contract(crate::semantic::codec::invalid_semantic_value(
                    crate::InterfaceValidationField::Dependency,
                    bray_diagnostics::DiagnosticSemanticValueDefect::OwnershipChoiceEmpty,
                ))),
            ),
        ] {
            assert_eq!(validate(outcome), expected);
        }
    }

    #[test]
    fn owned_transfer_outputs_reject_computation_even_without_a_callable() {
        let input = InterfaceConstantTermId::new(0);

        let unsupported = || {
            Err(in_first_contract(crate::semantic::codec::broken_rule(
                DiagnosticInterfaceSemanticRule::TransferOutputSelectsElement,
                None,
            )))
        };

        for (projection, expected) in [
            (InterfaceConstantProjection::TupleElement(SymbolOrdinal::new(0)), Ok(())),
            (InterfaceConstantProjection::ArrayElementOrdinal(SymbolOrdinal::new(0)), Ok(())),
            (InterfaceConstantProjection::NullableValue, Ok(())),
            (InterfaceConstantProjection::ArrayElement(input), unsupported()),
            (
                InterfaceConstantProjection::ArraySlice { lower: None, upper: None },
                unsupported(),
            ),
        ] {
            let semantics = InterfaceSemantics {
                constant_terms: vec![InterfaceConstantTerm::CallableArgument(SymbolOrdinal::new(
                    0,
                ))]
                .into(),
                dependency_contracts: vec![InterfaceDependencyContract::new([]).with_captured_values([
                    crate::InterfaceNormalOutcome::new(None, []).with_ownership(
                        bray_symbols::DependencyOwnedResult::Transfer(bray_symbols::DependencyOwnedTransfer::new(
                            input,
                            [projection],
                        )),
                    ),
                ])]
                .into(),
                ..InterfaceSemantics::default()
            };

            assert_eq!(
                semantics.validate_value_graph(0, 0, InterfaceValidationLimits::default()),
                expected
            );
        }
    }

    #[test]
    fn carrier_array_paths_require_fixed_unsigned_ordinals() {
        let rejected = || {
            Err(in_first_contract(crate::semantic::codec::broken_rule(
                DiagnosticInterfaceSemanticRule::CarrierElementOrdinal,
                Some(bray_diagnostics::DiagnosticInterfaceSemanticSubject::ConstantTerm(0)),
            )))
        };

        for (kind, dynamic, expected) in [
            (InterfaceConstantValueKind::Integer(IntegerConstant::from_u64(0)), false, Ok(())),
            (
                InterfaceConstantValueKind::Integer(IntegerConstant::from_u64(u64::from(u32::MAX))),
                false,
                Ok(()),
            ),
            (
                InterfaceConstantValueKind::Integer(IntegerConstant::from_u64(u64::from(u32::MAX) + 1)),
                false,
                rejected(),
            ),
            (InterfaceConstantValueKind::Boolean(false), false, rejected()),
            (
                InterfaceConstantValueKind::Integer(IntegerConstant::from_u64(0)),
                true,
                rejected(),
            ),
        ] {
            let term = if dynamic {
                InterfaceConstantTerm::CallableArgument(SymbolOrdinal::new(0))
            } else {
                InterfaceConstantTerm::Value(InterfaceConstantValueId::new(0))
            };

            let semantics = InterfaceSemantics {
                types: vec![InterfaceType::Tuple([].into())].into(),
                constant_values: vec![InterfaceConstantValue::new(InterfaceTypeId::new(0), kind)].into(),
                constant_terms: vec![term].into(),
                dependency_contracts: vec![InterfaceDependencyContract::new([]).with_captured_values([
                    crate::InterfaceNormalOutcome::new(None, []).with_carriers([DependencyWitnessCarrier::new(
                        InterfaceConstantTermId::new(0),
                        [DependencyProjection::Element(InterfaceConstantTermId::new(
                            0,
                        ))],
                    )]),
                ])]
                .into(),
                ..InterfaceSemantics::default()
            };

            assert_eq!(
                semantics.validate_value_graph(0, 0, InterfaceValidationLimits::default()),
                expected
            );
        }
    }

    #[test]
    fn dependency_variables_must_address_an_enclosing_equation() {
        for (depth, ordinal, valid) in [(0, 0, true), (1, 0, false), (0, 1, false)] {
            let variable = DependencyRequirement::variable(depth, SymbolOrdinal::new(ordinal));

            let semantics = InterfaceSemantics {
                dependency_contracts: vec![InterfaceDependencyContract::new([
                    DependencyRequirement::fixed_point([vec![variable.clone()]], [variable]),
                ])]
                .into(),
                ..InterfaceSemantics::default()
            };

            let result = semantics.validate_value_graph(0, 0, InterfaceValidationLimits::default());

            if valid {
                assert_eq!(result, Ok(()));
            } else {
                assert_eq!(
                    result,
                    Err(in_first_contract(crate::semantic::codec::broken_rule(
                        DiagnosticInterfaceSemanticRule::DependencyVariableUnbound,
                        None
                    )))
                );
            }
        }

        let semantics = InterfaceSemantics {
            dependency_contracts: vec![InterfaceDependencyContract::new([
                DependencyRequirement::variable(0, SymbolOrdinal::new(0)),
            ])]
            .into(),
            ..InterfaceSemantics::default()
        };

        assert_eq!(
            semantics.validate_value_graph(0, 0, InterfaceValidationLimits::default()),
            Err(in_first_contract(crate::semantic::codec::broken_rule(
                DiagnosticInterfaceSemanticRule::DependencyVariableUnbound,
                None
            )))
        );
    }
}
