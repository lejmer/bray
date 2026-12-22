use std::sync::Arc;

use bray_binder::{BindingQueryContext, BindingQueryError, SymbolQueryErrorProvider, SymbolQueryProvider};
use bray_bound_tree::{BoundSourceAnchor, BoundUnitKey};
use bray_checker::{
    CheckerOutcome, CheckerRequestContext, CheckerSemanticQueryProvider, CheckerSource, DefaultTargetValidityChecker,
    TargetValidity, TargetValidityChecker, TargetValidityContext, TargetValidityRequest,
};
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_source::SourceSnapshot;
use bray_symbols::{
    CheckedConstraintKind, GenericOwnerId, ImplementationInstanceId, ImplementationRequirementKey, SymbolQueryContract,
    SymbolQueryRequest, TraitSymbolId, TypeId,
};
use bray_target::TargetProfile;

use crate::compilation::Compilation;
use crate::compilation::binder::CompilationBindingContext;
use crate::compilation::generic_constraint::enclosing_header_type_constraints;
use crate::fact::{CancellationToken, FactQueryError};

pub(super) type CheckerQueryError = bray_checker::CheckerQueryError<FactQueryError>;
pub(super) type CheckerQueryResult<T> = bray_checker::CheckerQueryResult<T, FactQueryError>;

pub(in crate::compilation) struct CompilationCheckerContext<'compilation> {
    pub(super) binding_context: CompilationBindingContext<'compilation>,
    pub(super) implementation_witnesses: Arc<[ImplementationInstanceId]>,
    pub(super) type_equalities: DiagnosticResult<Vec<(TypeId, TypeId)>>,
}

impl<'compilation> CompilationCheckerContext<'compilation> {
    pub(in crate::compilation) fn new(binding_context: CompilationBindingContext<'compilation>) -> Self {
        Self {
            binding_context,
            implementation_witnesses: Arc::from([]),
            type_equalities: DiagnosticResult::new(Vec::new(), DiagnosticBag::new()),
        }
    }

    pub(in crate::compilation) fn with_implementation_witnesses(
        mut self,
        witnesses: impl IntoIterator<Item = ImplementationInstanceId>,
    ) -> Self {
        self.implementation_witnesses = witnesses.into_iter().collect::<Vec<_>>().into();

        self
    }

    pub(in crate::compilation) fn with_type_constraints(
        mut self,
        constraints: &[bray_symbols::CheckedConstraint],
    ) -> Self {
        let equalities = constraints
            .iter()
            .filter_map(|constraint| constraint.type_equality_requirement())
            .collect();

        self.type_equalities = DiagnosticResult::new(equalities, DiagnosticBag::new());

        self
    }

    pub(in crate::compilation) fn with_contextual_self(
        mut self,
        binding: Option<(bray_symbols::SelfTypeContext, TypeId)>,
    ) -> Result<Self, FactQueryError> {
        if let Some((context, subject)) = binding {
            let contextual = self
                .binding_context
                .semantic_values()
                .intern_type(bray_symbols::TypeData::ContextualSelf(context))?;

            let (mut equalities, diagnostics) = self.type_equalities.into_parts();

            equalities.push((contextual, subject));
            self.type_equalities = DiagnosticResult::new(equalities, diagnostics);
        }

        Ok(self)
    }

    pub(in crate::compilation) const fn binding_context(&self) -> &CompilationBindingContext<'compilation> {
        &self.binding_context
    }

    pub(in crate::compilation) fn symbols(&self) -> &bray_symbols::SymbolGraph {
        self.binding_context.symbols()
    }

    pub(super) fn matching_implementation_witness(
        &self,
        requirement: ImplementationRequirementKey,
        witnesses: &[ImplementationInstanceId],
    ) -> CheckerQueryResult<Option<ImplementationInstanceId>> {
        let selected = crate::compilation::implementation::matching_implementation_witness(
            &self.binding_context,
            requirement,
            witnesses,
        )
        .map_err(checker_query_error)?;

        match selected {
            Some(witness) => Ok(Some(witness)),
            None => crate::compilation::implementation::matching_implementation_witness(
                &self.binding_context,
                requirement,
                &self.implementation_witnesses,
            )
            .map_err(checker_query_error),
        }
    }

    pub(super) fn statically_establishes_copyability(
        &self,
        context: &bray_checker::SemanticUnitContext,
        ty: TypeId,
    ) -> CheckerQueryResult<bool> {
        let copyable_key = bray_compiler_known::CompilerKnownDeclarationKey::try_new("Copyable").unwrap_or_else(|| panic!("statically_establishes_copyability requires retained checked input: bray_compiler_known::CompilerKnownDeclarationKey::try_new(\"Copyable\"), ty: {ty:?}"));

        let copyable = self
            .available_compiler_known_symbols()
            .declaration_symbol::<TraitSymbolId>(&copyable_key).unwrap_or_else(|| panic!("statically_establishes_copyability requires retained checked input: self .available_compiler_known_symbols() .declaration_symbol::<TraitSymbolId>(&copyable_key), ty: {ty:?}"));

        let Some(mut symbol) = self.symbols().symbol_for_key(context.key().declared_owner()) else {
            panic!(
                "Canonical semantic value construction or lookup failed without an available store cause. in statically_establishes_copyability"
            );
        };

        loop {
            if let Some(owner) = GenericOwnerId::try_new(symbol)
                && self.generic_owner_establishes_copyability(context, owner, copyable, ty)?
            {
                return Ok(true);
            }

            let Some(containing) = self.symbols().containing_symbol(symbol) else {
                break;
            };

            symbol = containing;
        }

        let declaration = self
            .symbols()
            .symbol_for_key(context.key().declared_owner())
            .expect("a checked unit retains its declaration");

        let header =
            enclosing_header_type_constraints(&self.binding_context, declaration).map_err(checker_query_error)?;

        self.states_copyability(header, copyable, ty)
    }

    fn generic_owner_establishes_copyability(
        &self,
        context: &bray_checker::SemanticUnitContext,
        owner: GenericOwnerId,
        copyable: TraitSymbolId,
        ty: TypeId,
    ) -> CheckerQueryResult<bool> {
        let scope = self.generic_constraint_scope(context, owner)?;

        if *scope.value() == bray_checker::GenericConstraintScope::Unavailable {
            return Ok(false);
        }

        let constraints = self
            .binding_context
            .resolve_symbol_query(SymbolQueryRequest::<bray_symbols::GenericTypeConstraintsQuery>::new(owner))
            .map_err(checker_binder_error)?;

        if constraints.diagnostics().has_errors() {
            return Ok(false);
        }

        self.states_copyability(
            constraints.value().constraints().iter().map(|constraint| constraint.kind()),
            copyable,
            ty,
        )
    }

    fn states_copyability(
        &self,
        constraints: impl IntoIterator<Item = CheckedConstraintKind>,
        copyable: TraitSymbolId,
        ty: TypeId,
    ) -> CheckerQueryResult<bool> {
        let mut normalizer = bray_checker::TypeNormalizer::new(self, None);

        for constraint in constraints {
            let CheckedConstraintKind::TraitSatisfaction { subject, application } = constraint else {
                continue;
            };

            let application = self.binding_context.semantic_values().trait_application_data(application);

            if application.definition() != copyable {
                continue;
            }

            if subject == ty || normalizer.normalize_type(subject)? == normalizer.normalize_type(ty)? {
                return Ok(true);
            }
        }

        Ok(false)
    }
}

pub(in crate::compilation) fn checker_query_error(error: FactQueryError) -> CheckerQueryError {
    match error {
        FactQueryError::Cancelled => CheckerQueryError::Cancelled,
        error => CheckerQueryError::Upstream(error),
    }
}

struct CompilationTargetValidityContext<'compilation> {
    compilation: &'compilation Compilation,
    cancellation: &'compilation CancellationToken,
}

impl TargetValidityContext for CompilationTargetValidityContext<'_> {
    fn selected_target(&self) -> &TargetProfile {
        self.compilation.selected_target().target().profile()
    }

    fn source(&self, anchor: BoundSourceAnchor) -> CheckerSource<'_> {
        checker_source(self.compilation, anchor)
    }

    fn cancellation(&self) -> &dyn bray_base::Cancellation {
        self.cancellation
    }
}

fn checker_source_snapshot(compilation: &Compilation, anchor: BoundSourceAnchor) -> &SourceSnapshot {
    let source_id = anchor.syntax().source_id();

    let Some(source) = compilation.syntax_source(source_id) else {
        panic!("bound source {source_id:?} must exist in the immutable compilation snapshot");
    };

    if source.version() != anchor.source_version() {
        panic!(
            "bound source {source_id:?} requires revision {:?}, but the immutable compilation has {:?}",
            anchor.source_version(),
            source.version(),
        );
    }

    source
}

pub(super) fn checker_source(compilation: &Compilation, anchor: BoundSourceAnchor) -> CheckerSource<'_> {
    CheckerSource::new(checker_source_snapshot(compilation, anchor), anchor.syntax().range())
}

pub(super) fn checker_syntax_source(
    compilation: &Compilation,
    anchor: bray_declarations::SyntaxAnchor,
) -> CheckerSource<'_> {
    let source_id = anchor.source_id();

    let Some(source) = compilation.syntax_source(source_id) else {
        panic!("bound source {source_id:?} must exist in the immutable compilation snapshot");
    };

    CheckerSource::new(source, anchor.range())
}

pub(in crate::compilation) fn checker_binder_error(error: BindingQueryError<FactQueryError>) -> CheckerQueryError {
    match crate::compilation::binder::binding_query_error(error) {
        FactQueryError::Cancelled => CheckerQueryError::Cancelled,
        error => CheckerQueryError::Upstream(error),
    }
}

impl<'compilation, C> CheckerSemanticQueryProvider<C> for CompilationCheckerContext<'compilation>
where
    C: SymbolQueryContract,
    CompilationBindingContext<'compilation>:
        SymbolQueryErrorProvider<UpstreamError = FactQueryError> + SymbolQueryProvider<C>,
{
    fn resolve_symbol_query(
        &self,
        request: SymbolQueryRequest<C>,
    ) -> CheckerQueryResult<Arc<bray_diagnostics::DiagnosticResult<<C as bray_symbols::SymbolQueryContract>::Value>>>
    {
        self.binding_context.resolve_symbol_query(request).map_err(checker_binder_error)
    }
}

impl Compilation {
    /// Returns post-selection validity and diagnostics for one exact target requirement.
    pub fn target_validity(
        &self,
        request: TargetValidityRequest,
    ) -> Result<Arc<DiagnosticResult<TargetValidity>>, FactQueryError> {
        self.target_validity_with_cancellation(request, &self.state.cancellation)
    }

    pub(in crate::compilation) fn target_validity_with_cancellation(
        &self,
        request: TargetValidityRequest,
        cancellation: &CancellationToken,
    ) -> Result<Arc<DiagnosticResult<TargetValidity>>, FactQueryError> {
        let cell = self.state.target_validity.cell(request.clone())?;

        let published = self.query_with_cancellation(
            crate::fact::CompilationFactKey::TargetValidity(Arc::new(request.clone())),
            &cell,
            cancellation,
            |cancellation| {
                let context = CompilationTargetValidityContext { compilation: self, cancellation };

                checker_result(DefaultTargetValidityChecker.check_target_validity(&context, &request)).map(Arc::new)
            },
        )?;

        // The caller owns the immutable publication independently of the map cell guard.
        Ok(Arc::clone(published))
    }

    pub(in crate::compilation) fn checker_context<'compilation>(
        &'compilation self,
        cancellation: &'compilation CancellationToken,
    ) -> Result<CompilationCheckerContext<'compilation>, FactQueryError> {
        let binding_context = self.binding_context(cancellation)?;

        Ok(CompilationCheckerContext::new(binding_context))
    }

    pub(in crate::compilation) fn checker_context_for<'compilation>(
        &'compilation self,
        key: &BoundUnitKey,
        cancellation: &'compilation CancellationToken,
    ) -> Result<CompilationCheckerContext<'compilation>, FactQueryError> {
        let binding_context = self.binding_context_for(key, cancellation)?;

        let type_equalities = crate::compilation::generic_constraint::lexical_type_equalities(&binding_context, key)?;

        let mut context = CompilationCheckerContext::new(binding_context);

        context.type_equalities = type_equalities;

        Ok(context)
    }
}

pub(in crate::compilation) fn checker_result<T, Upstream>(
    outcome: CheckerOutcome<T, Upstream>,
) -> Result<DiagnosticResult<T>, FactQueryError>
where
    Upstream: Into<FactQueryError>,
{
    match outcome {
        CheckerOutcome::Complete(result) => Ok(result),
        CheckerOutcome::Cancelled => Err(FactQueryError::Cancelled),
        CheckerOutcome::UpstreamFailure(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::Arc;

    use bray_bound_tree::BoundSourceAnchor;
    use bray_checker::semantic_unit_context;
    use bray_checker::{
        CheckerRequestContext, CheckerUnitView, TargetValidity, TargetValidityRequest, TargetValidityRequirement,
    };
    use bray_compiler_known::RepresentationRole;
    use bray_diagnostics::DiagnosticKind;
    use bray_source::SourceVersion;
    use bray_symbols::{CallableSignatureQuery, CallableSymbolId, SymbolOrigin, SymbolQueryRequest};

    use super::{Compilation, checker_query_error, checker_result};
    use crate::fact::{CompilationFactKey, FactQueryError};
    use crate::test_support::{compilation, source_callable_body_key};

    #[test]
    fn checker_boundaries_preserve_exact_compilation_failures() {
        let error = FactQueryError::SymbolCapacity { index: 7 };

        assert_eq!(
            checker_query_error(error.clone()),
            bray_checker::CheckerQueryError::Upstream(error.clone()),
        );

        assert_eq!(
            checker_result::<(), _>(bray_checker::CheckerOutcome::UpstreamFailure(error.clone())),
            Err(error),
        );
    }

    #[test]
    fn contexts_resolve_only_the_source_range_named_by_a_bound_anchor() {
        let compilation = callable_compilation();
        let key = source_callable_body_key(&compilation);

        let context = match compilation.checker_context_for(&key, &compilation.state.cancellation) {
            Ok(context) => context,
            Err(error) => panic!("checker context must be available: {error:?}"),
        };

        let anchor = key.source();

        let source = context.source(anchor);

        let span = source.span();

        assert_eq!(span.source_id(), anchor.syntax().source_id());
        assert_eq!(span.range(), anchor.syntax().range());

        let Some(snapshot) = compilation.source(span.source_id()) else {
            panic!("test compilation must retain its source");
        };

        assert_eq!(snapshot.text_slice(span.range()), Some(source.text()));
        assert_ne!(source.text(), snapshot.text());
    }

    #[test]
    #[should_panic(expected = "requires revision")]
    fn contexts_reject_bound_anchors_from_another_source_revision() {
        let compilation = callable_compilation();
        let key = source_callable_body_key(&compilation);

        let context = match compilation.checker_context_for(&key, &compilation.state.cancellation) {
            Ok(context) => context,
            Err(error) => panic!("checker context must be available: {error:?}"),
        };

        let source = key.source();

        let stale = BoundSourceAnchor::new(source.syntax(), SourceVersion::new(source.source_version().raw() + 1));

        context.source(stale);
    }

    #[test]
    fn contexts_supply_typed_symbol_semantics_without_origin_specific_apis() {
        let compilation = callable_compilation();
        let key = source_callable_body_key(&compilation);

        let context = match compilation.checker_context_for(&key, &compilation.state.cancellation) {
            Ok(context) => context,
            Err(error) => panic!("checker context must be available: {error:?}"),
        };

        let bound = match compilation.bound_unit(key.clone()) {
            Ok(bound) => bound,
            Err(error) => panic!("bound unit must be available: {error:?}"),
        };

        let entry = semantic_unit_context(context.symbols(), bound.value());

        let request = CheckerUnitView::new(bound.value(), &entry, &context);

        let graph = match compilation.symbol_graph() {
            Ok(graph) => graph,
            Err(error) => panic!("symbol graph must be available: {error:?}"),
        };

        let source_functions = graph
            .functions()
            .iter()
            .filter(|function| function.origin() == SymbolOrigin::Source)
            .collect::<Vec<_>>();

        let [function] = source_functions.as_slice() else {
            panic!("test source must contain one function");
        };

        let signature_request =
            SymbolQueryRequest::<CallableSignatureQuery>::new(CallableSymbolId::from(function.id()));

        let signature = request.resolve_symbol_query(signature_request);

        assert!(signature.is_ok());
    }

    #[test]
    fn shared_fact_payloads_preserve_value_identity() {
        let compilation = callable_compilation();
        let source = source_callable_body_key(&compilation).source();

        let request = TargetValidityRequest::new(
            source,
            TargetValidityRequirement::Representation(RepresentationRole::ScalarI32),
        );

        let first = CompilationFactKey::TargetValidity(Arc::new(request.clone()));
        let second = CompilationFactKey::TargetValidity(Arc::new(request));

        let different = CompilationFactKey::TargetValidity(Arc::new(TargetValidityRequest::new(
            source,
            TargetValidityRequirement::Representation(RepresentationRole::ScalarR16),
        )));

        assert_eq!(first, second);
        assert_eq!(first.cmp(&second), std::cmp::Ordering::Equal);

        assert_ne!(first, different);

        assert_eq!(HashSet::from([&first, &second, &different]).len(), 2);

        let cloned = first.clone();

        let (CompilationFactKey::TargetValidity(original), CompilationFactKey::TargetValidity(shared)) =
            (&first, &cloned)
        else {
            panic!("cloned fact key must preserve its variant");
        };

        assert!(Arc::ptr_eq(original, shared));
    }

    #[test]
    fn target_validity_reuses_one_exact_published_result() {
        let compilation = callable_compilation();
        let source = source_callable_body_key(&compilation).source();

        let request = TargetValidityRequest::new(
            source,
            TargetValidityRequirement::Representation(RepresentationRole::ScalarR16),
        );

        let first = match compilation.target_validity(request.clone()) {
            Ok(result) => result,
            Err(error) => panic!("target validity must be available: {error:?}"),
        };

        let second = match compilation.target_validity(request) {
            Ok(result) => result,
            Err(error) => panic!("target validity must be available: {error:?}"),
        };

        assert!(Arc::ptr_eq(&first, &second));
    }

    #[test]
    fn unconditional_target_validity_does_not_demand_target_or_source() {
        let compilation = callable_compilation();
        let source = source_callable_body_key(&compilation).source();

        let stale_source =
            BoundSourceAnchor::new(source.syntax(), SourceVersion::new(source.source_version().raw() + 1));

        let request = TargetValidityRequest::new(
            stale_source,
            TargetValidityRequirement::Representation(RepresentationRole::ScalarI32),
        );

        let key = CompilationFactKey::TargetValidity(Arc::new(request.clone()));

        let validity = match compilation.target_validity(request) {
            Ok(result) => result,
            Err(error) => panic!("unconditional target validity must be available: {error:?}"),
        };

        let dependencies = match compilation.state.fact_runtime.input_dependencies(&key) {
            Ok(Some(dependencies)) => dependencies,
            Ok(None) => panic!("target-validity dependencies must be published"),
            Err(error) => panic!("target-validity dependencies must be readable: {error:?}"),
        };

        assert_eq!(*validity.value(), TargetValidity::Valid);
        assert!(validity.diagnostics().is_empty());
        assert!(dependencies.is_empty());
    }

    #[test]
    fn target_dependent_invalidity_demands_target_and_reports_source() {
        let compilation = callable_compilation();
        let source = source_callable_body_key(&compilation).source();

        let request = TargetValidityRequest::new(
            source,
            TargetValidityRequirement::Representation(RepresentationRole::ScalarR16),
        );

        let key = CompilationFactKey::TargetValidity(Arc::new(request.clone()));

        let validity = match compilation.target_validity(request) {
            Ok(result) => result,
            Err(error) => panic!("target validity must be available: {error:?}"),
        };

        let dependencies = match compilation.state.fact_runtime.input_dependencies(&key) {
            Ok(Some(dependencies)) => dependencies,
            Ok(None) => panic!("target-validity dependencies must be published"),
            Err(error) => panic!("target-validity dependencies must be readable: {error:?}"),
        };

        let diagnostic = bray_testing::single_diagnostic(validity.diagnostics());

        assert_eq!(*validity.value(), TargetValidity::Invalid);

        assert_eq!(diagnostic.kind(), DiagnosticKind::CheckingTargetRepresentationUnavailable);

        assert_eq!(
            diagnostic.primary_span().map(|span| span.range()),
            Some(source.syntax().range())
        );

        assert_eq!(
            dependencies.as_ref(),
            [
                crate::fact::CompilationInputKey::Source(bray_source::SourceId::new(0)),
                crate::fact::CompilationInputKey::SelectedTarget,
            ]
        );
    }

    fn callable_compilation() -> Compilation {
        compilation(
            r#"module app;
func main()
{
}
"#,
        )
    }
}
