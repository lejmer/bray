use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bray_bound_tree::{
    BoundControlTransferKind, BoundExpression, BoundExpressionId, BoundUnitKind, CheckedExpressionSemantics,
    CheckedPatterns, OperatorTarget, SelectedOperation, SemanticSelection, StoragePlan,
};
use bray_compiler_known::RepresentationRole;
use bray_symbols::TypeId;

use super::build::{ControlFlowGraphBuildOutcome, build_storage_control_flow_graph};
use super::id::AnalysisEdgeId;
use super::model::ControlFlowGraph;
use crate::asynchronous::{CleanupShape, CleanupShapeResolver};
use crate::execution_guarantees::ValueTypes;
use crate::{CheckerOutcome, CheckerRequestContext, CheckerUnitView};

/// Immutable selected control flow and cleanup shapes shared by body analysis consumers.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct PreparedBodyAnalysis {
    pub(crate) graph: ControlFlowGraph,
    pub(in crate::analysis) result_edges: BTreeSet<AnalysisEdgeId>,
    pub(crate) invocation_failures:
        BTreeSet<(bray_bound_tree::BoundExecutionSite, bray_symbols::DependencyFailureKind)>,
    pub(crate) generator_observations: bray_bound_tree::GeneratorObservations,
    pub(crate) values: super::liveness::ValueRetention,
    pub(crate) cleanup: super::guarantee::CleanupPlan,
    pub(crate) has_restricted_operations: bool,
    pub(crate) observed_types: Arc<BTreeMap<crate::ExecutionPlace, Option<TypeId>>>,
    pub(crate) value_types: Arc<ValueTypes>,
    /// The target facts that the proofs in this body can read.
    targets: bray_symbols::TargetInputs,
    /// The compiler-known function that returns the length of a slice.
    pub(crate) sequence_length: Option<(
        bray_symbols::CallableInstanceData,
        crate::execution_guarantees::ExecutionCallResult,
    )>,
    pub(in crate::analysis) absent_at_entry: Arc<BTreeSet<crate::ExecutionPlace>>,
    pub(crate) borrowed_inputs: BTreeSet<bray_bound_tree::BoundReferenceTarget>,
    pub(crate) input_invariants: Vec<crate::ExecutionCondition>,
    pub(crate) union_variants: BTreeMap<TypeId, Arc<[bray_symbols::UnionVariantSymbolId]>>,
    pub(crate) scope_places:
        BTreeMap<bray_bound_tree::StorageScope, Vec<(crate::ExecutionPlace, bray_bound_tree::StorageIdentityId)>>,
    pub(crate) yield_targets: BTreeMap<BoundExpressionId, BoundExpressionId>,
    pub(crate) literals: BTreeMap<BoundExpressionId, crate::ExecutionCondition>,
    pub(crate) pattern_conditions:
        BTreeMap<bray_bound_tree::BoundPatternId, crate::execution_guarantees::PatternMeaning>,
    kind: BoundUnitKind,
    cleanup_shapes: Arc<BTreeMap<TypeId, CleanupShape>>,
    storage_cleanup_types: Arc<BTreeMap<TypeId, bray_bound_tree::StorageCleanupType>>,
}

impl PreparedBodyAnalysis {
    /// Returns whether code in this body can run after a caught panic.
    pub fn catches_panics(&self) -> bool {
        self.graph
            .edges()
            .iter()
            .any(|edge| edge.kind() == super::model::AnalysisEdgeKind::Catch)
    }

    /// Returns the target facts that the proofs in this body can read.
    pub const fn target_inputs(&self) -> &bray_symbols::TargetInputs {
        &self.targets
    }

    /// Returns the established generator observations available to predicate normalization.
    pub const fn generator_observations(&self) -> &bray_bound_tree::GeneratorObservations {
        &self.generator_observations
    }

    /// Returns whole-value and represented-part finalizers selected for this body.
    pub fn finalizers(&self) -> impl Iterator<Item = (TypeId, bray_bound_tree::LifecycleCallable)> + '_ {
        self.cleanup.lifecycles.iter().filter_map(|((ty, slot), lifecycle)| {
            (*slot == bray_symbols::TypeAssociatedLifecycleSlot::Finalizer).then_some((*ty, lifecycle.call.clone()))
        })
    }

    /// Returns selected implicit lifecycle callees required by this body's summary component.
    pub fn lifecycle_callees(&self) -> impl Iterator<Item = bray_symbols::CallableSymbolId> + '_ {
        self.cleanup.callees()
    }

    /// Returns whether selected consuming-receiver cleanup can execute without suspension.
    /// Completion certification comes from its owning execution-guarantee analysis.
    pub fn destruction_is_synchronous<C, F>(
        &self,
        request: CheckerUnitView<'_, C>,
        ty: TypeId,
        completed: &mut F,
    ) -> Result<bray_diagnostics::DiagnosticResult<bool>, crate::CheckerQueryError<C::UpstreamError>>
    where
        C: CheckerRequestContext + crate::CheckerSemanticQueryProvider<bray_symbols::CallableContractsQuery> + ?Sized,
        F: FnMut(bray_bound_tree::LifecycleCallable) -> Result<bool, crate::CheckerQueryError<C::UpstreamError>>,
    {
        let mut resolver = self.cleanup_shapes(request);
        let synchronous = resolver.destruction_is_synchronous(ty, completed)?;

        Ok(bray_diagnostics::DiagnosticResult::new(synchronous, resolver.diagnostics))
    }

    /// Checks instantiated synchronous cleanup obligations using selected lifecycle contracts.
    /// Unresolved generic parts remain obligations of the enclosing callable's instances.
    pub fn check_synchronous_cleanup<C, F>(
        &self,
        request: CheckerUnitView<'_, C>,
        requirements: &[bray_symbols::DependencyRequirement],
        completed: &mut F,
    ) -> Result<bray_diagnostics::DiagnosticResult<()>, crate::CheckerQueryError<C::UpstreamError>>
    where
        C: CheckerRequestContext + crate::CheckerSemanticQueryProvider<bray_symbols::CallableContractsQuery> + ?Sized,
        F: FnMut(bray_bound_tree::LifecycleCallable) -> Result<bool, crate::CheckerQueryError<C::UpstreamError>>,
    {
        crate::dependency::check_synchronous_cleanup(request, self.cleanup_shapes(request), requirements, completed)
    }

    pub(crate) const fn kind(&self) -> BoundUnitKind {
        self.kind
    }

    pub(crate) fn cleanup_shapes<'a, C: CheckerRequestContext + ?Sized>(
        &self,
        request: CheckerUnitView<'a, C>,
    ) -> CleanupShapeResolver<'a, C> {
        let mut resolver = CleanupShapeResolver::new(request);

        resolver.completed = Arc::clone(&self.cleanup_shapes);
        resolver.requirements = Some(Arc::clone(&self.cleanup.requirements));
        resolver.storage_cleanup_types = Arc::clone(&self.storage_cleanup_types);

        resolver
    }
}

/// Prepares selected execution once, before contextual proof and ownership flow.
pub fn prepare_body_analysis<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    expressions: &CheckedExpressionSemantics,
    patterns: &CheckedPatterns,
    storage: &StoragePlan,
) -> CheckerOutcome<PreparedBodyAnalysis, C::UpstreamError> {
    crate::unit::assert_unit_inputs(
        request,
        [
            ("expression semantics", (expressions.unit(), expressions.kind())),
            ("patterns", (patterns.unit(), patterns.kind())),
            ("storage plan", (storage.unit(), storage.kind())),
        ],
    );

    let mut cleanup_shapes = CleanupShapeResolver::new(request);

    let mut graph = match build_storage_control_flow_graph(
        &mut cleanup_shapes,
        request,
        storage,
        expressions.selections(),
        Some(patterns),
        Some(expressions),
    ) {
        ControlFlowGraphBuildOutcome::Complete(graph) => graph,
        ControlFlowGraphBuildOutcome::Cancelled => return CheckerOutcome::Cancelled,
        ControlFlowGraphBuildOutcome::UpstreamFailure(error) => {
            return CheckerOutcome::UpstreamFailure(error);
        }
    };

    let cleanup =
        match super::guarantee::CleanupPlan::prepare(&mut cleanup_shapes, request, storage, expressions, &graph) {
            Ok(result) => {
                let (cleanup, diagnostics) = result.into_parts();

                cleanup_shapes.diagnostics.add_range(diagnostics);

                cleanup
            }
            Err(crate::CheckerQueryError::Cancelled) => return CheckerOutcome::Cancelled,
            Err(crate::CheckerQueryError::Upstream(error)) => {
                return CheckerOutcome::UpstreamFailure(error);
            }
        };

    if let Err(error) = cleanup_shapes.prepare_lowering_types(expressions.selections(), expressions.types(), storage) {
        return CheckerOutcome::from_query_error(error);
    }

    graph.select_cleanup_suspensions(
        &cleanup.asynchronous_scopes(storage),
        &cleanup.asynchronous_replacements(storage),
        &cleanup.expression_cleanup_calls,
        |value| {
            storage
                .root_access(value)
                .is_some_and(|access| cleanup.requires_suspension(access))
        },
    );

    let Some(values) = super::liveness::ValueRetention::prepare(&graph, request.unit(), storage, expressions, &request)
    else {
        return CheckerOutcome::Cancelled;
    };

    let mut prepared = PreparedBodyAnalysis {
        generator_observations: super::generator::collect_generator_observations(request, expressions),
        values,
        result_edges: super::outcomes::result_production_edges(&graph, storage),
        invocation_failures: graph
            .edges()
            .iter()
            .filter_map(|edge| match edge.refinement() {
                Some(super::model::AnalysisRefinement::InvocationFailure(site, kind)) => Some((site, kind)),
                _ => None,
            })
            .collect(),
        graph,
        cleanup,
        kind: request.unit().key().kind(),
        has_restricted_operations: false,
        observed_types: Arc::default(),
        value_types: Arc::default(),
        targets: bray_symbols::TargetInputs::EMPTY,
        sequence_length: sequence_length(request),
        absent_at_entry: Arc::new(
            storage
                .identity_entries()
                .filter(|(_, identity)| crate::ExecutionPlace::tracks_local_storage(identity))
                .filter_map(|(identity, _)| crate::ExecutionPlace::storage_identity(storage, identity))
                .collect(),
        ),
        borrowed_inputs: BTreeSet::new(),
        input_invariants: Vec::new(),
        union_variants: BTreeMap::new(),
        scope_places: BTreeMap::new(),
        yield_targets: BTreeMap::new(),
        literals: crate::execution_guarantees::condition_literals(expressions, request.semantic_values()),
        pattern_conditions: crate::execution_guarantees::pattern_conditions(
            request.unit(),
            patterns,
            request.semantic_values(),
        ),
        cleanup_shapes: cleanup_shapes.completed,
        storage_cleanup_types: Arc::new(cleanup_shapes.cleanup_types),
    };

    prepared.prepare_observations(request, expressions);

    let queried = prepared
        .prepare_input_invariants(request, storage, expressions)
        .and_then(|()| prepared.prepare_value_types(request, storage, expressions));

    match queried {
        Ok(()) => {}
        Err(crate::CheckerQueryError::Cancelled) => return CheckerOutcome::Cancelled,
        Err(crate::CheckerQueryError::Upstream(error)) => {
            return CheckerOutcome::UpstreamFailure(error);
        }
    }

    prepared.prepare_scope_places(request, storage);

    CheckerOutcome::complete(prepared, cleanup_shapes.diagnostics)
}

fn sequence_length<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
) -> Option<(
    bray_symbols::CallableInstanceData,
    crate::execution_guarantees::ExecutionCallResult,
)> {
    let key = bray_compiler_known::CompilerKnownDeclarationKey::try_new("SequenceLength")
        .expect("closed sequence length key must be valid");

    let symbol = *request
        .context()
        .available_compiler_known_symbols()
        .provider()
        .declaration_symbols()
        .get(&key)?;

    let definition =
        bray_symbols::CallableDefinitionId::try_new(symbol).expect("the sequence length declaration is callable");

    let owner = bray_symbols::GenericOwnerId::try_new(symbol)
        .expect("the sequence length declaration owns an empty substitution");

    let substitution = bray_symbols::GenericSubstitutionData::try_new(owner, [], [])
        .expect("sequence length has no generic parameters");

    let substitution = request
        .semantic_values()
        .intern_generic_substitution(substitution)
        .expect("the sequence length substitution belongs to this semantic store");

    let length = crate::representation::representation_type(request, RepresentationRole::ScalarUsize);

    Some((
        bray_symbols::CallableInstanceData::new(definition, substitution),
        crate::execution_guarantees::ExecutionCallResult::new(request.semantic_values(), length),
    ))
}

/// Adds the components that the contract of a call mentions, and the types of the calls in it.
fn collect_contract_types(
    values: &bray_symbols::SemanticValueStore,
    call: &bray_bound_tree::SelectedCall,
    components: &mut BTreeSet<bray_bound_tree::StorageProjection>,
    types: &mut BTreeSet<bray_symbols::TypeId>,
) {
    let phases = call.phase_behaviors();
    let completion = phases.deferred_execution().unwrap_or(phases.invocation());
    let inputs = call.arguments().len() + usize::from(call.receiver().is_some());

    for term in phases
        .invocation()
        .predicate_requirements()
        .iter()
        .chain(completion.predicate_guarantees())
        .filter_map(|predicate| predicate.condition())
    {
        crate::execution_condition_from_type_term(values, term, inputs)
            .expect("checked contract conditions belong to this semantic store")
            .collect_types(components, types);
    }
}

impl PreparedBodyAnalysis {
    fn prepare_value_types<C: CheckerRequestContext + ?Sized>(
        &mut self,
        request: CheckerUnitView<'_, C>,
        storage: &StoragePlan,
        expressions: &CheckedExpressionSemantics,
    ) -> Result<(), crate::CheckerQueryError<C::UpstreamError>> {
        let values = request.semantic_values();

        let mut types = ValueTypes {
            names: self
                .observed_types
                .iter()
                .filter_map(|(place, ty)| Some((crate::ValueName::initial(place), values.unborrowed_type((*ty)?))))
                .collect(),
            // The table shares its entries.
            expressions: Some(expressions.types().clone()),
            ..ValueTypes::default()
        };

        for (identity, kind) in storage.identity_entries() {
            let Some(ty) = storage.storage_type(identity) else {
                continue;
            };

            if matches!(kind, bray_bound_tree::StorageIdentity::PostconditionResult(_)) {
                types.result = Some(ty);
            }

            types
                .names
                .entry(crate::ValueName::initial(&crate::PlaceRoot::Storage(identity).into()))
                .or_insert(ty);
        }

        let mut components = storage
            .accesses()
            .iter()
            .flat_map(|access| access.projections())
            .copied()
            .collect::<BTreeSet<_>>();

        let mut known = self
            .sequence_length
            .iter()
            .map(|(_, returned)| returned.ty)
            .collect::<BTreeSet<_>>();

        for (expression, _) in request.unit().tree().expressions() {
            match expressions.selections().expression(expression) {
                Some(SemanticSelection::Call(call)) => {
                    collect_contract_types(values, call, &mut components, &mut known);
                }
                Some(SemanticSelection::Operation(SelectedOperation::Operator {
                    target: OperatorTarget::BuiltIn(_),
                    ..
                })) if !self.kind.uses_machine_arithmetic() => {
                    types.exact.insert(expression);
                }
                _ => {}
            }
        }

        known.extend(
            types
                .names
                .values()
                .chain(&types.result)
                .copied()
                .chain(expressions.types().entries().iter().map(|entry| entry.result().ty())),
        );

        let known = types.add_parts(request, known, components)?;

        types.add_sizes(request, &known, self.sequence_length.map(|(length, _)| length))?;

        // The size limit follows the pointer width.
        if types.sizes.is_some() {
            let property = request
                .context()
                .available_compiler_known_symbols()
                .provider()
                .target_property_symbol(bray_target::TargetPropertyKind::PointerBits);

            self.targets = bray_symbols::TargetInputs::new(property.map(bray_symbols::TargetInput::Property));
        }

        self.value_types = Arc::new(types);

        Ok(())
    }

    fn prepare_observations<C: CheckerRequestContext + ?Sized>(
        &mut self,
        request: CheckerUnitView<'_, C>,
        semantics: &CheckedExpressionSemantics,
    ) {
        let targets = crate::dependency::transfer_targets(request.unit());
        let mut yields = Vec::new();

        for (expression, node) in request.unit().tree().expressions() {
            self.has_restricted_operations |= matches!(
                semantics.selections().expression(expression),
                Some(bray_bound_tree::SemanticSelection::Operation(operation))
                    if operation.has_restricted_domain()
            );

            if let BoundExpression::ControlTransfer(transfer) = node
                && matches!(
                    transfer.kind(),
                    BoundControlTransferKind::Yield | BoundControlTransferKind::Break
                )
                && let Some(target) = transfer.target()
            {
                yields.push((expression, target));
            }

            if let Some(bray_bound_tree::SemanticSelection::Propagation(selection)) =
                semantics.selections().expression(expression)
                && let Some(bray_bound_tree::SelectedPropagationBoundary::YieldRegion(target)) = selection.boundary()
            {
                yields.push((expression, target));
            }

            if matches!(node, BoundExpression::Structured(operation) if matches!(
                operation.kind(),
                bray_bound_tree::BoundStructuredExpressionKind::Borrow
                    | bray_bound_tree::BoundStructuredExpressionKind::Condition
                    | bray_bound_tree::BoundStructuredExpressionKind::TrustBoundary
            )) {
                // The operand has its own observation. This wrapper is not a stored value.
                continue;
            }

            if let Some(place) = crate::execution_guarantees::expression_place(
                request.unit(),
                semantics,
                request.semantic_values(),
                expression,
            ) {
                let ty = match semantics.selections().expression(expression) {
                    Some(bray_bound_tree::SemanticSelection::Operation(
                        bray_bound_tree::SelectedOperation::Member(member),
                    )) if member.projection().is_some() => Some(member.result_type()),
                    _ => semantics
                        .types()
                        .expression(expression)
                        .map(|entry| request.semantic_values().unborrowed_type(entry.ty())),
                };

                Arc::make_mut(&mut self.observed_types)
                    .entry(place)
                    .and_modify(|known| {
                        if *known != ty {
                            *known = None;
                        }
                    })
                    .or_insert(ty);
            }
        }

        self.yield_targets = yields
            .into_iter()
            .filter_map(|(id, target)| {
                self.graph
                    .generator_yield(id)
                    .or_else(|| targets.get(&target).copied())
                    .map(|target| (id, target))
            })
            .collect();
    }

    fn prepare_input_invariants<C: CheckerRequestContext + ?Sized>(
        &mut self,
        request: CheckerUnitView<'_, C>,
        storage: &StoragePlan,
        expressions: &CheckedExpressionSemantics,
    ) -> Result<(), crate::CheckerQueryError<C::UpstreamError>> {
        // Cleanup and contracts can read inputs that the body never observes.
        let cleanup_roots = self.cleanup.owner_roots().collect::<BTreeSet<_>>();

        for (identity, _) in storage.identity_entries() {
            let Some(place) = crate::ExecutionPlace::storage_identity(storage, identity)
                .filter(|place| input_invariant_subject(place).is_some())
            else {
                continue;
            };

            let Some(ty) = storage.storage_type(identity) else {
                continue;
            };

            let ty = request.semantic_values().unborrowed_type(ty);

            if cleanup_roots.contains(&identity)
                || crate::representation::type_representation(request, ty)
                    .and_then(bray_compiler_known::RepresentationRole::integer_representation)
                    .is_some()
                || matches!(
                    request.semantic_values().type_data(ty),
                    bray_symbols::TypeData::Named {
                        definition: bray_symbols::NamedTypeSymbolId::Union(_),
                        ..
                    }
                )
            {
                Arc::make_mut(&mut self.observed_types).entry(place).or_insert(Some(ty));
            }
        }

        self.prepare_union_variants(request, expressions)?;

        let mut types = BTreeMap::new();
        let mut scalar_fields = Vec::new();

        for (place, ty) in self.observed_types.iter() {
            let Some(subject) = input_invariant_subject(place) else {
                continue;
            };

            let Some(ty) = ty.map(|ty| request.semantic_values().unborrowed_type(ty)) else {
                continue;
            };

            if let Some(variants) = self.union_variants.get(&ty) {
                // A typed union always has one declared variant, independently
                // of which patterns this body happens to test.
                self.input_invariants.push(crate::ExecutionCondition::operation(
                    bray_bound_tree::BoundOperator::LogicalOr,
                    variants
                        .iter()
                        .map(|variant| subject.clone().matches_variant(*variant))
                        .collect(),
                ));
            }

            if !place.is_callable_input() {
                continue;
            }

            let fields = if let Some(fields) = types.get(&ty) {
                *fields
            } else {
                let fields = crate::representation::raw_buffer_fields(request, ty)?;

                types.insert(ty, fields);

                fields
            };

            let Some(fields) = fields else {
                continue;
            };

            let (capacity, initialized) = (fields.capacity, fields.initialized);

            let scalar = crate::representation::representation_type(
                request,
                bray_compiler_known::RepresentationRole::ScalarUsize,
            );

            for field in [capacity, initialized] {
                scalar_fields.push((
                    place.clone().component(bray_bound_tree::StorageProjection::ProductField(field)),
                    scalar,
                ));
            }

            let field = |field| {
                crate::ExecutionCondition::new(crate::ExecutionConditionKind::Input(
                    crate::ValueName::initial(place).component(bray_bound_tree::StorageProjection::ProductField(field)),
                ))
            };

            self.input_invariants.push(crate::ExecutionCondition::operation(
                bray_bound_tree::BoundOperator::LessEqual,
                vec![field(initialized), field(capacity)],
            ));
        }

        for (place, ty) in scalar_fields {
            Arc::make_mut(&mut self.observed_types).entry(place).or_insert(Some(ty));
        }

        Ok(())
    }

    fn prepare_union_variants<C: CheckerRequestContext + ?Sized>(
        &mut self,
        request: CheckerUnitView<'_, C>,
        expressions: &CheckedExpressionSemantics,
    ) -> Result<(), crate::CheckerQueryError<C::UpstreamError>> {
        let types = self
            .observed_types
            .values()
            .flatten()
            .copied()
            .chain(
                request
                    .unit()
                    .tree()
                    .expressions()
                    .filter_map(|(id, _)| expressions.types().expression(id).map(|entry| entry.ty())),
            )
            .map(|ty| request.semantic_values().unborrowed_type(ty))
            .collect::<BTreeSet<_>>();

        for ty in types {
            if let bray_symbols::TypeData::Named {
                definition: bray_symbols::NamedTypeSymbolId::Union(union),
                ..
            } = request.semantic_values().type_data(ty)
            {
                let union = request.union(*union)?.expect("a checked union value retains its declaration");

                self.union_variants.insert(ty, Arc::from(union.variants()));
            }
        }

        Ok(())
    }

    fn prepare_scope_places<C: CheckerRequestContext + ?Sized>(
        &mut self,
        request: CheckerUnitView<'_, C>,
        storage: &StoragePlan,
    ) {
        for (target, binding) in storage.bindings() {
            let identity = match binding {
                bray_bound_tree::StorageBinding::Identity(identity) => Some(*identity),
                bray_bound_tree::StorageBinding::Access(access) => storage.root_identity(*access),
            };

            // Receiver expressions already expose their reached type. The stored
            // formal type retains whether the caller owns the referent.
            if let Some(identity) = identity
                && storage.storage_type(identity).is_some_and(|ty| {
                    matches!(request.semantic_values().type_data(ty), bray_symbols::TypeData::Borrow { .. })
                })
                && let Some(place) = crate::ExecutionPlace::binding(storage, *target)
                && place.is_callable_input()
            {
                self.borrowed_inputs.extend(place.reference());
            }

            // A borrowed input ends its local binding at return, while its caller retains
            // the reached storage and the authority carried by a returned projection.
            if identity.is_some_and(|identity| {
                matches!(
                    storage.identity(identity),
                    Some(
                        bray_bound_tree::StorageIdentity::Parameter(_)
                            | bray_bound_tree::StorageIdentity::Receiver(_)
                            | bray_bound_tree::StorageIdentity::ContractParameter(_)
                            | bray_bound_tree::StorageIdentity::AnonymousParameter(_)
                    )
                ) && storage.identity_type(identity).is_some_and(|ty| {
                    matches!(request.semantic_values().type_data(ty), bray_symbols::TypeData::Borrow { .. })
                })
            }) {
                continue;
            }

            if let Some(scope) = identity
                .and_then(|identity| self.cleanup.requirements.get(identity))
                .filter(|requirement| !requirement.transfers())
                .and_then(|requirement| requirement.owner())
                && let Some(place) = crate::ExecutionPlace::binding(storage, *target)
            {
                self.scope_places
                    .entry(scope)
                    .or_default()
                    .push((place, identity.expect("scoped binding has a storage identity")));
            }
        }

        for (scope, identities) in self.cleanup.requirements.retiring_scopes() {
            for &identity in identities {
                if let Some(place) = crate::ExecutionPlace::storage_identity(storage, identity)
                    && place.reference().is_none_or(|input| !self.borrowed_inputs.contains(&input))
                {
                    self.scope_places.entry(scope).or_default().push((place, identity));
                }
            }
        }

        for places in self.scope_places.values_mut() {
            places.sort();
            places.dedup();
        }
    }
}

fn input_invariant_subject(place: &crate::ExecutionPlace) -> Option<crate::ExecutionCondition> {
    if place.is_callable_input() {
        // Each invariant shares its immutable formal input and projection path.
        return Some(crate::ExecutionCondition::new(crate::ExecutionConditionKind::Input(
            crate::ValueName::initial(place),
        )));
    }

    if matches!(
        place.reference(),
        Some(bray_bound_tree::BoundReferenceTarget::Local(
            bray_symbols::AnyLocalSymbolId::PostconditionResult(_)
        ))
    ) {
        return Some(
            place
                .projections
                .iter()
                .copied()
                .fold(crate::ExecutionCondition::result(), crate::ExecutionCondition::project),
        );
    }

    None
}
