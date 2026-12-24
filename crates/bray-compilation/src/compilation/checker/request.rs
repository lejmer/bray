use std::sync::Arc;

use bray_binder::BindingQueryContext;
use bray_checker::{CheckerRequestContext, CheckerSemanticQueryProvider, CheckerSource, ImplementationHookResolution};
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::DiagnosticResult;
use bray_symbols::{
    AnySymbolId, AvailableCompilerKnownSymbols, CheckedConstraintKind, DeclaredTypeRepresentation, GenericOwnerId,
    ImplementationInstanceId, ImplementationRequirementKey, ImplementationSelection, MemberLookupResult,
    NamedTypeSymbolId, SemanticValueStore, StructSymbol, StructSymbolId, SymbolName, TraitApplicationId,
    TraitTypeMemberSymbolId, TypeId, UnionSymbol, UnionSymbolId, UnionVariantSymbol, UnionVariantSymbolId,
};
use bray_target::{TargetAtomicRepresentation, TargetProfile};

use super::context::{
    CheckerQueryResult, CompilationCheckerContext, checker_binder_error, checker_query_error, checker_result,
    checker_source,
};
use crate::compilation::generic_constraint::KnownConditions;
use crate::compilation::implementation::{
    TypeValuedMemberResolution, implementation_fulfillments, selected_type_valued_member,
};
use crate::fact::FactQueryError;

impl CheckerRequestContext for CompilationCheckerContext<'_> {
    type UpstreamError = FactQueryError;

    fn placement_constraints(
        &self,
        context: &bray_checker::SemanticUnitContext,
    ) -> CheckerQueryResult<Vec<bray_symbols::CheckedConstraint>> {
        crate::compilation::operation::placement_constraints(&self.binding_context, context.key(), 0)
            .map_err(checker_query_error)
    }

    fn declaration_placement_constraints(
        &self,
        declaration: AnySymbolId,
    ) -> CheckerQueryResult<Vec<bray_symbols::CheckedConstraint>> {
        crate::compilation::operation::declaration_placement_constraints(&self.binding_context, declaration)
            .map_err(checker_query_error)
    }

    fn generic_constraint_scope(
        &self,
        context: &bray_checker::SemanticUnitContext,
        owner: GenericOwnerId,
    ) -> CheckerQueryResult<DiagnosticResult<bray_checker::GenericConstraintScope>> {
        crate::compilation::generic_constraint::generic_constraint_scope(&self.binding_context, context.key(), owner)
            .map_err(checker_query_error)
    }

    fn inherited_callable_substitution(
        &self,
        instance: bray_symbols::CallableInstanceData,
    ) -> CheckerQueryResult<DiagnosticResult<Option<bray_symbols::GenericSubstitutionId>>> {
        self.binding_context
            .compilation()
            .inherited_callable_substitution(&self.binding_context, instance)
            .map_err(checker_query_error)
    }

    fn enclosing_self_type_context(
        &self,
        symbol: AnySymbolId,
    ) -> CheckerQueryResult<Option<bray_symbols::SelfTypeContext>> {
        self.binding_context
            .enclosing_self_type_context(symbol)
            .map_err(checker_binder_error)
    }

    fn implementation_subject_type(
        &self,
        implementation: bray_symbols::ImplementationSymbolId,
    ) -> CheckerQueryResult<DiagnosticResult<TypeId>> {
        let mut diagnostics = bray_diagnostics::DiagnosticBag::new();

        let ty = self
            .binding_context
            .compilation()
            .resolve_implementation_self_type(&self.binding_context, implementation, &mut diagnostics)
            .map_err(checker_query_error)?;

        Ok(DiagnosticResult::new(ty, diagnostics))
    }

    fn witness_callable(
        &self,
        callable: bray_symbols::CallableInstanceId,
        requirement: ImplementationRequirementKey,
        witnesses: &[ImplementationInstanceId],
    ) -> CheckerQueryResult<
        Option<(
            bray_symbols::CallableInstanceData,
            bray_symbols::SelfTypeContext,
            bray_symbols::ImplementationInstanceId,
        )>,
    > {
        // Nothing implements a refinement itself.
        let implemented = match self.refined_trait_application(requirement.trait_application())? {
            Some(refined) => ImplementationRequirementKey::new(requirement.subject(), refined),
            None => requirement,
        };

        let selected = self.implementation_selection(implemented, witnesses)?;

        let ImplementationSelection::Selected(witness) = selected.value() else {
            return Ok(None);
        };

        crate::compilation::implementation::witness_callable(&self.binding_context, callable, requirement, *witness)
    }

    fn implemented_predicate(
        &self,
        predicate: bray_symbols::PredicateInstanceData,
        implementation: ImplementationInstanceId,
    ) -> CheckerQueryResult<Option<bray_symbols::PredicateInstanceData>> {
        self.binding_context
            .compilation()
            .implemented_predicate(predicate, implementation, self.binding_context.cancellation())
            .map_err(checker_query_error)
    }

    fn static_condition_outcome(
        &self,
        condition: bray_symbols::CheckedConstraintKind,
        given: &[bray_symbols::CheckedConstraintKind],
    ) -> CheckerQueryResult<bray_symbols::ProofOutcome> {
        let known = self.unit.as_ref().map(KnownConditions::of_unit).unwrap_or_default();

        self.binding_context
            .compilation()
            .static_condition_outcome(
                condition,
                &known.with_guards(given.iter().copied()),
                self.binding_context.cancellation(),
            )
            .map_err(checker_query_error)
    }

    fn with_declared_promises(
        &self,
        signature: bray_symbols::CallableSignature,
        instance: bray_symbols::CallableInstanceData,
    ) -> CheckerQueryResult<bray_diagnostics::DiagnosticResult<bray_symbols::CallableSignature>> {
        let mut diagnostics = bray_diagnostics::DiagnosticBag::new();

        let signature = self
            .binding_context
            .compilation()
            .with_declared_promises(
                &self.binding_context,
                signature,
                instance,
                &KnownConditions::default(),
                &mut diagnostics,
            )
            .map_err(checker_query_error)?;

        Ok(bray_diagnostics::DiagnosticResult::new(signature, diagnostics))
    }

    fn semantic_values(&self) -> &SemanticValueStore {
        self.binding_context.semantic_values()
    }

    fn type_equalities(&self) -> DiagnosticResult<&[(TypeId, TypeId)]> {
        // Normalization shares the immutable diagnostics of the lexical premises.
        DiagnosticResult::new(
            self.type_equalities.value().as_slice(),
            self.type_equalities.diagnostics().clone(),
        )
    }

    fn symbols(&self) -> &bray_symbols::SymbolGraph {
        CompilationCheckerContext::symbols(self)
    }

    fn symbol_key(&self, symbol: AnySymbolId) -> CheckerQueryResult<Option<&bray_symbols::SymbolKey>> {
        self.binding_context.symbol_key(symbol).map_err(checker_binder_error)
    }

    fn lookup_member(&self, owner: AnySymbolId, name: &str) -> CheckerQueryResult<MemberLookupResult<AnySymbolId>> {
        self.binding_context.lookup_member(owner, name).map_err(checker_binder_error)
    }

    fn check_member_access(
        &self,
        unit: bray_bound_tree::BoundUnitView<'_>,
        reference: bray_bound_tree::AnyBoundNodeId,
        owner: AnySymbolId,
        member: AnySymbolId,
    ) -> CheckerQueryResult<DiagnosticResult<bool>> {
        let mut diagnostics = bray_diagnostics::DiagnosticBag::new();

        let accessible =
            bray_binder::check_member_access(&self.binding_context, unit, reference, owner, member, &mut diagnostics)
                .map_err(checker_binder_error)?;

        Ok(DiagnosticResult::new(accessible, diagnostics))
    }

    fn member_name(&self, member: AnySymbolId) -> CheckerQueryResult<Option<&SymbolName>> {
        self.binding_context.member_name(member).map_err(checker_binder_error)
    }

    fn default_subject(&self, provider: bray_symbols::DefaultValueProvider) -> CheckerQueryResult<Option<AnySymbolId>> {
        self.binding_context
            .runtime_default_subject(provider.symbol())
            .map_err(checker_binder_error)
    }

    fn callable_parameter(
        &self,
        parameter: bray_symbols::CallableParameterSymbolId,
    ) -> CheckerQueryResult<Option<&bray_symbols::CallableParameterSymbol>> {
        self.binding_context.callable_parameter(parameter).map_err(checker_binder_error)
    }

    fn structure(&self, id: StructSymbolId) -> CheckerQueryResult<Option<&StructSymbol>> {
        self.binding_context.structure(id).map_err(checker_binder_error)
    }

    fn open_named_type(&self, definition: NamedTypeSymbolId) -> CheckerQueryResult<TypeId> {
        crate::compilation::substitution::open_named_type(&self.binding_context, definition)
            .map_err(checker_query_error)
    }

    fn struct_field(
        &self,
        id: bray_symbols::StructFieldSymbolId,
    ) -> CheckerQueryResult<Option<&bray_symbols::StructFieldSymbol>> {
        self.binding_context.struct_field(id).map_err(checker_binder_error)
    }

    fn union(&self, id: UnionSymbolId) -> CheckerQueryResult<Option<&UnionSymbol>> {
        self.binding_context.union(id).map_err(checker_binder_error)
    }

    fn union_variant(&self, id: UnionVariantSymbolId) -> CheckerQueryResult<Option<&UnionVariantSymbol>> {
        self.binding_context.union_variant(id).map_err(checker_binder_error)
    }

    fn union_payload_field(
        &self,
        id: bray_symbols::UnionPayloadFieldSymbolId,
    ) -> CheckerQueryResult<Option<&bray_symbols::UnionPayloadFieldSymbol>> {
        self.binding_context.union_payload_field(id).map_err(checker_binder_error)
    }

    fn available_compiler_known_symbols(&self) -> &AvailableCompilerKnownSymbols {
        self.binding_context
            .compilation()
            .selected_target()
            .available_compiler_known_symbols()
    }

    fn recognized_standard_library_implementation_hook(
        &self,
        symbol: AnySymbolId,
    ) -> CheckerQueryResult<Option<ImplementationHookResolution>> {
        let compilation = self.binding_context.compilation();

        let imported = compilation
            .imported_standard_library_recognition(self.binding_context.cancellation())
            .map_err(checker_query_error)?;

        Ok(imported
            .and_then(|imported| imported.implementation_hook(symbol))
            .or_else(|| self.source_standard_library_hooks()?.get(&symbol).copied()))
    }

    fn recognized_standard_library_callable(
        &self,
        hook: bray_compiler_known::ImplementationHook,
    ) -> CheckerQueryResult<Option<(bray_symbols::CallableSymbolId, Vec<bray_symbols::GenericParameterSymbolId>)>> {
        let compilation = self.binding_context.compilation();

        let imported = compilation
            .imported_standard_library_recognition(self.binding_context.cancellation())
            .map_err(checker_query_error)?
            .and_then(|imported| imported.callable(hook));

        if let Some(callable) = imported {
            let symbols = self
                .binding_context
                .imported_symbols()
                .map_err(checker_binder_error)?
                .expect("an imported recognized declaration retains its provider");

            let parameters = crate::compilation::binder::generic_parameter_ids(symbols, callable.into_any())
                .map_err(checker_binder_error)?;

            return Ok(Some((callable, parameters)));
        }

        let Some(source) = self.source_standard_library_hooks() else {
            return Ok(None);
        };

        let Some(callable) = source
            .iter()
            .find(|(_, resolution)| resolution.hook() == hook && resolution.is_available())
            .and_then(|(symbol, _)| bray_symbols::CallableSymbolId::try_from_any(*symbol))
        else {
            return Ok(None);
        };

        let parameters = crate::compilation::binder::generic_parameter_ids(self.symbols(), callable.into_any())
            .map_err(checker_binder_error)?;

        Ok(Some((callable, parameters)))
    }

    fn selected_target(&self) -> &TargetProfile {
        self.binding_context.compilation().selected_target().target().profile()
    }

    fn checked_constant_expression(
        &self,
        occurrence: bray_symbols::ConstantExpressionOccurrence,
    ) -> CheckerQueryResult<DiagnosticResult<bray_symbols::ConstantTermId>> {
        self.binding_context
            .compilation()
            .valued_embedded_constant_term(occurrence, self.binding_context.cancellation())
            .map_err(checker_query_error)
    }

    fn normalize_array_length(
        &self,
        term: bray_symbols::ConstantTermId,
        span: Option<bray_source::SourceSpan>,
    ) -> CheckerQueryResult<DiagnosticResult<bray_symbols::ConstantTermId>> {
        let values = self.semantic_values();

        let term = self
            .binding_context
            .compilation()
            .with_fixed_constants(term, self.binding_context.cancellation())
            .map_err(checker_query_error)?;

        if matches!(
            values.constant_term_data(term),
            bray_symbols::ConstantTermData::IntegerLiteral {
                ty: bray_symbols::TargetSizedIntegerType::Usize,
                ..
            }
        ) || !values.constant_term_is_closed(term)
        {
            return Ok(DiagnosticResult::without_diagnostics(term));
        }

        let resolver = crate::compilation::constant::CompilationConstantTemplateResolver::new(
            self.binding_context.compilation(),
            self.binding_context.cancellation(),
        )
        .with_implementation_witnesses(&self.implementation_witnesses);

        let result_type =
            bray_checker::representation_type_for_context(self, bray_compiler_known::RepresentationRole::ScalarUsize);

        let evaluated = checker_result(bray_checker::evaluate_constant_term(self, term, result_type, &resolver, span))
            .map_err(checker_query_error)?;

        Ok(evaluated.map(|evaluated| {
            let Some(evaluated) = evaluated else {
                return term;
            };

            let data = values.constant_value_data(evaluated.value());

            let bray_symbols::ConstantValueKind::Integer(value) = data.kind() else {
                panic!("checked array extent must retain its integer value: {term:?}");
            };

            // IntegerConstant shares its immutable arbitrary-precision value.
            values
                .intern_constant_term(bray_symbols::ConstantTermData::IntegerLiteral {
                    ty: bray_symbols::TargetSizedIntegerType::Usize,
                    value: value.clone(),
                })
                .expect("checked array extent retains a valid semantic value")
        }))
    }

    fn normalize_constant_argument(
        &self,
        parameter: bray_symbols::GenericConstParameterSymbolId,
        substitution: bray_symbols::GenericSubstitutionId,
        contextual_self: Option<(bray_symbols::SelfTypeContext, TypeId)>,
        term: bray_symbols::ConstantTermId,
    ) -> CheckerQueryResult<DiagnosticResult<bray_symbols::ConstantTermId>> {
        let values = self.semantic_values();

        let term = self
            .binding_context
            .compilation()
            .with_fixed_constants(term, self.binding_context.cancellation())
            .map_err(checker_query_error)?;

        if matches!(values.constant_term_data(term), bray_symbols::ConstantTermData::Value(_))
            || !values.constant_term_is_closed(term)
        {
            return Ok(DiagnosticResult::without_diagnostics(term));
        }

        let compilation = self.binding_context.compilation();

        let (declared, mut diagnostics) = compilation
            .declared_constant_type(&self.binding_context, parameter.into(), self.binding_context.cancellation())
            .map_err(checker_query_error)?
            .into_parts();

        if diagnostics.has_errors() {
            return Ok(DiagnosticResult::new(term, diagnostics));
        }

        let ty = declared.expect("checked constant parameter retains its declared type");

        let ty = values
            .substitute_type(ty, substitution)
            .expect("constant parameter type uses established generic bindings");

        let ty = match contextual_self {
            Some((context, subject)) => values
                .substitute_contextual_self(ty, context, subject)
                .expect("constant parameter type retains selected Self"),
            None => ty,
        };

        let mut normalizer = bray_checker::TypeNormalizer::new(self, Some(substitution));
        let ty = normalizer.normalize_type(ty)?;

        diagnostics.extend(normalizer.take_diagnostics());

        if diagnostics.has_errors() || !values.type_is_concrete(ty) {
            return Ok(DiagnosticResult::new(term, diagnostics));
        }

        let resolver = crate::compilation::constant::CompilationConstantTemplateResolver::new(
            compilation,
            self.binding_context.cancellation(),
        );

        let evaluated = checker_result(bray_checker::evaluate_constant_term(self, term, ty, &resolver, None))
            .map_err(checker_query_error)?;

        diagnostics.extend(evaluated.diagnostics().iter().cloned());

        let normalized = evaluated.value().as_ref().map_or(term, |evaluated| {
            values
                .intern_constant_term(bray_symbols::ConstantTermData::Value(evaluated.value()))
                .expect("evaluated generic constant retains its materialized value")
        });

        Ok(DiagnosticResult::new(normalized, diagnostics))
    }

    fn generic_constraint(
        &self,
        obligation: bray_symbols::GenericConstraintObligationKey,
        ordinal: bray_symbols::SymbolOrdinal,
    ) -> CheckerQueryResult<DiagnosticResult<bray_symbols::ProofOutcome>> {
        match self.binding_context.compilation().one_generic_constraint_satisfaction(
            obligation,
            ordinal,
            self.binding_context.cancellation(),
        ) {
            Err(FactQueryError::Cycle(_)) => {
                Ok(DiagnosticResult::without_diagnostics(bray_symbols::ProofOutcome::Unknown))
            }
            result => result.map_err(checker_query_error),
        }
    }

    fn generic_constraints(
        &self,
        obligation: bray_symbols::GenericConstraintObligationKey,
    ) -> CheckerQueryResult<DiagnosticResult<bray_symbols::ProofOutcome>> {
        match self
            .binding_context
            .compilation()
            .generic_constraint_satisfaction_with_cancellation(obligation, self.binding_context.cancellation())
        {
            Ok(result) => Ok((*result).clone()),
            Err(FactQueryError::Cycle(_)) => {
                Ok(DiagnosticResult::without_diagnostics(bray_symbols::ProofOutcome::Unknown))
            }
            Err(error) => Err(checker_query_error(error)),
        }
    }

    fn implementation_selection(
        &self,
        requirement: ImplementationRequirementKey,
        witnesses: &[ImplementationInstanceId],
    ) -> CheckerQueryResult<DiagnosticResult<ImplementationSelection>> {
        if let Some(witness) = self.matching_implementation_witness(requirement, witnesses)? {
            return Ok(DiagnosticResult::without_diagnostics(ImplementationSelection::Selected(
                witness,
            )));
        }

        self.binding_context
            .compilation()
            .implementation_selection_result_with_cancellation(requirement, self.binding_context.cancellation())
            .map(|result| (*result).clone())
            .map_err(checker_query_error)
    }

    fn refined_trait_application(
        &self,
        application: bray_symbols::TraitApplicationId,
    ) -> CheckerQueryResult<Option<bray_symbols::TraitApplicationId>> {
        crate::compilation::trait_refinement::applied_refined_trait_application(&self.binding_context, application)
            .map_err(crate::compilation::binder::binding_query_error)
            .map_err(checker_query_error)
    }

    fn implementation_selection_with_constraint_evidence(
        &self,
        requirement: ImplementationRequirementKey,
        evidence: &[CheckedConstraintKind],
    ) -> CheckerQueryResult<DiagnosticResult<ImplementationSelection>> {
        if let Some(witness) = self.matching_implementation_witness(requirement, &[])? {
            return Ok(DiagnosticResult::without_diagnostics(ImplementationSelection::Selected(
                witness,
            )));
        }

        self.binding_context
            .compilation()
            .implementation_selection_with_constraint_evidence(
                requirement,
                evidence,
                self.binding_context.cancellation(),
            )
            .map(|result| (*result).clone())
            .map_err(checker_query_error)
    }

    fn selected_type_valued_member(
        &self,
        subject: TypeId,
        application: TraitApplicationId,
        member: TraitTypeMemberSymbolId,
    ) -> CheckerQueryResult<DiagnosticResult<Option<TypeId>>> {
        let requirement = ImplementationRequirementKey::new(subject, application);

        let (instance, mut diagnostics) =
            if let Some(instance) = self.matching_implementation_witness(requirement, &[])? {
                (instance, bray_diagnostics::DiagnosticBag::new())
            } else {
                let selection = self
                    .binding_context
                    .compilation()
                    .implementation_selection_result_with_cancellation(requirement, self.binding_context.cancellation())
                    .map_err(checker_query_error)?;

                let diagnostics = selection.diagnostics().clone();

                let ImplementationSelection::Selected(instance) = selection.value() else {
                    return Ok(DiagnosticResult::new(None, diagnostics));
                };

                (*instance, diagnostics)
            };

        let instance = self.semantic_values().implementation_instance_data(instance);

        let fulfillments =
            implementation_fulfillments(&self.binding_context, instance.definition()).map_err(checker_query_error)?;

        let resolved = selected_type_valued_member(
            &self.binding_context,
            instance.substitution(),
            fulfillments.types,
            member,
            &mut diagnostics,
        )
        .map_err(checker_query_error)?;

        let ty = match resolved {
            TypeValuedMemberResolution::Resolved(ty) => Some(ty),
            TypeValuedMemberResolution::Invalid | TypeValuedMemberResolution::Deferred => None,
        };

        Ok(DiagnosticResult::new(ty, diagnostics))
    }

    fn storage_declaration_type(
        &self,
        member: AnySymbolId,
    ) -> CheckerQueryResult<Arc<DiagnosticResult<bray_symbols::TypeExpressionTemplate>>> {
        match member {
            AnySymbolId::StructField(field) => self.resolve_symbol_query(bray_symbols::SymbolQueryRequest::<
                bray_symbols::StructFieldTypeQuery,
            >::new(field)),
            AnySymbolId::UnionPayloadField(field) => self.resolve_symbol_query(bray_symbols::SymbolQueryRequest::<
                bray_symbols::UnionPayloadFieldTypeQuery,
            >::new(field)),
            AnySymbolId::Static(declaration) => self.resolve_symbol_query(bray_symbols::SymbolQueryRequest::<
                bray_symbols::StaticDeclaredTypeQuery,
            >::new(declaration)),
            _ => panic!("storage declaration type requires a checked field or static: {member:?}"),
        }
    }

    fn may_contain_borrow(&self, ty: TypeId) -> CheckerQueryResult<bool> {
        self.binding_context
            .compilation()
            .may_contain_borrow(ty)
            .map_err(bray_checker::CheckerQueryError::Upstream)
    }

    fn changes_outside(&self, entry: &bray_symbols::AccessPath, result: TypeId) -> CheckerQueryResult<bool> {
        self.binding_context
            .compilation()
            .changes_outside(entry, result, self.binding_context.cancellation())
            .map_err(bray_checker::CheckerQueryError::Upstream)
    }

    fn declared_type_representation(
        &self,
        subject: NamedTypeSymbolId,
    ) -> CheckerQueryResult<DiagnosticResult<DeclaredTypeRepresentation>> {
        // The checker request contract returns an owned result across the crate boundary.
        self.binding_context
            .compilation()
            .declared_type_representation_with_cancellation(subject, self.binding_context.cancellation())
            .map(|result| (*result).clone())
            .map_err(checker_query_error)
    }

    fn raw_buffer_element(
        &self,
        definition: bray_symbols::NamedTypeSymbolId,
        substitution: bray_symbols::GenericSubstitutionId,
    ) -> CheckerQueryResult<Option<TypeId>> {
        self.binding_context
            .compilation()
            .raw_buffer_element(definition, substitution, self.binding_context.cancellation())
            .map_err(checker_query_error)
    }

    fn plain_storage_atomic_representation(
        &self,
        ty: TypeId,
    ) -> CheckerQueryResult<Option<TargetAtomicRepresentation>> {
        self.binding_context
            .compilation()
            .plain_storage_atomic_representation(ty, self.binding_context.cancellation())
            .map_err(checker_query_error)
    }

    fn storage_protocol_callable(
        &self,
        storage: TypeId,
        target: TypeId,
        member: &bray_compiler_known::CompilerKnownDeclarationKey,
    ) -> CheckerQueryResult<
        DiagnosticResult<Option<(bray_symbols::CallableInstanceData, bray_symbols::CallableSignature)>>,
    > {
        let selected = crate::compilation::operation::selected_storage_callable(
            self.binding_context.compilation(),
            &self.binding_context,
            storage,
            target,
            member,
            self.binding_context.cancellation(),
        )
        .map_err(checker_query_error)?;

        let (selected, diagnostics) = selected.into_parts();

        Ok(DiagnosticResult::new(
            selected.map(|(_, _, callable, signature)| (callable, signature)),
            diagnostics,
        ))
    }

    fn raw_place_callable(
        &self,
        pointee: TypeId,
        key: &bray_compiler_known::CompilerKnownDeclarationKey,
    ) -> CheckerQueryResult<DiagnosticResult<(bray_symbols::CallableInstanceData, bray_symbols::CallableSignature)>>
    {
        crate::compilation::operation::raw_place_callable(
            self.binding_context.compilation(),
            &self.binding_context,
            pointee,
            key,
        )
        .map_err(checker_query_error)
    }

    fn constrained_storage_protocol_callable(
        &self,
        owner: AnySymbolId,
        storage: TypeId,
        target: TypeId,
        member: &bray_compiler_known::CompilerKnownDeclarationKey,
    ) -> CheckerQueryResult<
        Option<(
            bray_symbols::CallableInstanceData,
            bray_symbols::CallableSignature,
            bray_symbols::ImplementationRequirementKey,
        )>,
    > {
        crate::compilation::operation::constrained_storage_callable(
            self.binding_context.compilation(),
            &self.binding_context,
            owner,
            storage,
            target,
            member,
        )
        .map_err(checker_query_error)
    }

    fn lifecycle_callable(
        &self,
        ty: TypeId,
        slot: bray_symbols::TypeAssociatedLifecycleSlot,
    ) -> CheckerQueryResult<
        DiagnosticResult<Option<(bray_symbols::CallableInstanceData, bray_symbols::CallableSignature)>>,
    > {
        self.binding_context
            .compilation()
            .selected_lifecycle_signature(ty, slot, &KnownConditions::default(), self.binding_context.cancellation())
            .map_err(checker_query_error)
    }

    fn finalizer_always_completes(
        &self,
        finalizer: bray_symbols::CallableInstanceData,
        result: TypeId,
    ) -> CheckerQueryResult<bool> {
        self.binding_context
            .compilation()
            .finalizer_always_completes(finalizer, result, self.binding_context.cancellation())
            .map_err(checker_query_error)
    }

    fn declared_type_lifecycle(
        &self,
        subject: NamedTypeSymbolId,
    ) -> CheckerQueryResult<DiagnosticResult<bray_symbols::TypeLifecycle>> {
        let surface = self
            .binding_context
            .compilation()
            .type_associated_surface_result_with_cancellation(subject, self.binding_context.cancellation())
            .map_err(checker_query_error)?;

        use bray_symbols::{TypeAssociatedLifecycleSlot, TypeLifecycle};

        let lifecycle = surface
            .value()
            .lifecycle_members()
            .iter()
            .fold(TypeLifecycle::None, |current, member| match member.slot() {
                TypeAssociatedLifecycleSlot::Finalizer => TypeLifecycle::Graceful,
                TypeAssociatedLifecycleSlot::Destructor if current == TypeLifecycle::None => TypeLifecycle::Destruction,
                _ => current,
            });

        Ok(DiagnosticResult::new(lifecycle, surface.diagnostics().clone()))
    }

    fn statically_establishes_copyability(
        &self,
        context: &bray_checker::SemanticUnitContext,
        ty: TypeId,
    ) -> CheckerQueryResult<bool> {
        CompilationCheckerContext::statically_establishes_copyability(self, context, ty)
    }

    fn type_condition_holds(
        &self,
        condition: bray_symbols::TypeCondition,
        ty: TypeId,
        premises: &[(bray_symbols::TypeCondition, TypeId)],
    ) -> CheckerQueryResult<bool> {
        self.binding_context
            .compilation()
            .type_condition_holds(condition, ty, premises, self.binding_context.cancellation())
            .map_err(checker_query_error)
    }

    fn source(&self, anchor: SyntaxAnchor) -> CheckerSource<'_> {
        checker_source(self.binding_context.compilation(), anchor)
    }

    fn cancellation(&self) -> &dyn bray_base::Cancellation {
        self.binding_context.cancellation()
    }
}
