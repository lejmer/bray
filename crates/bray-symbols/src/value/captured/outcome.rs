use std::sync::Arc;

use super::super::{ConstantTermId, DependencyProjection};

use super::failure::CapturedFailureOutcome;
use super::rows::{common_bindings, common_cell_changes, normalize_references, reference_origins, stored_dependencies};
use super::template::{CapturedCallable, CapturedValueOperation, CapturedValueTemplate};

/// A storage effect in one ID space.
pub type StorageEffect<I> =
    <super::super::DependencyStorageEffect as crate::SemanticValue<crate::SymbolIds>>::Mapped<I>;

/// The values and effects of one normal exit, in one ID space.
pub type NormalOutcome<I> = <CapturedValueOutcome as crate::SemanticValue<crate::SymbolIds>>::Mapped<I>;

/// The effects and report of one abnormal exit, in one ID space.
pub type FailureOutcome<I> = <CapturedFailureOutcome as crate::SemanticValue<crate::SymbolIds>>::Mapped<I>;

/// A possible effect of one exit with the path condition that holds wherever it happened. An effect without one can
/// happen on every path to the exit.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, crate::SemanticValue)]
#[semantic(instance(Effect = crate::DependencyStorageEffect<crate::DependencySubject<I>, crate::DependencyProjection<I>, I::Ty, I::CallableInstance, I::ImplementationRequirement>, Guard = I::ConstantTerm))]
#[semantic(family = Dependency)]
pub struct GuardedEffect<Effect = super::super::DependencyStorageEffect, Guard = ConstantTermId> {
    /// The effect.
    pub effect: Effect,
    /// Its path condition.
    pub guard: Option<Guard>,
}

impl<Effect, Guard> GuardedEffect<Effect, Guard> {
    /// An effect that can happen on every path.
    pub const fn unconditional(effect: Effect) -> Self {
        Self { effect, guard: None }
    }
}

/// The dependencies of a report held in the produced value at a normal exit.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, crate::SemanticValue)]
#[semantic(instance(Subject = crate::DependencySubject<I>, Report = crate::ReportRequirement<I>))]
#[semantic(family = Dependency)]
pub struct CapturedReportPayload<Subject = super::super::DependencySubject, Report = super::super::ReportRequirement> {
    /// Checked storage path of the report in the produced value.
    pub destination: Subject,
    /// Portable requirements retained by that payload.
    #[semantic(set)]
    pub requirements: Arc<[Report]>,
    /// Every possible dependency of this payload is represented.
    pub complete: bool,
}

/// Values produced together on one feasible normal exit.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, crate::SemanticValue)]
#[semantic(instance(Subject = crate::DependencySubject<I>, Input = I::ConstantTerm, Projection = crate::DependencyProjection<I>, Static = crate::StaticReferenceSelection<I>, Guard = I::ConstantTerm, OwnedProjection = crate::ConstantProjectionKind<I>, Callee = crate::CapturedCallable<I::CallableInstance, I::Ty, I::ImplementationRequirement, I::ImplementationInstance>, Variant = I::Symbol<crate::UnionVariantSymbolId>, Report = crate::ReportRequirement<I>, Effect = crate::DependencyStorageEffect<crate::DependencySubject<I>, crate::DependencyProjection<I>, I::Ty, I::CallableInstance, I::ImplementationRequirement>, WitnessSubject = crate::DependencySubject<I>))]
#[semantic(family = Dependency)]
pub struct CapturedValueOutcome<
    Subject = super::super::DependencySubject,
    Input = ConstantTermId,
    Projection = DependencyProjection,
    Static = crate::StaticReferenceSelection,
    Guard = Input,
    OwnedProjection = super::super::ConstantProjectionKind,
    Callee = CapturedCallable,
    Variant = crate::UnionVariantSymbolId,
    Report = super::super::ReportRequirement,
    Effect = super::super::DependencyStorageEffect,
    WitnessSubject = super::super::DependencySubject,
> {
    /// The report produced on this exit, including any storage dependencies it carries.
    #[semantic(set)]
    pub report: Option<Arc<[Report]>>,
    /// Explicit report payloads held in this exit's produced values.
    #[semantic(set)]
    pub report_payloads: Arc<[CapturedReportPayload<Subject, Report>]>,
    /// Possible transitions on paths reaching this exit, each with the path condition that holds wherever it
    /// happened. A transition without one can happen on every path.
    #[semantic(set)]
    pub effects: Arc<[GuardedEffect<Effect, Guard>]>,
    /// Exact typed cell updates established on this exit.
    #[semantic(set)]
    pub cell_changes: Option<Arc<[Effect]>>,
    /// Checked guarantees and the returned owners supporting them on this exit.
    #[semantic(set)]
    pub carriers: Arc<[super::super::DependencyWitnessCarrier<Projection, Guard, WitnessSubject>]>,
    /// Transfers of existing input ownership on this exit, sharing its guard and result.
    pub ownership: super::super::DependencyOwnedResult<OwnedProjection, Guard>,
    /// Reference descriptors and their actual origins on this exit.
    #[semantic(set)]
    pub references: Arc<[super::super::DependencyBorrowRelation<Subject, Projection>]>,
    /// Remaining storage dependencies and their completeness on this exit.
    #[semantic(set)]
    pub stored_values: Arc<[super::super::DependencyStoredValue<Subject>]>,
    /// Payload subtrees known to be inactive on this exit.
    #[semantic(set)]
    pub inactive_payloads: Arc<[Subject]>,
    /// Ordinary entry or result-shape condition. An absent guard is feasible unconditionally.
    pub guard: Option<Guard>,
    /// Writes established on this exit. An unknown value still establishes a write.
    /// An omitted destination supplies no write guarantee.
    #[expect(
        clippy::type_complexity,
        reason = "the SemanticValue derive reads the structure of this field from its spelled type, so an alias would hide it"
    )]
    #[semantic(set)]
    pub bindings: Arc<[(Subject, CapturedValueTemplate<Input, Projection, Static, Callee, Variant>)]>,
}

impl CapturedValueOutcome {
    /// Whole contents established for a callable root by this outcome.
    pub fn root_binding(&self, root: super::super::DependencySubjectRoot) -> Option<&CapturedValueTemplate> {
        self.bindings.iter().find_map(|(subject, value)| {
            (subject.subject_root() == root && subject.projections().is_empty()).then_some(value)
        })
    }

    /// Exact tag carried by a produced union value, when the row establishes it.
    pub fn result_variant(&self) -> Option<crate::UnionVariantSymbolId> {
        let mut value = self.root_binding(super::super::DependencySubjectRoot::Result)?;

        loop {
            match value {
                CapturedValueTemplate::Tagged(variant, _) => return Some(*variant),
                CapturedValueTemplate::Aggregate { base, .. } => value = base,
                CapturedValueTemplate::Operation(
                    CapturedValueOperation::Owned | CapturedValueOperation::Scalar,
                    inputs,
                ) => value = &inputs[1],
                CapturedValueTemplate::Operation(CapturedValueOperation::Inline, inputs) => value = &inputs[0],
                _ => return None,
            }
        }
    }
}

impl<
    Subject,
    Input,
    Projection,
    Static,
    Guard,
    OwnedProjection,
    Callee: Eq,
    Variant: Eq,
    Report,
    Effect,
    WitnessSubject,
>
    CapturedValueOutcome<
        Subject,
        Input,
        Projection,
        Static,
        Guard,
        OwnedProjection,
        Callee,
        Variant,
        Report,
        Effect,
        WitnessSubject,
    >
where
    Subject: Ord,
    Input: Eq,
    Projection: Eq,
    Static: Eq,
{
    /// Retains the report accompanying this normal result.
    pub fn with_report(mut self, report: Option<Arc<[Report]>>) -> Self {
        self.report = report;

        self
    }

    /// Retains the selected result's actual report payloads.
    pub fn with_report_payloads(
        mut self,
        payloads: impl IntoIterator<Item = CapturedReportPayload<Subject, Report>>,
    ) -> Self
    where
        Report: Clone + Ord,
    {
        let mut payloads = payloads.into_iter().collect::<Vec<_>>();

        payloads.sort_unstable_by(|left, right| left.destination.cmp(&right.destination));

        payloads.dedup_by(|next, current| {
            if next.destination != current.destination {
                return false;
            }

            current.requirements = bray_base::sorted_unique_shared_slice(
                current.requirements.iter().chain(next.requirements.iter()).cloned(),
            );

            current.complete &= next.complete;

            true
        });

        self.report_payloads = payloads.into();

        self
    }

    /// Records exact typed cell changes that survive this outcome.
    pub fn with_cell_changes(mut self, cell_changes: Option<Arc<[Effect]>>) -> Self {
        self.cell_changes = cell_changes;

        self
    }

    /// Records the possible transition prefix of this exit.
    pub fn with_effects(mut self, effects: impl IntoIterator<Item = GuardedEffect<Effect, Guard>>) -> Self
    where
        Effect: Ord,
        Guard: Ord,
    {
        self.effects = super::rows::guarded_effects(effects);

        self
    }

    /// Attaches only guarantees established by this exit.
    pub fn with_carriers(
        mut self,
        carriers: impl IntoIterator<Item = super::super::DependencyWitnessCarrier<Projection, Guard, WitnessSubject>>,
    ) -> Self
    where
        Projection: Ord,
        Guard: Ord,
        WitnessSubject: Ord,
    {
        self.carriers = bray_base::sorted_unique_shared_slice(carriers);

        self
    }

    /// Attaches the complete ownership layout established by this exit.
    pub fn with_ownership(mut self, ownership: super::super::DependencyOwnedResult<OwnedProjection, Guard>) -> Self {
        self.ownership = ownership;

        self
    }

    /// Attaches the same exit's resolved physical observations.
    pub fn with_storage(
        mut self,
        references: impl IntoIterator<Item = super::super::DependencyBorrowRelation<Subject, Projection>>,
        stored_values: impl IntoIterator<Item = super::super::DependencyStoredValue<Subject>>,
    ) -> Self
    where
        Subject: Clone,
        Projection: Ord,
    {
        self.references = normalize_references(references);
        self.stored_values = super::super::DependencyStoredValue::normalize(stored_values);

        self
    }

    /// Records inactive payloads directly from the producing exit.
    pub fn with_inactive_payloads(mut self, payloads: impl IntoIterator<Item = Subject>) -> Self {
        self.inactive_payloads = bray_base::sorted_unique_shared_slice(payloads);

        self
    }

    /// Binds all writes of one exit. Aliased destinations retain only a common value.
    pub fn new(
        guard: Option<Guard>,
        bindings: impl IntoIterator<Item = (Subject, CapturedValueTemplate<Input, Projection, Static, Callee, Variant>)>,
    ) -> Self {
        let mut writes = std::collections::BTreeMap::new();

        for (destination, value) in bindings {
            match writes.entry(destination) {
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(value);
                }
                std::collections::btree_map::Entry::Occupied(mut entry) if entry.get() != &value => {
                    entry.insert(CapturedValueTemplate::Unknown);
                }
                _ => {}
            }
        }

        Self {
            guard,
            report: None,
            report_payloads: Arc::default(),
            effects: Arc::default(),
            cell_changes: None,
            carriers: Arc::default(),
            bindings: writes.into_iter().collect(),
            ownership: Default::default(),
            references: Arc::default(),
            stored_values: Arc::default(),
            inactive_payloads: Arc::default(),
        }
    }
}

impl<
    Subject: Ord + Clone,
    Input: Ord + Clone,
    Projection: Ord + Clone,
    Static: Ord + Clone,
    Guard: Ord + Copy,
    OwnedProjection: Ord + Clone,
    Callee: Ord + Clone,
    Variant: Ord + Clone,
    Report: Ord + Clone,
    Effect: Ord + Clone,
    WitnessSubject: Ord + Clone,
>
    CapturedValueOutcome<
        Subject,
        Input,
        Projection,
        Static,
        Guard,
        OwnedProjection,
        Callee,
        Variant,
        Report,
        Effect,
        WitnessSubject,
    >
{
    /// Restores the canonical form after a mapping that can merge distinct values, such as a
    /// substitution.
    pub fn canonical(self) -> Self {
        Self::new(self.guard, self.bindings.iter().cloned())
            .with_report(self.report)
            .with_report_payloads(self.report_payloads.iter().cloned())
            .with_effects(self.effects.iter().cloned())
            .with_cell_changes(self.cell_changes)
            .with_carriers(self.carriers.iter().cloned())
            .with_ownership(self.ownership.canonical())
            .with_storage(self.references.iter().cloned(), self.stored_values.iter().cloned())
            .with_inactive_payloads(self.inactive_payloads.iter().cloned())
    }

    /// Guarantees every listed exit establishes on the same owner.
    pub fn common_carriers(
        rows: &[Self],
    ) -> Arc<[super::super::DependencyWitnessCarrier<Projection, Guard, WitnessSubject>]> {
        super::super::DependencyWitnessCarrier::common(rows.iter().map(|row| &row.carriers))
    }

    /// Returns ownership across all normal exits for consumers operating before exit selection.
    pub fn ownership_layout(rows: &[Self]) -> super::super::DependencyOwnedResult<OwnedProjection, Guard> {
        super::super::DependencyOwnedResult::choice(rows.iter().map(|row| match &row.guard {
            Some(guard) => super::super::DependencyOwnedResult::case(*guard, row.ownership.clone()),
            None => row.ownership.clone(),
        }))
    }

    /// Joins the established reference origins for callers that cannot select an exit.
    pub fn reference_origins<'a>(
        rows: impl IntoIterator<Item = &'a Self>,
        contains: impl Fn(&Subject, &Subject) -> bool,
    ) -> Arc<[super::super::DependencyBorrowRelation<Subject, Projection>]>
    where
        Self: 'a,
    {
        reference_origins(rows, contains)
    }

    /// Joins known stored dependencies without treating a missing active slot as independent.
    pub fn stored_dependencies<'a>(
        rows: impl IntoIterator<Item = &'a Self>,
        contains: impl Fn(&Subject, &Subject) -> bool,
    ) -> Arc<[super::super::DependencyStoredValue<Subject>]>
    where
        Self: 'a,
    {
        stored_dependencies(rows, contains)
    }

    /// Retains inactive subtrees established by every feasible normal exit.
    pub fn common_inactive_payloads<'a>(
        rows: impl IntoIterator<Item = &'a Self>,
        contains: impl Fn(&Subject, &Subject) -> bool,
    ) -> Arc<[Subject]>
    where
        Self: 'a,
    {
        let mut rows = rows.into_iter();

        let Some(first) = rows.next() else {
            return Arc::new([]);
        };

        let Some(second) = rows.next() else {
            return Arc::clone(&first.inactive_payloads);
        };

        let rows = [first, second].into_iter().chain(rows).collect::<Vec<_>>();

        bray_base::sorted_unique_shared_slice(
            rows.iter()
                .flat_map(|row| row.inactive_payloads.iter())
                .filter(|payload| {
                    rows.iter()
                        .all(|row| row.inactive_payloads.iter().any(|ancestor| contains(ancestor, payload)))
                })
                .cloned(),
        )
    }

    /// Joins possible reports across normal exits, retaining independent reports.
    pub fn possible_report<'a>(rows: impl IntoIterator<Item = &'a Self>) -> Option<Arc<[Report]>>
    where
        Self: 'a,
    {
        let mut reports = rows.into_iter().filter_map(|row| row.report.as_ref());
        let first = reports.next()?;

        if let Some(second) = reports.next() {
            Some(bray_base::sorted_unique_shared_slice(
                first
                    .iter()
                    .chain(second.iter())
                    .chain(reports.flat_map(|report| report.iter()))
                    .cloned(),
            ))
        } else {
            Some(Arc::clone(first))
        }
    }

    /// Whether this row accounts for all support of a report at the checked path.
    pub fn accounts_for_report_payload(
        &self,
        destination: &Subject,
        contains: impl Fn(&Subject, &Subject) -> bool,
    ) -> bool {
        match self
            .report_payloads
            .binary_search_by(|payload| payload.destination.cmp(destination))
        {
            Ok(index) => self.report_payloads[index].complete,
            Err(_) => self.inactive_payloads.iter().any(|payload| contains(payload, destination)),
        }
    }

    fn joined_report_payloads(
        rows: &[Self],
        contains: impl Fn(&Subject, &Subject) -> bool,
    ) -> Arc<[CapturedReportPayload<Subject, Report>]> {
        use std::collections::{BTreeMap, BTreeSet};

        let mut payloads = BTreeMap::<_, BTreeSet<_>>::new();

        for row in rows {
            for payload in &*row.report_payloads {
                payloads
                    .entry(&payload.destination)
                    .or_default()
                    .extend(payload.requirements.iter().cloned());
            }
        }

        payloads
            .into_iter()
            .map(|(destination, requirements)| {
                let complete = rows.iter().all(|row| row.accounts_for_report_payload(destination, &contains));

                CapturedReportPayload {
                    destination: destination.clone(),
                    requirements: requirements.into_iter().collect(),
                    complete,
                }
            })
            .collect()
    }

    /// Widens successive approximations of reachable exits at a fixed point.
    /// An unspecified normal outcome supplies no guaranteed writes.
    pub fn join_reachable(left: &[Self], right: &[Self], contains: impl Fn(&Subject, &Subject) -> bool) -> Arc<[Self]> {
        if left == right {
            return left.into();
        }

        let opaque = Self::new(None, []);

        let rows = |side: &[Self]| {
            if side.is_empty() {
                vec![opaque.clone()]
            } else {
                side.to_vec()
            }
        };

        let mut groups = std::collections::BTreeMap::<_, (Vec<Self>, Vec<Self>)>::new();

        for row in rows(left) {
            groups.entry(row.guard).or_default().0.push(row);
        }

        for row in rows(right) {
            groups.entry(row.guard).or_default().1.push(row);
        }

        let mut result = Vec::new();

        for (guard, (mut old, new)) in groups {
            if old.is_empty() {
                result.extend(new);
            } else if new.is_empty() || old == new {
                result.extend(old);
            } else {
                old.extend(new);

                let bindings =
                    common_bindings(old.iter().map(|row| row.bindings.as_ref()), &CapturedValueTemplate::Unknown);

                let carriers = Self::common_carriers(&old);
                let references = Self::reference_origins(&old, &contains);
                let stored_values = Self::stored_dependencies(&old, &contains);

                let inactive_payloads = Self::common_inactive_payloads(&old, &contains);
                let report = Self::possible_report(&old);
                let report_payloads = Self::joined_report_payloads(&old, &contains);

                let effects = super::rows::guarded_effects(old.iter().flat_map(|row| row.effects.iter().cloned()));

                let cell_changes = common_cell_changes(old.iter().map(|row| row.cell_changes.as_ref()));
                let ownership = super::super::DependencyOwnedResult::choice(old.into_iter().map(|row| row.ownership));

                result.push(Self {
                    guard,
                    report,
                    report_payloads,
                    effects,
                    cell_changes,
                    bindings,
                    ownership,
                    carriers,
                    references,
                    stored_values,
                    inactive_payloads,
                });
            }
        }

        result.into()
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        CapturedFailureOutcome as FailureOutcome, CapturedValueOutcome as Outcome, CapturedValueTemplate as Value,
    };
    type Row = Outcome<u8, u8, (), (), u8>;
    type Failure = FailureOutcome<u8, (), (), (), u8, ()>;

    fn failure(
        references: impl IntoIterator<Item = crate::DependencyBorrowRelation<u8, ()>>,
        stored_values: impl IntoIterator<Item = crate::DependencyStoredValue<u8>>,
    ) -> Failure {
        Failure {
            kind: None,
            guard: None,
            effects: None,
            cell_changes: None,
            writes: std::sync::Arc::new([]),
            references: references.into_iter().collect::<Vec<_>>().into(),
            stored_values: stored_values.into_iter().collect::<Vec<_>>().into(),
            report: None,
        }
    }

    #[test]
    fn inactive_payloads_and_unknown_observations_have_distinct_joins() {
        use crate::{
            DependencyBorrowRelation, DependencyReferenceKind, DependencyStoredValue, DependencyStoredValuePath,
        };

        let input = DependencyStoredValuePath::new(1, 0);
        let destination = DependencyStoredValuePath::new(2, 0);

        let origin = DependencyBorrowRelation::new(Some(1), 2, DependencyReferenceKind::Address);
        let dependencies = DependencyStoredValue::new(destination, [input], true);

        let active = Row::new(None, []).with_storage([origin.clone()], [dependencies.clone()]);

        let inactive = Row::new(None, []).with_storage(
            [DependencyBorrowRelation::new_no_payload(
                2,
                DependencyReferenceKind::Address,
            )],
            [],
        );

        let contains = |parent: &u8, child: &u8| parent == child || *parent == 3 && *child == 2;

        for inactive in [inactive, Row::new(None, []).with_inactive_payloads([3])] {
            let feasible = [active.clone(), inactive];

            assert_eq!(
                Row::reference_origins(&feasible, contains).as_ref(),
                std::slice::from_ref(&origin)
            );

            assert_eq!(
                Row::stored_dependencies(&feasible, contains).as_ref(),
                std::slice::from_ref(&dependencies)
            );
        }

        let feasible = [active, Row::new(None, [])];

        assert!(Row::reference_origins(&feasible, PartialEq::eq).is_empty());

        assert_eq!(
            Row::stored_dependencies(&feasible, PartialEq::eq).as_ref(),
            [dependencies.incomplete()]
        );
    }

    #[test]
    fn exact_reference_dominates_its_own_bound_but_not_another_exit() {
        use crate::{DependencyBorrowRelation, DependencyReferenceKind, DependencyReferenceProvenance};

        let exact = DependencyBorrowRelation::new(Some(1), 2, DependencyReferenceKind::Borrow);
        let bound = exact.clone().with_provenance(DependencyReferenceProvenance::InputRegions);
        let one_exit = Row::new(None, []).with_storage([bound.clone(), exact.clone()], []);

        assert_eq!(one_exit.references.as_ref(), std::slice::from_ref(&exact));

        assert_eq!(
            Row::reference_origins([&one_exit], PartialEq::eq).as_ref(),
            std::slice::from_ref(&exact)
        );

        let other_exit = Row::new(None, []).with_storage([bound.clone()], []);

        assert_eq!(
            Row::reference_origins([&one_exit, &other_exit], PartialEq::eq).as_ref(),
            std::slice::from_ref(&bound)
        );
    }

    #[test]
    fn abnormal_rows_join_logical_and_physical_writes_at_the_same_selection() {
        use crate::{
            DependencyBorrowRelation, DependencyReferenceKind, DependencyStoredValue, DependencyStoredValuePath,
        };

        let input = DependencyStoredValuePath::new(1, 0);
        let destination = DependencyStoredValuePath::new(2, 0);

        let origin = DependencyBorrowRelation::new(Some(1), 2, DependencyReferenceKind::Address);

        let dependency = DependencyStoredValue::new(destination, [input], true);
        let active = failure([origin.clone()], [dependency.clone()]);

        assert_eq!(
            Failure::reference_origins([&active], PartialEq::eq).as_ref(),
            std::slice::from_ref(&origin),
        );

        assert_eq!(
            Failure::stored_dependencies([&active], PartialEq::eq).as_ref(),
            std::slice::from_ref(&dependency),
        );

        let rows = [active, failure([], [])];

        assert!(Failure::reference_origins(&rows, PartialEq::eq).is_empty());

        assert_eq!(
            Failure::stored_dependencies(&rows, PartialEq::eq).as_ref(),
            &[dependency.incomplete()],
        );
    }

    #[test]
    fn recursive_exits_widen_only_writes_established_by_every_alternative() {
        let first = Row::new(None, [(0, Value::Input(1)), (1, Value::Input(2))]);
        let second = Row::new(None, [(0, Value::Input(2)), (2, Value::Input(1))]);
        let other = Row::new(Some(1), [(1, Value::Input(3))]);
        let rows = [first.clone(), second.clone()];

        assert_eq!(&*Row::join_reachable(&rows, &rows, PartialEq::eq), &rows);

        let widened =
            Row::join_reachable(&[first.clone(), other.clone()], std::slice::from_ref(&second), PartialEq::eq);

        assert_eq!(&*widened, &[Row::new(None, [(0, Value::Unknown)]), other]);
        assert_eq!(Row::join_reachable(&widened, &[second], PartialEq::eq), widened);
        assert_eq!(&*Row::join_reachable(&[], &[first], PartialEq::eq), &[Row::new(None, [])]);
    }
}
