use super::super::super::core::StorageFlowCollector;
use crate::CheckerRequestContext;
use crate::ExecutionCondition;
use crate::analysis::guarantee::{ExecutionState, ReturnedCarrier};
use crate::analysis::storage_flow::memory::{Origin, Place, ReferenceExit};
use crate::analysis::storage_flow::model::StorageFlowState;
use crate::storage::dependency_projections;
use bray_symbols::{ConstantBinaryOperation, ConstantTermData, ConstantUnaryOperation, DependencySubjectRoot};
use bray_symbols::{DependencyProjection, DependencySubject};
use std::collections::{BTreeMap, BTreeSet};

impl<C: CheckerRequestContext + ?Sized> StorageFlowCollector<'_, C> {
    pub(in crate::analysis::storage_flow::check::analysis) fn result_dependencies(
        &mut self,
        diagnostics: &mut bray_diagnostics::DiagnosticBag,
        completed: &[&StorageFlowState],
        failures: &[(&StorageFlowState, bray_symbols::DependencyFailureKind)],
    ) -> crate::CheckerQueryResult<bray_symbols::DependencyContractTemplateData, C::UpstreamError> {
        let mut guards = BTreeMap::new();
        let mut captured_values = Vec::new();

        let exits = completed
            .iter()
            .map(|&state| {
                let Some(bray_bound_tree::StorageBinding::Identity(result)) =
                    self.storage.binding(bray_bound_tree::StorageBindingTarget::Result)
                else {
                    panic!("a completed body has planned result storage");
                };

                (state, result, state.memory.exit_references(result, &state.initialization))
            })
            .collect::<Vec<_>>();

        let result_slots = exits
            .iter()
            .flat_map(|(_, _, storage)| storage.observed_slots())
            .filter(|path| self.formal_root(path.root) == Some(DependencySubjectRoot::Result))
            .cloned()
            .collect::<BTreeSet<_>>();

        for (state, result, physical) in exits {
            captured_values.push(self.exit_value_outcome(state, result, &physical, &result_slots, &mut guards)?);
        }

        diagnostics.add_range(std::mem::take(&mut self.trusted).finish(self.execution, &self.memory_decisions)?);

        let relations =
            bray_symbols::CapturedValueOutcome::reference_origins(&captured_values, DependencySubject::contains);

        let normal = !captured_values.is_empty();

        let summary = std::mem::take(&mut self.results).summary();

        let mut requirements = summary.requirements().to_vec();

        // Storage owned by this evaluation ends when it returns. When this body has rejected
        // its result's dependency on that storage, callers do not inherit the same escape.
        if self.rejected_result_escape {
            requirements.retain(|requirement| {
                !matches!(
                    requirement,
                    bray_symbols::DependencyRequirement::Direct { subject, kind }
                        if subject.subject_root() == DependencySubjectRoot::EvaluationStorage
                            && *kind != bray_symbols::DependencyRequirementKind::ValueDependencies
                )
            });
        }

        // Established borrow origins retain references installed by mutation.
        // Possible physical input regions do not establish a borrow origin.
        requirements.extend(
            relations
                .iter()
                .filter(|relation| {
                    relation.kind() == bray_symbols::DependencyReferenceKind::Borrow
                        && relation.provenance() != bray_symbols::DependencyReferenceProvenance::InputRegions
                        && relation.entry().is_some()
                        && relation.exit().subject_root() == DependencySubjectRoot::Result
                })
                .map(|relation| {
                    bray_symbols::DependencyRequirement::direct(
                        relation.entry().expect("complete borrow origin has its input").clone(),
                        bray_symbols::DependencyRequirementKind::ValueDependencies,
                    )
                }),
        );

        let failure_outcomes = self.failure_outcomes(failures)?;

        let summary = summary
            .with_requirements(requirements)
            .with_normal_completion(normal)
            .with_captured_values(captured_values)
            .with_failure_outcomes(Some(failure_outcomes));

        // Path names follow the order of the analysis. Numbering them in order of appearance makes equal
        // interfaces encode equally.
        let (summary, _) = self
            .request
            .semantic_values()
            .number_path_conditions(&summary)
            .expect("the published contract belongs to this semantic store");

        Ok(summary)
    }

    /// The captured value outcome that one completed exit publishes for the body result.
    fn exit_value_outcome(
        &mut self,
        state: &StorageFlowState,
        result: bray_bound_tree::StorageIdentityId,
        physical: &ReferenceExit<'_>,
        result_slots: &BTreeSet<Place>,
        guards: &mut BTreeMap<Vec<bray_bound_tree::StorageProjection>, Option<bray_symbols::ConstantTermId>>,
    ) -> crate::CheckerQueryResult<bray_symbols::CapturedValueOutcome, C::UpstreamError> {
        let request = self.request;

        let execution = state.execution.as_ref().expect("reachable exit retains execution facts");

        let value = match self.request.root() {
            crate::CheckerUnitRoot::Expression(expression) => self.execution.value(execution, expression),
            _ => self.execution.returned_value(execution),
        };

        self.results.merge_returns(&state.result_dependencies);

        let returned = self.trusted.exit(self.execution, execution, &value, state.exit_writes());
        let report = state.completed_report().map(|report| self.portable_report(state, &report));
        let cell_changes = self.outcome_cell_changes(state);
        let effects = self.exit_effects(state).collect::<Vec<_>>();

        let report_payloads = physical
            .report_payloads(result)
            .filter_map(|(slot, report, complete)| {
                let path = dependency_projections(request, &slot.projections)?;

                Some(bray_symbols::CapturedReportPayload {
                    destination: DependencySubject::new(DependencySubjectRoot::Result, path),
                    requirements: self.portable_report(state, &report.requirements),
                    complete,
                })
            })
            .collect::<Vec<_>>();

        let (stored_values, embedded) = self.stored_values(physical)?;

        let (written_values, written_references) = self.written_storage(physical, &state.written_inputs)?;

        let exit_references = self
            .borrow_relations(physical)?
            .into_iter()
            .chain(embedded)
            .chain(written_references);

        let stored_values = stored_values.into_iter().chain(written_values);

        let inactive_payloads = physical
            .absent_payloads()
            .iter()
            .filter_map(|absent| {
                let root = self.formal_root(absent.root)?;

                let path = dependency_projections(self.request, &absent.projections)?;

                Some(DependencySubject::new(root, path))
            })
            .chain(
                result_slots
                    .iter()
                    .filter_map(|slot| self.inactive_result_payload(slot, &value)),
            )
            .collect::<Vec<_>>();

        let Some(crate::analysis::guarantee::NormalReturn { captured: outcome, carriers, transfers: ownership }) =
            returned
        else {
            return Ok(bray_symbols::CapturedValueOutcome::new(None, [])
                .with_cell_changes(cell_changes)
                .with_report(report)
                .with_effects(effects)
                .with_storage(exit_references, stored_values)
                .with_inactive_payloads(inactive_payloads)
                .with_report_payloads(report_payloads));
        };

        let published = self.published_carriers(execution, &value, carriers, guards)?;

        Ok(outcome
            .with_cell_changes(cell_changes)
            .with_report(report)
            .with_effects(effects)
            .with_ownership(self.owned_result(ownership)?)
            .with_carriers(published)
            .with_storage(exit_references, stored_values)
            .with_report_payloads(report_payloads)
            .with_inactive_payloads(inactive_payloads))
    }

    /// The returned witness carriers that stay active at this exit. A carrier that is only possibly active is
    /// guarded by the condition of its result path.
    fn published_carriers(
        &mut self,
        execution: &ExecutionState,
        value: &ExecutionCondition,
        carriers: BTreeSet<ReturnedCarrier>,
        guards: &mut BTreeMap<Vec<bray_bound_tree::StorageProjection>, Option<bray_symbols::ConstantTermId>>,
    ) -> crate::CheckerQueryResult<Vec<bray_symbols::DependencyWitnessCarrier>, C::UpstreamError> {
        let mut published = Vec::with_capacity(carriers.len());

        for carrier in carriers {
            let activity = self.execution.returned_path_activity(execution, value, carrier.path());

            if activity == Some(false) {
                continue;
            }

            let guard = if activity == Some(true) {
                None
            } else if let Some(guard) = guards.get(carrier.path()) {
                *guard
            } else {
                // Payload steps own their activity guards. A complete nullable
                // carrier can establish a protocol even when its value is absent.
                let guard = self.result_path_condition(carrier.path())?;

                guards.insert(carrier.path().to_vec(), guard);

                guard
            };

            let condition = if let Some(guard) = guard {
                // Both terms already retain their checked portable subjects.
                // Compose them directly rather than reconstructing local places.
                let values = self.request.semantic_values();

                let inactive = values
                    .intern_constant_term(ConstantTermData::Unary {
                        operation: ConstantUnaryOperation::LogicalNot,
                        operand: guard,
                    })
                    .expect("a checked result guard belongs to this semantic store");

                values
                    .intern_constant_term(ConstantTermData::Binary {
                        operation: ConstantBinaryOperation::LogicalOr,
                        left: inactive,
                        right: carrier.guarantee(),
                    })
                    .expect("checked returned witness terms belong to this semantic store")
            } else {
                carrier.guarantee()
            };

            let support = carrier.support().and_then(|support| {
                support
                    .try_map(
                        &mut (),
                        |_, place| self.witness_owner_subject(place).ok_or(()),
                        |_, term| Ok(*term),
                    )
                    .ok()
            });

            published.push(
                bray_symbols::DependencyWitnessCarrier::new(
                    condition,
                    crate::analysis::guarantee::portable_carrier_path(self.request, carrier.path()),
                )
                .with_support(support),
            );
        }

        Ok(published)
    }

    /// Publishes each reachable failure with its report, effects and the result storage that it
    /// leaves written.
    fn failure_outcomes(
        &self,
        failures: &[(&StorageFlowState, bray_symbols::DependencyFailureKind)],
    ) -> crate::CheckerQueryResult<Vec<bray_symbols::CapturedFailureOutcome>, C::UpstreamError> {
        failures
            .iter()
            .map(|(state, kind)| {
                let execution = state.execution.as_ref().expect("reachable failure retains its execution facts");

                let mut outcome = self
                    .trusted
                    .failure_outcome(self.execution, execution, *kind, state.exit_writes());

                outcome.effects = Some(self.exit_effects(state).collect());
                outcome.cell_changes = self.outcome_cell_changes(state);

                let report = state.completed_report().map(|report| self.portable_report(state, &report));

                outcome.report = match kind {
                    bray_symbols::DependencyFailureKind::Panic => Some(report.unwrap_or_default()),
                    bray_symbols::DependencyFailureKind::Cancellation => report,
                };

                let Some(bray_bound_tree::StorageBinding::Identity(result)) =
                    self.storage.binding(bray_bound_tree::StorageBindingTarget::Result)
                else {
                    panic!("a completed body has planned result storage");
                };

                let physical = state.memory.exit_references(result, &state.initialization);

                let (stored_values, references) = self.written_storage(&physical, &state.written_inputs)?;

                Ok(outcome.with_storage(references, stored_values))
            })
            .collect()
    }

    /// The effects performed on the paths to an exit, each with its portable path condition.
    fn exit_effects<'a>(
        &'a self,
        state: &'a StorageFlowState,
    ) -> impl Iterator<Item = bray_symbols::GuardedEffect> + 'a {
        state.effect_prefix.iter().map(|(effect, guard)| bray_symbols::GuardedEffect {
            effect: effect.clone(),
            guard: guard.and_then(|guard| self.portable_path_guard(guard)),
        })
    }

    /// A report's portable dependencies under their portable path conditions, each group closed over the result's
    /// equations.
    fn portable_report(
        &self,
        state: &StorageFlowState,
        requirements: &bray_bound_tree::PathGuarded<bray_symbols::DependencyRequirement>,
    ) -> std::sync::Arc<[bray_symbols::ReportRequirement]> {
        let mut groups = std::collections::BTreeMap::<_, std::collections::BTreeSet<_>>::new();

        for (requirement, guard) in requirements.iter() {
            groups.entry(guard).or_default().insert(requirement.clone());
        }

        bray_base::sorted_unique_shared_slice(groups.into_iter().flat_map(|(guard, requirements)| {
            let guard = guard.and_then(|guard| self.portable_path_guard(guard));

            state
                .result_dependencies
                .closed_requirements(requirements)
                .into_iter()
                .map(move |requirement| bray_symbols::ReportRequirement { requirement, guard })
        }))
    }

    /// The interface term of a path guard. Its path names are the ones the exit's facts use.
    fn portable_path_guard(&self, guard: &bray_bound_tree::PathGuard) -> Option<bray_symbols::ConstantTermId> {
        crate::analysis::guarantee::portable_term(self.request, &crate::ExecutionCondition::from_path_guard(guard))
    }

    fn witness_owner_subject(&self, place: &crate::ExecutionPlace) -> Option<DependencySubject> {
        use crate::PlaceRoot;

        let (root, base) = match &place.root {
            PlaceRoot::Binding(reference) => (crate::dependency::parameter_root(self.request, *reference)?, Vec::new()),
            PlaceRoot::Storage(identity) => (self.formal_root(*identity)?, Vec::new()),
            PlaceRoot::Static(selection) => {
                let declaration = selection.template().declaration();
                let duration = self.request.static_dependencies().get(&declaration)?.static_duration()?;

                let reference = self
                    .request
                    .semantic_values()
                    .intern_static_reference(selection.as_ref().clone())
                    .expect("a checked static selection belongs to the semantic store");

                (DependencySubjectRoot::StaticInstance(reference, duration), Vec::new())
            }
            PlaceRoot::Pointee { target, .. } if target.is_exact() && !target.previous => match &target.origin {
                Origin::Storage(path) => (
                    self.formal_root(path.root)?,
                    dependency_projections(self.request, &path.projections)?,
                ),
                Origin::Entry {
                    reference,
                    kind: bray_symbols::DependencyReferenceKind::Address,
                    projections,
                    ..
                } if projections.is_empty() => {
                    let mut path = dependency_projections(self.request, &reference.projections)?;

                    path.push(DependencyProjection::AddressTarget);

                    (self.formal_root(reference.root)?, path)
                }
                Origin::Static {
                    root: root @ DependencySubjectRoot::StaticInstance(..),
                    projections,
                    ..
                } => (*root, dependency_projections(self.request, projections)?),
                _ => return None,
            },
            _ => return None,
        };

        let tail = dependency_projections(self.request, &place.projections)?;

        Some(DependencySubject::new(root, base.into_iter().chain(tail)))
    }

    fn inactive_result_payload(&self, slot: &Place, value: &crate::ExecutionCondition) -> Option<DependencySubject> {
        let mut value = value.clone();

        for (depth, projection) in slot.projections.iter().copied().enumerate() {
            if value.excludes_component(projection) {
                let path = dependency_projections(self.request, &slot.projections[..=depth])?;

                return Some(DependencySubject::new(DependencySubjectRoot::Result, path));
            }

            value = value.project(projection);
        }

        None
    }
}
