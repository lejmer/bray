use super::super::core::StorageFlowCollector;
use crate::CheckerRequestContext;
use crate::analysis::storage_flow::memory::{Origin, Place, ReferenceBounds, ReferenceExit, ReferenceExitValue};
use crate::analysis::storage_flow::model::StorageFlowState;
use crate::storage::{dependency_projection, dependency_projections};
use bray_bound_tree::StorageProjection;
use bray_symbols::{
    ConstantBinaryOperation, ConstantTermData, ConstantUnaryOperation, DependencySubjectRoot, TypeData,
};
use bray_symbols::{
    DependencyBorrowRelation, DependencyProjection, DependencyReferenceProvenance, DependencyStoredValue,
    DependencyStoredValuePath, DependencySubject,
};
use std::collections::{BTreeMap, BTreeSet};

impl<C: CheckerRequestContext + ?Sized> StorageFlowCollector<'_, C> {
    pub(in crate::analysis::storage_flow::check::analysis) fn result_dependencies(
        &mut self,
        diagnostics: &mut bray_diagnostics::DiagnosticBag,
        completed: &[&StorageFlowState],
        failures: &[(&StorageFlowState, bray_symbols::DependencyFailureKind)],
    ) -> crate::CheckerQueryResult<bray_symbols::DependencyContractTemplateData, C::UpstreamError> {
        let request = self.request;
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
            let execution = state.execution.as_ref().expect("reachable exit retains execution facts");

            let value = match self.request.root() {
                crate::CheckerUnitRoot::Expression(expression) => self.execution.value(execution, expression),
                _ => self.execution.returned_value(execution),
            };

            self.results.merge_returns(&state.result_dependencies);

            let returned = self.trusted.exit(self.execution, execution, &value, &state.written_inputs);
            let report = state.completed_report();
            let cell_changes = self.outcome_cell_changes(state);
            let effects = state.effect_prefix.iter().cloned();

            let report_payloads = physical.report_payloads(result).filter_map(|(slot, report, complete)| {
                let path = dependency_projections(request, &slot.projections)?;

                Some(bray_symbols::CapturedReportPayload {
                    destination: DependencySubject::new(DependencySubjectRoot::Result, path),
                    requirements: state
                        .result_dependencies
                        .closed_requirements(report.requirements.clone())
                        .into(),
                    complete,
                })
            });

            let (stored_values, embedded) = self.stored_values(&physical)?;

            let (written_values, written_references) = self.written_storage(&physical, &state.written_inputs)?;

            let exit_references = self
                .borrow_relations(&physical)?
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
                captured_values.push(
                    bray_symbols::CapturedValueOutcome::new(None, [])
                        .with_cell_changes(cell_changes)
                        .with_report(report)
                        .with_effects(effects)
                        .with_storage(exit_references, stored_values)
                        .with_inactive_payloads(inactive_payloads)
                        .with_report_payloads(report_payloads),
                );

                continue;
            };

            let mut published = Vec::with_capacity(carriers.len());

            for carrier in carriers {
                let activity = self.execution.returned_path_activity(execution, &value, carrier.path());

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

            captured_values.push(
                outcome
                    .with_cell_changes(cell_changes)
                    .with_report(report)
                    .with_effects(effects)
                    .with_ownership(self.owned_result(ownership)?)
                    .with_carriers(published)
                    .with_storage(exit_references, stored_values)
                    .with_report_payloads(report_payloads)
                    .with_inactive_payloads(inactive_payloads),
            );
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

        Ok(summary
            .with_requirements(requirements)
            .with_normal_completion(normal)
            .with_captured_values(captured_values)
            .with_failure_outcomes(Some(failure_outcomes)))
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
                    .failure_outcome(self.execution, execution, *kind, &state.written_inputs);

                outcome.effects = Some(state.effect_prefix.iter().cloned().collect());
                outcome.cell_changes = self.outcome_cell_changes(state);

                outcome.report = match kind {
                    bray_symbols::DependencyFailureKind::Panic => Some(state.completed_report().unwrap_or_default()),
                    bray_symbols::DependencyFailureKind::Cancellation => state.completed_report(),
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

    fn borrow_relations(
        &self,
        references: &ReferenceExit<'_>,
    ) -> crate::CheckerQueryResult<Vec<DependencyBorrowRelation>, C::UpstreamError> {
        let mut relations = Vec::new();
        let mut unbounded = std::collections::BTreeSet::new();
        let mut allocations = std::collections::BTreeMap::new();

        // A portable anchor denotes one producing region. A mixed slot cannot
        // name two regions, even if both came from the same source site.
        for (slot, address, bounds) in references.addresses() {
            if bounds == ReferenceBounds::Unknown || address.targets.len() != 1 {
                continue;
            }

            let target = address.targets.first().expect("one region identifies its producer");

            let Origin::Allocation { allocation, projections, .. } = &target.origin else {
                continue;
            };

            let Some(root) = self.formal_root(slot.root) else {
                continue;
            };

            let Some(ty) = self.storage.identity_type(slot.root) else {
                continue;
            };

            if !projections.contains(&StorageProjection::OwnedTarget)
                && self.reference_kind(slot, ty)? == Some(bray_symbols::DependencyReferenceKind::Address)
                && let Some(exit) = dependency_projections(self.request, &slot.projections)
            {
                allocations
                    .entry((allocation, target.previous))
                    .or_insert_with(|| DependencySubject::new(root, exit));
            }
        }

        for (slot, target, exact, bounds) in references.targets() {
            if self.formal_root(slot.root).is_none() {
                continue;
            }

            let Some(ty) = self.storage.identity_type(slot.root) else {
                continue;
            };

            let allocation_relation = if let Origin::Allocation { allocation, projections, .. } = &target.origin
                && bounds != ReferenceBounds::Unknown
                && !projections.contains(&StorageProjection::OwnedTarget)
                && let Some(anchor) = allocations.get(&(allocation, target.previous))
                && let Some(exit) = dependency_projections(self.request, &slot.projections)
                && let Some(target_projections) = dependency_projections(self.request, projections)
                && self.reference_kind(slot, ty)? == Some(bray_symbols::DependencyReferenceKind::Address)
            {
                let exit = DependencySubject::new(
                    self.formal_root(slot.root).expect("allocation output has a formal root"),
                    exit,
                );

                Some(
                    DependencyBorrowRelation::new_allocation(
                        anchor.clone(),
                        exit,
                        bray_symbols::DependencyReferenceKind::Address,
                    )
                    .with_target_projections(target_projections),
                )
            } else {
                None
            };

            let relation = if allocation_relation.is_some() {
                allocation_relation
            } else {
                self.result_reference(slot, &target.origin, ty, exact, false)?
            };

            if let Some(relation) = relation {
                let bounded = match bounds {
                    ReferenceBounds::Known => true,
                    ReferenceBounds::InputRegions => true,
                    ReferenceBounds::Displaced => relation.kind() == bray_symbols::DependencyReferenceKind::Address,
                    ReferenceBounds::Unknown => false,
                };

                if bounded {
                    let exact = exact && relation.entry().is_some();

                    let relation = relation.with_exactness(exact);

                    let relation = if bounds == ReferenceBounds::InputRegions
                        || relation.allocation().is_some() && (target.previous || bounds == ReferenceBounds::Displaced)
                        || relation
                            .target_projections()
                            .contains(&bray_symbols::DependencyProjection::AnyElement)
                    {
                        relation.with_provenance(bray_symbols::DependencyReferenceProvenance::InputRegions)
                    } else {
                        relation
                    };

                    relations.push((slot.clone(), relation));
                } else {
                    unbounded.insert(slot.clone());
                }
            } else {
                unbounded.insert(slot.clone());
            }
        }

        let empty = references.empty_slots().map(|slot| (slot, false));
        let absent = references.no_payload_slots().map(|slot| (slot, true));

        for (slot, absent) in empty.chain(absent) {
            let Some(root) = self.formal_root(slot.root) else {
                continue;
            };

            let ty = self
                .storage
                .identity_type(slot.root)
                .expect("published reference has its storage type");

            let Some(kind) = self.reference_kind(slot, ty)? else {
                continue;
            };

            let Some(projections) = dependency_projections(self.request, &slot.projections) else {
                continue;
            };

            let exit = bray_symbols::DependencySubject::new(root, projections);

            let relation = if absent {
                DependencyBorrowRelation::new_no_payload(exit, kind)
            } else {
                DependencyBorrowRelation::new_empty(exit, kind)
            };

            relations.push((slot.clone(), relation));
        }

        Ok(relations
            .into_iter()
            .filter_map(|(slot, relation)| (!unbounded.contains(&slot)).then_some(relation))
            .collect())
    }

    // Map storage within the producing exit while its allocation anchors are still distinct.
    fn stored_values(
        &self,
        exit: &ReferenceExit<'_>,
    ) -> crate::CheckerQueryResult<(Vec<DependencyStoredValue>, Vec<DependencyBorrowRelation>), C::UpstreamError> {
        type Paths = BTreeMap<DependencyStoredValuePath, (BTreeSet<DependencyStoredValuePath>, bool)>;

        let anchors = self.storage_anchors(exit)?;

        let mut paths = Paths::new();

        for (destination, sources, complete) in exit.whole_sources() {
            let Some((destination, _, precise)) = self.stored_endpoint(destination, false, &anchors)? else {
                continue;
            };

            let mut mapped = BTreeSet::new();
            let mut complete = complete && precise;

            for source in sources {
                if let Some((source, _, precise)) = self.stored_endpoint(source, true, &anchors)? {
                    mapped.insert(source);
                    complete &= precise;
                } else {
                    complete = false;
                }
            }

            let entry = paths.entry(destination).or_insert_with(|| (BTreeSet::new(), true));

            entry.0.extend(mapped);
            entry.1 &= complete;
        }

        let mut values = paths
            .into_iter()
            .map(|(destination, (sources, complete))| DependencyStoredValue::new(destination, sources, complete))
            .collect::<Vec<_>>();

        let (physical_values, references) = self.physical_storage(exit, &anchors, |destination| {
            matches!(&destination.origin, Origin::Allocation { .. } | Origin::Returned { .. })
                || destination
                    .projections()
                    .contains(&bray_bound_tree::StorageProjection::OwnedTarget)
        })?;

        values.extend(physical_values);

        Ok((values, references))
    }

    fn written_storage(
        &self,
        exit: &ReferenceExit<'_>,
        writes: &crate::analysis::storage_flow::ReachedInputWrites,
    ) -> crate::CheckerQueryResult<(Vec<DependencyStoredValue>, Vec<DependencyBorrowRelation>), C::UpstreamError> {
        let anchors = self.storage_anchors(exit)?;

        self.physical_storage(exit, &anchors, |destination| {
            writes.values().any(|written| written.target.contains_storage(destination))
        })
    }

    fn physical_storage(
        &self,
        exit: &ReferenceExit<'_>,
        anchors: &super::stored::StorageAnchors,
        include: impl Fn(&crate::analysis::storage_flow::memory::Target) -> bool,
    ) -> crate::CheckerQueryResult<(Vec<DependencyStoredValue>, Vec<DependencyBorrowRelation>), C::UpstreamError> {
        type Physical = BTreeMap<DependencyStoredValuePath, (BTreeSet<DependencyBorrowRelation>, bool)>;

        // Physical reference payloads keep their actual reference origins.
        // These bounds do not forward borrow authority to the caller. Known
        // origins remain may-dependencies when additional origins are unknown.
        let mut physical = Physical::new();

        for (destination, value) in exit.stored_bindings() {
            if !include(destination) {
                continue;
            }

            let Some((endpoint, place, precise)) = self.stored_endpoint(destination, false, anchors)? else {
                continue;
            };

            let entry = physical.entry(endpoint.clone()).or_insert_with(|| (BTreeSet::new(), true));

            let Some(ty) = self.storage.identity_type(place.root) else {
                entry.1 = false;
                continue;
            };

            let Some(kind) = self.physical_reference_kind(&place, ty)? else {
                entry.1 = false;
                continue;
            };

            if endpoint.dereferences() != 0 {
                entry.1 = false;
                continue;
            }

            entry.1 &= precise;

            let ReferenceExitValue::Address { targets, nullable, bounds } = value else {
                if precise {
                    entry
                        .0
                        .insert(DependencyBorrowRelation::new_no_payload(endpoint.subject().clone(), kind));
                }

                continue;
            };

            entry.1 &= bounds == ReferenceBounds::Known;

            if nullable {
                if destination.is_exact() {
                    entry
                        .0
                        .insert(DependencyBorrowRelation::new_empty(endpoint.subject().clone(), kind));
                } else {
                    entry.1 = false;
                }
            }

            for target in targets {
                if target.previous {
                    entry.1 = false;
                }

                let precise_source = match &target.origin {
                    Origin::Entry { reference, projections, .. } => {
                        self.stored_projections(&reference.projections)
                            .is_some_and(|(_, precise)| precise)
                            && self.stored_projections(projections).is_some_and(|(_, precise)| precise)
                    }
                    Origin::Storage(place) => {
                        self.stored_projections(&place.projections).is_some_and(|(_, precise)| precise)
                    }
                    _ => true,
                };

                if !precise_source {
                    entry.1 = false;
                }

                let Some(relation) = self.result_reference(&place, &target.origin, ty, false, true)? else {
                    entry.1 = false;
                    continue;
                };

                if relation.is_backing_region() {
                    entry.0.insert(relation);
                } else if relation.entry().is_some() {
                    entry
                        .0
                        .insert(relation.with_provenance(DependencyReferenceProvenance::InputRegions));
                } else {
                    entry.1 = false;
                }
            }
        }

        let mut values = Vec::new();
        let mut references = Vec::new();

        for (destination, (relations, complete)) in physical {
            references.extend(relations);

            if !complete {
                values.push(DependencyStoredValue::new(destination, [], false));
            }
        }

        Ok((values, references))
    }

    fn stored_endpoint(
        &self,
        target: &crate::analysis::storage_flow::memory::Target,
        source: bool,
        anchors: &std::collections::BTreeMap<
            (Place, bool),
            Vec<(Place, Vec<bray_bound_tree::StorageProjection>, bool)>,
        >,
    ) -> crate::CheckerQueryResult<Option<(bray_symbols::DependencyStoredValuePath, Place, bool)>, C::UpstreamError>
    {
        if target.previous {
            return Ok(None);
        }

        let (place, terminal) = match &target.origin {
            Origin::Storage(place) => {
                let Some(root) = self.formal_root(place.root) else {
                    return Ok(None);
                };

                if source == (root == DependencySubjectRoot::Result) {
                    return Ok(None);
                }

                (place.clone(), 0)
            }
            Origin::Entry { reference, layer, kind, projections } => {
                let Some(root) = self.formal_root(reference.root) else {
                    return Ok(None);
                };

                if root == DependencySubjectRoot::Result {
                    return Ok(None);
                }

                let mut projections = projections.to_vec();
                let mut terminal = *layer;

                if *kind == bray_symbols::DependencyReferenceKind::Address {
                    projections.insert(0, StorageProjection::AddressTarget);
                    terminal = terminal.checked_sub(1).expect("entry reference has a positive layer");
                }

                let mut combined = reference.projections.to_vec();

                combined.extend(projections.iter().copied());

                if !projections.is_empty() {
                    let Some(ty) = self.storage.identity_type(reference.root) else {
                        return Ok(None);
                    };

                    let Some((_, prepared)) =
                        crate::storage::reference_path(self.request, ty, combined.clone().into(), None)?
                    else {
                        return Ok(None);
                    };

                    let implied = prepared
                        .reads()
                        .filter(|(_, index, _, _)| *index == reference.projections.len())
                        .count();

                    let expected = if *kind == bray_symbols::DependencyReferenceKind::Address {
                        *layer
                    } else {
                        terminal
                    };

                    if implied != expected {
                        return Ok(None);
                    }

                    terminal = 0;
                }

                (Place { root: reference.root, projections: combined.into() }, terminal)
            }
            Origin::Allocation { allocation, projections, .. }
            | Origin::Returned { reference: allocation, projections, .. }
                if !source =>
            {
                let allocated = matches!(&target.origin, Origin::Allocation { .. });

                let Some((anchor, prefix, owned)) = anchors
                    .get(&(allocation.clone(), allocated))
                    .into_iter()
                    .flatten()
                    .find(|(_, prefix, _)| projections.starts_with(prefix))
                else {
                    return Ok(None);
                };

                let mut path = anchor.projections.to_vec();

                path.push(if *owned {
                    StorageProjection::OwnedTarget
                } else {
                    StorageProjection::AddressTarget
                });

                path.extend_from_slice(&projections[prefix.len()..]);

                let Some(ty) = self.storage.identity_type(anchor.root) else {
                    return Ok(None);
                };

                if crate::storage::reference_path(self.request, ty, path.clone().into(), None)?.is_none() {
                    return Ok(None);
                }

                (Place { root: anchor.root, projections: path.into() }, 0)
            }
            _ => return Ok(None),
        };

        let Some(root) = self.formal_root(place.root) else {
            return Ok(None);
        };

        let Some((projections, precise)) = self.stored_projections(&place.projections) else {
            return Ok(None);
        };

        Ok(Some((
            DependencyStoredValuePath::new(
                DependencySubject::new(root, projections),
                u32::try_from(terminal).expect("checked borrow depth fits the portable path"),
            ),
            place,
            precise,
        )))
    }

    // These paths describe may-carry storage, so dynamic selectors may widen
    // without changing the authority-bearing projection conversion.
    fn stored_projections(
        &self,
        projections: &[bray_bound_tree::StorageProjection],
    ) -> Option<(Vec<bray_symbols::DependencyProjection>, bool)> {
        let mut precise = true;
        let mut result = Vec::with_capacity(projections.len());

        for projection in projections.iter().copied() {
            result.push(match projection {
                StorageProjection::AnyElement => DependencyProjection::AnyElement,
                StorageProjection::Element(_)
                | StorageProjection::ElementFromInput(_)
                | StorageProjection::ElementFromEnd(_) => {
                    precise = false;

                    DependencyProjection::AnyElement
                }
                _ => dependency_projection(self.request, projection)?,
            });
        }

        Some((result, precise))
    }

    fn physical_reference_kind(
        &self,
        slot: &Place,
        mut ty: bray_symbols::TypeId,
    ) -> crate::CheckerQueryResult<Option<bray_symbols::DependencyReferenceKind>, C::UpstreamError> {
        for projection in slot.projections.iter().copied() {
            let projected = crate::storage::projected_storage_type(self.request, ty, projection)?;

            let Some(projected) = *projected.value() else {
                return Ok(None);
            };

            ty = projected;
        }

        Ok(crate::representation::reference_kind(self.request, ty))
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn reference_kind(
        &self,
        slot: &Place,
        mut ty: bray_symbols::TypeId,
    ) -> crate::CheckerQueryResult<Option<bray_symbols::DependencyReferenceKind>, C::UpstreamError> {
        let Some(projections) = dependency_projections(self.request, &slot.projections) else {
            return Ok(None);
        };

        for projection in projections {
            let projected = crate::storage::projected_value_type(self.request, ty, projection)?;

            let Some(projected) = *projected.value() else {
                return Ok(None);
            };

            ty = projected;
        }

        Ok(crate::representation::reference_kind(self.request, ty))
    }

    pub(in crate::analysis::storage_flow::check::analysis) fn formal_root(
        &self,
        identity: bray_bound_tree::StorageIdentityId,
    ) -> Option<DependencySubjectRoot> {
        let reference = match self.storage.identity(identity)? {
            bray_bound_tree::StorageIdentity::Parameter(parameter) => {
                bray_bound_tree::BoundReferenceTarget::Surface(parameter.into())
            }
            bray_bound_tree::StorageIdentity::ContractParameter(parameter) => {
                bray_bound_tree::BoundReferenceTarget::Local(parameter.into())
            }
            bray_bound_tree::StorageIdentity::AnonymousParameter(parameter) => {
                bray_bound_tree::BoundReferenceTarget::Local(parameter.into())
            }
            bray_bound_tree::StorageIdentity::Receiver(receiver) => {
                bray_bound_tree::BoundReferenceTarget::Surface(receiver.into())
            }
            bray_bound_tree::StorageIdentity::Result(_) => {
                return Some(DependencySubjectRoot::Result);
            }
            bray_bound_tree::StorageIdentity::Static(selection) => {
                let declaration = selection.template().declaration();
                let values = self.request.semantic_values();

                let duration = self.request.static_dependencies()[&declaration]
                    .static_duration()
                    .expect("prepared static roots retain their ownership domain");

                let reference = values
                    .intern_static_reference(selection.as_ref().clone())
                    .expect("planned static references fit the semantic store");

                return Some(DependencySubjectRoot::StaticInstance(reference, duration));
            }
            _ => return None,
        };

        crate::dependency::parameter_root(self.request, reference)
    }

    fn result_reference(
        &self,
        slot: &Place,
        origin: &Origin,
        ty: bray_symbols::TypeId,
        exact: bool,
        physical: bool,
    ) -> crate::CheckerQueryResult<Option<bray_symbols::DependencyBorrowRelation>, C::UpstreamError> {
        let static_source = match origin {
            Origin::Storage(path) => self
                .formal_root(path.root)
                .filter(|root| root.is_static())
                .map(|root| (root, path.projections.as_ref())),
            Origin::Static { root, projections, .. } => Some((*root, projections.as_ref())),
            _ => None,
        };

        if let Some((root, projections)) = static_source {
            let Some(entry) = dependency_projections(self.request, projections) else {
                return Ok(None);
            };

            let Some(exit) = dependency_projections(self.request, &slot.projections) else {
                return Ok(None);
            };

            let kind = if physical {
                self.physical_reference_kind(slot, ty)?
            } else {
                self.reference_kind(slot, ty)?
            };

            let Some(kind) = kind else {
                return Ok(None);
            };

            let exit_root = self
                .formal_root(slot.root)
                .expect("static borrow exits through a formal subject");

            return Ok(Some(DependencyBorrowRelation::new(
                Some(DependencySubject::new(root, entry)),
                DependencySubject::new(exit_root, exit),
                kind,
            )));
        }

        let source = match origin {
            Origin::Entry { reference: path, .. } => Some((path, true)),
            Origin::Storage(path) => Some((path, false)),
            Origin::Allocation { .. } | Origin::Returned { .. } | Origin::BackingRegion | Origin::Static { .. } => None,
        };

        let Some((target, stored_reference)) = source else {
            let Some(exit) = (if physical {
                self.stored_projections(&slot.projections).map(|(path, _)| path)
            } else {
                dependency_projections(self.request, &slot.projections)
            }) else {
                return Ok(None);
            };

            let kind = if physical {
                self.physical_reference_kind(slot, ty)?
            } else {
                self.reference_kind(slot, ty)?
            };

            // An ordinary borrow's lifetime is established separately. Static and
            // forwarded external origins need no invented alias to a call input.
            return Ok(kind
                .filter(|kind| {
                    *kind == bray_symbols::DependencyReferenceKind::Address
                        || !matches!(origin, Origin::Allocation { .. })
                })
                .map(|kind| {
                    let exit = bray_symbols::DependencySubject::new(
                        self.formal_root(slot.root).expect("reference exit has a formal root"),
                        exit,
                    );

                    if origin.is_backing_region() || matches!(origin, Origin::Allocation { .. }) {
                        bray_symbols::DependencyBorrowRelation::new_backing_region(exit, kind)
                    } else {
                        bray_symbols::DependencyBorrowRelation::new(None, exit, kind)
                    }
                }));
        };

        let Some(root) = self.formal_root(target.root) else {
            return Ok(None);
        };

        if root == DependencySubjectRoot::Result {
            return Ok(None);
        }

        let Some(entry) = (if physical {
            self.stored_projections(&target.projections).map(|(path, _)| path)
        } else {
            dependency_projections(self.request, &target.projections)
        }) else {
            return Ok(None);
        };

        let Some(exit) = (if physical {
            self.stored_projections(&slot.projections).map(|(path, _)| path)
        } else {
            dependency_projections(self.request, &slot.projections)
        }) else {
            return Ok(None);
        };

        let Some(mut entry_type) = self.storage.identity_type(target.root) else {
            return Ok(None);
        };

        if !stored_reference && !matches!(self.request.semantic_values().type_data(entry_type), TypeData::Borrow { .. })
        {
            return Ok(None);
        }

        for projection in &entry {
            let projected = crate::storage::projected_value_type(self.request, entry_type, *projection)?;

            let Some(projected) = *projected.value() else {
                return Ok(None);
            };

            entry_type = projected;
        }

        // This target is the field's storage, not a reference value held in that field.
        if !stored_reference
            && !entry.is_empty()
            && crate::representation::reference_kind(self.request, entry_type).is_some()
        {
            return Ok(None);
        }

        let kind = if physical {
            self.physical_reference_kind(slot, ty)?
        } else {
            self.reference_kind(slot, ty)?
        };

        let Some(kind) = kind else {
            return Ok(None);
        };

        let target_projections = match origin {
            Origin::Entry { projections, .. } if physical => self.stored_projections(projections).map(|(path, _)| path),
            Origin::Entry { projections, .. }
                if !exact
                    || projections
                        .iter()
                        .any(|projection| matches!(projection, StorageProjection::ElementFromInput(_))) =>
            {
                projections
                    .iter()
                    .copied()
                    .map(|projection| match projection {
                        bray_bound_tree::StorageProjection::Element(_)
                        | bray_bound_tree::StorageProjection::ElementFromInput(_)
                        | bray_bound_tree::StorageProjection::AnyElement
                        | bray_bound_tree::StorageProjection::ElementFromStart(_)
                        | bray_bound_tree::StorageProjection::ElementFromEnd(_) => {
                            Some(bray_symbols::DependencyProjection::AnyElement)
                        }
                        projection => dependency_projection(self.request, projection),
                    })
                    .collect::<Option<Vec<_>>>()
            }
            Origin::Entry { projections, .. } => dependency_projections(self.request, projections),
            _ => Some(Vec::new()),
        };

        let Some(target_projections) = target_projections else {
            return Ok(None);
        };

        Ok(Some(
            bray_symbols::DependencyBorrowRelation::new(
                Some(bray_symbols::DependencySubject::new(root, entry)),
                bray_symbols::DependencySubject::new(
                    self.formal_root(slot.root).expect("reference exit has a formal root"),
                    exit,
                ),
                kind,
            )
            .with_dereferences(match origin {
                Origin::Entry { layer, .. } => {
                    u32::try_from(layer - 1).expect("borrow layers fit the bounded source type")
                }
                _ => 0,
            })
            .with_target_projections(target_projections),
        ))
    }
}
