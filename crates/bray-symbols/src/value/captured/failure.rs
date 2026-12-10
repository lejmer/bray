use std::sync::Arc;

use super::super::ConstantTermId;

use super::rows::{common_bindings, normalize_references, reference_origins, stored_dependencies};
use super::template::CapturedValueTemplate;

/// The transfer that ends a callable without publishing its normal result.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, crate::SemanticValue)]
#[repr(u8)]
#[semantic(family = Dependency)]
pub enum DependencyFailureKind {
    /// Propagation of a panic report.
    #[semantic(tag = 1)]
    Panic = 1,
    /// Completion of current-run cancellation.
    #[semantic(tag = 2)]
    Cancellation = 2,
}

impl DependencyFailureKind {
    /// Both ways of leaving execution without a normal result.
    pub const ALL: [Self; 2] = [Self::Panic, Self::Cancellation];

    /// Its position in the complete set of failure channels.
    pub const fn index(self) -> usize {
        match self {
            Self::Panic => 0,
            Self::Cancellation => 1,
        }
    }
}

/// Performed effects and the report produced together on one abnormal exit.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, crate::SemanticValue)]
#[semantic(instance(Guard = I::ConstantTerm, Report = std::sync::Arc<[crate::ReportRequirement<I>]>, Effect = crate::DependencyStorageEffect<crate::DependencySubject<I>, crate::DependencyProjection<I>, I::Ty, I::CallableInstance, I::ImplementationRequirement>, Write = (crate::DependencySubject<I>, crate::CapturedValueTemplate<I::ConstantTerm, crate::DependencyProjection<I>, crate::StaticReferenceSelection<I>, crate::CapturedCallable<I::CallableInstance, I::Ty, I::ImplementationRequirement, I::ImplementationInstance>, I::Symbol<crate::UnionVariantSymbolId>>), Subject = crate::DependencySubject<I>, Projection = crate::DependencyProjection<I>))]
#[semantic(family = Dependency)]
pub struct CapturedFailureOutcome<
    Guard = ConstantTermId,
    Report = Arc<[super::super::ReportRequirement]>,
    Effect = super::super::DependencyStorageEffect,
    Write = (super::super::DependencySubject, CapturedValueTemplate),
    Subject = super::super::DependencySubject,
    Projection = super::super::DependencyProjection,
> {
    /// The actual exit kind, or an opaque summary covering either kind.
    pub kind: Option<DependencyFailureKind>,
    /// Entry condition for this exit, independent of any normal result.
    pub guard: Option<Guard>,
    /// Performed effect bound, each effect with the path condition that holds wherever it happened. Absence
    /// uses the callable's conservative envelope.
    #[semantic(set)]
    pub effects: Option<Arc<[super::outcome::GuardedEffect<Effect, Guard>]>>,
    /// Exact typed cell updates established on this exit.
    #[semantic(set)]
    pub cell_changes: Option<Arc<[Effect]>>,
    /// Values installed in caller storage before this failure. No normal result is published.
    #[semantic(set)]
    pub writes: Arc<[Write]>,
    /// Reference descriptors installed by the same abnormal writes.
    #[semantic(set)]
    pub references: Arc<[super::super::DependencyBorrowRelation<Subject, Projection>]>,
    /// Remaining physical dependencies installed by the same abnormal writes.
    #[semantic(set)]
    pub stored_values: Arc<[super::super::DependencyStoredValue<Subject>]>,
    /// Report dependencies. An empty present list describes an independent report.
    #[semantic(set)]
    pub report: Option<Report>,
}

impl<Guard, Report, Effect, Write, Subject, Projection>
    CapturedFailureOutcome<Guard, Report, Effect, Write, Subject, Projection>
{
    /// Restores the canonical storage summary after a mapping that can merge distinct values.
    pub fn canonical(self) -> Self
    where
        Subject: Clone + Ord,
        Projection: Clone + Ord,
    {
        let references = self.references.iter().cloned().collect::<Vec<_>>();
        let stored_values = self.stored_values.iter().cloned().collect::<Vec<_>>();

        self.with_storage(references, stored_values)
    }

    /// An opaque outcome conservatively covers any abnormal exit.
    pub fn covers(&self, kind: DependencyFailureKind) -> bool {
        self.kind.is_none_or(|actual| actual == kind)
    }

    /// Attaches the physical values established by this abnormal exit.
    pub fn with_storage(
        mut self,
        references: impl IntoIterator<Item = super::super::DependencyBorrowRelation<Subject, Projection>>,
        stored_values: impl IntoIterator<Item = super::super::DependencyStoredValue<Subject>>,
    ) -> Self
    where
        Subject: Clone + Ord,
        Projection: Ord,
    {
        self.references = normalize_references(references);
        self.stored_values = super::super::DependencyStoredValue::normalize(stored_values);

        self
    }

    /// Joins the established abnormal reference origins before one failure row is selected.
    pub fn reference_origins<'a>(
        rows: impl IntoIterator<Item = &'a Self>,
        contains: impl Fn(&Subject, &Subject) -> bool,
    ) -> Arc<[super::super::DependencyBorrowRelation<Subject, Projection>]>
    where
        Self: 'a,
        Subject: Clone + Ord + 'a,
        Projection: Clone + Ord + 'a,
    {
        reference_origins(rows, contains)
    }

    /// Joins physical dependencies installed by the selected abnormal writes.
    pub fn stored_dependencies<'a>(
        rows: impl IntoIterator<Item = &'a Self>,
        contains: impl Fn(&Subject, &Subject) -> bool,
    ) -> Arc<[super::super::DependencyStoredValue<Subject>]>
    where
        Self: 'a,
        Subject: Clone + Ord + 'a,
        Projection: 'a,
    {
        stored_dependencies(rows, contains)
    }
}

impl CapturedFailureOutcome {
    /// Widens recursive failure writes while preserving distinct performed prefixes and reports.
    pub fn join_reachable(left: &[Self], right: &[Self]) -> Vec<Self> {
        if left == right {
            return left.to_vec();
        }

        let mut outcomes = std::collections::BTreeMap::new();

        for row in left.iter().chain(right) {
            let key = (
                row.kind,
                row.guard,
                row.effects.clone(),
                row.cell_changes.clone(),
                row.report.clone(),
            );

            outcomes
                .entry(key)
                .and_modify(|known: &mut Self| {
                    if known.writes != row.writes {
                        known.writes = common_bindings(
                            [known.writes.as_ref(), row.writes.as_ref()].into_iter(),
                            &CapturedValueTemplate::Unknown,
                        );
                    }

                    if known.references != row.references {
                        known.references = reference_origins([&*known, row], PartialEq::eq);
                    }

                    if known.stored_values != row.stored_values {
                        known.stored_values = stored_dependencies([&*known, row], PartialEq::eq);
                    }
                })
                .or_insert_with(|| row.clone());
        }

        outcomes.into_values().collect()
    }
}
