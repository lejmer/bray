use crate::{
    CheckerQueryResult, CheckerRequestContext, CheckerSemanticQueryProvider, CheckerSource, SemanticUnitContext,
};
use bray_bound_tree::BoundSourceAnchor;
use bray_declarations::SyntaxAnchor;
use bray_source::SourceSnapshot;
use bray_symbols::testing::available_compiler_known_symbols;
use bray_symbols::{AnySymbolId, GenericOwnerId, SemanticValueStore, SymbolGraph, TypeId};
use bray_target::TargetProfile;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::fixtures::{semantic_values, source_snapshot, symbol_graph, test_target_profile};

pub(crate) struct TestCheckerContext {
    cancelled: bool,
    cancel_after: Option<usize>,
    observations: AtomicUsize,
    target_observations: AtomicUsize,
    source: Option<SourceSnapshot>,
    target: Option<TargetProfile>,
    semantic_values: Option<SemanticValueStore>,
}

impl TestCheckerContext {
    pub(crate) fn new(cancelled: bool) -> Self {
        Self {
            cancelled,
            cancel_after: None,
            observations: AtomicUsize::new(0),
            target_observations: AtomicUsize::new(0),
            source: None,
            target: None,
            semantic_values: None,
        }
    }

    pub(crate) fn cancelling_after(observations: usize) -> Self {
        Self {
            cancelled: false,
            cancel_after: Some(observations),
            observations: AtomicUsize::new(0),
            target_observations: AtomicUsize::new(0),
            source: None,
            target: None,
            semantic_values: None,
        }
    }

    pub(crate) fn with_source(source: SourceSnapshot) -> Self {
        Self {
            cancelled: false,
            cancel_after: None,
            observations: AtomicUsize::new(0),
            target_observations: AtomicUsize::new(0),
            source: Some(source),
            target: None,
            semantic_values: None,
        }
    }

    pub(crate) fn with_selected_target(mut self, target: TargetProfile) -> Self {
        self.target = Some(target);

        self
    }

    pub(crate) fn with_semantic_values(mut self, semantic_values: SemanticValueStore) -> Self {
        self.semantic_values = Some(semantic_values);

        self
    }

    pub(crate) fn target_observations(&self) -> usize {
        self.target_observations.load(Ordering::Relaxed)
    }
}

impl bray_base::Cancellation for TestCheckerContext {
    fn is_cancelled(&self) -> bool {
        self.cancelled
            || self
                .cancel_after
                .is_some_and(|limit| self.observations.fetch_add(1, Ordering::Relaxed) >= limit)
    }
}

impl CheckerRequestContext for TestCheckerContext {
    fn maximum_recursion_depth(&self) -> usize {
        256
    }

    fn classify_trusted_completion(
        &self,
        contract: &mut crate::TrustedCallContract,
        _: &mut bray_diagnostics::DiagnosticBag,
    ) -> CheckerQueryResult<(), Self::UpstreamError> {
        assert!(
            contract.guarantees.is_empty(),
            "checker test signatures have no trusted completion declarations"
        );

        Ok(())
    }

    fn generic_constraint_scope(
        &self,
        context: &SemanticUnitContext,
        owner: GenericOwnerId,
    ) -> CheckerQueryResult<bray_diagnostics::DiagnosticResult<crate::GenericConstraintScope>, Self::UpstreamError>
    {
        let scope = if context.key().kind() == bray_bound_tree::BoundUnitKind::Constraint
            && self.symbols().symbol_key(owner.symbol()) == Some(context.key().declared_owner())
        {
            crate::GenericConstraintScope::TypeHeader
        } else {
            crate::GenericConstraintScope::Complete
        };

        Ok(bray_diagnostics::DiagnosticResult::without_diagnostics(scope))
    }

    fn inherited_callable_substitution(
        &self,
        instance: bray_symbols::CallableInstanceData,
    ) -> crate::CheckerQueryResult<
        bray_diagnostics::DiagnosticResult<Option<bray_symbols::GenericSubstitutionId>>,
        Self::UpstreamError,
    > {
        Ok(bray_diagnostics::DiagnosticResult::without_diagnostics(Some(
            instance.substitution(),
        )))
    }

    fn implementation_subject_type(
        &self,
        _implementation: bray_symbols::ImplementationSymbolId,
    ) -> crate::CheckerQueryResult<bray_diagnostics::DiagnosticResult<TypeId>, Self::UpstreamError> {
        panic!(
            "Semantic-selection inputs do not describe the requested bound unit or operation category. in implementation_subject_type"
        )
    }

    fn witness_callable(
        &self,
        _callable: bray_symbols::CallableInstanceId,
        _requirement: bray_symbols::ImplementationRequirementKey,
        _witnesses: &[bray_symbols::ImplementationInstanceId],
    ) -> crate::CheckerQueryResult<
        Option<(
            bray_symbols::CallableInstanceData,
            bray_symbols::SelfTypeContext,
            bray_symbols::ImplementationInstanceId,
        )>,
        Self::UpstreamError,
    > {
        Ok(None)
    }

    fn callable_result_dependencies(
        &self,
        _callable: bray_symbols::CallableSymbolId,
    ) -> crate::CheckerQueryResult<bray_symbols::DependencyContractTemplateId, Self::UpstreamError> {
        Ok(self
            .semantic_values()
            .empty_dependency_contract_template()
            .unwrap_or_else(|error| {
                panic!("callable_result_dependencies must satisfy its checked construction contract: {error:?}")
            }))
    }
    fn anonymous_result_dependencies(
        &self,
        _key: &bray_bound_tree::BoundUnitKey,
    ) -> crate::CheckerQueryResult<bray_symbols::DependencyContractTemplateId, Self::UpstreamError> {
        panic!("anonymous result tests require a checked source body");
    }

    fn static_result_dependencies(
        &self,
        _declaration: bray_symbols::StaticSymbolId,
    ) -> crate::CheckerQueryResult<bray_symbols::DependencyContractTemplateId, Self::UpstreamError> {
        Ok(self
            .semantic_values()
            .empty_dependency_contract_template()
            .expect("test initializer has no carried authority"))
    }

    fn default_result_dependencies(
        &self,
        _provider: bray_symbols::DefaultValueProvider,
    ) -> crate::CheckerQueryResult<bray_symbols::DependencyContractTemplateId, Self::UpstreamError> {
        Ok(self
            .semantic_values()
            .empty_dependency_contract_template()
            .expect("test default summary has no retained inputs"))
    }

    type UpstreamError = std::convert::Infallible;

    fn semantic_values(&self) -> &SemanticValueStore {
        self.semantic_values.as_ref().unwrap_or_else(|| semantic_values())
    }

    fn check_member_access(
        &self,
        _unit: bray_bound_tree::BoundUnitView<'_>,
        _reference: bray_bound_tree::AnyBoundNodeId,
        _owner: AnySymbolId,
        member: AnySymbolId,
    ) -> CheckerQueryResult<bray_diagnostics::DiagnosticResult<bool>, Self::UpstreamError> {
        assert_ne!(
            self.symbols().symbol_origin(member),
            Some(bray_symbols::SymbolOrigin::Imported),
            "checker fixtures contain only definition-site source and compiler-known declarations"
        );

        Ok(bray_diagnostics::DiagnosticResult::without_diagnostics(true))
    }

    fn symbols(&self) -> &SymbolGraph {
        symbol_graph()
    }

    fn available_compiler_known_symbols(&self) -> &bray_symbols::AvailableCompilerKnownSymbols {
        available_compiler_known_symbols()
    }

    fn selected_target(&self) -> &TargetProfile {
        self.target_observations.fetch_add(1, Ordering::Relaxed);

        self.target.as_ref().unwrap_or_else(|| test_target_profile())
    }

    fn checked_constant_expression(
        &self,
        _occurrence: bray_symbols::ConstantExpressionOccurrence,
    ) -> CheckerQueryResult<bray_diagnostics::DiagnosticResult<bray_symbols::ConstantTermId>> {
        panic!(
            "Canonical semantic value construction or lookup failed without an available store cause. in checked_constant_expression"
        )
    }

    fn normalize_array_length(
        &self,
        term: bray_symbols::ConstantTermId,
    ) -> CheckerQueryResult<bray_diagnostics::DiagnosticResult<bray_symbols::ConstantTermId>> {
        Ok(bray_diagnostics::DiagnosticResult::without_diagnostics(term))
    }

    fn evaluate_closed_constant(
        &self,
        _term: bray_symbols::ConstantTermId,
        _ty: bray_symbols::TypeId,
    ) -> CheckerQueryResult<bray_diagnostics::DiagnosticResult<Option<bray_symbols::ConstantValueId>>> {
        Ok(bray_diagnostics::DiagnosticResult::without_diagnostics(None))
    }

    fn normalize_constant_argument(
        &self,
        _parameter: bray_symbols::GenericConstParameterSymbolId,
        _substitution: bray_symbols::GenericSubstitutionId,
        _contextual_self: Option<(bray_symbols::SelfTypeContext, bray_symbols::TypeId)>,
        term: bray_symbols::ConstantTermId,
    ) -> CheckerQueryResult<bray_diagnostics::DiagnosticResult<bray_symbols::ConstantTermId>> {
        assert!(
            matches!(
                self.semantic_values().constant_term_data(term),
                bray_symbols::ConstantTermData::Value(_)
            ) || !self.semantic_values().constant_term_is_closed(term),
            "this test context requires pre-evaluated closed generic arguments"
        );

        Ok(bray_diagnostics::DiagnosticResult::without_diagnostics(term))
    }

    fn generic_constraints(
        &self,
        _obligation: bray_symbols::GenericConstraintObligationKey,
    ) -> CheckerQueryResult<bray_diagnostics::DiagnosticResult<bray_symbols::ProofOutcome>> {
        Ok(bray_diagnostics::DiagnosticResult::without_diagnostics(
            bray_symbols::ProofOutcome::Proven,
        ))
    }

    fn storage_declaration_type(
        &self,
        member: AnySymbolId,
    ) -> CheckerQueryResult<std::sync::Arc<bray_diagnostics::DiagnosticResult<bray_symbols::TypeExpressionTemplate>>>
    {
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

    fn declared_type_representation(
        &self,
        subject: bray_symbols::NamedTypeSymbolId,
    ) -> CheckerQueryResult<bray_diagnostics::DiagnosticResult<bray_symbols::DeclaredTypeRepresentation>> {
        Ok(bray_diagnostics::DiagnosticResult::without_diagnostics(
            bray_symbols::DeclaredTypeRepresentation::new(subject),
        ))
    }

    fn raw_buffer_element(
        &self,
        _definition: bray_symbols::NamedTypeSymbolId,
        _substitution: bray_symbols::GenericSubstitutionId,
    ) -> CheckerQueryResult<Option<TypeId>, Self::UpstreamError> {
        Ok(None)
    }

    fn lifecycle_callable(
        &self,
        _ty: TypeId,
        _slot: bray_symbols::TypeAssociatedLifecycleSlot,
    ) -> CheckerQueryResult<
        bray_diagnostics::DiagnosticResult<
            Option<(bray_symbols::CallableInstanceData, bray_symbols::CallableSignature)>,
        >,
        Self::UpstreamError,
    > {
        Ok(bray_diagnostics::DiagnosticResult::without_diagnostics(None))
    }

    fn declared_type_lifecycle(
        &self,
        _subject: bray_symbols::NamedTypeSymbolId,
    ) -> CheckerQueryResult<bray_diagnostics::DiagnosticResult<bray_symbols::TypeLifecycle>> {
        Ok(bray_diagnostics::DiagnosticResult::without_diagnostics(
            bray_symbols::TypeLifecycle::None,
        ))
    }

    fn statically_establishes_copyability(
        &self,
        _context: &SemanticUnitContext,
        _ty: TypeId,
    ) -> CheckerQueryResult<bool> {
        Ok(false)
    }

    fn type_condition_holds(
        &self,
        condition: bray_symbols::TypeCondition,
        ty: TypeId,
        premises: &[(bray_symbols::TypeCondition, TypeId)],
    ) -> CheckerQueryResult<bool> {
        Ok(premises.contains(&(condition, ty)))
    }

    fn source(&self, anchor: BoundSourceAnchor) -> CheckerSource<'_> {
        let source = self.source.as_ref().unwrap_or_else(|| source_snapshot());

        CheckerSource::new(source, anchor.syntax().range())
    }

    fn source_syntax(&self, anchor: SyntaxAnchor) -> CheckerSource<'_> {
        let source = self.source.as_ref().unwrap_or_else(|| source_snapshot());

        CheckerSource::new(source, anchor.range())
    }

    fn cancellation(&self) -> &dyn bray_base::Cancellation {
        self
    }
}

impl<C> CheckerSemanticQueryProvider<C> for TestCheckerContext
where
    C: bray_symbols::SymbolQueryContract,
{
    fn resolve_symbol_query(
        &self,
        request: bray_symbols::SymbolQueryRequest<C>,
    ) -> CheckerQueryResult<
        std::sync::Arc<bray_diagnostics::DiagnosticResult<<C as bray_symbols::SymbolQueryContract>::Value>>,
    > {
        panic!(
            "A required semantic query could not be supplied. in resolve_symbol_query, symbol: {:?}, kind: {:?}",
            request.symbol(),
            request.kind()
        )
    }
}
