use std::collections::{BTreeMap, BTreeSet};

use super::super::flow::ExecutionFlowDomain;
use super::super::state::ExecutionState;
use crate::analysis::id::AnalysisBlockId;
use crate::{CheckerRequestContext, CheckerUnitView, ExecutionCondition};
use bray_bound_tree::{AnyBoundNodeId, BoundExpressionId, CheckedExpressionSemantics, MemoryOperationStatus};
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticExpressionCategory, DiagnosticKind, DiagnosticLabel,
    DiagnosticLabelKind, DiagnosticNote, DiagnosticNoteKind, SeverityKind,
};

/// Requirements checked on reached operands before the invocation changes storage.
pub(in crate::analysis) struct CallAdmissionChecks {
    pub(in crate::analysis) requirements: Result<(), crate::UnprovenExecutionCondition>,
    execution_requirements: Result<(), crate::UnprovenExecutionCondition>,
    value_requirements: Result<(), crate::UnprovenExecutionCondition>,
    checks_assertions: bool,
}

impl CallAdmissionChecks {
    /// Whether the invocation needs no runtime check, because it has no asserted requirement
    /// and the caller establishes each ordinary one.
    pub(in crate::analysis) const fn needs_no_runtime_check(&self) -> bool {
        !self.checks_assertions && self.value_requirements.is_ok()
    }
}

type Failures<Key, Cause> = BTreeMap<Key, (Option<AnalysisBlockId>, Cause)>;

fn record_failure<Key: Ord, Cause>(
    failures: &mut Failures<Key, Cause>,
    block: Option<AnalysisBlockId>,
    key: Key,
    cause: impl FnOnce() -> Cause,
) {
    use std::collections::btree_map::Entry;

    match failures.entry(key) {
        Entry::Vacant(entry) => {
            entry.insert((block, cause()));
        }
        Entry::Occupied(mut entry) if block < entry.get().0 => {
            entry.insert((block, cause()));
        }
        Entry::Occupied(_) => {}
    }
}

fn merge_failures<Key: Ord, Cause>(failures: &mut Failures<Key, Cause>, incoming: Failures<Key, Cause>) {
    for (key, (block, cause)) in incoming {
        record_failure(failures, block, key, || cause);
    }
}

#[derive(Default)]
pub(in crate::analysis) struct TrustedChecks {
    pub(in crate::analysis) block: Option<AnalysisBlockId>,
    failed: Failures<bray_bound_tree::BoundExecutionSite, crate::UnprovenExecutionCondition>,
    failed_execution: Failures<bray_bound_tree::BoundExecutionSite, crate::UnprovenExecutionCondition>,
    failed_value: Failures<bray_bound_tree::BoundExecutionSite, crate::UnprovenExecutionCondition>,
    transfers: Failures<BoundExpressionId, super::transfers::WitnessTransferFailure>,
    transferred: BTreeSet<BoundExpressionId>,
    pending_transfers: Vec<(
        bray_bound_tree::BoundExecutionSite,
        Option<ExecutionCondition>,
        super::transfers::WitnessTransferFailure,
    )>,
    cleanup_failures: Failures<
        (AnyBoundNodeId, bray_symbols::CallableInstanceData),
        (DiagnosticKind, crate::UnprovenExecutionCondition),
    >,
    pub(super) guarantees: Vec<(ExecutionCondition, bray_source::SourceSpan)>,
    guarantee_failures: Vec<Option<crate::UnprovenExecutionCondition>>,
    pub(super) owned_entry_conditions: BTreeSet<(ExecutionCondition, bool)>,
}

impl TrustedChecks {
    pub(in crate::analysis) fn merge_block_failures(&mut self, incoming: Self) {
        merge_failures(&mut self.failed, incoming.failed);
        merge_failures(&mut self.failed_execution, incoming.failed_execution);
        merge_failures(&mut self.failed_value, incoming.failed_value);
        merge_failures(&mut self.transfers, incoming.transfers);
        merge_failures(&mut self.cleanup_failures, incoming.cleanup_failures);
    }

    pub(in crate::analysis) fn new<C: CheckerRequestContext + ?Sized>(
        domain: &ExecutionFlowDomain<'_, '_, C>,
        boundary: Option<&ExecutionState>,
    ) -> Self {
        let guarantees = boundary
            .into_iter()
            .flat_map(|boundary| {
                domain
                    .request
                    .trusted_contracts()
                    .into_iter()
                    .flat_map(crate::TrustedContractInputs::proof_guarantees)
                    .map(|(condition, span)| {
                        let condition = condition.capture_entry(
                            &|input| boundary.current.entry_value(input).unwrap_or_else(ExecutionCondition::unknown),
                            &boundary.trusted_assumptions,
                            &boundary.assumptions,
                        );

                        (condition, *span)
                    })
            })
            .collect::<Vec<_>>();

        Self {
            owned_entry_conditions: boundary.into_iter().flat_map(|state| state.assumptions.iter()).filter(|(condition, _)| matches!(condition.kind(), crate::ExecutionConditionKind::Input(name) if name.is_callable_input())).cloned().collect(),
            guarantee_failures: vec![None; guarantees.len()],
            guarantees,
            ..Self::default()
        }
    }

    pub(in crate::analysis) fn before_operation<C: CheckerRequestContext + ?Sized>(
        &mut self,
        domain: &ExecutionFlowDomain<'_, '_, C>,
        state: &ExecutionState,
        operation: crate::analysis::model::AnalysisOperationKind,
        current_access: &impl Fn(bray_bound_tree::StorageAccessPlan) -> Option<bray_bound_tree::StoragePath>,
    ) {
        self.transferred = super::transfers::check_witness_transfers(
            domain.request,
            domain.storage,
            domain,
            state,
            operation
                .storage_plans(domain.storage)
                .filter(|plan| !domain.storage.access_is_produced_at(plan.access(), operation.occurrence())),
            current_access,
            |expression, failure| record_failure(&mut self.transfers, self.block, expression, || failure),
        );
    }

    pub(in crate::analysis) fn capture_returned_witness_transfers<C: CheckerRequestContext + ?Sized>(
        &mut self,
        domain: &ExecutionFlowDomain<'_, '_, C>,
        state: &ExecutionState,
        operation: crate::analysis::model::AnalysisOperationKind,
    ) {
        self.pending_transfers.clear();

        super::transfers::collect_returned_witness_transfers(domain, state, operation, &mut self.pending_transfers);
    }

    pub(in crate::analysis) fn cleanup(
        &mut self,
        node: AnyBoundNodeId,
        lifecycle: &super::super::Lifecycle,
        proof: &Result<(), crate::UnprovenExecutionCondition>,
    ) {
        let Err(failure) = proof else {
            return;
        };

        let kind = if lifecycle.contract.value_requirements.contains(failure.required()) {
            DiagnosticKind::CheckingRequirementNotProven
        } else if !lifecycle.contract.requirements.is_empty() {
            DiagnosticKind::CheckingTrustedObligationNotProven
        } else {
            return;
        };

        record_failure(&mut self.cleanup_failures, self.block, (node, lifecycle.call.callable), || {
            (kind, failure.clone())
        });
    }

    pub(in crate::analysis) fn after_operation<C: CheckerRequestContext + ?Sized>(
        &mut self,
        domain: &ExecutionFlowDomain<'_, '_, C>,
        state: &ExecutionState,
        operation: crate::analysis::model::AnalysisOperationKind,
        admission: Option<&CallAdmissionChecks>,
        current_access: &impl Fn(bray_bound_tree::StorageAccessPlan) -> Option<bray_bound_tree::StoragePath>,
    ) {
        let produced_transfers = super::transfers::check_witness_transfers(
            domain.request,
            domain.storage,
            domain,
            state,
            operation
                .storage_plans(domain.storage)
                .filter(|plan| domain.storage.access_is_produced_at(plan.access(), operation.occurrence())),
            current_access,
            |expression, failure| record_failure(&mut self.transfers, self.block, expression, || failure),
        );

        let mut transferred = std::mem::take(&mut self.transferred);

        transferred.extend(produced_transfers);

        // Completion facts can prove that a potential extraction never occurred.
        let proof = state.ordinary_proof();

        for (invocation, condition, failure) in self.pending_transfers.drain(..) {
            let active = condition.is_none_or(|condition| {
                let condition = condition.substitute(
                    &|name| ExecutionCondition::new(crate::ExecutionConditionKind::Input(name.clone())),
                    &domain.invocation_value(state, invocation),
                );

                proof.decide(&condition) != Some(false)
            });

            let expression = invocation
                .expression()
                .expect("pending ownership transfer has its source expression");

            if active && !transferred.contains(&expression) {
                record_failure(&mut self.transfers, self.block, expression, || failure);
            }
        }

        let Some(expression) = operation.occurrence().expression() else {
            return;
        };

        if let Some(bray_bound_tree::BoundExpression::Structured(bound)) = domain.request.view().expression(expression)
            && bound.kind() == bray_bound_tree::BoundStructuredExpressionKind::RepeatedArray
            && let [value] = bound.runtime_operands()
            && state.owns_witness(&domain.value(state, *value))
        {
            let ty = domain
                .semantics
                .types()
                .expression(expression)
                .expect("checked repetition retains its type")
                .ty();

            let no_copies = crate::constant::known_array_length(domain.request.semantic_values(), ty)
                .is_some_and(|count| count == 0);

            if !no_copies {
                record_failure(&mut self.transfers, self.block, expression, || {
                    super::transfers::copied_witness(state, domain.value(state, *value))
                });
            }
        }

        let invocation = operation.occurrence();

        if let Some(Err(failure)) = admission.map(|admission| &admission.execution_requirements) {
            record_failure(&mut self.failed_execution, self.block, invocation, || failure.clone());
        }

        if let Some(Err(failure)) = admission.map(|admission| &admission.value_requirements) {
            record_failure(&mut self.failed_value, self.block, invocation, || failure.clone());
        }

        if let Some(Err(failure)) = admission.map(|admission| &admission.requirements) {
            // Acknowledgement is local to execution. Certification still checks
            // that the enclosing callable establishes or exposes the obligation.

            record_failure(&mut self.failed, self.block, invocation, || failure.clone());
        }
    }

    pub(in crate::analysis) fn exit<C: CheckerRequestContext + ?Sized>(
        &mut self,
        domain: &ExecutionFlowDomain<'_, '_, C>,
        state: &ExecutionState,
        result: &ExecutionCondition,
        writes: super::captured::ExitWrites<'_>,
    ) -> Option<super::owned::NormalReturn> {
        super::super::postcondition::check_postconditions(
            domain,
            state,
            &self.guarantees,
            &mut self.guarantee_failures,
        );

        self.normal_return(domain, state, result, writes)
    }

    pub(in crate::analysis) fn failure_outcome<C: CheckerRequestContext + ?Sized>(
        &self,
        domain: &ExecutionFlowDomain<'_, '_, C>,
        state: &ExecutionState,
        kind: bray_symbols::DependencyFailureKind,
        writes: super::captured::ExitWrites<'_>,
    ) -> bray_symbols::CapturedFailureOutcome {
        let result = ExecutionCondition::unknown();
        let return_substitution = super::super::flow::return_substitution(&result);

        let guards = super::captured::exit_guards(
            domain,
            state,
            &result,
            &self.owned_entry_conditions,
            &return_substitution,
            writes,
        );

        bray_symbols::CapturedFailureOutcome {
            kind: Some(kind),
            guard: domain
                .request
                .semantic_values()
                .intern_conjunction(guards.guards.iter().copied()),
            effects: None,
            cell_changes: None,
            writes: super::captured::captured_bindings(domain, state, None, writes, &guards)
                .into_iter()
                .collect(),
            references: Default::default(),
            stored_values: Default::default(),
            report: None,
        }
    }

    pub(in crate::analysis) fn finish<C: CheckerRequestContext + ?Sized>(
        self,
        domain: &ExecutionFlowDomain<'_, '_, C>,
        memory_decisions: &BTreeMap<BoundExpressionId, MemoryOperationStatus>,
    ) -> crate::CheckerQueryResult<DiagnosticBag, C::UpstreamError> {
        let mut diagnostics = DiagnosticBag::new();

        for ((_, span), failed) in self.guarantees.into_iter().zip(self.guarantee_failures) {
            let Some(failed) = failed else {
                continue;
            };

            diagnostics.add(super::diagnostic::with_obligation(
                domain,
                bray_diagnostics::DiagnosticContractObligationKind::Postcondition,
                &failed,
                Diagnostic::new(
                    bray_diagnostics::DiagnosticId::new(span.start().bytes()),
                    DiagnosticKind::CheckingTrustedObligationNotProven,
                    SeverityKind::Error,
                )
                .with_primary_span(span)
                .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::UnestablishedCondition, span))
                .with_note(DiagnosticNote::new(DiagnosticNoteKind::TrustedObligationEvidenceRequired)),
            )?);
        }

        for ((node, callable), (_, (kind, failure))) in self.cleanup_failures {
            diagnostics.add(super::diagnostic::failed_obligation(
                domain,
                node,
                kind,
                bray_diagnostics::DiagnosticContractObligationKind::CleanupRequirement,
                &failure,
                Some(callable),
            )?);
        }

        for (expression, (_, failure)) in self.transfers {
            diagnostics.add(
                contract_diagnostic(
                    domain.request,
                    domain.semantics,
                    expression.into(),
                    DiagnosticKind::CheckingTrustedWitnessTransferNotProven,
                )?
                .with_arg(DiagnosticArg::witness_transfer(
                    super::super::diagnostic::witness_transfer(
                        domain,
                        failure.kind,
                        &failure.carrier,
                        &failure.guarantee,
                    )?,
                )),
            );
        }

        for (invocation, (_, failure)) in self.failed_execution {
            diagnostics.add(super::diagnostic::failed_obligation(
                domain,
                invocation.node(),
                DiagnosticKind::CheckingExecutionRequirementNotProven,
                bray_diagnostics::DiagnosticContractObligationKind::ExecutionRequirement,
                &failure,
                domain.semantics.selections().invoked_callable(invocation),
            )?);
        }

        for (invocation, (_, failure)) in self.failed_value {
            diagnostics.add(super::diagnostic::failed_obligation(
                domain,
                invocation.node(),
                DiagnosticKind::CheckingRequirementNotProven,
                requirement_obligation(invocation),
                &failure,
                domain.semantics.selections().invoked_callable(invocation),
            )?);
        }

        for (invocation, (_, failure)) in self.failed {
            if let bray_bound_tree::BoundExecutionSite::Node(AnyBoundNodeId::Expression(expression)) = invocation
                && memory_decisions.get(&expression) == Some(&MemoryOperationStatus::UninitializedRawStorage)
                && domain.initialization_requirement(["InitializedAs", "InitializedRangeAs"])(failure.actual())
            {
                // The physical initialization diagnostic carries this failure and its origin.
                continue;
            }

            diagnostics.add(super::diagnostic::failed_obligation(
                domain,
                invocation.node(),
                DiagnosticKind::CheckingTrustedObligationNotProven,
                requirement_obligation(invocation),
                &failure,
                domain.semantics.selections().invoked_callable(invocation),
            )?);
        }

        Ok(diagnostics)
    }
}

impl<C: CheckerRequestContext + ?Sized> ExecutionFlowDomain<'_, '_, C> {
    pub(in crate::analysis) fn admits_normal_effect_bound(
        &self,
        invocation: bray_bound_tree::BoundExecutionSite,
        entry: &crate::ExecutionCallEvidence,
    ) -> bool {
        let contract = self
            .request
            .trusted_contracts()
            .and_then(|contracts| contracts.calls.get(&invocation));

        contract.is_none_or(|contract| {
            entry
                .prove_requirements_with_cache(
                    &self.proofs,
                    contract.preconditions.iter().map(|(condition, _)| condition),
                )
                .is_ok()
                && (entry.trusted_boundary || self.prove_trusted_requirements(entry, &contract.requirements).is_ok())
        })
    }

    /// Assumes the ordinary requirements of `invocation` at its entry. The caller must establish
    /// them, which the check of its trusted contracts proves.
    pub(in crate::analysis::guarantee) fn assume_value_requirements(
        &self,
        state: &mut ExecutionState,
        invocation: bray_bound_tree::BoundExecutionSite,
    ) {
        let Some(contract) = self
            .request
            .trusted_contracts()
            .and_then(|contracts| contracts.calls.get(&invocation))
            .filter(|contract| !contract.value_requirements.is_empty())
        else {
            return;
        };

        let Some(evidence) = state.admitted_call_mut(invocation) else {
            return;
        };

        let conditions = contract
            .value_requirements
            .iter()
            .map(|condition| evidence.bind_condition(condition, &ExecutionCondition::unknown()))
            .collect::<Vec<_>>();

        for condition in &conditions {
            condition.clone().assume(true, &mut evidence.assumptions);
        }

        for condition in conditions {
            condition.assume(true, &mut state.assumptions);
        }
    }

    pub(in crate::analysis) fn capture_entry_check(
        &self,
        state: &mut ExecutionState,
        invocation: bray_bound_tree::BoundExecutionSite,
    ) -> Option<bool> {
        let contract = self.request.trusted_contracts()?.calls.get(&invocation)?;

        if !contract.checks_preconditions() {
            return None;
        }

        let evidence = state
            .entries
            .get(&invocation)
            .expect("runtime preconditions retain the captured input evidence");

        let conditions = contract
            .asserted_requirements
            .iter()
            .map(|condition| evidence.bind_condition(condition, &ExecutionCondition::unknown()))
            .collect();

        let guard = ExecutionCondition::operation(bray_bound_tree::BoundOperator::LogicalAnd, conditions);
        let proven = guard.prove_ordinary(&evidence.assumptions, Some(&self.proofs));

        state.entry_check = Some((invocation, proven.map_or(guard, ExecutionCondition::boolean)));

        Some(proven == Some(true))
    }

    pub(in crate::analysis::guarantee) fn refine_invocation_entry(
        &self,
        state: &mut ExecutionState,
        invocation: bray_bound_tree::BoundExecutionSite,
        admitted: bool,
    ) -> bool {
        let Some((site, condition)) = state.entry_check.take() else {
            // Some implicit CFG calls reserve an admission fork before evidence is available.
            return admitted
                || self
                    .request
                    .trusted_contracts()
                    .and_then(|contracts| contracts.calls.get(&invocation))
                    .is_none_or(crate::TrustedCallContract::checks_preconditions);
        };

        assert_eq!(site, invocation, "admission consumes its evaluated check");

        if !state.ordinary_proof().can_assume(&condition, admitted) {
            return false;
        }

        let evidence = state
            .admitted_call_mut(invocation)
            .expect("guarded admission retains its evidence");

        condition.clone().assume(admitted, &mut evidence.assumptions);
        condition.assume(admitted, &mut state.assumptions);

        true
    }

    pub(in crate::analysis) fn call_admission_checks(
        &self,
        state: &mut ExecutionState,
        invocation: bray_bound_tree::BoundExecutionSite,
        protected_initialized: bool,
    ) -> Option<CallAdmissionChecks> {
        let contract = self.request.trusted_contracts()?.calls.get(&invocation)?;

        if protected_initialized {
            state
                .admitted_call_mut(invocation)
                .expect("a checked protected read retains its admission")
                .memory_access = Some(crate::execution_guarantees::MemoryAccessProof::ProtectedCellInitialized);
        }

        let evidence = state.entries.get(&invocation)?;

        let execution_requirements =
            evidence.prove_requirements_with_cache(&self.proofs, &contract.execution_requirements);

        let value_requirements = evidence.prove_requirements_with_cache(&self.proofs, &contract.value_requirements);

        let requirements = self.prove_trusted_requirements(evidence, &contract.requirements);

        if !matches!(invocation, bray_bound_tree::BoundExecutionSite::Node(AnyBoundNodeId::Expression(expression))
            if self.memory.operation(expression).is_some())
        {
            return Some(CallAdmissionChecks {
                requirements,
                execution_requirements,
                value_requirements,
                checks_assertions: contract.checks_preconditions(),
            });
        }

        let empty_copy = self.empty_memory_copy(state, invocation);

        let protected =
            evidence.memory_access == Some(crate::execution_guarantees::MemoryAccessProof::ProtectedCellInitialized);

        let initialized = requirements.is_ok() || empty_copy || protected || {
            // Failure of another requirement must not erase established initialization.
            // Resolve these identities only on the failing path.
            let is_initialization = self.initialization_requirement(["InitializedAs", "InitializedRangeAs"]);

            // Conditions share their immutable operand trees with the call contract.
            let initialization = contract
                .requirements
                .iter()
                .filter(|condition| is_initialization(condition))
                .cloned()
                .collect::<Vec<_>>();

            !initialization.is_empty() && self.prove_trusted_requirements(evidence, &initialization).is_ok()
        };

        let memory_access = initialized.then_some(if empty_copy {
            crate::execution_guarantees::MemoryAccessProof::EmptyCopy
        } else if protected {
            crate::execution_guarantees::MemoryAccessProof::ProtectedCellInitialized
        } else {
            crate::execution_guarantees::MemoryAccessProof::Initialized
        });

        if evidence.memory_access != memory_access {
            state
                .admitted_call_mut(invocation)
                .expect("memory completion retains its checked admission")
                .memory_access = memory_access;
        }

        Some(CallAdmissionChecks {
            requirements,
            execution_requirements,
            value_requirements,
            checks_assertions: contract.checks_preconditions(),
        })
    }

    pub(super) fn initialization_requirement<const N: usize>(
        &self,
        predicates: [&str; N],
    ) -> impl Fn(&ExecutionCondition) -> bool {
        use crate::ExecutionConditionKind as Kind;

        let provider = self.request.context().available_compiler_known_symbols().provider();

        let predicates = predicates.map(|name| {
            let key = bray_compiler_known::CompilerKnownDeclarationKey::try_new(name)
                .expect("closed initialization predicate key must be valid");

            provider
                .declaration_symbol::<bray_symbols::PredicateSymbolId>(&key)
                .map(bray_symbols::PredicateDefinitionSymbolId::from)
        });

        move |condition| {
            let predicate = match condition.kind() {
                Kind::Trusted(value) => value.as_ref(),
                _ => condition,
            };

            matches!(predicate.kind(), Kind::Predicate(predicate, _, _) if predicates.contains(&Some(*predicate)))
        }
    }
}

/// The boundary that owns a requirement of the invocation at `site`.
fn requirement_obligation(
    site: bray_bound_tree::BoundExecutionSite,
) -> bray_diagnostics::DiagnosticContractObligationKind {
    if matches!(site, bray_bound_tree::BoundExecutionSite::ScopedExit(_)) {
        bray_diagnostics::DiagnosticContractObligationKind::CleanupRequirement
    } else {
        bray_diagnostics::DiagnosticContractObligationKind::CallRequirement
    }
}

pub(super) fn contract_diagnostic<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    expressions: &CheckedExpressionSemantics,
    node: AnyBoundNodeId,
    kind: DiagnosticKind,
) -> crate::CheckerQueryResult<Diagnostic, C::UpstreamError> {
    let origin = crate::diagnostic::bound_node_origin(request, node)
        .expect("trusted requirement failure retains its source origin");

    let anchor = origin.source_anchor().syntax();
    let span = bray_source::SourceSpan::new(anchor.source_id(), anchor.range());

    let category = if let AnyBoundNodeId::Expression(expression) = node {
        crate::diagnostic::expression_category(
            request
                .unit()
                .tree()
                .expression(expression)
                .expect("trusted call expression belongs to the checked unit"),
        )
    } else {
        DiagnosticExpressionCategory::ControlFlow
    };

    let (label, note, callable_label) = match kind {
        DiagnosticKind::CheckingExecutionRequirementNotProven => (
            DiagnosticLabelKind::ExecutionRequirementFailure,
            DiagnosticNoteKind::ExecutionRequirementEvidenceRequired,
            None,
        ),
        DiagnosticKind::CheckingTrustedWitnessTransferNotProven => (
            DiagnosticLabelKind::UnestablishedCondition,
            DiagnosticNoteKind::TrustedWitnessTransferRequired,
            Some(DiagnosticLabelKind::TrustedCallable),
        ),
        DiagnosticKind::CheckingRequirementNotProven => (
            DiagnosticLabelKind::UnestablishedCondition,
            if request
                .trusted_contracts()
                .is_some_and(crate::TrustedContractInputs::evaluated_at_compile_time)
            {
                DiagnosticNoteKind::CompileTimeRequirementEvidenceRequired
            } else {
                DiagnosticNoteKind::RequirementEvidenceRequired
            },
            Some(DiagnosticLabelKind::RequiringCallable),
        ),
        DiagnosticKind::CheckingTrustedObligationNotProven => (
            DiagnosticLabelKind::UnestablishedCondition,
            DiagnosticNoteKind::TrustedObligationEvidenceRequired,
            Some(DiagnosticLabelKind::TrustedCallable),
        ),
        _ => panic!("contract failure diagnostic has no contract proof kind: {kind:?}"),
    };

    let mut diagnostic = Diagnostic::new(
        bray_diagnostics::DiagnosticId::new(span.start().bytes()),
        kind,
        SeverityKind::Error,
    )
    .with_primary_span(span)
    .with_arg(DiagnosticArg::expression_category(category))
    .with_label(DiagnosticLabel::primary(label, span))
    .with_note(DiagnosticNote::new(note));

    if let Some(callable_label) = callable_label
        && let AnyBoundNodeId::Expression(expression) = node
        && let Some(bray_bound_tree::SemanticSelection::Call(call)) = expressions.selections().expression(expression)
        && let bray_bound_tree::BoundCallableTarget::Declaration(callable) = call.target()
        && let Some(name) = request.member_name(callable.definition().symbol())?
    {
        diagnostic = diagnostic.with_label(
            DiagnosticLabel::secondary(callable_label, span)
                .with_arg(DiagnosticArg::declaration_name(bray_diagnostics::DiagnosticName::of(&name))),
        );
    }

    Ok(diagnostic)
}
