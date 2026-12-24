use bray_diagnostics::{DiagnosticInterfaceDeclarationRule as Rule, DiagnosticInterfaceSemanticSubject as Subject};
use bray_symbols::{DeclaredStorageShape, SymbolKind};

use crate::semantic::codec::broken_declaration_rule;
use crate::semantic::validation::lookup::declaration_subject;
use crate::validation::is_strictly_sorted;
use crate::{
    InterfaceIds, InterfaceLimit, InterfaceSemanticRecordKind, InterfaceSemantics, InterfaceSymbolReference,
    InterfaceValidationError, InterfaceValidationLimits, PackageInterfaceSurface,
};

use super::super::declaration::validate_predicate_definition;
use super::super::saturating_u64;
use super::context::semantic_record_error;
use super::reference::{local_symbol, validate_symbol, validate_symbol_kind};

impl InterfaceSemantics {
    pub(in crate::semantic::validation) fn validate_surface_semantics(
        &self,
        surface: &PackageInterfaceSurface,
        symbol_count: usize,
        dependency_count: usize,
        limits: InterfaceValidationLimits,
    ) -> Result<(), InterfaceValidationError> {
        self.validate_surface_ordering()?;
        self.validate_trait_member_projections(surface)?;
        self.validate_constraints(symbol_count, dependency_count)?;
        self.validate_callable_surface(surface, symbol_count, dependency_count)?;
        self.validate_declarations(surface, symbol_count, dependency_count)?;
        self.validate_type_representations(surface, symbol_count, dependency_count)?;
        self.validate_implementations(symbol_count, dependency_count)?;

        self.validate_environment(symbol_count, dependency_count, limits)
    }

    fn validate_trait_member_projections(
        &self,
        surface: &PackageInterfaceSurface,
    ) -> Result<(), InterfaceValidationError> {
        for ty in &*self.types {
            if let crate::InterfaceType::TypeValuedMemberProjection { application, member, .. } = ty {
                self.validate_trait_member_reference(*application, member, SymbolKind::TraitTypeMember, surface)?;
            }
        }

        for term in &*self.constant_terms {
            match term {
                crate::InterfaceConstantTerm::TraitConstant { requirement: (_, application), member } => {
                    self.validate_trait_member_reference(
                        *application,
                        member,
                        SymbolKind::TraitConstantMember,
                        surface,
                    )?;
                }
                crate::InterfaceConstantTerm::Call {
                    callable,
                    implementation: Some(bray_symbols::CallImplementation::Required((_, application))),
                    ..
                } => {
                    let callable = callable
                        .to_index()
                        .and_then(|index| self.callable_instances.get(index))
                        .expect("value-graph validation establishes callable instance indices");

                    self.validate_trait_member_reference(
                        *application,
                        &callable.definition(),
                        SymbolKind::TraitCallableMember,
                        surface,
                    )?;
                }
                crate::InterfaceConstantTerm::PredicateCall { predicate, .. } => {
                    if let Some((_, application)) = predicate.requirement() {
                        self.validate_trait_member_reference(
                            application,
                            &predicate.definition(),
                            SymbolKind::TraitPredicateMember,
                            surface,
                        )?;
                    }
                }
                _ => {}
            }
        }

        Ok(())
    }

    fn validate_trait_member_reference(
        &self,
        application: crate::InterfaceTraitApplicationId,
        member: &InterfaceSymbolReference,
        kind: SymbolKind,
        surface: &PackageInterfaceSurface,
    ) -> Result<(), InterfaceValidationError> {
        let application = application
            .to_index()
            .and_then(|index| self.trait_applications.get(index))
            .expect("value-graph validation establishes trait application indices");

        if validate_symbol_kind(&application.definition(), surface)? != SymbolKind::Trait {
            return Err(broken_declaration_rule(
                Rule::TraitApplicationNotTrait,
                declaration_subject(&application.definition()),
            ));
        }

        super::reference::validate_owned_parameter(&application.definition(), member, kind, surface)
    }

    fn validate_surface_ordering(&self) -> Result<(), InterfaceValidationError> {
        use InterfaceSemanticRecordKind as Kind;

        check_record_order(&self.constraints, Kind::GenericConstraint, |left, right| {
            (&left.owner, left.constraint.ordinal()) < (&right.owner, right.constraint.ordinal())
        })?;

        check_record_order(&self.callable_contracts, Kind::CallableContracts, |left, right| {
            left.owner < right.owner
        })?;

        check_record_order(&self.call_facts, Kind::CallFacts, |left, right| left.owner < right.owner)?;

        check_record_order(&self.type_requirements, Kind::TypeRequirements, |left, right| {
            left.owner < right.owner
        })?;

        check_record_order(&self.trait_refinements, Kind::TraitRefinement, |left, right| {
            left.owner < right.owner
        })?;

        check_record_order(&self.generic_needs, Kind::GenericNeeds, |left, right| left.owner < right.owner)?;

        check_record_order(&self.callable_signatures, Kind::CallableSignature, |left, right| {
            left.owner < right.owner
        })?;

        check_record_order(&self.generic_declarations, Kind::GenericDeclaration, |left, right| {
            left.owner < right.owner
        })?;

        check_record_order(
            &self.callable_parameter_defaults,
            Kind::CallableParameterDefault,
            |left, right| left.parameter < right.parameter,
        )?;

        check_record_order(&self.predicate_definitions, Kind::PredicateDefinition, |left, right| {
            left.signature().owner() < right.signature().owner()
        })?;

        check_record_order(&self.declared_types, Kind::DeclaredType, |left, right| left.owner < right.owner)?;

        check_record_order(&self.type_representations, Kind::TypeRepresentation, |left, right| {
            left.subject() < right.subject()
        })?;

        check_record_order(&self.implementations, Kind::Implementation, |left, right| {
            left.implementation < right.implementation
        })?;

        check_record_order(&self.target_dependencies, Kind::TargetProperty, |left, right| {
            (&left.owner, left.dependency.input()) < (&right.owner, right.dependency.input())
        })?;

        check_record_order(&self.abi_dependencies, Kind::Abi, |left, right| left.symbol < right.symbol)?;

        check_record_order(&self.runtime_requirements, Kind::Runtime, |left, right| {
            left.owner < right.owner
        })?;

        if !is_strictly_sorted(&self.coherence) {
            return Err(broken_declaration_rule(Rule::CoherenceOrder, None));
        }

        if !is_strictly_sorted(&self.provenance) {
            return Err(broken_declaration_rule(Rule::ProvenanceOrder, None));
        }

        Ok(())
    }

    fn validate_constraints(
        &self,
        symbol_count: usize,
        dependency_count: usize,
    ) -> Result<(), InterfaceValidationError> {
        for (index, constraint) in self.constraints.iter().enumerate() {
            let validation = (|| {
                self.validate_references(constraint, symbol_count, dependency_count)?;

                if let Some(predicate) = constraint.constraint.predicate() {
                    self.validate_predicate_summary(predicate)?;
                }

                Ok(())
            })();

            validation
                .map_err(|error| semantic_record_error(error, InterfaceSemanticRecordKind::GenericConstraint, index))?;
        }

        Ok(())
    }

    fn validate_declarations(
        &self,
        surface: &PackageInterfaceSurface,
        symbol_count: usize,
        dependency_count: usize,
    ) -> Result<(), InterfaceValidationError> {
        for (index, definition) in self.predicate_definitions.iter().enumerate() {
            let validation = (|| {
                validate_predicate_definition(definition, surface)?;

                self.validate_references(definition, symbol_count, dependency_count)?;

                if let bray_symbols::PredicateDefinitionState::Defined(summary) = definition.state() {
                    self.validate_predicate_summary(*summary)?;

                    if let Some(condition) = summary.condition() {
                        self.validate_execution_term(
                            condition,
                            definition.signature().parameters().len(),
                            false,
                            surface,
                        )?;
                    }
                }

                Ok(())
            })();

            validation.map_err(|error| {
                semantic_record_error(error, InterfaceSemanticRecordKind::PredicateDefinition, index)
            })?;
        }

        for (index, declared) in self.declared_types.iter().enumerate() {
            let validation = self.validate_references(declared, symbol_count, dependency_count);

            validation
                .map_err(|error| semantic_record_error(error, InterfaceSemanticRecordKind::DeclaredType, index))?;
        }

        Ok(())
    }

    fn validate_type_representations(
        &self,
        surface: &PackageInterfaceSurface,
        symbol_count: usize,
        dependency_count: usize,
    ) -> Result<(), InterfaceValidationError> {
        for (index, representation) in self.type_representations.iter().enumerate() {
            let validation = (|| {
                self.validate_references(representation, symbol_count, dependency_count)?;

                let subject = representation.subject();
                let owner = local_symbol(&subject)?;
                let owner_kind = validate_symbol_kind(&subject, surface)?;

                let owner_subject = Some(Subject::Declaration(owner.raw()));
                let broken = |rule| Err(broken_declaration_rule(rule, owner_subject));

                if !matches!(owner_kind, SymbolKind::Struct | SymbolKind::Union) {
                    return broken(Rule::RepresentationOwnerKind);
                }

                if representation.is_recovered() {
                    return broken(Rule::RepresentationRecovered);
                }

                if representation.alignment().is_some_and(|value| !value.is_power_of_two()) {
                    return broken(Rule::RepresentationAlignment);
                }

                if representation.packing().is_some_and(|value| !value.is_power_of_two()) {
                    return broken(Rule::RepresentationPacking);
                }

                if owner_kind != SymbolKind::Union
                    && (representation.union_tag_type().is_some() || !representation.union_tags().is_empty())
                {
                    return broken(Rule::UnionTagsOnNonUnion);
                }

                for tag in representation.union_tags() {
                    let variant = local_symbol(&tag.variant())?;
                    let subject = Some(Subject::Declaration(variant.raw()));

                    if validate_symbol_kind(&tag.variant(), surface)? != SymbolKind::UnionVariant {
                        return Err(broken_declaration_rule(Rule::UnionTagVariantKind, subject));
                    }

                    if !has_relationship(surface, owner, bray_symbols::SymbolRelationshipKind::UnionVariant, variant) {
                        return Err(broken_declaration_rule(Rule::UnionTagVariantOwner, subject));
                    }
                }

                validate_storage_shape(representation.storage(), owner, owner_kind, surface)?;

                if representation.copy_contract() == bray_symbols::DeclaredCopyContract::Conditional {
                    if representation.copy_dependencies().is_empty() {
                        return broken(Rule::CopyDependenciesEmpty);
                    }

                    if !is_strictly_sorted(representation.copy_dependencies()) {
                        return broken(Rule::CopyDependencyOrder);
                    }
                } else if !representation.copy_dependencies().is_empty() {
                    return broken(Rule::CopyDependenciesWithoutConditionalCopy);
                }

                for dependency in representation.copy_dependencies() {
                    let parameter = local_symbol(dependency)?;
                    let subject = Some(Subject::Declaration(parameter.raw()));

                    if validate_symbol_kind(dependency, surface)? != SymbolKind::GenericTypeParameter {
                        return Err(broken_declaration_rule(Rule::CopyDependencyKind, subject));
                    }

                    if !has_relationship(
                        surface,
                        owner,
                        bray_symbols::SymbolRelationshipKind::GenericParameter,
                        parameter,
                    ) {
                        return Err(broken_declaration_rule(Rule::CopyDependencyOwner, subject));
                    }
                }

                Ok(())
            })();

            validation.map_err(|error| {
                semantic_record_error(error, InterfaceSemanticRecordKind::TypeRepresentation, index)
            })?;
        }

        Ok(())
    }

    fn validate_implementations(
        &self,
        symbol_count: usize,
        dependency_count: usize,
    ) -> Result<(), InterfaceValidationError> {
        for (index, implementation) in self.implementations.iter().enumerate() {
            let validation = self.validate_references(implementation, symbol_count, dependency_count);

            validation
                .map_err(|error| semantic_record_error(error, InterfaceSemanticRecordKind::Implementation, index))?;
        }

        for coherence in &*self.coherence {
            self.validate_references(coherence, symbol_count, dependency_count)?;

            if coherence.implementations.is_empty() {
                return Err(broken_declaration_rule(Rule::CoherenceEmpty, None));
            }

            if !coherence.implementations.windows(2).all(|pair| pair[0] < pair[1]) {
                return Err(broken_declaration_rule(Rule::CoherenceImplementationOrder, None));
            }
        }

        Ok(())
    }

    fn validate_environment(
        &self,
        symbol_count: usize,
        dependency_count: usize,
        limits: InterfaceValidationLimits,
    ) -> Result<(), InterfaceValidationError> {
        for (index, target) in self.target_dependencies.iter().enumerate() {
            let validation = self.validate_references(target, symbol_count, dependency_count);

            validation
                .map_err(|error| semantic_record_error(error, InterfaceSemanticRecordKind::TargetProperty, index))?;
        }

        for (index, dependency) in self.abi_dependencies.iter().enumerate() {
            self.validate_references(dependency, symbol_count, dependency_count)
                .map_err(|error| semantic_record_error(error, InterfaceSemanticRecordKind::Abi, index))?;
        }

        self.validate_runtime_requirements(symbol_count, dependency_count, limits)?;

        for provenance in &*self.provenance {
            validate_symbol(&provenance.symbol, symbol_count, dependency_count)?;

            limits.check(InterfaceLimit::StringLength, saturating_u64(provenance.document.as_str().len()))?;

            if provenance.line == 0 {
                return Err(broken_declaration_rule(
                    Rule::ProvenanceLine,
                    declaration_subject(&provenance.symbol),
                ));
            }
        }

        Ok(())
    }

    fn validate_runtime_requirements(
        &self,
        symbol_count: usize,
        dependency_count: usize,
        limits: InterfaceValidationLimits,
    ) -> Result<(), InterfaceValidationError> {
        for (index, runtime) in self.runtime_requirements.iter().enumerate() {
            let validation = (|| {
                validate_symbol(runtime.owner(), symbol_count, dependency_count)?;

                limits.check(InterfaceLimit::RecordCount, saturating_u64(runtime.frames().len()))?;

                let subject = declaration_subject(runtime.owner());

                if runtime.requirements().runtime().is_some() {
                    return Err(broken_declaration_rule(Rule::RuntimeRequirementRuntime, subject));
                }

                if !runtime.requirements().roles().is_empty() {
                    return Err(broken_declaration_rule(Rule::RuntimeRequirementRoles, subject));
                }

                match (runtime.frames().is_empty(), runtime.requirements().frame_abi().is_some()) {
                    (false, false) => return Err(broken_declaration_rule(Rule::FramesWithoutFrameAbi, subject)),
                    (true, true) => return Err(broken_declaration_rule(Rule::FrameAbiWithoutFrames, subject)),
                    _ => {}
                }

                for value in [
                    runtime.requirements().target().as_str(),
                    runtime.requirements().panic_abi().as_str(),
                ] {
                    limits.check(InterfaceLimit::StringLength, saturating_u64(value.len()))?;
                }

                if let Some(identity) = runtime.requirements().runtime() {
                    limits.check(InterfaceLimit::StringLength, saturating_u64(identity.as_str().len()))?;
                }

                Ok(())
            })();

            validation.map_err(|error| semantic_record_error(error, InterfaceSemanticRecordKind::Runtime, index))?;
        }

        Ok(())
    }
}

fn validate_storage_shape(
    storage: &DeclaredStorageShape<InterfaceIds>,
    owner: bray_symbols::InterfaceSymbolId,
    owner_kind: SymbolKind,
    surface: &PackageInterfaceSurface,
) -> Result<(), InterfaceValidationError> {
    match storage {
        DeclaredStorageShape::Structure(members) if owner_kind == SymbolKind::Struct => {
            for field in members.iter().filter_map(|member| member.field()) {
                validate_storage_member(&field, owner, SymbolKind::StructField, surface)?;
            }
        }
        DeclaredStorageShape::Union(variants) if owner_kind == SymbolKind::Union => {
            for variant in &**variants {
                let variant_id = local_symbol(&variant.variant())?;

                validate_storage_member(&variant.variant(), owner, SymbolKind::UnionVariant, surface)?;

                for field in variant.members().iter().filter_map(|member| member.field()) {
                    validate_storage_member(&field, variant_id, SymbolKind::UnionPayloadField, surface)?;
                }
            }
        }
        DeclaredStorageShape::Structure(_) => {
            return Err(broken_declaration_rule(
                Rule::StructureShapeOnUnion,
                Some(Subject::Declaration(owner.raw())),
            ));
        }
        DeclaredStorageShape::Union(_) => {
            return Err(broken_declaration_rule(
                Rule::UnionShapeOnStruct,
                Some(Subject::Declaration(owner.raw())),
            ));
        }
    }

    Ok(())
}

fn validate_storage_member(
    member: &InterfaceSymbolReference,
    owner: bray_symbols::InterfaceSymbolId,
    expected_kind: SymbolKind,
    surface: &PackageInterfaceSurface,
) -> Result<(), InterfaceValidationError> {
    use bray_symbols::SymbolRelationshipKind as Relationship;

    let (relationship, kind_rule) = match expected_kind {
        SymbolKind::StructField => (Relationship::StructField, Rule::StorageFieldKind),
        SymbolKind::UnionVariant => (Relationship::UnionVariant, Rule::StorageVariantKind),
        SymbolKind::UnionPayloadField => (Relationship::UnionPayloadField, Rule::StoragePayloadFieldKind),
        kind => panic!("storage shape validation has no rule for {kind:?} members"),
    };

    let member_id = local_symbol(member)?;
    let subject = Some(Subject::Declaration(member_id.raw()));

    if validate_symbol_kind(member, surface)? != expected_kind {
        return Err(broken_declaration_rule(kind_rule, subject));
    }

    if !has_relationship(surface, owner, relationship, member_id) {
        return Err(broken_declaration_rule(Rule::StorageMemberOwner, subject));
    }

    Ok(())
}

/// Checks that records are in strictly increasing key order and names the first record that is not.
fn check_record_order<T>(
    records: &[T],
    kind: InterfaceSemanticRecordKind,
    in_order: impl Fn(&T, &T) -> bool,
) -> Result<(), InterfaceValidationError> {
    match records.windows(2).position(|pair| !in_order(&pair[0], &pair[1])) {
        Some(index) => Err(semantic_record_error(
            broken_declaration_rule(Rule::RecordOrder, None),
            kind,
            index + 1,
        )),
        None => Ok(()),
    }
}

/// Returns whether the surface relates the member to the owner through this relationship.
fn has_relationship(
    surface: &PackageInterfaceSurface,
    owner: bray_symbols::InterfaceSymbolId,
    relationship: bray_symbols::SymbolRelationshipKind,
    member: bray_symbols::InterfaceSymbolId,
) -> bool {
    surface
        .relationships_for(owner, relationship)
        .iter()
        .any(|candidate| candidate.member() == member)
}

#[cfg(test)]
mod tests {
    use crate::{
        InterfaceCallableInstance, InterfaceCallableInstanceId, InterfaceConstantTerm, InterfaceGenericSubstitution,
        InterfaceGenericSubstitutionId, InterfaceProductIdentity, InterfaceSemantics, InterfaceSymbolReference,
        InterfaceTraitApplication, InterfaceTraitApplicationId, InterfaceType, InterfaceTypeId,
    };
    use bray_symbols::{CallImplementation, PackageIdentity, PredicateInstanceData, SymbolKind};

    use super::{Rule, Subject, broken_declaration_rule};

    #[test]
    fn trait_member_projections_reject_wrong_owners_and_kinds() {
        let package = PackageIdentity::try_new("example.projections").expect("fixture package is valid");

        let module = crate::test_support::module_key(package.clone(), "api");
        let first = crate::test_support::named_key(module.clone(), SymbolKind::Trait, "First");
        let second = crate::test_support::named_key(module, SymbolKind::Trait, "Second");

        let kinds = [
            (SymbolKind::TraitConstantMember, Rule::TraitConstantMemberKind),
            (SymbolKind::TraitTypeMember, Rule::TraitTypeMemberKind),
            (SymbolKind::TraitCallableMember, Rule::TraitCallableMemberKind),
            (SymbolKind::TraitPredicateMember, Rule::TraitPredicateMemberKind),
        ];

        let members = kinds.map(|(kind, _)| crate::test_support::named_key(first.clone(), kind, "member"));

        let surface = crate::test_support::identity_surface(
            package,
            InterfaceProductIdentity::try_new("library").expect("fixture product is valid"),
            [first.clone(), second.clone()].into_iter().chain(members.clone()),
            [],
        );

        let reference = |key| {
            InterfaceSymbolReference::Local(
                surface
                    .symbols()
                    .symbol_by_external_key(key)
                    .expect("fixture symbol is exported"),
            )
        };

        let first = reference(&first);
        let second = reference(&second);
        let members = members.each_ref().map(reference);

        for (position, (wrong_owner, wrong_kind)) in (0..kinds.len())
            .flat_map(|position| [(false, false), (true, false), (false, true)].map(|case| (position, case)))
        {
            let (kind, rule) = kinds[position];

            let application = InterfaceTraitApplicationId::new(u32::from(wrong_owner));
            let member = members[(position + usize::from(wrong_kind)) % members.len()].clone();

            let InterfaceSymbolReference::Local(member_symbol) = &member else {
                panic!("fixture member is local");
            };

            let member_symbol = *member_symbol;

            let mut types = vec![InterfaceType::Tuple([].into())];
            let mut terms = Vec::new();
            let mut callables = Vec::new();

            match kind {
                SymbolKind::TraitTypeMember => types.push(InterfaceType::TypeValuedMemberProjection {
                    subject: InterfaceTypeId::new(0),
                    application,
                    member,
                }),
                SymbolKind::TraitConstantMember => terms.push(InterfaceConstantTerm::TraitConstant {
                    requirement: (InterfaceTypeId::new(0), application),
                    member,
                }),
                SymbolKind::TraitPredicateMember => terms.push(InterfaceConstantTerm::PredicateCall {
                    predicate: PredicateInstanceData::new(member, InterfaceGenericSubstitutionId::new(0))
                        .with_requirement(Some((InterfaceTypeId::new(0), application))),
                    arguments: [].into(),
                }),
                _ => {
                    callables.push(InterfaceCallableInstance::new(member, InterfaceGenericSubstitutionId::new(0)));

                    terms.push(InterfaceConstantTerm::Call {
                        callable: InterfaceCallableInstanceId::new(0),
                        implementation: Some(CallImplementation::Required((InterfaceTypeId::new(0), application))),
                        implementation_witnesses: [].into(),
                        arguments: [].into(),
                    });
                }
            }

            let semantics = InterfaceSemantics::new()
                .with_applications(
                    [
                        InterfaceGenericSubstitution::new(first.clone(), []),
                        InterfaceGenericSubstitution::new(second.clone(), []),
                    ],
                    [
                        InterfaceTraitApplication::new(first.clone(), InterfaceGenericSubstitutionId::new(0)),
                        InterfaceTraitApplication::new(second.clone(), InterfaceGenericSubstitutionId::new(1)),
                    ],
                    callables,
                    [],
                )
                .with_values(types, [], terms);

            let broken = match (wrong_kind, wrong_owner) {
                (true, _) => Some(rule),
                (false, true) => Some(Rule::TraitMemberOwner),
                (false, false) => None,
            };

            assert_eq!(
                semantics.validate_trait_member_projections(&surface),
                broken.map_or(Ok(()), |rule| Err(broken_declaration_rule(
                    rule,
                    Some(Subject::Declaration(member_symbol.raw()))
                ))),
            );
        }
    }
}
