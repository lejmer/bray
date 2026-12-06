use std::collections::BTreeMap;

use super::model::ExecutionFlowDomain;
use super::super::state::ExecutionState;
use crate::CheckerRequestContext;

use bray_bound_tree::{StorageMutation, StoragePath, StorageProjection};
use bray_bound_tree::StorageObservationKind as Kind;

use crate::{ExecutionCondition, ExecutionPlace};
use crate::execution_guarantees::RetainedSnapshots;

/// The checked physical-survival mask for one actual storage value. It holds
/// no object data or evidence and is applied to the retained source once.
#[derive(Default)]
pub(in crate::analysis::guarantee) struct ValuePreservation {
    pub(super) value: bool,
    inline: bool,
    pub(super) descriptor: bool,
    pub(super) discriminant: bool,
    children: BTreeMap<StorageProjection, Self>,
}

impl ValuePreservation {
    /// Interprets portable inline preservation using roles carried by the actual value.
    /// Opaque inputs retain the expression until a caller supplies their actual roles.
    pub(super) fn inline_snapshot(source: &ExecutionCondition, mutation: StorageMutation) -> ExecutionCondition {
        let observations = source.captured_observations();

        if observations.is_empty() || observations.iter().all(|(_, kind)| *kind == Kind::InlineBits) {
            return ExecutionCondition::storage_value(bray_symbols::CapturedValueOperation::Inline, vec![source.clone()].into());
        }

        let mut mask = Self::default();

        for (path, kind) in observations { mask.at_mut(&path).record(kind); }

        let value = mask.apply_bounded(source, None, mutation, false, &Default::default(), &mut { ExecutionCondition::WORK_LIMIT });
        let value = if value == *source { value } else { source.with_current_contents(value) };

        match (value.inline_captured_storage(), source.inline_captured_storage()) {
            (None, Some(storage)) => value.captured_value(storage.clone()),
            _ => value,
        }
    }

    pub(super) fn at_mut(&mut self, path: &[StorageProjection]) -> &mut Self {
        let mut node = self;

        for projection in path {
            if node.value { return node; }
            node = node.children.entry(*projection).or_default();
        }

        node
    }

    pub(super) fn at(&self, path: &[StorageProjection]) -> Option<&Self> {
        let mut node = self;

        for projection in path {
            if node.value { return Some(node); }
            node = node.children.get(projection)?;
        }

        Some(node)
    }

    pub(super) fn record(&mut self, kind: bray_bound_tree::StorageObservationKind) {
        match kind {
            Kind::Identity | Kind::Reference(_) => self.descriptor = true,
            Kind::Discriminant => self.discriminant = true,
            Kind::InlineBits => self.inline = true,
            Kind::Mutable | Kind::Initialization => {},
            _ => {
                self.value = true;
                self.children.clear();
            },
        }
    }

    pub(super) fn frame_prepared(
        &self,
        state: &mut super::super::state::ExecutionState,
        source: &ExecutionCondition,
        path: &[StorageProjection],
        place: Option<&ExecutionPlace>,
        mutation: StorageMutation,
        moved: &RetainedSnapshots,
    ) -> ExecutionCondition {
        let source = path.iter().copied().fold(source.clone(), ExecutionCondition::project);
        let empty = Self::default();
        let mask = self.at(path).unwrap_or(&empty);

        let extracted = moved.retains_owner(&source);
        let next = mask.apply_bounded(&source, place, mutation, true, moved, &mut { ExecutionCondition::WORK_LIMIT });

        state.preserve_owned_result(&source, &next, extracted, |path| {
            mask.at(path).map_or_else(bray_symbols::DependencyValuePreservation::none, Self::contents_preservation)
        });

        next
    }

    pub(super) fn prepare_frame(&mut self, source: &ExecutionCondition) {
        self.retain_inline_descriptors(source, &mut { ExecutionCondition::WORK_LIMIT });
    }

    #[cfg(test)]
    pub(super) fn frame(
        &mut self,
        state: &mut super::super::state::ExecutionState,
        source: &ExecutionCondition,
        path: &[StorageProjection],
        place: Option<&ExecutionPlace>,
        mutation: StorageMutation,
        moved: &RetainedSnapshots,
    ) -> ExecutionCondition {
        self.prepare_frame(source);

        self.frame_prepared(state, source, path, place, mutation, moved)
    }

    fn retain_inline_descriptors(&mut self, source: &ExecutionCondition, budget: &mut usize) {
        let Some(remaining) = budget.checked_sub(1) else { return; };

        *budget = remaining;

        if self.value || !self.descriptor && self.children.is_empty() { return; }

        if self.descriptor && !source.is_reference() && source.deferred_value().is_some() {
            // An opaque computation's saved handle owns the captured frame.
            // The body can change reachable storage without replacing that handle.
            self.record(Kind::Value);
            return;
        }

        let source = source.clone().into_referent();

        for projection in source.component_projections() {
            if !bray_bound_tree::StoragePath::inline_projections(&[projection]) || source.excludes_component(projection) { continue; }

            let child = source.clone().project(projection);

            if child.is_reference() {
                // A retained owner's inline reference slot keeps its descriptor.
                // Its reached contents and nested owners need separate preservation.
                if self.descriptor { self.children.entry(projection).or_default().descriptor = true; }
            } else if let Some(mask) = self.children.get_mut(&projection) {
                mask.retain_inline_descriptors(&child, budget);
            }
        }
    }

    fn contents_preservation(&self) -> bray_symbols::DependencyValuePreservation<StorageProjection> {
        let children: BTreeMap<_, _> = self.children.iter()
            .map(|(field, child)| (*field, child.contents_preservation())).collect();

        let preserved = self.value || self.inline || self.discriminant
            && children.get(&StorageProjection::NullableValue).is_some_and(|payload| payload.preserves_value());

        bray_symbols::DependencyValuePreservation::new(preserved, children)
    }

    fn preserves_value(&self) -> bool {
        self.value || self.discriminant && self.children.get(&StorageProjection::NullableValue)
            .is_some_and(Self::preserves_value)
    }

    /// Select physical data without granting the containing value's ownership.
    #[cfg(test)]
    fn apply(
        &self,
        source: &ExecutionCondition,
        place: Option<&ExecutionPlace>,
        mutation: StorageMutation,
    ) -> ExecutionCondition {
        self.apply_bounded(source, place, mutation, false, &Default::default(), &mut { ExecutionCondition::WORK_LIMIT })
    }

    fn apply_bounded(
        &self,
        source: &ExecutionCondition,
        place: Option<&ExecutionPlace>,
        mutation: StorageMutation,
        in_place: bool,
        moved: &RetainedSnapshots,
        budget: &mut usize,
    ) -> ExecutionCondition {
        if let crate::ExecutionConditionKind::DeferredValue { value, .. } = source.kind() {
            if self.preserves_value() && !moved.retains_owner(source) {
                return source.clone();
            }

            return self.apply_bounded(value, place, mutation, in_place, moved, budget);
        }

        let Some(remaining) = budget.checked_sub(1) else {
            return ExecutionCondition::unknown();
        };

        *budget = remaining;

        if let crate::ExecutionConditionKind::CapturedValue { value, storage } = source.kind() {
            let framed = self.apply_bounded(value, place, mutation, in_place, moved, budget);

            let framed = if source.is_reference() && !framed.is_reference() {
                ExecutionCondition::reference_value(
                    ExecutionCondition::post_state(mutation, source.owner_identity().clone()).borrowed(),
                    ExecutionCondition::unknown(),
                )
            } else { framed };

            return if self.preserves_value() || self.descriptor {
                framed.captured_value(storage.clone())
            } else {
                framed.captured_value(storage.bounded())
            };
        }

        let consumed = moved.retains_owner(source);
        let retained = self.preserves_value() && !consumed;

        if !retained && self.descriptor
            && let Some(referent) = match source.kind() {
                crate::ExecutionConditionKind::Borrowed(referent)
                | crate::ExecutionConditionKind::Observation { contents: referent, kind: crate::execution_guarantees::ExecutionObservationKind::Reference, .. } => Some(referent.as_ref()),
                _ => None,
            }
        {
            // Frame reached data before retaining the loan descriptor. Its
            // fields keep their actual values rather than projected field loans.
            return source.with_referent(self.apply_bounded(referent, place, mutation, in_place, moved, budget));
        }

        if !retained && self.descriptor && let Some((context, copied)) = source.storage_contents() {
            // The private copy context is not the descriptor it contains. Update
            // the copied descriptor's reached data without replacing its origin.
            return ExecutionCondition::scalar_observation(
                context.clone(),
                self.apply_bounded(copied, place, mutation, in_place, moved, budget),
            );
        }

        let mut contents = if retained && in_place && source.observation_kind().is_none()
            && source.known_presence().is_some()
        {
            // A lifted nullable owns its payload, with no independent wrapper owner.
            // Retain its actual data under the tag instead of adopting the payload's identity.
            source.discriminant().with_component(&[StorageProjection::NullableValue],
                source.clone().project(StorageProjection::NullableValue))
        } else if retained { source.clone() }
        else if self.inline { ExecutionCondition::storage_value(bray_symbols::CapturedValueOperation::Inline, vec![source.clone()].into()) }
        else if self.discriminant && !consumed {
            source.discriminant()
        } else {
            let reached = source.clone().into_referent();

            let identity = if reached.ownership_identity().is_some() || reached.storage_contents().is_some() {
                reached.owner_identity().clone()
            } else {
                place.cloned().map_or(ExecutionCondition::unknown(), |place| ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::initial(&place))))
            };

            ExecutionCondition::post_state(mutation, identity)
        };

        for (projection, preservation) in &self.children {
            if source.excludes_component(*projection) { continue; }

            let child = source.clone().project(*projection);
            let child_place = place.and_then(|place| place.clone().project(&[*projection]));
            let next = preservation.apply_bounded(&child, child_place.as_ref(), mutation, in_place, moved, budget);

            contents = contents.with_component(&[*projection], next);
        }

        // An in-place contents update retains its existing owned context.
        // The physical slot can survive extraction, but its moved owner cannot
        // remain the identity of the replacement value.
        if !retained && place.is_some() && !consumed && (self.descriptor
            || source.observation_kind() == Some(crate::execution_guarantees::ExecutionObservationKind::Owned)
            || in_place && source.ownership_identity().is_some_and(|(role, _)| role == crate::execution_guarantees::ExecutionObservationKind::Owned)) {
            return source.with_current_contents(contents);
        }

        contents
    }
}

/// A storage path that a change preserves, with its current place when it has one.
pub(super) struct StoragePreservation<'path> {
    pub(super) place: Option<crate::ExecutionPlace>,
    pub(super) path: &'path StoragePath,
    pub(super) kind: Kind,
}

impl StoragePreservation<'_> {
    pub(super) fn mask(&self) -> Option<(&crate::ExecutionPlace, &[StorageProjection], Kind)> {
        Some((self.place.as_ref()?, &self.path.projections, self.kind))
    }
}

impl<C: CheckerRequestContext + ?Sized> ExecutionFlowDomain<'_, '_, C> {
    pub(super) fn storage_preservations<'path>(
        &self,
        paths: &'path BTreeMap<StoragePath, Kind>,
    ) -> Vec<StoragePreservation<'path>> {
        paths.iter().map(|(path, kind)| StoragePreservation {
            place: self.storage_place(path),
            path,
            kind: *kind,
        }).collect()
    }

    pub(super) fn preserved_storage_values(
        &self,
        state: &ExecutionState,
        values: &[StoragePreservation<'_>],
    ) -> crate::execution_guarantees::ObservationSet {
        let mut observations = crate::execution_guarantees::ObservationSet::default();

        for StoragePreservation { place, path, kind } in values.iter().filter(|entry| {
            entry.kind.is_immutable_inline() || entry.kind == Kind::Discriminant
        }) {
            let value = match place {
                Some(place) => state.current.live_value(place),
                None => Some(self.storage_path_value(state, path)),
            };

            let Some(snapshot) = value else { continue; };

            if kind.is_immutable_inline() {
                for value in state.owned_values(&snapshot).filter(|value| *value != ExecutionCondition::unknown()) {
                    // Existing loans can still observe the unchanged value.
                    observations.insert(value.clone());

                    if !value.is_reference() && value.has_discriminant() {
                        // A complete inline value also retains its tag after an
                        // earlier result wrapper has left the live value tree.
                        observations.insert_classified(value.clone(), Kind::Discriminant);
                    }

                    let borrowed = if value.is_reference() {
                        value.predicate_observation()
                    } else {
                        value.borrowed()
                    };

                    observations.insert(borrowed);
                }
            } else {
                observations.insert_classified(snapshot.clone(), *kind);
                observations.insert_classified(snapshot.borrowed(), *kind);
            }
        }

        observations
    }

    pub(super) fn preserve_normal_snapshots(
        &self,
        state: &ExecutionState,
        mutation: bray_bound_tree::StorageMutation,
        snapshots: &BTreeMap<(bray_bound_tree::StorageSnapshotRoot, std::sync::Arc<[bray_bound_tree::StorageProjection]>), bray_bound_tree::StorageObservationKind>,
        observations: &mut crate::execution_guarantees::ObservationSet,
    ) {
        let bray_bound_tree::StorageMutation::Operation(site) = mutation else { return; };

        let Some(expression) = site.expression() else { return; };

        let entry = state.entries.get(&site);

        for ((root, projections), kind) in snapshots {
            let value = match root {
                bray_bound_tree::StorageSnapshotRoot::Produced(destination) => entry.and_then(|entry| entry.outputs.common_value(destination)).cloned(),
                bray_bound_tree::StorageSnapshotRoot::PendingResult =>
                    state.pending_results.get(&expression).or_else(|| state.expressions.get(&expression)).cloned(),
                bray_bound_tree::StorageSnapshotRoot::Argument(ordinal) =>
                    entry.and_then(|entry| entry.arguments.get(&crate::ValueName::argument(*ordinal))).cloned(),
                bray_bound_tree::StorageSnapshotRoot::Extracted { producer, term } =>
                    state.admitted_extraction(site, producer.as_ref(), *term).cloned(),
            };

            let Some(mut value) = value else { continue; };

            // The snapshot owns inline contents extracted from the old loan. It
            // does not preserve the source slot or the loan's mutable referents.
            value = value.into_referent();

            for projection in projections.iter().copied() {
                value = value.project(projection);
            }

            if *kind == bray_bound_tree::StorageObservationKind::Initialization {
                self.preserve_initialized_snapshot(
                    entry.map_or(&state.trusted_assumptions, |entry| &entry.trusted_assumptions),
                    value, observations,
                );
            } else if matches!(root, bray_bound_tree::StorageSnapshotRoot::Extracted { .. })
                && projections.is_empty() && *kind == bray_bound_tree::StorageObservationKind::Value
            {
                for retained in state.owned_values(&value).filter(|value| !value.is_unknown()) {
                    observations.insert(retained.clone());
                    observations.insert(retained.borrowed());
                }
            } else {
                observations.insert_classified(value.clone(), *kind);
                observations.insert_classified(value.borrowed(), *kind);
            }
        }
    }

    fn preserve_initialized_snapshot(
        &self,
        facts: &crate::execution_guarantees::ExecutionAssumptions,
        value: ExecutionCondition,
        observations: &mut crate::execution_guarantees::ObservationSet,
    ) {
        let predicate = self.request.available_compiler_known_symbols().provider()
            .declaration_symbol::<bray_symbols::PredicateSymbolId>(
                &bray_compiler_known::CompilerKnownDeclarationKey::try_new("UninitInitialized")
                    .expect("closed protected initialization predicate key is valid"),
            ).map(bray_symbols::PredicateDefinitionSymbolId::from);

        let snapshots = crate::execution_guarantees::RetainedSnapshots::from_iter([value]);

        for (condition, holds) in facts {
            let crate::ExecutionConditionKind::Trusted(inner) = condition.kind() else {
                continue;
            };

            let crate::ExecutionConditionKind::Predicate(identity, _, arguments) = inner.kind() else {
                continue;
            };

            // Carry the existing initialization clause, never an opaque predicate
            // on the wrapper or a permission on its consumed source storage.
            if *holds && Some(*identity) == predicate
                && let [owner] = arguments.as_ref()
                && snapshots.retains_inline_contents(&owner.clone().into_referent()) {
                observations.insert(condition.clone());
            }
        }
    }

    pub(super) fn preservation_masks<'a>(
        &self,
        descriptors: impl Iterator<Item = (&'a crate::ExecutionPlace, &'a [bray_bound_tree::StorageProjection])>,
        values: impl Iterator<Item = (&'a crate::ExecutionPlace, &'a [bray_bound_tree::StorageProjection], bray_bound_tree::StorageObservationKind)>,
    ) -> BTreeMap<crate::ExecutionPlace, ValuePreservation> {
        let mut masks = BTreeMap::<crate::ExecutionPlace, ValuePreservation>::new();

        for (place, path, kind) in descriptors.map(|(place, path)| (place, path, bray_bound_tree::StorageObservationKind::Identity)).chain(values) {
            let root = super::super::current::root_place(place);
            let mask = masks.entry(root).or_default().at_mut(path);

            mask.record(kind);
        }

        masks
    }
}

#[cfg(test)]
mod tests {
    use super::ValuePreservation;
    use super::super::super::state::ExecutionState;
    use bray_bound_tree::{BoundOperator, StorageObservationKind as Kind};
    use bray_symbols::{ConstantValueData, ConstantValueKind, DependencyOwnedResult, DependencyOwnedTransfer};
    use bray_symbols::{DependencyOwnedResult as Layout, DependencyOwnedTransfer as Transfer, DependencyValuePreservation as Mask};
    use std::sync::Arc;
    use crate::{ExecutionCondition, ExecutionPlace, ValueName};
    use bray_bound_tree::{BoundExecutionSite, BoundUnitId, StorageMutation, StorageProjection};
    use bray_symbols::SymbolOrdinal;

    #[test]
    fn anonymous_nullable_wrappers_and_payloads_retain_their_recorded_layout() {
        let place = ExecutionPlace::slot(0);
        let input = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::initial(&place)));
        let layout = Layout::Transfer(Transfer::new(input.clone(), []).with_preservation(Mask::all()));
        let source = ExecutionCondition::new(crate::ExecutionConditionKind::Present(Arc::new(input.clone())));
        let mut state = ExecutionState::default();

        state.owned_results.insert(input.clone(), layout.clone());

        let (_, sites) = crate::test_support::integer_expression_unit(BoundUnitId::new(0), 1);

        let mut mask = ValuePreservation::default();

        mask.record(Kind::Value);

        let framed = mask.frame(&mut state, &source, &[], Some(&place), StorageMutation::Operation(sites[0].into()), &Default::default());

        assert_eq!(framed.ownership_identity(), None,
            "the nullable wrapper has no independent owner after framing its opaque payload");

        let whole = state.owned_result(&framed);
        let transfers = whole.transfers().collect::<Vec<_>>();

        assert_eq!(transfers.len(), 1);
        assert_eq!(transfers[0].input(), input);
        assert_eq!(transfers[0].output(), &[StorageProjection::NullableValue]);
        assert_eq!(transfers[0].preservation(), &Mask::all());

        let payload = framed.clone().project(StorageProjection::NullableValue);

        assert_eq!(state.owned_result(&payload), layout,
            "payload selection projects the same recorded wrapper layout");

        state.owned_results.insert(framed.clone(), Layout::default());
        assert!(state.owned_result(&framed).is_empty());

        assert!(state.owned_result(&payload).is_empty(),
            "an explicit no-transfer wrapper cannot recover an earlier payload mapping");

        let borrowed = input.borrowed();

        state.owned_results.insert(borrowed.clone(), layout);
        assert!(state.owned_result(&borrowed).is_empty());
        assert!(state.owned_result(&ExecutionCondition::unknown()).is_empty());
    }

    #[test]
    fn repeated_identity_returns_keep_current_data_and_finite_snapshots() {
        let place = ExecutionPlace::slot(0);
        let owner = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::initial(&place)));
        let retained = StorageProjection::TupleElement(SymbolOrdinal::new(0));
        let changed = StorageProjection::TupleElement(SymbolOrdinal::new(1));

        let source = ExecutionCondition::constructed(owner.clone(), [
            (retained, ExecutionCondition::boolean(true)),
            (changed, ExecutionCondition::boolean(false)),
        ].into());

        let (_, sites) = crate::test_support::integer_expression_unit(BoundUnitId::new(0), 2);

        let mut mask = ValuePreservation::default();

        mask.at_mut(&[retained]).record(Kind::Value);

        let contents = mask.apply(&source, Some(&place), StorageMutation::Operation(sites[0].into()));

        let mut current = ExecutionCondition::owned_value(owner.clone(), contents);
        let expected = current.clone();
        let producer = ExecutionCondition::new(crate::ExecutionConditionKind::Expression(sites[1]));

        for _ in 0..16 {
            current = current.with_producer(producer.clone());

            assert_eq!(current, expected);
        }

        assert_eq!(current.clone().project(retained), ExecutionCondition::boolean(true));
        assert_ne!(current.project(changed), ExecutionCondition::boolean(false));
    }
    #[test]
    fn shallow_transport_keeps_ordinary_bits_without_freezing_protected_or_reached_data() {
        let root = ExecutionPlace::slot(0);
        let input = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::initial(&root)));
        let fields = [0, 1, 2, 3].map(|index| StorageProjection::TupleElement(SymbolOrdinal::new(index)));
        let referent = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(1)));

        let source = ExecutionCondition::constructed(input.clone(), [
            (fields[0], ExecutionCondition::boolean(true)),
            (fields[1], ExecutionCondition::boolean(true)),
            (fields[2], ExecutionCondition::reference_value(referent.clone().borrowed(), ExecutionCondition::boolean(true))),
            (fields[3], ExecutionCondition::boolean(true)),
        ].into());

        let (unit, sites) = crate::test_support::integer_expression_unit(BoundUnitId::new(0), 1);

        let mutation = StorageMutation::Operation(sites[0].into());
        let mut complete = ValuePreservation::default();

        complete.at_mut(&[fields[0]]).record(Kind::Identity);
        complete.record(Kind::Value);

        assert_eq!(complete.apply(&source, Some(&root), mutation), source,
            "whole-value preservation subsumes earlier child descriptor masks");

        let mut carried = ValuePreservation::default();

        for index in [0, 1, 3] { carried.at_mut(&[fields[index]]).record(Kind::Value); }
        carried.at_mut(&[fields[2]]).record(Kind::Reference(crate::test_support::error_type()));

        let captured = carried.apply(&source, Some(&root), mutation);

        assert_eq!(captured.clone().project(fields[0]), ExecutionCondition::boolean(true));

        assert_eq!(captured.clone().project(fields[1]), ExecutionCondition::boolean(true),
            "the captured tree carries actual ordinary data without reconstructing its type");

        assert_eq!(captured.clone().project(fields[2]).owner_identity(), source.clone().project(fields[2]).owner_identity());

        assert_ne!(captured.project(fields[2]).into_referent().computed_value(), &ExecutionCondition::boolean(true),
            "a captured reference descriptor does not freeze reached data");

        let observations: [(Arc<[StorageProjection]>, Kind); 5] = [
            (Arc::from([]), Kind::Identity),
            (Arc::from([fields[0]]), Kind::Value),
            (Arc::from([fields[1]]), Kind::Mutable),
            (Arc::from([fields[2]]), Kind::Reference(crate::test_support::error_type())),
            (Arc::from([fields[3]]), Kind::Address),
        ];

        let mut mask = ValuePreservation::default();

        for (path, kind) in &observations { mask.at_mut(path).record(*kind); }

        let actual = mask.apply(&source, Some(&root), mutation);

        assert_eq!(actual.clone().project(fields[0]), ExecutionCondition::boolean(true));
        assert_ne!(actual.clone().project(fields[1]).computed_value(), &ExecutionCondition::boolean(true));
        assert_eq!(actual.clone().project(fields[2]).owner_identity(), source.clone().project(fields[2]).owner_identity());
        assert_ne!(actual.clone().project(fields[2]).into_referent().computed_value(), &ExecutionCondition::boolean(true));
        assert_eq!(actual.project(fields[3]), ExecutionCondition::boolean(true));

        let mut storage = bray_bound_tree::StoragePlanBuilder::new(unit.unit(), unit.key().kind());

        let slot = storage.push_identity(bray_bound_tree::StorageIdentity::Temporary(sites[0]))
            .expect("captured inline value retains its planned storage");

        let snapshot = bray_bound_tree::StorageCapturedValue::new(
            bray_bound_tree::StorageTarget::storage(bray_bound_tree::StoragePath::root(slot)), Default::default(),
        ).with_observations(std::iter::once((vec![fields[0]], Kind::Identity))
            .chain(observations.iter().map(|(path, kind)| (path.to_vec(), *kind))));

        let captured = source.clone().captured_value(snapshot);
        let inline = ValuePreservation::inline_snapshot(&captured, mutation);

        assert_eq!(inline.clone().project(fields[0]).computed_value(), &ExecutionCondition::boolean(true),
            "inline data and identity roles coexist on the same captured component");

        assert_ne!(inline.clone().project(fields[1]).computed_value(), &ExecutionCondition::boolean(true));
        assert_eq!(inline.clone().project(fields[2]).owner_identity(), source.clone().project(fields[2]).owner_identity());
        assert_ne!(inline.project(fields[2]).into_referent().computed_value(), &ExecutionCondition::boolean(true));

        let mut mask = ValuePreservation::default();

        mask.record(Kind::InlineBits);

        assert_eq!(mask.contents_preservation(), Mask::all());
        assert_ne!(mask.apply(&input, Some(&root), mutation).computed_value(), input.computed_value());

        let mut nullable = ValuePreservation::default();

        nullable.record(Kind::Discriminant);

        assert_eq!(nullable.contents_preservation(), Mask::none());

        nullable.at_mut(&[StorageProjection::NullableValue]).record(Kind::InlineBits);

        assert_eq!(nullable.contents_preservation(), Mask::all());
        assert!(!nullable.preserves_value(), "portable inline preservation cannot freeze generic payload data");

        let mut partial = ValuePreservation::default();

        partial.at_mut(&[fields[3]]).record(Kind::Value);

        let actual = partial.apply(&source, Some(&root), mutation);

        assert_ne!(actual.clone().project(fields[0]).computed_value(), &ExecutionCondition::boolean(true));
        assert_eq!(actual.project(fields[3]), ExecutionCondition::boolean(true));
    }

    #[test]
    fn retained_owner_descriptors_keep_inline_reference_slots_without_freezing_referents() {
        let place = ExecutionPlace::slot(0);
        let owner = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::initial(&place)));
        let referent = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(1)));
        let other = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(2)));
        let field = StorageProjection::TupleElement(SymbolOrdinal::new(0));
        let data = StorageProjection::TupleElement(SymbolOrdinal::new(1));

        let reference = ExecutionCondition::reference_value(referent.clone().borrowed(),
            ExecutionCondition::constructed(referent, [(field, other.clone().borrowed())].into()));

        let source = ExecutionCondition::owned_value(owner.clone(), ExecutionCondition::constructed(owner,
            [(field, reference.clone()), (data, ExecutionCondition::boolean(true))].into()));

        let (_, sites) = crate::test_support::integer_expression_unit(BoundUnitId::new(0), 1);

        let mutation = StorageMutation::Operation(sites[0].into());
        let mut mask = ValuePreservation { descriptor: true, ..Default::default() };
        let mut state = ExecutionState::default();
        let child_place = place.clone().project(&[field]).expect("inline reference field");
        let selected = mask.frame(&mut state, &source, &[field], Some(&child_place), mutation, &Default::default());

        assert_eq!(selected.ownership_identity(), reference.ownership_identity(),
            "a projected update inherits the same owner's descriptor before selecting its field");

        assert_ne!(selected.into_referent(), reference.clone().into_referent());

        for whole in [true, false] {
            let mut mask = ValuePreservation { descriptor: whole, ..Default::default() };

            if !whole { mask.at_mut(&[field]).descriptor = true; }

            let mut state = ExecutionState::default();
            let updated = mask.frame(&mut state, &source, &[], Some(&place), mutation, &Default::default());
            let retained = updated.clone().project(field);

            assert_eq!(retained.ownership_identity(), reference.ownership_identity(),
                "an unchanged inline reference slot keeps its actual descriptor");

            assert_ne!(retained.clone().into_referent(), reference.clone().into_referent(),
                "retaining a reference slot does not retain reached contents");

            assert_ne!(retained.into_referent().project(field).ownership_identity(), other.clone().borrowed().ownership_identity(),
                "descriptor preservation stops at the stored reference boundary");

            assert_ne!(updated.clone().project(data).computed_value(), &ExecutionCondition::boolean(true));

            assert_eq!(mask.frame(&mut state, &updated, &[], Some(&place), mutation, &Default::default()), updated,
                "repeated framing must stabilize");
        }
    }

    #[test]
    fn nested_owner_and_shared_alias_join_one_contents_snapshot() {
        let (_, sites) = crate::test_support::integer_expression_unit(BoundUnitId::new(0), 3);

        let scope = StorageProjection::TupleElement(SymbolOrdinal::new(0));
        let marker = StorageProjection::TupleElement(SymbolOrdinal::new(1));
        let operation = StorageProjection::TupleElement(SymbolOrdinal::new(2));
        let payload = StorageProjection::NullableValue;
        let nested = ExecutionCondition::new(crate::ExecutionConditionKind::Expression(sites[0]));
        let retained_marker = nested.clone().project(operation).project(payload).project(marker);
        let container = ExecutionCondition::new(crate::ExecutionConditionKind::Expression(sites[1]));
        let source = ExecutionCondition::owned_value(container.clone(), ExecutionCondition::constructed(container, [(scope, nested)].into()));

        assert_eq!(crate::execution_guarantees::owned_snapshot(&source, source.owner_identity().clone(),
            &mut { ExecutionCondition::WORK_LIMIT }), source, "retaining an owner does not move its existing nested producers");

        let place = ExecutionPlace::slot(0);
        let alias_place = ExecutionPlace::slot(1);
        let mut mask = ValuePreservation { descriptor: true, ..Default::default() };

        mask.at_mut(&[scope]).descriptor = true;
        mask.at_mut(&[scope, marker]).value = true;
        mask.at_mut(&[scope, operation]).discriminant = true;
        mask.at_mut(&[scope, operation]).descriptor = true;
        mask.at_mut(&[scope, operation, payload]).descriptor = true;
        mask.at_mut(&[scope, operation, payload, marker]).value = true;

        let framed = mask.apply(&source, Some(&place), StorageMutation::Operation(sites[2].into()));
        let alias = source.clone().project(scope).borrowed();
        let framed_alias = mask.children[&scope].apply(&alias, Some(&alias_place), StorageMutation::Operation(sites[2].into()));
        let predicate = crate::test_support::compiler_known_symbol::<bray_symbols::PredicateSymbolId>("ValidWrite");
        let substitution = crate::test_support::empty_substitution(predicate.into());

        let absent = ExecutionCondition::new(crate::ExecutionConditionKind::Literal(Arc::new(ConstantValueData::new(
            crate::test_support::error_type(), ConstantValueKind::NullableAbsent,
        ))));

        let held = |value: ExecutionCondition| {
            let selected = value.project(operation);

            ExecutionCondition::operation(BoundOperator::LogicalOr, vec![
                ExecutionCondition::operation(BoundOperator::Equal, vec![selected.clone(), absent.clone()]),
                ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(Arc::new(ExecutionCondition::predicate(predicate.into(), substitution,
                    vec![selected.project(payload).project(marker).borrowed()])))),
            ])
        };

        let mut left = ExecutionState::default();
        let mut right = ExecutionState::default();

        for (state, value, alias) in [(&mut left, source, alias), (&mut right, framed, framed_alias)] {
            let guarantee = held(value.clone().project(scope));

            state.carry_guarantee(value.clone().project(scope).project(operation).project(payload), guarantee.clone());
            guarantee.assume(true, &mut state.trusted_assumptions);
            state.assign(place.clone(), value.clone());
            state.assign(alias_place.clone(), alias);
            state.assign(ExecutionPlace::slot(2), retained_marker.clone());
        }

        for (state, is_absent) in [(&mut left, true), (&mut right, false)] {
            let selected = place.value_in(&state.current).expect("current predecessor").project(scope).project(operation);

            ExecutionCondition::operation(BoundOperator::Equal, vec![selected, absent.clone()])
                .assume(is_absent, &mut state.assumptions);
        }

        let untouched = Some(left.clone());
        let mut joined = Some(left);
        let boundary = super::super::merge::ExecutionJoin::Block(crate::analysis::id::AnalysisBlockId::from_slot(BoundUnitId::new(0), 1));

        super::super::merge::merge(&mut joined, &Some(right), boundary);

        let state = joined.expect("reachable owner join");
        let owned = place.value_in(&state.current).expect("current owner").project(scope);
        let borrowed = alias_place.value_in(&state.current).expect("current shared alias").into_referent();

        assert_eq!(owned.clone().project(marker).computed_value(), borrowed.clone().project(marker).computed_value());
        assert_eq!(owned.computed_value(), borrowed.computed_value(), "the nested object has one joined contents snapshot through both views");

        assert_eq!(owned.clone().project(operation).project(payload).project(marker).computed_value(),
            retained_marker.computed_value(), "joining an inactive path does not move the retained active payload");

        assert_eq!(held(owned).prove_trusted(&state.trusted_assumptions, &state.assumptions), Some(true),
            "joining both views must preserve the complete owner's guarantee");

        let mut joined = Some(state);
        let boundary = super::super::merge::ExecutionJoin::Block(crate::analysis::id::AnalysisBlockId::from_slot(BoundUnitId::new(0), 2));

        super::super::merge::merge(&mut joined, &untouched, boundary);

        let state = joined.expect("reachable outer join");
        let required = held(place.value_in(&state.current).expect("current owner").project(scope));

        assert_eq!(required.prove_trusted(&state.trusted_assumptions, &state.assumptions), Some(true),
            "the next join must preserve the same conditional guarantee");
    }

    #[test]
    fn selected_empty_ownership_survives_framing_and_both_join_boundaries() {
        let (_, sites) = crate::test_support::integer_expression_unit(BoundUnitId::new(0), 3);

        let place = ExecutionPlace::slot(2);
        let input = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(0)));
        let guard = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(1)));
        let field = StorageProjection::TupleElement(SymbolOrdinal::new(0));
        let origin = ExecutionCondition::new(crate::ExecutionConditionKind::Expression(sites[0]));

        let source = ExecutionCondition::owned_value(origin.clone(), ExecutionCondition::constructed(origin,
            [(field, input.clone())].into()));

        let conditional = Layout::case(guard.clone(), Layout::Transfer(Transfer::new(input.clone(), [field])
            .with_preservation(Mask::all())));

        let mut selected = ExecutionState::default();

        selected.owned_results.insert(source.clone(), conditional.clone());
        guard.clone().assume(true, &mut selected.assumptions);

        let mut mask = ValuePreservation { descriptor: true, value: true, ..Default::default() };
        let value = mask.frame(&mut selected, &source, &[], Some(&place), StorageMutation::Operation(sites[0].into()), &Default::default());

        selected.assumptions.clear();

        assert_eq!(selected.owned_result(&value), conditional,
            "a branch-local proof cannot make selected ownership unconditional");

        guard.clone().assume(false, &mut selected.assumptions);

        assert!(selected.owned_result(&value).is_empty(), "the other branch cannot claim the selected input");

        let mut states = Vec::new();

        for (index, unchanged) in [true, false].into_iter().enumerate() {
            let mut state = ExecutionState::default();

            state.owned_results.insert(input.clone(), Layout::Transfer(Transfer::new(input.clone(), []).with_preservation(Mask::all())));
            state.owned_results.insert(source.clone(), conditional.clone());
            guard.clone().assume(false, &mut state.assumptions);

            let mut mask = ValuePreservation { descriptor: true, value: unchanged, ..Default::default() };

            mask.at_mut(&[field]).descriptor = true;

            let value = mask.frame(&mut state, &source, &[], Some(&place), StorageMutation::Operation(sites[index].into()), &Default::default());

            state.assumptions.clear();
            assert!(state.owned_result(&source).is_empty(), "the original selected snapshot cannot revive after its selector expires");
            assert!(state.owned_result(&value).is_empty(), "a retained inactive child is no ownership proof");
            state.assign(place.clone(), value.clone());
            states.push((state, value));
        }

        let mut joined = Some(states[0].0.clone());

        super::super::merge::merge(&mut joined, &Some(states[1].0.clone()), super::super::merge::ExecutionJoin::Boundary);

        let mut current = joined.expect("reachable current-value join");
        let value = place.value_in(&current.current).expect("joined value");

        assert!(current.owned_result(&value).is_empty(), "current-value join retains explicit no-transfer information");

        let returned = super::super::joins::merge_returned(&mut current, &states[1].0, &value, &states[1].1,
            &ExecutionCondition::new(crate::ExecutionConditionKind::Expression(sites[2])), sites[2], None);

        assert!(current.owned_result(&returned).is_empty(), "result publication retains explicit no-transfer information");
    }

    #[test]
    fn framing_joined_ownership_keeps_only_retained_actual_components() {
        let input = |ordinal| ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(ordinal)));
        let kept = StorageProjection::TupleElement(SymbolOrdinal::new(0));
        let changed = StorageProjection::TupleElement(SymbolOrdinal::new(1));
        let origin = input(3);

        let source = ExecutionCondition::constructed(origin.clone(), [
            (kept, origin.clone().project(kept)),
            (changed, origin.project(changed)),
        ].into());

        let ownership = Layout::all([
            Layout::Transfer(Transfer::new(input(0), []).with_preservation(Mask::all())),
            Layout::Transfer(Transfer::new(input(1), [kept]).with_preservation(Mask::all())),
            Layout::Transfer(Transfer::new(input(2), [changed]).with_preservation(Mask::all())),
        ]);

        let mut state = ExecutionState::default();

        state.owned_results.insert(source.clone(), ownership.clone());

        let mut mask = ValuePreservation { descriptor: true, ..Default::default() };

        mask.at_mut(&[kept]).value = true;

        let (_, sites) = crate::test_support::integer_expression_unit(BoundUnitId::new(0), 1);

        let mutation = StorageMutation::Operation(sites[0].into());
        let place = ExecutionPlace::slot(3);
        let next = mask.frame(&mut state, &source, &[], Some(&place), mutation, &Default::default());
        let retained = state.owned_result(&next);

        assert_eq!(retained.transfers().count(), 2);

        let root = retained.transfers().find(|transfer| transfer.output().is_empty()).expect("retained aggregate identity");

        assert!(!root.preservation().preserves_value());
        assert!(root.preservation().projected(&kept).preserves_value());
        assert!(!root.preservation().projected(&changed).preserves_value());
        assert!(retained.transfers().any(|transfer| transfer.input() == input(1) && transfer.preservation().preserves_value()));
        assert_eq!(state.owned_result(&source), ownership, "framing cannot rewrite a prior snapshot");

        let replay = mask.frame(&mut state, &next, &[], Some(&place), mutation, &Default::default());

        assert_eq!(state.owned_result(&replay), retained, "repeated physical framing stabilizes");

        let mut overwritten = ValuePreservation { descriptor: true, ..Default::default() };
        let final_value = overwritten.frame(&mut state, &next, &[], Some(&place), mutation, &Default::default());

        assert_eq!(state.owned_result(&final_value).transfers().count(), 1, "a later overwrite retires the old child authority");
    }

    #[test]
    fn retained_discriminants_keep_tags_without_payload_data_or_authority() {
        let place = ExecutionPlace::slot(0);
        let owner = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::initial(&place)));
        let absent = ExecutionCondition::new(crate::ExecutionConditionKind::Literal(Arc::new(ConstantValueData::new(crate::test_support::error_type(), ConstantValueKind::NullableAbsent))));
        let payload = StorageProjection::NullableValue;

        let (_, sites) = crate::test_support::integer_expression_unit(BoundUnitId::new(0), 1);

        let mutation = StorageMutation::Operation(sites[0].into());
        let mask = ValuePreservation { discriminant: true, ..Default::default() };
        let presence = |value| ExecutionCondition::operation(BoundOperator::NotEqual, vec![value, absent.clone()]);

        for source in [absent.clone(), owner.clone().present(), owner.clone()] {
            let updated = mask.apply(&source, Some(&place), mutation);

            assert_eq!(presence(updated.clone()), presence(source.clone()));
            assert_ne!(updated.clone().project(payload), owner);

            assert!(ExecutionState::default().owned_values(&updated)
                .all(|value| value.ownership_identity().is_none()));

            assert_eq!(mask.apply(&updated, Some(&place), mutation), updated);
            assert_ne!(presence(ValuePreservation::default().apply(&source, Some(&place), mutation)), presence(source));
        }

        let mut payload_mask = ValuePreservation { discriminant: true, ..Default::default() };

        payload_mask.at_mut(&[payload]).value = true;

        assert_eq!(payload_mask.apply(&owner, Some(&place), mutation), owner,
            "a nullable's retained tag and complete payload retain its whole value");

        assert_eq!(payload_mask.contents_preservation(), bray_symbols::DependencyValuePreservation::all());

        payload_mask.at_mut(&[payload]).value = false;
        payload_mask.at_mut(&[payload, StorageProjection::TupleElement(SymbolOrdinal::new(0))]).value = true;

        let framed = payload_mask.apply(&owner, Some(&place), mutation);
        let conditions = Default::default();
        let cache = crate::execution_guarantees::ExecutionProofCache::default();
        let conditions = cache.ordinary_proof(&conditions);

        let joined = crate::execution_guarantees::common_components(&owner, &framed,
            Some(ExecutionCondition::result()), (&conditions, &conditions), &mut Vec::new(),
            &mut { ExecutionCondition::WORK_LIMIT });

        let moved = crate::execution_guarantees::owned_snapshot(&framed,
            ExecutionCondition::result(), &mut { ExecutionCondition::WORK_LIMIT });

        for value in [joined, moved] {
            assert_eq!(presence(value.clone()), presence(owner.clone()), "retained nullable tags survive joins and owner transfer");

            let marker = StorageProjection::TupleElement(SymbolOrdinal::new(0));

            assert_ne!(value.clone().project(payload).project(marker), ExecutionCondition::unknown(), "joining a framed nullable owner preserves its retained payload marker");
            assert_ne!(value.project(payload), owner.clone().project(payload), "retaining a tag does not restore old payload contents");
        }

        for source in [owner.clone(), ExecutionCondition::owned_value(owner.clone(), owner.clone())] {
            let join = |left: &ExecutionCondition, right: &ExecutionCondition| crate::execution_guarantees::common_components(
                left, right, Some(ExecutionCondition::result()), (&conditions, &conditions), &mut Vec::new(),
                &mut { ExecutionCondition::WORK_LIMIT });

            let mut joined = join(&source, &payload_mask.apply(&source, Some(&place), mutation));

            for _ in 0..3 {
                let updated = payload_mask.apply(&joined, Some(&place), mutation);

                joined = join(&joined, &updated);
                joined = join(&joined, &source);

                let marker = joined.clone().project(payload).project(StorageProjection::TupleElement(SymbolOrdinal::new(0)));

                assert_ne!(marker, ExecutionCondition::unknown(), "repeated framing and joining cannot erase a physically retained payload marker: {joined:?}");
            }

            assert_eq!(join(&joined, &payload_mask.apply(&joined, Some(&place), mutation)), joined, "retained payload analysis stabilizes");
        }

        let variant = bray_symbols::UnionVariantSymbolId::from_symbol_id(bray_symbols::SymbolId::new(902));

        for source in [ExecutionCondition::new(crate::ExecutionConditionKind::Tagged(variant, Arc::new(owner.clone()))), owner.clone()] {
            let updated = mask.apply(&source, Some(&place), mutation);

            assert_eq!(updated.clone().matches_variant(variant), source.clone().matches_variant(variant));
            assert_eq!(updated.known_variant(), source.known_variant());

            assert!(ExecutionState::default().owned_values(&updated)
                .all(|value| value.ownership_identity().is_none()));

            assert_eq!(mask.apply(&updated, Some(&place), mutation), updated);

            let moved = crate::execution_guarantees::owned_snapshot(&updated,
                ExecutionCondition::result(), &mut { ExecutionCondition::WORK_LIMIT });

            assert_eq!(moved.matches_variant(variant), source.clone().matches_variant(variant));

            if matches!(updated.kind(), crate::ExecutionConditionKind::Discriminant(_)) {
                let joined = crate::execution_guarantees::common_components(&source, &updated,
                    Some(ExecutionCondition::result()), (&conditions, &conditions), &mut Vec::new(),
                    &mut { ExecutionCondition::WORK_LIMIT });

                assert_eq!(joined.matches_variant(variant), source.clone().matches_variant(variant),
                    "a physically retained union tag survives a join");
            }
        }

        let replaced = ExecutionCondition::new(crate::ExecutionConditionKind::PostState(mutation, Arc::new(owner.clone())));

        assert_eq!(owner.common_retained_discriminant(&replaced.discriminant()), None,
            "a different snapshot cannot preserve an older tag");

    }

    #[test]
    fn framing_a_lifted_payload_does_not_claim_the_whole_nullable_input() {
        let place = ExecutionPlace::slot(0);
        let input = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::initial(&place)));
        let mut state = ExecutionState::default();

        state.owned_results.insert(input.clone(), DependencyOwnedResult::Transfer(
            DependencyOwnedTransfer::new(input.clone(), []),
        ));

        let (_, sites) = crate::test_support::integer_expression_unit(BoundUnitId::new(0), 1);

        let mutation = StorageMutation::Operation(sites[0].into());
        let mut mask = ValuePreservation { descriptor: true, discriminant: true, ..Default::default() };

        mask.at_mut(&[StorageProjection::NullableValue]).value = true;

        let lifted = mask.apply(&input.clone().present(), Some(&place), mutation);
        let transfers = state.owned_result(&lifted);
        let transfers = transfers.transfers().collect::<Vec<_>>();

        assert_eq!(transfers.len(), 1);
        assert_eq!(transfers[0].input(), input);
        assert_eq!(transfers[0].output(), &[StorageProjection::NullableValue]);

        let retained = mask.apply(&input, Some(&place), mutation);

        assert!(state.owned_result(&retained).transfers().any(|transfer| transfer.output().is_empty()),
            "an actual nullable input keeps its existing whole-owner context");
    }

    #[test]
    fn mutation_retains_an_existing_owned_context_without_retaining_joined_contents() {
        let place = ExecutionPlace::slot(0);
        let owner = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::initial(&place)));
        let join = crate::ExecutionJoinSite::Block(BoundUnitId::new(0), 1);
        let previous = ExecutionCondition::new(crate::ExecutionConditionKind::Joined(join, place.clone()));

        let (_, sites) = crate::test_support::integer_expression_unit(BoundUnitId::new(0), 2);

        let mutation = StorageMutation::Operation(sites[0].into());
        let mut mask = ValuePreservation::default();
        let fresh = ExecutionCondition::new(crate::ExecutionConditionKind::Expression(sites[1]));

        let term = crate::test_support::semantic_values()
            .intern_constant_term(bray_symbols::ConstantTermData::CallableArgument(SymbolOrdinal::new(0)))
            .expect("the extraction's formal input");

        for source in [owner.clone(), ExecutionCondition::owned_value(owner.clone(), previous.clone()), fresh] {
            let mut state = ExecutionState::default();

            let layout = if matches!(source.kind(), crate::ExecutionConditionKind::Expression(_)) {
                DependencyOwnedResult::default()
            } else {
                DependencyOwnedResult::Transfer(
                    DependencyOwnedTransfer::new(owner.clone(), []),
                )
            };

            state.owned_results.insert(source.clone(), layout.clone());

            let updated = mask.frame(&mut state, &source, &[], Some(&place), mutation, &Default::default());

            assert_eq!(updated.ownership_identity(), source.ownership_identity());
            assert_eq!(updated.computed_value(), &ExecutionCondition::post_state(mutation, source.owner_identity().clone()));
            assert_ne!(updated.computed_value(), &previous);
            assert_ne!(updated.computed_value(), &owner);
            assert_eq!(mask.frame(&mut state, &updated, &[], Some(&place), mutation, &Default::default()), updated);
            assert_eq!(state.owned_result(&source), layout, "framing leaves the prior snapshot intact");

            let child = StorageProjection::TupleElement(SymbolOrdinal::new(0));
            let parent = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(9)));
            let nested = ExecutionCondition::constructed(parent, [(child, source.clone())].into());
            let mut nested_mask = ValuePreservation::default();

            nested_mask.at_mut(&[child]);

            let nested = nested_mask.frame(&mut state, &nested, &[], Some(&place), mutation, &Default::default()).project(child);

            assert_eq!(nested.ownership_identity(), source.ownership_identity(), "in-place framing preserves the existing role at every visited component");
            assert_eq!(nested.computed_value(), updated.computed_value());

            let mut extraction = state.clone();

            extraction.entries.insert(sites[0].into(), crate::ExecutionCallEvidence {
                outputs: Default::default(),
                extracted_values: [(term, source.clone())].into(),
                ..Default::default()
            }.into());

            let moved = extraction.extracted_input_snapshots(mutation, None);
            let vacated = mask.frame(&mut extraction, &source, &[], Some(&place), mutation, &moved);

            assert_ne!(vacated.ownership_identity(), source.ownership_identity(),
                "a vacated slot cannot keep the moved owner's authority");

            assert_eq!(vacated.computed_value(), &ExecutionCondition::post_state(mutation, source.owner_identity().clone()));

            assert_eq!(mask.frame(&mut extraction, &vacated, &[], Some(&place), mutation, &moved), vacated,
                "replaying extraction must stabilize without restoring the prior owner");

            assert!(extraction.owned_result(&vacated).is_empty(), "the vacated value cannot inherit the moved formal lineage");
            assert_eq!(extraction.owned_result(&source), layout, "the returned snapshot keeps its own lineage");
        }

        let formal = ExecutionPlace::from(bray_bound_tree::BoundReferenceTarget::Surface(
            bray_symbols::CallableParameterSymbolId::from_symbol_id(bray_symbols::SymbolId::new(0)).into(),
        ));

        let source = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::initial(&formal)))
            .project(StorageProjection::TupleElement(SymbolOrdinal::new(0)));

        for (extracted, known_empty) in [(false, false), (true, false), (true, true)] {
            let mut state = ExecutionState::default();

            if known_empty {
                state.owned_results.insert(source.clone(), Default::default());
            }

            if extracted {
                state.entries.insert(sites[0].into(), crate::ExecutionCallEvidence {
                    outputs: Default::default(),
                    extracted_values: [(term, source.clone())].into(),
                    ..Default::default()
                }.into());
            }

            let moved = state.extracted_input_snapshots(mutation, None);
            let next = mask.frame(&mut state, &source, &[], Some(&place), mutation, &moved);
            let returned = state.owned_result(&source);

            assert_eq!(returned.is_empty(), !extracted || known_empty,
                "only a checked extraction can retain an unrecorded borrowed formal origin");

            assert!(returned.transfers().all(|transfer| transfer.input() == source));
            assert!(state.owned_result(&next).is_empty(), "replacement contents cannot inherit the extracted origin");
        }
    }

    #[test]
    fn same_owner_mutation_observations_agree_across_alias_places_without_retaining_old_contents() {
        let input = |ordinal| ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(ordinal)));
        let owner = input(0);
        let source = owner.clone().borrowed();
        let aliases = [1, 2].map(|ordinal| ExecutionPlace::slot(ordinal));

        let (_, sites) = crate::test_support::integer_expression_unit(BoundUnitId::new(0), 2);

        let mutation = StorageMutation::Operation(sites[0].into());
        let mask = ValuePreservation { descriptor: true, ..Default::default() };
        let predicate = bray_symbols::PredicateSymbolId::from_symbol_id(bray_symbols::SymbolId::new(900));
        let substitution = crate::test_support::empty_substitution(predicate.into());
        let condition = |value| ExecutionCondition::predicate(predicate.into(), substitution, vec![value]);
        let left = mask.apply(&source, Some(&aliases[0]), mutation);
        let right = mask.apply(&source, Some(&aliases[1]), mutation);

        assert_eq!(left.ownership_identity(), source.ownership_identity());
        assert_eq!(right.ownership_identity(), source.ownership_identity());
        assert_ne!(condition(left.clone()), condition(source.clone()), "owner retention cannot retain old contents");

        assert_ne!(condition(left.clone()), condition(mask.apply(&input(3).borrowed(), Some(&aliases[0]), mutation)),
            "distinct owners do not share a mutation observation");

        assert_ne!(condition(left.clone()), condition(mask.apply(&source, Some(&aliases[0]), StorageMutation::Operation(sites[1].into()))),
            "distinct mutations produce distinct contents");

        assert_eq!(mask.apply(&left, Some(&aliases[0]), mutation), left, "replay must stabilize");
        assert_eq!(condition(left), condition(right), "one mutated owner has one contents observation through both aliases");
    }

    #[test]
    fn preserving_a_copied_descriptor_keeps_its_value_origin_without_old_contents() {
        let place = ExecutionPlace::slot(0);
        let origin = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(1)));
        let context = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::initial(&place)));
        let copied = ExecutionCondition::scalar_observation(context.clone(), origin.clone());

        let (_, sites) = crate::test_support::integer_expression_unit(BoundUnitId::new(0), 1);

        let mutation = StorageMutation::Operation(sites[0].into());
        let mask = ValuePreservation { descriptor: true, ..Default::default() };

        let updated = mask.apply(&copied, Some(&place), mutation);

        assert_eq!(updated.storage_contents().map(|(owner, _)| owner), Some(&context));
        assert_eq!(updated.copied_value().owner_identity(), &origin);
        assert_eq!(updated.computed_value(), &ExecutionCondition::post_state(mutation, origin));

        assert!(ExecutionState::default().owned_values(&updated)
            .all(|value| value.ownership_identity().is_none()));
    }

    #[test]
    fn repeated_effects_keep_actual_nested_owners_and_only_unchanged_data() {
        let root = ExecutionPlace::slot(0);
        let owner = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(1)));
        let marker = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(2)));
        let child = StorageProjection::TupleElement(SymbolOrdinal::new(0));
        let progress = StorageProjection::TupleElement(SymbolOrdinal::new(1));

        let mut value = ExecutionCondition::constructed(ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::initial(&root))), [
            (child, ExecutionCondition::constructed(owner.clone(), [(child, marker.clone())].into())),
            (progress, ExecutionCondition::boolean(true)),
        ].into());

        let mut mask = ValuePreservation::default();

        mask.descriptor = true;
        mask.at_mut(&[child]).descriptor = true;
        mask.at_mut(&[child, child]).value = true;

        let (_, sites) = crate::test_support::integer_expression_unit(BoundUnitId::new(0), 2);

        for site in sites {
            value = mask.apply(&value, Some(&root), StorageMutation::Operation(BoundExecutionSite::from(site)));

            let retained = value.clone().project(child);

            assert_eq!(retained.owner_identity(), &owner);
            assert_eq!(retained.project(child), marker);
            assert_ne!(value.clone().project(progress), ExecutionCondition::boolean(true));
        }
    }
    #[test]
    fn framing_a_loan_retains_field_data_without_storing_a_field_loan() {
        let root = ExecutionPlace::slot(0);
        let owner = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::initial(&root)));
        let field = StorageProjection::TupleElement(SymbolOrdinal::new(0));
        let source = owner.clone().borrowed();
        let mut mask = ValuePreservation { descriptor: true, ..Default::default() };

        mask.at_mut(&[field]).value = true;

        let (_, sites) = crate::test_support::integer_expression_unit(BoundUnitId::new(0), 1);

        let updated = mask.apply(&source, Some(&root), StorageMutation::Operation(sites[0].into()));
        let data = updated.clone().into_referent().project(field);

        assert_eq!(data, owner.project(field));
        assert_eq!(updated.ownership_identity(), source.ownership_identity());
    }
}
