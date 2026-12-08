use std::sync::Arc;

use bray_base::shared_slice;

use super::subject::{DependencyProjection, DependencySubject};

/// The representation of a checked reference at normal completion.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, crate::SemanticValue)]
#[semantic(family = Dependency)]
pub enum DependencyReferenceKind {
    /// A language borrow that observes its referent.
    #[semantic(tag = 1)]
    Borrow,
    /// A raw address whose value does not itself observe its referent.
    #[semantic(tag = 2)]
    Address,
}

/// What a checked reference relation establishes about its input.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, crate::SemanticValue)]
#[semantic(family = Dependency)]
pub enum DependencyReferenceProvenance {
    /// The output has the same address as the selected input.
    #[semantic(tag = 1)]
    Exact,
    /// The output forwards one of the established input origins.
    #[semantic(tag = 2)]
    Alternatives,
    /// The output may reach these input or allocation regions without forwarding address authority.
    #[semantic(tag = 3)]
    InputRegions,
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, crate::SemanticValue)]
#[semantic(instance(Subject = crate::DependencySubject<I>))]
#[semantic(family = Dependency)]
enum ReferenceSource<Subject> {
    #[semantic(tag = 1)]
    Input(Subject),
    #[semantic(tag = 2)]
    Independent,
    #[semantic(tag = 3)]
    BackingRegion,
    #[semantic(tag = 4)]
    Allocation(Subject),
    #[semantic(tag = 5)]
    Empty,
    #[semantic(tag = 6)]
    NoPayload,
}

/// Checked origin information across one callable's normal completion.
/// An input can identify an address or bound its possible regions. Allocations
/// retain producer identity and independence from pre-existing storage. Other
/// independent origins establish no freshness. None grants access authority.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, crate::SemanticValue)]
#[semantic(instance(Subject = crate::DependencySubject<I>, Projection = crate::DependencyProjection<I>))]
#[semantic(family = Dependency, check = validate)]
pub struct DependencyBorrowRelation<Subject = DependencySubject, Projection = DependencyProjection> {
    source: ReferenceSource<Subject>,
    exit: Subject,
    kind: DependencyReferenceKind,
    target_projections: Arc<[Projection]>,
    dereferences: u32,
    provenance: DependencyReferenceProvenance,
}

impl<Subject, Projection> DependencyBorrowRelation<Subject, Projection> {
    /// Records a complete normal-exit origin bound.
    /// An absent input records a reference's independence from invocation inputs,
    /// without establishing freshness, initialization, lifetime or trusted authority.
    pub fn new(entry: Option<Subject>, exit: Subject, kind: DependencyReferenceKind) -> Self {
        Self {
            provenance: if entry.is_some() {
                DependencyReferenceProvenance::Exact
            } else {
                DependencyReferenceProvenance::Alternatives
            },
            source: entry.map_or(ReferenceSource::Independent, ReferenceSource::Input),
            exit,
            kind,
            target_projections: Arc::from([]),
            dereferences: 0,
        }
    }

    /// Records storage allocated during this invocation. References with the same
    /// allocation subject share one allocation identity, including aliased outputs.
    pub fn new_allocation(allocation: Subject, exit: Subject, kind: DependencyReferenceKind) -> Self {
        assert_eq!(
            kind,
            DependencyReferenceKind::Address,
            "a raw allocation does not establish a borrowed lifetime"
        );

        Self {
            source: ReferenceSource::Allocation(allocation),
            ..Self::new(None, exit, kind)
        }
    }

    /// Records a possible address in owning backing, including backing carried by an input.
    pub fn new_backing_region(exit: Subject, kind: DependencyReferenceKind) -> Self {
        Self {
            source: ReferenceSource::BackingRegion,
            ..Self::new(None, exit, kind)
        }
    }

    /// Whether the output identifies a backing region without an actual address.
    pub const fn is_backing_region(&self) -> bool {
        matches!(self.source, ReferenceSource::BackingRegion)
    }

    /// Records a live reference with a null address.
    pub fn new_empty(exit: Subject, kind: DependencyReferenceKind) -> Self {
        Self {
            source: ReferenceSource::Empty,
            ..Self::new(None, exit, kind)
        }
    }

    /// Whether the producer established that this slot has no reference target.
    pub const fn is_empty_reference(&self) -> bool {
        matches!(self.source, ReferenceSource::Empty)
    }

    /// Records an inactive slot that contributes no reference value.
    pub fn new_no_payload(exit: Subject, kind: DependencyReferenceKind) -> Self {
        Self {
            source: ReferenceSource::NoPayload,
            ..Self::new(None, exit, kind)
        }
    }

    /// Whether the slot contributes no live payload to this normal outcome.
    pub const fn is_no_payload(&self) -> bool {
        matches!(self.source, ReferenceSource::NoPayload)
    }

    /// Retains a complete origin bound without claiming one exact address.
    pub const fn with_exactness(mut self, exact: bool) -> Self {
        assert!(
            !exact || self.entry().is_some(),
            "independent reference origin cannot identify an input address"
        );

        if exact {
            self.provenance = DependencyReferenceProvenance::Exact;
        } else if !matches!(self.provenance, DependencyReferenceProvenance::InputRegions) {
            self.provenance = DependencyReferenceProvenance::Alternatives;
        }

        self
    }

    /// Whether the relation identifies one address on every completing path.
    pub const fn is_exact(&self) -> bool {
        matches!(self.provenance, DependencyReferenceProvenance::Exact)
    }

    /// Records whether the relation forwards a value or only bounds possible reachability.
    pub fn with_provenance(mut self, provenance: DependencyReferenceProvenance) -> Self {
        assert!(
            !(self.is_empty_reference() || self.is_no_payload())
                || provenance == DependencyReferenceProvenance::Alternatives,
            "an empty address or inactive slot has no input provenance"
        );

        assert!(
            provenance != DependencyReferenceProvenance::Exact || self.entry().is_some(),
            "independent reference origin cannot identify an input address"
        );

        self.provenance = provenance;

        self
    }

    /// Whether the relation identifies an address, forwards an origin, or only bounds reachability.
    pub const fn provenance(&self) -> DependencyReferenceProvenance {
        self.provenance
    }

    /// Selects additional nested borrow layers before reading the entry reference.
    pub fn with_dereferences(mut self, count: u32) -> Self {
        assert!(
            count == 0 || self.entry().is_some(),
            "independent reference origin has no input to dereference"
        );

        self.dereferences = count;

        self
    }

    /// Additional borrow layers beyond the reference selected by the entry subject.
    pub const fn dereferences(&self) -> u32 {
        self.dereferences
    }

    /// Projects the reached storage without reading a reference value stored in the selected field.
    pub fn with_target_projections(mut self, projections: impl IntoIterator<Item = Projection>) -> Self {
        self.target_projections = shared_slice(projections);

        assert!(
            self.source_subject().is_some() || self.target_projections.is_empty(),
            "independent reference origin has no input target to project"
        );

        self
    }

    /// Returns the address path relative to the entry reference's target.
    pub fn target_projections(&self) -> &[Projection] {
        &self.target_projections
    }

    /// Returns the reference representation established by dependency inference.
    pub const fn kind(&self) -> DependencyReferenceKind {
        self.kind
    }

    /// Checks the invariants its constructors assert, one condition at a time.
    /// Decoding builds relations field by field and rejects any that fail this check.
    pub fn validate(&self) -> Result<(), bray_diagnostics::DiagnosticSemanticValueDefect> {
        match &self.source {
            ReferenceSource::Input(_) => return Ok(()),
            ReferenceSource::Empty | ReferenceSource::NoPayload => {
                if self.provenance != DependencyReferenceProvenance::Alternatives {
                    return Err(bray_diagnostics::DiagnosticSemanticValueDefect::ReferenceAlternativesProvenance);
                }
            }
            ReferenceSource::Allocation(_) | ReferenceSource::Independent | ReferenceSource::BackingRegion => {
                if self.provenance == DependencyReferenceProvenance::Exact {
                    return Err(bray_diagnostics::DiagnosticSemanticValueDefect::ReferenceExactProvenance);
                }
            }
        }

        if matches!(self.source, ReferenceSource::Allocation(_)) && self.kind != DependencyReferenceKind::Address {
            return Err(bray_diagnostics::DiagnosticSemanticValueDefect::ReferenceAllocationKind);
        }

        if self.dereferences != 0 {
            return Err(bray_diagnostics::DiagnosticSemanticValueDefect::ReferenceDereference);
        }

        if !matches!(self.source, ReferenceSource::Allocation(_)) && !self.target_projections.is_empty() {
            return Err(bray_diagnostics::DiagnosticSemanticValueDefect::ReferenceTargetProjection);
        }

        Ok(())
    }

    /// Returns the input origin. Allocations and other independent origins have no input.
    pub const fn entry(&self) -> Option<&Subject> {
        match &self.source {
            ReferenceSource::Input(subject) => Some(subject),
            ReferenceSource::Independent
            | ReferenceSource::BackingRegion
            | ReferenceSource::Allocation(_)
            | ReferenceSource::Empty
            | ReferenceSource::NoPayload => None,
        }
    }

    /// Returns the output subject identifying storage allocated by this invocation.
    pub const fn allocation(&self) -> Option<&Subject> {
        match &self.source {
            ReferenceSource::Allocation(subject) => Some(subject),
            ReferenceSource::Independent
            | ReferenceSource::BackingRegion
            | ReferenceSource::Input(_)
            | ReferenceSource::Empty
            | ReferenceSource::NoPayload => None,
        }
    }

    /// Returns the input or allocation subject carried by this origin.
    pub const fn source_subject(&self) -> Option<&Subject> {
        match &self.source {
            ReferenceSource::Allocation(subject) | ReferenceSource::Input(subject) => Some(subject),
            ReferenceSource::Independent
            | ReferenceSource::BackingRegion
            | ReferenceSource::Empty
            | ReferenceSource::NoPayload => None,
        }
    }

    /// Returns the borrow observed after normal completion.
    pub const fn exit(&self) -> &Subject {
        &self.exit
    }
}

#[cfg(test)]
mod tests {
    use crate::{DependencySubject, DependencySubjectRoot};

    #[test]
    fn borrow_relations_accept_only_constructible_origin_flags() {
        use super::{
            DependencyBorrowRelation, DependencyReferenceKind as Kind, DependencyReferenceProvenance as Provenance,
            ReferenceSource,
        };

        let subject = || DependencySubject::root(DependencySubjectRoot::Result);

        let relation = |source, kind, provenance, dereferences, projected: bool| DependencyBorrowRelation::<
            DependencySubject,
            super::DependencyProjection,
        > {
            source,
            exit: subject(),
            kind,
            target_projections: if projected {
                [super::DependencyProjection::AnyElement].into()
            } else {
                [].into()
            },
            dereferences,
            provenance,
        };

        use bray_diagnostics::DiagnosticSemanticValueDefect as Defect;

        let cases = [
            (
                relation(ReferenceSource::Input(subject()), Kind::Borrow, Provenance::Exact, 2, true),
                Ok(()),
            ),
            (
                relation(
                    ReferenceSource::Allocation(subject()),
                    Kind::Address,
                    Provenance::InputRegions,
                    0,
                    true,
                ),
                Ok(()),
            ),
            (
                relation(ReferenceSource::Independent, Kind::Borrow, Provenance::InputRegions, 0, false),
                Ok(()),
            ),
            (
                relation(ReferenceSource::Empty, Kind::Address, Provenance::Alternatives, 0, false),
                Ok(()),
            ),
            (
                relation(
                    ReferenceSource::Allocation(subject()),
                    Kind::Borrow,
                    Provenance::Alternatives,
                    0,
                    false,
                ),
                Err(Defect::ReferenceAllocationKind),
            ),
            (
                relation(
                    ReferenceSource::Allocation(subject()),
                    Kind::Address,
                    Provenance::Exact,
                    0,
                    false,
                ),
                Err(Defect::ReferenceExactProvenance),
            ),
            (
                relation(
                    ReferenceSource::Allocation(subject()),
                    Kind::Address,
                    Provenance::Alternatives,
                    1,
                    false,
                ),
                Err(Defect::ReferenceDereference),
            ),
            (
                relation(ReferenceSource::Independent, Kind::Borrow, Provenance::Exact, 0, false),
                Err(Defect::ReferenceExactProvenance),
            ),
            (
                relation(ReferenceSource::BackingRegion, Kind::Borrow, Provenance::Alternatives, 1, false),
                Err(Defect::ReferenceDereference),
            ),
            (
                relation(ReferenceSource::BackingRegion, Kind::Borrow, Provenance::Alternatives, 0, true),
                Err(Defect::ReferenceTargetProjection),
            ),
            (
                relation(ReferenceSource::Empty, Kind::Address, Provenance::InputRegions, 0, false),
                Err(Defect::ReferenceAlternativesProvenance),
            ),
            (
                relation(ReferenceSource::NoPayload, Kind::Borrow, Provenance::Exact, 0, false),
                Err(Defect::ReferenceAlternativesProvenance),
            ),
            (
                relation(ReferenceSource::NoPayload, Kind::Borrow, Provenance::Alternatives, 0, true),
                Err(Defect::ReferenceTargetProjection),
            ),
        ];

        for (relation, expected) in cases {
            assert_eq!(relation.validate(), expected, "{relation:?}");
        }
    }
}
