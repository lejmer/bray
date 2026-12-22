use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::{
    BorrowCapabilityOrigin, BoundBlockId, BoundBlockItem, BoundCallableBodyKind, BoundExpression, BoundExpressionId,
    BoundPatternId, BoundReferenceTarget, CheckedExpressionSemantics, CheckedExpressionTypes, CheckedLiteralValues,
    CheckedPatterns, CheckedSemanticSelections, DeclaredValueTypeTemplates, DeclaredValueTypeTerm, EntryInput,
    ExpressionTypeResult, PlannedBorrowCapability, SelectedIterationSource, SemanticSelection, StorageAccess,
    StorageAccessId, StorageAccessPurpose, StorageAccessRoot, StorageBinding, StorageBindingTarget, StorageIdentity,
    StoragePlan, StoragePlanBuilder,
};
use bray_symbols::{
    AnySymbolId, BorrowKind, CallableSignatureQuery, CallableSymbolId, PredicateDefinitionSymbolId, ReceiverMode,
    SymbolQueryRequest, TypeData, TypeExpressionTemplate, TypeId,
};

use crate::{
    CheckerOutcome, CheckerQueryError, CheckerRequestContext, CheckerSemanticQueryProvider, CheckerUnitRoot,
    CheckerUnitView, SemanticUnitContext,
    expression::{TemplateResolution, resolve_type_template},
};

#[derive(Clone, Copy)]
struct EntryStorage {
    ty: TypeId,
    borrow: Option<(BorrowKind, TypeId)>,
}

struct DeclaredCallableEntry {
    parameter_types: BTreeMap<bray_symbols::CallableParameterSymbolId, TypeExpressionTemplate>,
    receiver: Option<(bray_symbols::ReceiverParameterSymbolId, Option<(BorrowKind, TypeId)>)>,
}

pub(crate) fn plan_storage<C>(
    request: CheckerUnitView<'_, C>,
    declared_types: &DeclaredValueTypeTemplates,
    expressions: &CheckedExpressionSemantics,
    patterns: &CheckedPatterns,
) -> CheckerOutcome<StoragePlan, C::UpstreamError>
where
    C: CheckerRequestContext + CheckerSemanticQueryProvider<CallableSignatureQuery> + ?Sized,
{
    if request.is_cancelled() {
        return CheckerOutcome::Cancelled;
    }

    let unit = request.unit().unit();
    let kind = request.unit().key().kind();
    let types = expressions.types();
    let selections = expressions.selections();

    if declared_types.unit() != unit
        || declared_types.kind() != kind
        || types.unit() != unit
        || types.kind() != kind
        || patterns.unit() != unit
        || patterns.kind() != kind
        || selections.unit() != unit
        || selections.kind() != kind
    {
        panic!("Storage-planning inputs or constructed records violate the requested unit contract. in plan_storage");
    }

    let callable_entry = match declared_callable_entry(request) {
        Ok(entry) => entry,
        Err(CheckerQueryError::Cancelled) => return CheckerOutcome::Cancelled,
        Err(CheckerQueryError::Upstream(error)) => {
            return CheckerOutcome::UpstreamFailure(error);
        }
    };

    let mut planner = Planner::new(request, declared_types, expressions, patterns, callable_entry);

    match planner.plan() {
        Ok(plan) => match super::authority::check_access_authority(request, selections, &plan) {
            Ok(authority) => {
                planner.diagnostics.add_range(authority);

                CheckerOutcome::complete(plan, planner.diagnostics)
            }
            Err(CheckerQueryError::Cancelled) => CheckerOutcome::Cancelled,
            Err(CheckerQueryError::Upstream(error)) => CheckerOutcome::UpstreamFailure(error),
        },
        Err(PlanError::Cancelled) => CheckerOutcome::Cancelled,
        Err(PlanError::Upstream(error)) => CheckerOutcome::UpstreamFailure(error),
    }
}

pub(super) struct Planner<'view, C>
where
    C: CheckerRequestContext + ?Sized,
{
    pub(super) request: CheckerUnitView<'view, C>,
    pub(super) declared_types: &'view DeclaredValueTypeTemplates,
    pub(super) types: &'view CheckedExpressionTypes,
    pub(super) literals: &'view CheckedLiteralValues,
    pub(super) patterns: &'view CheckedPatterns,
    pub(super) selections: &'view CheckedSemanticSelections,
    pub(super) iterations: BTreeMap<BoundExpressionId, &'view SelectedIterationSource>,
    pub(super) builder: Option<StoragePlanBuilder>,
    pub(super) diagnostics: bray_diagnostics::DiagnosticBag,
    pub(super) expression_accesses: BTreeMap<BoundExpressionId, StorageAccessId>,
    pub(super) transfer_targets: BTreeMap<bray_declarations::SyntaxAnchor, BoundExpressionId>,
    pub(super) borrowed_values: BTreeMap<bray_bound_tree::StorageIdentityId, StorageAccessId>,
    pub(super) planned_blocks: BTreeSet<BoundBlockId>,
    pub(super) planned_patterns: BTreeSet<BoundPatternId>,
    pub(super) alternative_pattern_bindings: BTreeMap<bray_symbols::LocalBindingSymbolId, Vec<Vec<StorageAccessId>>>,
    pub(super) result_storage: bray_bound_tree::StorageIdentityId,
    receiver_entry: Option<(bray_symbols::ReceiverParameterSymbolId, Option<(BorrowKind, TypeId)>)>,
    parameter_type_templates: BTreeMap<bray_symbols::CallableParameterSymbolId, TypeExpressionTemplate>,
}

pub(super) enum PlanError<Upstream = std::convert::Infallible> {
    Cancelled,
    Upstream(Upstream),
}

impl<C> Planner<'_, C>
where
    C: CheckerRequestContext + ?Sized,
{
    pub(super) fn receiver_parameter(&self) -> Option<bray_symbols::ReceiverParameterSymbolId> {
        self.receiver_entry.map(|(receiver, _)| receiver)
    }
}

impl<Upstream> From<CheckerQueryError<Upstream>> for PlanError<Upstream> {
    fn from(error: CheckerQueryError<Upstream>) -> Self {
        match error {
            CheckerQueryError::Cancelled => Self::Cancelled,
            CheckerQueryError::Upstream(error) => Self::Upstream(error),
        }
    }
}

impl<C> Planner<'_, C>
where
    C: CheckerRequestContext + ?Sized,
{
    fn new<'view>(
        request: CheckerUnitView<'view, C>,
        declared_types: &'view DeclaredValueTypeTemplates,
        expressions: &'view CheckedExpressionSemantics,
        patterns: &'view CheckedPatterns,
        callable_entry: DeclaredCallableEntry,
    ) -> Planner<'view, C> {
        let unit = request.unit().unit();
        let root = request.unit().root().into();
        let mut builder = StoragePlanBuilder::new(unit, request.unit().key().kind());

        let result_storage = builder.push_identity(StorageIdentity::Result(root)).unwrap_or_else(|error| {
            panic!("The storage-plan builder rejected one exact relationship. in new: {error:?}")
        });

        let result_type = expressions.types().callable_result_type().or_else(|| match request.root() {
            CheckerUnitRoot::Expression(expression) => expressions.types().expression(expression).map(|ty| ty.ty()),
            _ => None,
        });

        if let Some(ty) = result_type {
            builder
                .set_identity_type(result_storage, ty)
                .expect("checked result storage retains its declared type");
        }

        builder
            .bind(StorageBindingTarget::Result, StorageBinding::Identity(result_storage))
            .unwrap_or_else(|error| {
                panic!("The storage-plan builder rejected one exact relationship. in new: {error:?}")
            });

        Planner {
            request,
            declared_types,
            types: expressions.types(),
            literals: expressions.literals(),
            patterns,
            selections: expressions.selections(),
            iterations: expressions
                .selections()
                .entries()
                .iter()
                .filter_map(|entry| match entry.selection() {
                    SemanticSelection::Iteration(selection) => Some((selection.expression(), selection)),
                    SemanticSelection::Reference(_)
                    | SemanticSelection::CallableReference(_)
                    | SemanticSelection::StaticReference(_)
                    | SemanticSelection::Call(_)
                    | SemanticSelection::Operation(_)
                    | SemanticSelection::ScopedUse(_)
                    | SemanticSelection::Propagation(_) => None,
                })
                .collect(),
            builder: Some(builder),
            diagnostics: bray_diagnostics::DiagnosticBag::new(),
            expression_accesses: BTreeMap::new(),
            transfer_targets: transfer_targets(request.unit()),
            borrowed_values: BTreeMap::new(),
            planned_blocks: BTreeSet::new(),
            planned_patterns: BTreeSet::new(),
            alternative_pattern_bindings: BTreeMap::new(),
            result_storage,
            receiver_entry: callable_entry.receiver,
            parameter_type_templates: callable_entry.parameter_types,
        }
    }

    fn plan(&mut self) -> Result<StoragePlan, PlanError<C::UpstreamError>> {
        self.install_entry_storage()?;

        match self.request.root() {
            CheckerUnitRoot::CallableBody(id) => {
                let body = self.request.view().callable_body(id).unwrap_or_else(|| missing_node(id));

                let block = match body.kind() {
                    BoundCallableBodyKind::Block(block) => Some(block),
                    BoundCallableBodyKind::Error(error) => error.body(),
                };

                if let Some(block) = block {
                    self.plan_block(block)?;
                }
            }
            CheckerUnitRoot::Expression(expression) => {
                let purpose = if self.request.unit().key().kind() == bray_bound_tree::BoundUnitKind::RuntimeDefault {
                    StorageAccessPurpose::ValueTransfer
                } else {
                    StorageAccessPurpose::Read
                };

                self.plan_expression(expression, Some(purpose))?;
            }
            CheckerUnitRoot::ExpressionSequence(block) => self.plan_block(block)?,
        }

        self.install_recovered_local_storage()?;

        let Some(builder) = self.builder.take() else {
            panic!("Storage-planning inputs or constructed records violate the requested unit contract. in plan");
        };

        let plan = self.resolve_reference_routes(builder.finish())?;

        let (copyable, diagnostics) = super::copyability::storage_copyable_types(self.request, &plan)?;

        self.diagnostics.add_range(diagnostics);

        Ok(plan.with_copyable_types(copyable))
    }

    fn resolve_reference_routes(&self, plan: StoragePlan) -> Result<StoragePlan, PlanError<C::UpstreamError>> {
        let mut routes = Vec::new();

        for (access, reached) in plan.access_entries() {
            let Some(path) = plan.logical_path(access) else {
                continue;
            };

            let route = if let Some(ty) = plan.identity_type(path.root) {
                super::reference_path(self.request, ty, path.projections.clone(), Some(reached.reached_type()))?
            } else {
                // A direct result slot has an identity before its value type is installed.
                (path.projections.is_empty() && matches!(reached.root(), StorageAccessRoot::Storage(_))).then(|| {
                    (
                        reached.reached_type(),
                        bray_bound_tree::StorageReferencePath::new(path.projections.clone(), std::sync::Arc::from([])),
                    )
                })
            };

            if let Some(route) = route {
                routes.push((access, route));
            }
        }

        Ok(plan.with_reference_routes(routes))
    }

    fn install_entry_storage(&mut self) -> Result<(), PlanError<C::UpstreamError>> {
        match self.request.semantic_context() {
            SemanticUnitContext::AnonymousCallable(context) => {
                for parameter in context.parameters() {
                    let target = StorageBindingTarget::AnonymousParameter(*parameter);

                    let reference = BoundReferenceTarget::Local(bray_symbols::AnyLocalSymbolId::from(*parameter));

                    self.bind_entry(
                        target,
                        StorageIdentity::AnonymousParameter(*parameter),
                        self.entry_storage(reference)?,
                    )?;
                }
            }
            SemanticUnitContext::CallableBody(context)
            | SemanticUnitContext::RuntimeDefault(context)
            | SemanticUnitContext::ConstantTemplate(context)
            | SemanticUnitContext::EmbeddedConstant(context)
            | SemanticUnitContext::PredicateDefinition(context)
            | SemanticUnitContext::Constraint(context)
            | SemanticUnitContext::TargetGate(context) => {
                self.install_declared_inputs(context.declaration())?;
            }
            SemanticUnitContext::ContractClause(context) => {
                if self.request.unit().key().has_local_inputs() {
                    let parameters = self
                        .request
                        .unit()
                        .local_symbols()
                        .bindings()
                        .iter()
                        .filter(|binding| binding.key().ordinal().is_some())
                        .map(|binding| binding.id())
                        .collect::<Vec<_>>();

                    for parameter in parameters {
                        let reference = BoundReferenceTarget::Local(parameter.into());

                        self.bind_entry(
                            StorageBindingTarget::Local(parameter),
                            StorageIdentity::ContractParameter(parameter),
                            self.entry_storage(reference)?,
                        )?;
                    }
                } else {
                    self.install_declared_inputs(context.declaration().declaration())?;
                }
            }
        }

        let results = self
            .request
            .unit()
            .local_symbols()
            .postcondition_results()
            .iter()
            .map(|result| result.id())
            .collect::<Vec<_>>();

        for result in results {
            let storage = self
                .builder_mut()
                .push_identity(StorageIdentity::PostconditionResult(result))
                .unwrap_or_else(|error| {
                    panic!(
                        "The storage-plan builder rejected one exact relationship. in install_entry_storage: {error:?}"
                    )
                });

            self.builder_mut()
                .bind(
                    StorageBindingTarget::PostconditionResult(result),
                    StorageBinding::Identity(storage),
                )
                .unwrap_or_else(|error| {
                    panic!(
                        "The storage-plan builder rejected one exact relationship. in install_entry_storage: {error:?}"
                    )
                });
        }

        Ok(())
    }

    fn install_declared_inputs(&mut self, mut symbol: AnySymbolId) -> Result<(), PlanError<C::UpstreamError>> {
        loop {
            if let Some(callable) = CallableSymbolId::try_from_any(symbol) {
                let Some((parameters, receiver)) = self.request.symbols().callable_parameters_and_receiver(callable)
                else {
                    panic!(
                        "Storage-planning inputs or constructed records violate the requested unit contract. in install_declared_inputs"
                    );
                };

                let parameters = parameters.to_vec();

                for parameter in parameters {
                    let entry = if let Some(entry) =
                        self.entry_storage(BoundReferenceTarget::Surface(parameter.into()))?
                    {
                        Some(entry)
                    } else {
                        let template = self
                            .parameter_type_templates
                            .get(&parameter).unwrap_or_else(|| panic!("install_declared_inputs requires entry parameter type, symbol: {symbol:?}, parameter: {parameter:?}"));

                        self.entry_storage_from_template(template)?
                    };

                    let target = StorageBindingTarget::Parameter(parameter);

                    self.bind_entry(target, StorageIdentity::Parameter(parameter), entry)?;
                }

                if let Some(receiver) = receiver {
                    let borrow = self
                        .receiver_entry
                        .filter(|(parameter, _)| parameter == &receiver)
                        .map(|(_, borrow)| borrow)
                        .unwrap_or_else(|| {
                            panic!("install_declared_inputs requires entry receiver borrow, symbol: {symbol:?}")
                        });

                    let entry = match borrow {
                        Some((kind, fallback_target)) => {
                            let target = self
                                .entry_storage(BoundReferenceTarget::Surface(receiver.into()))?
                                .map(|entry| match entry.borrow {
                                    Some((_, target)) => target,
                                    None => entry.ty,
                                })
                                .unwrap_or(fallback_target);

                            let ty = self
                                .request
                                .semantic_values()
                                .intern_type(TypeData::Borrow { kind, target }).unwrap_or_else(|error| panic!("install_declared_inputs must satisfy its checked construction contract: {error:?}"));

                            Some(EntryStorage { ty, borrow: Some((kind, target)) })
                        }
                        None => self.entry_storage(BoundReferenceTarget::Surface(receiver.into()))?,
                    };

                    self.bind_entry(
                        StorageBindingTarget::Receiver(receiver),
                        StorageIdentity::Receiver(receiver),
                        entry,
                    )?;
                }

                return Ok(());
            }

            if let Some(predicate) = PredicateDefinitionSymbolId::try_from_any(symbol) {
                let Some(parameters) = self.request.symbols().predicate_definition_parameters(predicate) else {
                    panic!(
                        "Storage-planning inputs or constructed records violate the requested unit contract. in install_declared_inputs"
                    );
                };

                let parameters = parameters.to_vec();

                for parameter in parameters {
                    let target = StorageBindingTarget::PredicateParameter(parameter);

                    self.bind_entry(
                        target,
                        StorageIdentity::PredicateParameter(parameter),
                        self.entry_storage(BoundReferenceTarget::Surface(parameter.into()))?,
                    )?;
                }

                return Ok(());
            }

            let Some(owner) = self.request.symbols().containing_symbol(symbol) else {
                return Ok(());
            };

            symbol = owner;
        }
    }

    pub(super) fn bind_identity(
        &mut self,
        target: StorageBindingTarget,
        identity: StorageIdentity,
        ty: Option<TypeId>,
    ) -> Result<Option<bray_bound_tree::StorageIdentityId>, PlanError<C::UpstreamError>> {
        if self.builder().binding(target).is_some() {
            return Ok(None);
        }

        let storage = self.builder_mut().push_identity(identity).unwrap_or_else(|error| {
            panic!("The storage-plan builder rejected one exact relationship. in bind_identity: {error:?}")
        });

        if let Some(ty) = ty {
            self.builder_mut().set_identity_type(storage, ty).unwrap_or_else(|error| {
                panic!("The storage-plan builder rejected one exact relationship. in bind_identity: {error:?}")
            });
        }

        self.builder_mut()
            .bind(target, StorageBinding::Identity(storage))
            .unwrap_or_else(|error| {
                panic!("The storage-plan builder rejected one exact relationship. in bind_identity: {error:?}")
            });

        Ok(Some(storage))
    }

    /// Whether this unit is a postcondition that names what an input held when the body started.
    fn names_entry(&self, input: EntryInput) -> bool {
        matches!(self.request.semantic_context(), SemanticUnitContext::ContractClause(_))
            && self.request.unit().tree().expressions().any(|(_, expression)| {
                matches!(expression, BoundExpression::Name(name) if name.target() == BoundReferenceTarget::Entry(input))
            })
    }

    fn bind_entry(
        &mut self,
        target: StorageBindingTarget,
        identity: StorageIdentity,
        entry: Option<EntryStorage>,
    ) -> Result<(), PlanError<C::UpstreamError>> {
        if self.builder().binding(target).is_some() {
            return Ok(());
        }

        if let Some(input) = target.reference_target().and_then(EntryInput::try_new)
            && self.names_entry(input)
        {
            self.bind_entry(StorageBindingTarget::Entry(input), StorageIdentity::Entry(input), entry)?;
        }

        // A function's parameter is a binding of its own, like a local, and a borrow is a value that it holds. So the
        // name stands for the binding, and assigning it replaces the borrow.
        let entry = match target {
            StorageBindingTarget::Parameter(_) | StorageBindingTarget::AnonymousParameter(_)
                if !identity.borrows_input_storage(self.request.unit().key().kind()) =>
            {
                entry.map(|entry| EntryStorage { borrow: None, ..entry })
            }
            _ => entry,
        };

        let storage = self.builder_mut().push_identity(identity).unwrap_or_else(|error| {
            panic!("The storage-plan builder rejected one exact relationship. in bind_entry: {error:?}")
        });

        if let Some(entry) = entry {
            self.builder_mut().set_identity_type(storage, entry.ty).unwrap_or_else(|error| {
                panic!("The storage-plan builder rejected one exact relationship. in bind_entry: {error:?}")
            });
        }

        let source = bray_bound_tree::BoundSourceAnchor::new(
            self.request.unit().key().source().syntax(),
            self.request.unit().key().source().source_version(),
        );

        let root_access = if let Some(entry) = entry {
            let reached_type = entry.borrow.map(|(_, reached_type)| reached_type).unwrap_or(entry.ty);

            let access = StorageAccess::new(StorageAccessRoot::Storage(storage), [], reached_type, source, false);

            Some(self.builder_mut().push_access(access).unwrap_or_else(|error| {
                panic!("The storage-plan builder rejected one exact relationship. in bind_entry: {error:?}")
            }))
        } else {
            None
        };

        let Some((kind, reached_type)) = entry.and_then(|entry| entry.borrow) else {
            self.builder_mut()
                .bind(target, StorageBinding::Identity(storage))
                .unwrap_or_else(|error| {
                    panic!("The storage-plan builder rejected one exact relationship. in bind_entry: {error:?}")
                });

            return Ok(());
        };

        let borrowed = root_access.unwrap_or_else(|| {
            panic!("bind_entry requires borrowed entry root access, target: {target:?}, storage: {storage:?}")
        });

        let capability =
            PlannedBorrowCapability::new(BorrowCapabilityOrigin::Entry(target), kind, borrowed, None, source, false);

        let capability = self.builder_mut().push_borrow_capability(capability).unwrap_or_else(|error| {
            panic!("The storage-plan builder rejected one exact relationship. in bind_entry: {error:?}")
        });

        let access = StorageAccess::new(StorageAccessRoot::Borrow(capability), [], reached_type, source, false);

        let access = self.builder_mut().push_access(access).unwrap_or_else(|error| {
            panic!("The storage-plan builder rejected one exact relationship. in bind_entry: {error:?}")
        });

        self.builder_mut()
            .bind(target, StorageBinding::Access(access))
            .unwrap_or_else(|error| panic!("bind_entry must satisfy its checked construction contract: {error:?}"));

        Ok(())
    }

    fn entry_storage(&self, target: BoundReferenceTarget) -> Result<Option<EntryStorage>, PlanError<C::UpstreamError>> {
        let Some(template) = self
            .declared_types
            .evidence()
            .iter()
            .find(|evidence| evidence.term() == DeclaredValueTypeTerm::Value(target))
            .map(|evidence| evidence.template())
        else {
            return Ok(None);
        };

        self.entry_storage_from_template(template)
    }

    fn entry_storage_from_template(
        &self,
        template: &TypeExpressionTemplate,
    ) -> Result<Option<EntryStorage>, PlanError<C::UpstreamError>> {
        // The expression check resolves the same declared types and reports their diagnostics.
        let ty = match resolve_type_template(self.request, template, &mut bray_diagnostics::DiagnosticBag::new())? {
            TemplateResolution::Resolved(ty) => ty,
            TemplateResolution::Unsupported => return Ok(None),
        };

        let data = self.request.semantic_values().type_data(ty);

        let borrow = match data {
            TypeData::Borrow { kind, target } => Some((*kind, *target)),
            _ => None,
        };

        Ok(Some(EntryStorage { ty, borrow }))
    }

    fn install_recovered_local_storage(&mut self) -> Result<(), PlanError<C::UpstreamError>> {
        let root = self.request.unit().root().into();

        let bindings = self
            .patterns
            .binding_types()
            .iter()
            .map(|binding| binding.binding())
            .collect::<Vec<_>>();

        for binding in bindings {
            let target = StorageBindingTarget::Local(binding);

            if self.builder().binding(target).is_none() {
                let _ = self.bind_identity(target, StorageIdentity::LocalOwned(root), None)?;
            }
        }

        Ok(())
    }

    pub(super) fn plan_block(&mut self, id: BoundBlockId) -> Result<(), PlanError<C::UpstreamError>> {
        self.check_cancellation()?;

        if !self.planned_blocks.insert(id) {
            return Ok(());
        }

        // The immutable block is cloned so recursive planning can mutably advance task-local
        // state.
        let block = self.request.view().block(id).unwrap_or_else(|| missing_node(id)).clone();

        for item in block.items() {
            match item {
                BoundBlockItem::LocalBinding(binding) => {
                    let subject = self.plan_expression(binding.initializer(), None)?;

                    self.record_purpose(binding.initializer(), Some(StorageAccessPurpose::Projection), subject)?;

                    self.plan_pattern(binding.pattern(), binding.initializer(), subject)?;
                }
                BoundBlockItem::LocalConstant(_) => {}
                BoundBlockItem::Expression(expression) => {
                    self.plan_expression(*expression, Some(StorageAccessPurpose::Read))?;
                }
            }
        }

        Ok(())
    }

    pub(super) fn expression_type(&self, expression: BoundExpressionId) -> ExpressionTypeResult {
        self.types
            .expression(expression)
            .unwrap_or_else(|| panic!("storage planning requires a checked expression type for {expression:?}"))
    }

    pub(super) fn builder(&self) -> &StoragePlanBuilder {
        self.builder
            .as_ref()
            .expect("storage-plan builder must remain present until the plan is finished")
    }

    pub(super) fn builder_mut(&mut self) -> &mut StoragePlanBuilder {
        self.builder
            .as_mut()
            .expect("storage-plan builder must remain present until the plan is finished")
    }

    pub(super) fn check_cancellation(&self) -> Result<(), PlanError<C::UpstreamError>> {
        if self.request.is_cancelled() {
            Err(PlanError::Cancelled)
        } else {
            Ok(())
        }
    }
}

fn declared_callable_entry<C>(
    request: CheckerUnitView<'_, C>,
) -> Result<DeclaredCallableEntry, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + CheckerSemanticQueryProvider<CallableSignatureQuery> + ?Sized,
{
    let Some(callable) = request
        .containing_callable()
        .filter(|_| request.unit().key().callable_type_header().is_none())
    else {
        return Ok(DeclaredCallableEntry { parameter_types: BTreeMap::new(), receiver: None });
    };

    let signature = request.resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(callable))?;

    let parameter_types = signature
        .value()
        .parameter_type_templates(request.semantic_values())
        .unwrap_or_else(|error| panic!("checked callable signature must match its storage plan: {error:?}"));

    if signature.value().parameters().len() != parameter_types.len() {
        panic!(
            "Storage-planning inputs or constructed records violate the requested unit contract. in declared_callable_entry"
        );
    }

    let parameter_types = signature.value().parameters().iter().copied().zip(parameter_types).collect();

    let receiver = signature.value().receiver().map(|receiver| {
        let borrow = match receiver.mode() {
            ReceiverMode::Shared => Some((BorrowKind::Shared, receiver.ty())),
            ReceiverMode::Mutable => Some((BorrowKind::Mutable, receiver.ty())),
            ReceiverMode::Consuming | ReceiverMode::ConsumingMutable => None,
        };

        (receiver.parameter(), borrow)
    });

    Ok(DeclaredCallableEntry { parameter_types, receiver })
}

pub(super) fn missing_node(id: impl Into<bray_bound_tree::AnyBoundNodeId>) -> ! {
    panic!(
        "storage node {:?} must belong to the committed tree and checked inputs",
        id.into()
    );
}

pub(super) const fn iteration_purpose(mode: bray_bound_tree::IterationSourceMode) -> StorageAccessPurpose {
    match mode {
        bray_bound_tree::IterationSourceMode::Shared => StorageAccessPurpose::Borrow(BorrowKind::Shared),
        bray_bound_tree::IterationSourceMode::Mutable => StorageAccessPurpose::Borrow(BorrowKind::Mutable),
        // Consuming iteration passes the source value like a by-value argument, so a borrow source stays a copy.
        bray_bound_tree::IterationSourceMode::Move => StorageAccessPurpose::ValueTransfer,
    }
}

/// The expression that owns each source position, for transfers that name their target by position.
fn transfer_targets(unit: &bray_bound_tree::BoundUnit) -> BTreeMap<bray_declarations::SyntaxAnchor, BoundExpressionId> {
    let mut targets = BTreeMap::new();

    for (id, expression) in unit.tree().expressions() {
        targets.insert(expression.origin().source_anchor().syntax(), id);

        for block in expression.child_blocks() {
            if let Some(block) = unit.tree().block(block) {
                targets.insert(block.origin().source_anchor().syntax(), id);
            }
        }
    }

    targets
}
