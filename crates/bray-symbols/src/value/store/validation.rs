use super::{
    super::{
        CallableInstanceData, ConstantTermData, ConstantValueData, ConstantValueKind,
        DependencyContractTemplateData, DependencyProjection,
        DependencyRequirement, DependencySubject, GenericArgument,
        GenericSubstitutionData, GenericSubstitutionId, ImplementationInstanceData,
        SemanticValueStoreId, TraitApplicationData, TypeData, TypeId,
    },
    table::SemanticTables,
};
use crate::{SemanticValue, SemanticVisitor, SymbolIds};

pub(super) fn validate_type_data(
    tables: &SemanticTables,
    store: SemanticValueStoreId,
    data: &TypeData,
) {
    match data {
        TypeData::Error
        | TypeData::ExactInteger { .. }
        | TypeData::TypeParameter(_)
        | TypeData::ContextualSelf(_) => {}
        TypeData::Named { substitution, .. } => {
            tables.substitutions.get(store, *substitution);
        }
        TypeData::TypeValuedMemberProjection {
            subject,
            application,
            ..
        } => {
            tables.types.get(store, *subject);
            tables.trait_applications.get(store, *application);
        }
        TypeData::TraitView(application) => {
            tables.trait_applications.get(store, *application);
        }
        TypeData::Tuple(elements) => validate_types(tables, store, elements),
        TypeData::Array { element, length } => {
            tables.types.get(store, *element);
            tables.constant_terms.get(store, *length);
        }
        TypeData::FlexibleArray(target)
        | TypeData::Slice(target)
        | TypeData::Generator(target)
        | TypeData::Nullable(target)
        | TypeData::Borrow { target, .. } => {
            tables.types.get(store, *target);
        }
        TypeData::OwnedIndirection { storage, target } => {
            tables.types.get(store, *storage);
            tables.types.get(store, *target);
        }
        TypeData::Callable(callable) => {
            for parameter in callable.parameters() {
                tables.types.get(store, parameter.ty());
            }

            tables.types.get(store, callable.result());

            for behavior in std::iter::once(callable.phase_behaviors().invocation())
                .chain(callable.phase_behaviors().deferred_execution())
            {
                validate_types(tables, store, behavior.receiver_cleanup());
            }

            let dependencies = callable.dependency_contracts();

            tables
                .dependency_contracts
                .get(store, dependencies.invocation());

            if let Some(deferred) = dependencies.deferred_execution() {
                tables.dependency_contracts.get(store, deferred);
            }
        }
    }
}

pub(super) fn validate_constant_value_data(
    tables: &SemanticTables,
    store: SemanticValueStoreId,
    data: &ConstantValueData,
) {
    tables.types.get(store, data.ty());

    match data.kind() {
        ConstantValueKind::Borrowed(value) => {
            let borrowed = tables.constant_values.get(store, *value);
            let ty = tables.types.get(store, data.ty());

            assert!(
                matches!(ty, TypeData::Borrow { kind: crate::BorrowKind::Shared, target }
                if *target == borrowed.ty()),
                "constant observation retains its shared referent type: {data:?}"
            );
        }
        ConstantValueKind::NullablePresent(value) => {
            tables.constant_values.get(store, *value);
        }
        ConstantValueKind::Tuple(values) | ConstantValueKind::Array(values) => {
            validate_values(tables, store, values);
        }
        ConstantValueKind::Product(fields) => {
            validate_field_values(tables, store, fields);
        }
        ConstantValueKind::Union { fields, .. } => {
            validate_field_values(tables, store, fields);
        }
        ConstantValueKind::Error
        | ConstantValueKind::Boolean(_)
        | ConstantValueKind::Character(_)
        | ConstantValueKind::Integer(_)
        | ConstantValueKind::Real(_)
        | ConstantValueKind::Complex { .. }
        | ConstantValueKind::String(_)
        | ConstantValueKind::StaticAddress(_)
        | ConstantValueKind::Unit
        | ConstantValueKind::NullableAbsent => {}
    }
}

pub(super) fn validate_constant_term_data(
    tables: &SemanticTables,
    store: SemanticValueStoreId,
    data: &ConstantTermData,
) {
    match data {
        ConstantTermData::Typed { term, ty } => {
            tables.constant_terms.get(store, *term);
            tables.types.get(store, *ty);
        }
        ConstantTermData::Value(value) => {
            tables.constant_values.get(store, *value);
        }
        ConstantTermData::IntegerLiteral { .. } => {}
        ConstantTermData::CallableArgument(_)
        | ConstantTermData::Parameter(_)
        | ConstantTermData::TargetProperty(_) => {}
        ConstantTermData::Unary { operand, .. } => {
            tables.constant_terms.get(store, *operand);
        }
        ConstantTermData::RepeatedArray {
            value: left,
            count: right,
        }
        | ConstantTermData::Binary { left, right, .. } => {
            tables.constant_terms.get(store, *left);
            tables.constant_terms.get(store, *right);
        }
        ConstantTermData::Conversion { operand, target } => {
            tables.constant_terms.get(store, *operand);
            tables.types.get(store, *target);
        }
        ConstantTermData::VariantTest { subject: value, .. }
        | ConstantTermData::NullablePresent(value) => {
            tables.constant_terms.get(store, *value);
        }
        ConstantTermData::Tuple(values) | ConstantTermData::Array(values) => {
            for value in values.iter() {
                tables.constant_terms.get(store, *value);
            }
        }
        ConstantTermData::Product(fields) => {
            validate_field_terms(tables, store, fields);
        }
        ConstantTermData::Union { fields, .. } => {
            validate_field_terms(tables, store, fields);
        }
        ConstantTermData::TraitConstant { requirement, .. } => {
            tables.types.get(store, requirement.subject());

            tables
                .trait_applications
                .get(store, requirement.trait_application());
        }
        ConstantTermData::DefinitionApplication {
            definition,
            substitution,
            selected_implementation,
        } => {
            let expected = super::super::GenericOwnerId::try_new(definition.into_any())
                .expect("application definition must be a generic owner");

            validate_application_owner(tables, store, expected, *substitution);

            if let Some(implementation) = selected_implementation {
                tables.implementation_instances.get(store, *implementation);
            }
        }
        ConstantTermData::Call {
            callable,
            selected_implementation,
            arguments,
            implementation_witnesses,
        } => {
            tables.callable_instances.get(store, *callable);

            if let Some(implementation) = selected_implementation {
                tables.implementation_instances.get(store, *implementation);
            }

            for witness in implementation_witnesses.iter().copied() {
                tables.implementation_instances.get(store, witness);
            }

            for argument in arguments.iter().copied() {
                tables.constant_terms.get(store, argument);
            }
        }
        ConstantTermData::PredicateCall {
            predicate,
            arguments,
        } => {
            let expected = super::super::GenericOwnerId::try_new(predicate.definition().into_any())
                .expect("application definition must be a generic owner");

            validate_application_owner(tables, store, expected, predicate.substitution());

            for argument in arguments.iter().copied() {
                tables.constant_terms.get(store, argument);
            }
        }
        ConstantTermData::Projection(projection) => {
            tables.constant_terms.get(store, projection.subject());

            for term in projection.kind().term_references() {
                tables.constant_terms.get(store, term);
            }
        }
    }
}

fn validate_field_values<I>(
    tables: &SemanticTables,
    store: SemanticValueStoreId,
    fields: &[super::super::ConstantField<I, super::super::ConstantValueId>],
) {
    for field in fields {
        tables.constant_values.get(store, *field.value());
    }
}

fn validate_field_terms<I>(
    tables: &SemanticTables,
    store: SemanticValueStoreId,
    fields: &[super::super::ConstantField<I, super::super::ConstantTermId>],
) {
    for field in fields {
        tables.constant_terms.get(store, *field.value());
    }
}

pub(super) fn validate_substitution_data(
    tables: &SemanticTables,
    store: SemanticValueStoreId,
    data: &GenericSubstitutionData,
) {
    for binding in data.bindings() {
        match binding.argument() {
            GenericArgument::Type(ty) => {
                tables.types.get(store, ty);
            }
            GenericArgument::Constant(term) => {
                tables.constant_terms.get(store, term);
            }
        }
    }
}

pub(super) fn validate_trait_application_data(
    tables: &SemanticTables,
    store: SemanticValueStoreId,
    data: TraitApplicationData,
) {
    let symbol = crate::AnySymbolId::from(data.definition());

    let expected = super::super::GenericOwnerId::try_new(symbol)
        .expect("application definition must be a generic owner");

    validate_application_owner(tables, store, expected, data.substitution())
}

pub(super) fn validate_callable_instance_data(
    tables: &SemanticTables,
    store: SemanticValueStoreId,
    data: CallableInstanceData,
) {
    let expected = super::super::GenericOwnerId::try_new(data.definition().symbol())
        .expect("application definition must be a generic owner");

    validate_application_owner(tables, store, expected, data.substitution())
}

pub(super) fn validate_implementation_instance_data(
    tables: &SemanticTables,
    store: SemanticValueStoreId,
    data: ImplementationInstanceData,
) {
    let expected_symbol = data.definition().into_any();

    let expected = super::super::GenericOwnerId::try_new(expected_symbol)
        .expect("application definition must be a generic owner");

    validate_application_owner(tables, store, expected, data.substitution())
}

fn validate_application_owner(
    tables: &SemanticTables,
    store: SemanticValueStoreId,
    expected: super::super::GenericOwnerId,
    substitution: GenericSubstitutionId,
) {
    let substitution = tables.substitutions.get(store, substitution);
    let actual = substitution.owner();

    assert_eq!(actual, expected, "application substitution owner mismatch");
}

fn validate_captured_bindings(tables: &SemanticTables, store: SemanticValueStoreId,
    bindings: &[(crate::DependencySubject, crate::CapturedValueTemplate)],
) {
    assert!(bindings.windows(2).all(|pair| pair[0].0 < pair[1].0), "outcome destinations are unique and ordered");

    for (destination, value) in bindings {
        validate_dependency_projections(tables, store, destination.projections());

        for input in value.terms() { tables.constant_terms.get(store, *input); }

        for root in value.static_roots() {
            tables.substitutions.get(store, root.substitution());

            for witness in root.selected_witnesses() { tables.implementation_instances.get(store, *witness); }
        }

        for projection in value.projections() {
            validate_dependency_projections(tables, store, std::slice::from_ref(projection));
        }

        for node in value.nodes() {
            match node {
                super::super::CapturedValueTemplate::Operation(operation, values) => {
                    assert_eq!(operation.operand_count(), values.len(), "checked captured-value operation retains its operands");
                }
                super::super::CapturedValueTemplate::Deferred { alternatives, unknown } => {
                    assert!(!alternatives.is_empty() || *unknown, "a formed deferred value retains a feasible producer");

                    for alternative in alternatives.iter() {
                        assert!(alternative.owned_inputs.windows(2).all(|pair| pair[0] < pair[1])
                            && alternative.owned_inputs.iter().all(|ordinal| ordinal.to_index().is_some_and(|index| index < alternative.captures.len())),
                            "owned deferred inputs name distinct captured values");

                        if let Some(call) = &alternative.call {
                            tables.callable_instances.get(store, call.instance);

                            let crate::TypeData::Callable(signature) = tables.types.get(store, call.signature) else {
                                panic!("a deferred selection carries its callable signature");
                            };

                            if let Some(receiver) = call.receiver { tables.types.get(store, receiver); }

                            let required = signature.parameters().len() + usize::from(call.receiver.is_some());

                            assert!(alternative.captures.len() == required || signature.is_variadic() && alternative.captures.len() >= required,
                                "captured arguments match the selected deferred signature");

                            if let Some(r) = call.requirement {
                                tables.types.get(store, r.subject());
                                tables.trait_applications.get(store, r.trait_application());
                            }

                            for witness in call.dispatch.iter().chain(&*call.witnesses) { tables.implementation_instances.get(store, *witness); }
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

pub(super) fn validate_dependency_template_data(
    tables: &SemanticTables,
    store: SemanticValueStoreId,
    data: &DependencyContractTemplateData,
) {
    for outcome in data.captured_values() {
        if let Some(guard) = outcome.guard { tables.constant_terms.get(store, guard); }
        assert!(outcome.carriers.windows(2).all(|pair| pair[0] < pair[1]), "outcome witness carriers are unique and ordered");
        validate_captured_bindings(tables, store, &outcome.bindings);
    }

    for outcome in data.failure_outcomes().into_iter().flatten() {
        assert!(outcome.writes.iter().all(|(destination, _)| matches!(destination.subject_root(),
            crate::DependencySubjectRoot::Receiver | crate::DependencySubjectRoot::Parameter(_))),
            "abnormal exits publish only caller-visible writes");

        validate_captured_bindings(tables, store, &outcome.writes);
    }

    for condition in data.captured_values().iter().flat_map(|row| row.ownership.conditions()) {
        tables.constant_terms.get(store, *condition);
    }

    for transfer in data.captured_values().iter().flat_map(|row| row.ownership.transfers()) {
        tables.constant_terms.get(store, transfer.input());

        assert!(
            transfer.output().iter().all(|projection| matches!(
                projection,
                super::super::ConstantProjectionKind::ProductField(_)
                    | super::super::ConstantProjectionKind::UnionPayloadField(_)
                    | super::super::ConstantProjectionKind::TupleElement(_)
                    | super::super::ConstantProjectionKind::ArrayElementOrdinal(_)
                    | super::super::ConstantProjectionKind::NullableValue
            )),
            "ownership transfers contain only owning projections"
        );
    }

    for carrier in data.captured_values().iter().flat_map(|row| row.carriers.iter()) {
        tables.constant_terms.get(store, carrier.guarantee());
        validate_dependency_projections(tables, store, carrier.path());

        if let Some(support) = carrier.support() {
            for owner in support.owner_subjects() {
                assert!(matches!(owner.subject_root(),
                    crate::DependencySubjectRoot::Receiver | crate::DependencySubjectRoot::Parameter(_)
                    | crate::DependencySubjectRoot::Result | crate::DependencySubjectRoot::StaticInstance(..)),
                    "a portable witness owner has an exact external storage root");

                validate_dependency_subject(tables, store, owner);
            }

            for address in support.addresses().keys() { tables.constant_terms.get(store, *address); }
        }
    }

    for payload in data.captured_values().iter().flat_map(|row| row.inactive_payloads.iter()) {
        validate_dependency_subject(tables, store, payload);
    }

    let storage_rows = data.captured_values().iter().map(|row| {
        (row.references.as_ref(), row.stored_values.as_ref())
    }).chain(data.failure_outcomes().into_iter().flatten().map(|row| {
        (row.references.as_ref(), row.stored_values.as_ref())
    }));

    for stored in storage_rows.clone().flat_map(|(_, stored)| stored) {
        for (endpoint, destination) in std::iter::once((stored.destination(), true))
            .chain(stored.sources().iter().map(|source| (source, false))) {
            let root = endpoint.subject().subject_root();

            assert!(matches!(root, crate::DependencySubjectRoot::Receiver | crate::DependencySubjectRoot::Parameter(_)
                    | crate::DependencySubjectRoot::ProductStatic(_) | crate::DependencySubjectRoot::ExactThreadStatic(_)
                    | crate::DependencySubjectRoot::StaticInstance(..))
                || destination && matches!(root, crate::DependencySubjectRoot::Result),
                "stored value {} has a nonphysical root: {root:?}", if destination { "destination" } else { "source" });

            validate_dependency_subject(tables, store, endpoint.subject());

            assert!(u64::from(endpoint.dereferences()) <= crate::EXECUTION_CONDITION_WORK_LIMIT as u64,
                "stored value {} borrow depth exceeds the work limit: {root:?}", if destination { "destination" } else { "source" });
        }
    }

    for relation in storage_rows.flat_map(|(references, _)| references) {
        if let Some(entry) = relation.entry() {
            validate_dependency_subject(tables, store, entry);
        }

        validate_dependency_subject(tables, store, relation.exit());
        validate_dependency_projections(tables, store, relation.target_projections());
    }

    assert!(data.cell_changes().all(crate::DependencyStorageEffect::is_cell_change), "an exit establishes only exact typed cell changes");
    assert!(!data.effects().iter().any(crate::DependencyStorageEffect::is_discharge), "possible effects cannot establish a definite discharge");

    for effect in data.effects().iter().chain(data.cell_changes()) {
        assert!(effect.is_valid_route(), "invalid storage effect route: {effect:?}");

        for ty in effect.referenced_types() {
            tables.types.get(store, *ty);
        }

        for subject in effect.subjects() {
            validate_dependency_subject(tables, store, subject);
        }

        for projections in effect.projection_paths() {
            validate_dependency_projections(tables, store, projections);
        }

        if let crate::DependencyStorageEffect::Invocation(invocation) = effect {
            tables.callable_instances.get(store, invocation.callable);
            tables.types.get(store, invocation.requirement.subject());
            tables.trait_applications.get(store, invocation.requirement.trait_application());

            for (root, _) in invocation.inputs.iter() {
                assert!(root.projections().is_empty() && matches!(root.subject_root(),
                    crate::DependencySubjectRoot::Receiver | crate::DependencySubjectRoot::Parameter(_)),
                    "a pending invocation binds whole callee inputs: {root:?}");
            }
        }
    }

    validate_dependency_variables(data.requirements(), &mut Vec::new());
    validate_dependency_variables(data.synchronous_cleanup(), &mut Vec::new());

    use crate::DependencyCallOutput as Output;

    let reports = data.captured_values().iter().filter_map(|row| row.report.as_deref());
    let failures = data.failure_outcomes().into_iter().flatten();
    let abnormal_reports = failures.clone().filter_map(|row| row.report.as_deref());

    for guard in failures.filter_map(|row| row.guard) {
        tables.constant_terms.get(store, guard);
    }

    for requirements in reports.clone().chain(abnormal_reports.clone()) {
        validate_dependency_variables(requirements, &mut Vec::new());
    }

    let mut pending = data.requirements().iter().map(|item| (Output::Value, item))
        .chain(reports.flatten().map(|item| (Output::CompletionReport, item)))
        .chain(abnormal_reports.flatten().map(|item| (Output::AbnormalReport, item)))
        .chain(data.synchronous_cleanup().iter().map(|item| (Output::SynchronousCleanup, item)))
        .collect::<Vec<_>>();

    for (_, requirement) in &pending {
        requirement.visit(&mut StoreReferences { tables, store }).unwrap_or_else(|never| match never {});
    }

    while let Some((output, requirement)) = pending.pop() {
        let cleanup = match requirement {
            DependencyRequirement::SynchronousCleanup(_)
            | DependencyRequirement::SynchronousInputCleanup { .. }
            | DependencyRequirement::FinalizerBodyCleanup(_)
            | DependencyRequirement::DefaultCleanup { .. } => true,
            DependencyRequirement::ResultCall {
                output: crate::DependencyCallOutput::SynchronousCleanup,
                inputs,
                ..
            } => {
                assert!(
                    inputs.is_empty(),
                    "cleanup call edges carry no value dependencies"
                );

                true
            }
            DependencyRequirement::ResultCall { .. }
            | DependencyRequirement::CleanupDependencies { .. }
            | DependencyRequirement::FixedPoint { .. }
            | DependencyRequirement::Variable { .. }
            | DependencyRequirement::Direct { .. }
            | DependencyRequirement::Guarded(_) => false,
        };

        assert_eq!(
            output == crate::DependencyCallOutput::SynchronousCleanup,
            cleanup,
            "dependency requirements retain their value or cleanup output category"
        );

        match requirement {
            DependencyRequirement::CleanupDependencies { requirements, .. } => {
                pending.extend(requirements.iter().map(|item| (output, item)));
            }
            DependencyRequirement::FixedPoint {
                definitions,
                result,
            } => {
                pending.extend(
                    definitions
                        .iter()
                        .flat_map(|definition| definition.iter())
                        .chain(result.iter())
                        .map(|item| (output, item)),
                );
            }
            DependencyRequirement::ResultCall { inputs, .. } => {
                for input in inputs.iter() {
                    pending.extend(
                        input
                            .values()
                            .iter()
                            .chain(input.storage())
                            .map(|item| (crate::DependencyCallOutput::Value, item)),
                    );
                }
            }
            DependencyRequirement::Guarded(guarded) => {
                pending.extend(guarded.requirements().iter().map(|item| (output, item)));
            }
            DependencyRequirement::SynchronousCleanup(_)
            | DependencyRequirement::SynchronousInputCleanup { .. }
            | DependencyRequirement::FinalizerBodyCleanup(_)
            | DependencyRequirement::DefaultCleanup { .. }
            | DependencyRequirement::Variable { .. }
            | DependencyRequirement::Direct { .. } => {}
        }
    }
}

fn validate_dependency_variables(requirements: &[DependencyRequirement], scopes: &mut Vec<usize>) {
    for requirement in requirements {
        match requirement {
            DependencyRequirement::CleanupDependencies { requirements, .. } => {
                validate_dependency_variables(requirements, scopes);
            }
            DependencyRequirement::Variable { depth, ordinal } => {
                let count = usize::try_from(*depth)
                    .ok()
                    .and_then(|depth| scopes.iter().rev().nth(depth))
                    .copied();

                if !count.is_some_and(|count| u64::from(ordinal.raw()) < count as u64) {
                    panic!(
                        "dependency variable {depth}:{} is outside its enclosing equations",
                        ordinal.raw()
                    );
                }
            }
            DependencyRequirement::FixedPoint {
                definitions,
                result,
            } => {
                scopes.push(definitions.len());

                for definition in definitions.iter().chain(std::iter::once(result)) {
                    validate_dependency_variables(definition, scopes);
                }

                scopes.pop();
            }
            DependencyRequirement::ResultCall { inputs, .. } => {
                for input in inputs.iter() {
                    validate_dependency_variables(input.values(), scopes);
                    validate_dependency_variables(input.storage(), scopes);
                }
            }
            DependencyRequirement::Guarded(guarded) => {
                validate_dependency_variables(guarded.requirements(), scopes)
            }
            DependencyRequirement::Direct { .. }
            | DependencyRequirement::SynchronousCleanup(_)
            | DependencyRequirement::SynchronousInputCleanup { .. }
            | DependencyRequirement::FinalizerBodyCleanup(_)
            | DependencyRequirement::DefaultCleanup { .. } => {}
        }
    }
}

fn validate_dependency_subject(
    tables: &SemanticTables,
    store: SemanticValueStoreId,
    subject: &DependencySubject,
) {
    subject.visit(&mut StoreReferences { tables, store }).unwrap_or_else(|never| match never {});
}

fn validate_dependency_projections(
    tables: &SemanticTables,
    store: SemanticValueStoreId,
    projections: &[DependencyProjection],
) {
    for projection in projections {
        projection.visit(&mut StoreReferences { tables, store }).unwrap_or_else(|never| match never {});
    }
}

/// Asserts that every ID of a semantic value belongs to this store.
struct StoreReferences<'a> {
    tables: &'a SemanticTables,
    store: SemanticValueStoreId,
}

impl SemanticVisitor<SymbolIds> for StoreReferences<'_> {
    type Error = std::convert::Infallible;

    fn variant(&mut self, _index: u32) -> Result<(), Self::Error> { Ok(()) }

    fn word(&mut self, _value: u32) -> Result<(), Self::Error> { Ok(()) }

    fn count(&mut self, _count: usize) -> Result<(), Self::Error> { Ok(()) }

    fn ty(&mut self, id: &TypeId) -> Result<(), Self::Error> {
        self.tables.types.get(self.store, *id);

        Ok(())
    }

    fn constant_term(&mut self, id: &crate::ConstantTermId) -> Result<(), Self::Error> {
        self.tables.constant_terms.get(self.store, *id);

        Ok(())
    }

    fn substitution(&mut self, id: &GenericSubstitutionId) -> Result<(), Self::Error> {
        self.tables.substitutions.get(self.store, *id);

        Ok(())
    }

    fn callable_instance(&mut self, id: &crate::CallableInstanceId) -> Result<(), Self::Error> {
        self.tables.callable_instances.get(self.store, *id);

        Ok(())
    }

    fn implementation_instance(&mut self, id: &crate::ImplementationInstanceId) -> Result<(), Self::Error> {
        self.tables.implementation_instances.get(self.store, *id);

        Ok(())
    }

    fn implementation_requirement(&mut self, id: &crate::ImplementationRequirementKey) -> Result<(), Self::Error> {
        self.tables.types.get(self.store, id.subject());
        self.tables.trait_applications.get(self.store, id.trait_application());

        Ok(())
    }

    fn static_declaration(&mut self, _id: &crate::StaticSymbolId) -> Result<(), Self::Error> { Ok(()) }

    fn static_reference(&mut self, id: &crate::StaticReferenceId) -> Result<(), Self::Error> {
        self.tables.statics.get(self.store, *id);

        Ok(())
    }

    fn struct_field(&mut self, _id: &crate::StructFieldSymbolId) -> Result<(), Self::Error> { Ok(()) }

    fn union_payload_field(&mut self, _id: &crate::UnionPayloadFieldSymbolId) -> Result<(), Self::Error> { Ok(()) }

    fn union_variant(&mut self, _id: &crate::UnionVariantSymbolId) -> Result<(), Self::Error> { Ok(()) }

    fn default_provider(&mut self, _id: &crate::DefaultValueProvider) -> Result<(), Self::Error> { Ok(()) }

    fn self_context(&mut self, _id: &crate::SelfTypeContext) -> Result<(), Self::Error> { Ok(()) }
}

fn validate_types(tables: &SemanticTables, store: SemanticValueStoreId, types: &[TypeId]) {
    for ty in types.iter().copied() {
        tables.types.get(store, ty);
    }
}

fn validate_values(
    tables: &SemanticTables,
    store: SemanticValueStoreId,
    values: &[super::super::ConstantValueId],
) {
    for value in values.iter().copied() {
        tables.constant_values.get(store, value);
    }
}

#[cfg(test)]
mod tests {
    use crate::DependencyRequirement;
    use crate::SymbolOrdinal;

    #[test]
    fn dependency_variable_validation_retains_the_invalid_reference() {
        for (depth, ordinal, valid) in [(0, 0, true), (1, 0, false), (0, 1, false)] {
            let variable = DependencyRequirement::variable(depth, SymbolOrdinal::new(ordinal));
            let graph = DependencyRequirement::fixed_point([vec![variable.clone()]], [variable]);

            let result = std::panic::catch_unwind(|| {
                super::validate_dependency_variables(&[graph], &mut Vec::new())
            });

            assert_eq!(result.is_ok(), valid);
        }
    }
}
