use std::collections::BTreeSet;
use std::sync::Arc;

use super::address::{StorageAddressValue, StorageMutationTarget, StorageValueRetirement};
use crate::storage::StorageObservationKind;
use crate::storage::target::StorageTarget as Target;

/// Whether the possible carried dependencies are exhaustive. Completeness supplies no value identity.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum StorageDependencyCompleteness {
    /// No whole-value dependency relation has been recorded.
    #[default]
    Untracked,
    /// Recorded sources can omit additional possible dependencies.
    Partial,
    /// Recorded sources bound all possible dependencies.
    Complete,
}

impl StorageDependencyCompleteness {
    /// Whether a whole-value dependency relation is present.
    pub fn tracked(self) -> bool {
        self != Self::Untracked
    }

    /// Whether all possible carried dependencies are bounded by the recorded sources.
    pub fn complete(self) -> bool {
        self == Self::Complete
    }

    /// Retains tracked sources while admitting additional unknown dependencies.
    pub fn lose_completeness(&mut self) {
        if self.tracked() {
            *self = Self::Partial;
        }
    }

    /// Records whether an established dependency relation is exhaustive.
    pub fn for_tracked(complete: bool) -> Self {
        if complete {
            Self::Complete
        } else {
            Self::Partial
        }
    }

    fn join(self, incoming: Self) -> Self {
        match (self, incoming) {
            (Self::Untracked, Self::Untracked) => Self::Untracked,
            (Self::Complete, Self::Complete) => Self::Complete,
            _ => Self::Partial,
        }
    }

    fn include(self, incoming: Self) -> Self {
        match (self, incoming) {
            (Self::Untracked, _) => incoming,
            (_, Self::Untracked) => self,
            _ => self.join(incoming),
        }
    }
}

/// Scope obligations and portable dependencies captured by the same report owner.
#[derive(Clone, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ReportDependencies {
    /// Storage and borrow obligations retained by the report.
    pub subjects: BTreeSet<crate::BoundDependencySubject>,
    /// Reached storage that the report itself needs to remain available.
    pub storage: BTreeSet<crate::StorageAccessId>,
    /// Portable dependencies retained by the same report, each with the path guard where the report retains it.
    pub requirements: crate::PathGuarded<bray_symbols::DependencyRequirement>,
}

impl ReportDependencies {
    /// Combines the possible supports of two reached reports. When the join names a path, each requirement keeps
    /// the guard of the side that retained it.
    pub fn merge(self: &mut Arc<Self>, incoming: &Self, path: Option<u32>) -> bool {
        if std::ptr::eq(self.as_ref(), incoming) {
            return false;
        }

        let mut requirements = self.requirements.clone();

        let changed = requirements.join(&incoming.requirements, path);

        if !changed && incoming.subjects.is_subset(&self.subjects) && incoming.storage.is_subset(&self.storage) {
            return false;
        }

        let retained = Arc::make_mut(self);

        retained.subjects.extend(incoming.subjects.iter().copied());
        retained.storage.extend(incoming.storage.iter().copied());
        retained.requirements = requirements;

        true
    }

    /// Applies `edit` to the requirement guards, cloning the dependencies only when they change.
    pub fn edit_guards(
        self: &mut Arc<Self>,
        edit: impl FnOnce(&mut crate::PathGuarded<bray_symbols::DependencyRequirement>) -> bool,
    ) -> bool {
        let mut requirements = self.requirements.clone();

        if !edit(&mut requirements) {
            return false;
        }

        Arc::make_mut(self).requirements = requirements;

        true
    }

    /// Adds the support of a report part that a caller retains where `guard` holds.
    pub fn include_guarded(&mut self, part: Self, guard: Option<&crate::PathGuard>) {
        self.subjects.extend(part.subjects);
        self.storage.extend(part.storage);

        for (requirement, inner) in part.requirements.iter() {
            let guard = match (guard, inner) {
                (Some(outer), Some(inner)) => crate::PathGuard::combine(true, [outer.clone(), inner.clone()]),
                (outer, inner) => outer.or(inner).cloned(),
            };

            self.requirements.insert_guarded(requirement.clone(), guard);
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
struct CapturedReport {
    dependencies: Arc<ReportDependencies>,
    complete: bool,
}

/// One evaluated value's address and carried dependencies, captured and published together.
#[derive(Clone, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct StorageValueBinding {
    /// Checked observation roles carried together by this actual value, never by a region bound.
    pub observations: BTreeSet<StorageObservationKind>,
    report: Option<CapturedReport>,
    dependency_support: Option<Arc<ReportDependencies>>,
    borrow_capability: Option<crate::BorrowCapabilityId>,
    // An inactive payload contributes no value, independently of an actual null address.
    no_payload: bool,
    /// Actual descriptor knowledge, independently of carried dependency bounds.
    pub address: Option<StorageAddressValue>,
    /// Possible address origins carried by generic transport, never evaluated address identity.
    pub address_bounds: Option<StorageAddressValue>,
    owned_backing: Option<Arc<StorageAddressValue>>,
    /// Possible whole-value dependency origins. These are not identity or ownership edges.
    pub sources: BTreeSet<Target>,
    /// Completeness of the possible dependency origins.
    pub completeness: StorageDependencyCompleteness,
}

impl StorageValueBinding {
    /// A formed loan publishes its capability with the evaluated descriptor.
    pub fn borrowed(address: StorageAddressValue, capability: crate::BorrowCapabilityId) -> Self {
        Self {
            borrow_capability: Some(capability),
            ..Self::from(address)
        }
    }

    /// The raw address formed from this descriptor carries no ordinary borrow authority.
    pub fn exposed_address(&self) -> Self {
        Self {
            observations: [StorageObservationKind::Address].into(),
            address: self.address.clone(),
            address_bounds: self.address_bounds.clone(),
            ..Self::default()
        }
    }

    /// Returns a capability carried by the actual descriptor, independently of its address.
    pub fn borrow_capability(&self) -> Option<crate::BorrowCapabilityId> {
        self.address
            .as_ref()
            .is_some_and(|address| {
                address.has_values()
                    && !address.targets.is_empty()
                    && address.targets.iter().all(|target| !target.previous)
            })
            .then_some(self.borrow_capability)
            .flatten()
    }

    /// The access kind carried by this evaluated descriptor.
    pub fn reference_kind(&self) -> bray_symbols::DependencyReferenceKind {
        if self.borrow_capability().is_some() {
            bray_symbols::DependencyReferenceKind::Borrow
        } else {
            bray_symbols::DependencyReferenceKind::Address
        }
    }

    /// Support retained by this evaluated value independently of its original slot.
    pub fn dependency_support(&self) -> Option<&Arc<ReportDependencies>> {
        self.dependency_support.as_ref()
    }

    /// Retains checked support with the current value and its storage transfers.
    pub fn include_dependency_support(&mut self, incoming: &Arc<ReportDependencies>) {
        if let Some(support) = &mut self.dependency_support {
            support.merge(incoming, None);
        } else {
            self.dependency_support = Some(Arc::clone(incoming));
        }
    }

    /// Creates a known inactive payload, distinct from null and unknown.
    pub fn no_payload() -> Self {
        Self { no_payload: true, ..Self::default() }
    }

    /// Returns carried report dependencies and whether they include every possible support.
    pub fn report_dependencies(&self) -> Option<(&Arc<ReportDependencies>, bool)> {
        self.report.as_ref().map(|report| (&report.dependencies, report.complete))
    }

    /// Attaches the already bound dependencies to the produced report.
    pub fn attach_report_dependencies(&mut self, dependencies: Arc<ReportDependencies>, complete: bool) {
        self.make_present();

        if let Some(report) = &mut self.report {
            report.dependencies.merge(&dependencies, None);
            report.complete &= complete;
        } else {
            self.report = Some(CapturedReport { dependencies, complete });
        }
    }

    /// The latest path name that the guards of the carried dependencies use, or zero without one.
    pub fn last_report_path(&self) -> u32 {
        let report = self.report.as_ref().map(|report| &report.dependencies);

        report
            .into_iter()
            .chain(&self.dependency_support)
            .map(|dependencies| dependencies.requirements.last_path())
            .max()
            .unwrap_or(0)
    }

    /// Applies `edit` to the guards of the carried dependencies.
    pub fn edit_report_guards(
        &mut self,
        edit: impl Fn(&mut crate::PathGuarded<bray_symbols::DependencyRequirement>) -> bool,
    ) -> bool {
        let report = self.report.as_mut().map(|report| &mut report.dependencies);

        report
            .into_iter()
            .chain(&mut self.dependency_support)
            .fold(false, |changed, dependencies| dependencies.edit_guards(&edit) | changed)
    }

    fn merge_report_dependencies(&mut self, incoming: &Self, alternative: bool, path: Option<u32>) {
        match (&mut self.report, &incoming.report) {
            (Some(report), Some(incoming)) => {
                report.dependencies.merge(&incoming.dependencies, path);

                report.complete = if alternative {
                    report.complete && incoming.complete
                } else {
                    report.complete || incoming.complete
                };
            }
            (Some(report), None) if alternative => {
                // The dependencies were carried only where the named path does not hold.
                report.dependencies.merge(&ReportDependencies::default(), path);
                report.complete = false;
            }
            (None, Some(incoming)) => {
                let mut dependencies = Arc::clone(&incoming.dependencies);

                if alternative && path.is_some() {
                    dependencies = Arc::default();
                    dependencies.merge(&incoming.dependencies, path);
                }

                self.report = Some(CapturedReport {
                    dependencies,
                    complete: !alternative && incoming.complete,
                });
            }
            _ => {}
        }
    }

    /// Whether this alternative contains no active payload value.
    pub fn is_no_payload(&self) -> bool {
        self.no_payload
    }

    /// Returns possible whole-value sources and their dependency completeness.
    pub fn whole_sources(&self) -> Option<(&BTreeSet<Target>, bool)> {
        (!self.no_payload && self.completeness.tracked()).then_some((&self.sources, self.completeness.complete()))
    }

    /// Whether the value has exhaustive dependency bounds or is explicitly inactive.
    pub fn whole_complete(&self) -> bool {
        self.no_payload || self.completeness.complete()
    }

    /// Whether additional unrecorded dependencies remain possible.
    pub fn unknown_dependencies(&self) -> bool {
        !self.no_payload && self.completeness == StorageDependencyCompleteness::Partial
    }

    /// Begins a present value after a previously inactive payload.
    pub fn make_present(&mut self) {
        if self.no_payload {
            *self = Self::default();
        }
    }

    /// Returns the actual address component of the produced value.
    pub fn produced_address(&mut self) -> &mut StorageAddressValue {
        self.make_present();

        self.address.get_or_insert_with(StorageAddressValue::default)
    }

    /// The backing reached by the evaluated owning representation.
    pub fn owned_backing(&self) -> Option<&StorageAddressValue> {
        self.owned_backing.as_deref()
    }

    /// Attaches the reached backing to its produced owner.
    pub fn attach_owned_backing(&mut self, backing: StorageAddressValue) {
        self.make_present();
        self.owned_backing = Some(Arc::new(backing));
    }

    /// Retains conservative input regions without claiming an evaluated address.
    pub fn capture_inputs(&mut self, captures: impl IntoIterator<Item = Target>) {
        self.make_present();

        let bounds = self.address_bounds.get_or_insert_with(StorageAddressValue::default);

        bounds.forget_value();
        bounds.targets.extend(captures);
    }

    /// Conservative address information. Actual-value queries read `address` directly.
    pub fn reference(&self) -> Option<&StorageAddressValue> {
        if self.no_payload {
            return None;
        }

        self.address.as_ref().or(self.address_bounds.as_ref())
    }

    /// Returns the retained address or bounds for conservative knowledge updates.
    pub fn reference_mut(&mut self) -> Option<&mut StorageAddressValue> {
        if self.no_payload {
            return None;
        }

        self.address.as_mut().or(self.address_bounds.as_mut())
    }

    /// Visits actual address knowledge and carried address bounds.
    pub fn references(&self) -> impl Iterator<Item = &StorageAddressValue> {
        self.address
            .iter()
            .chain(self.address_bounds.iter())
            .chain(self.owned_backing.as_deref())
    }

    /// Visits conservative alternatives, preferring a complete actual address value.
    pub fn possible_references(&self) -> impl Iterator<Item = &StorageAddressValue> {
        let known = self.address.as_ref().is_some_and(StorageAddressValue::is_value_set);

        self.address
            .iter()
            .chain(self.address_bounds.iter().filter(move |_| !known))
            .filter(|_| !self.no_payload)
    }

    /// Reached regions carried by an owner or reference value.
    pub fn carried_references(&self) -> impl Iterator<Item = &StorageAddressValue> {
        self.possible_references().chain(self.owned_backing())
    }

    /// Adds the available regions and reports whether the carried address bounds are complete.
    pub fn collect_carried_regions(&self, regions: &mut BTreeSet<Target>) -> bool {
        if self.is_no_payload() {
            return true;
        }

        let mut references = self.carried_references().peekable();

        let mut complete = !self.unknown_dependencies()
            && (references.peek().is_some()
                || !self.observations.iter().any(|kind| {
                    matches!(
                        kind,
                        crate::StorageObservationKind::Address | crate::StorageObservationKind::Reference(_)
                    )
                }));

        for reference in references {
            if let Some(bounds) = reference.regions() {
                regions.extend(bounds);
            } else {
                complete = false;
                regions.extend(reference.targets.iter().cloned());
            }
        }

        complete
    }

    /// Captures descriptor knowledge while retaining its actual or bounded precision.
    pub fn captured_reference(&self) -> Option<StorageAddressValue> {
        let mut references = self.possible_references();

        // An evaluated snapshot owns descriptors and shares immutable target paths.
        let mut captured = references.next()?.clone();

        for bounds in references {
            captured.merge(bounds);
        }

        Some(captured)
    }

    /// Returns the possible regions reached by this value.
    pub fn reference_regions(&self) -> Option<Vec<Target>> {
        let mut references = self.possible_references();
        let mut regions = references.next()?.regions()?;

        for bounds in references {
            regions.extend(bounds.regions()?);
        }

        regions.sort_unstable();
        regions.dedup();

        Some(regions)
    }

    /// Captures mutation operands without promoting possible regions to actual addresses.
    pub fn mutation_targets(&self) -> Option<Vec<StorageMutationTarget>> {
        if self.is_no_payload() {
            return Some(Vec::new());
        }

        Some(StorageMutationTarget::reference(
            self.address.as_ref(),
            self.reference_regions()?,
        ))
    }

    /// Visits address components for conservative incarnation and knowledge updates.
    pub fn references_mut(&mut self) -> impl Iterator<Item = &mut StorageAddressValue> {
        self.address
            .iter_mut()
            .chain(self.address_bounds.iter_mut())
            .chain(self.owned_backing.iter_mut().map(Arc::make_mut))
    }

    /// Retires carried descriptors without copying an unaffected backing.
    pub fn retire_references(&mut self, current: &Target, retirement: StorageValueRetirement) {
        for address in self.address.iter_mut().chain(self.address_bounds.iter_mut()) {
            address.retire(current, retirement);
        }

        if let Some(backing) = &mut self.owned_backing
            && backing.reaches_incarnation(current, retirement)
        {
            Arc::make_mut(backing).retire(current, retirement);
        }
    }

    pub(in crate::storage) fn commit_referenced_producers(&mut self) {
        for address in self.address.iter_mut().chain(self.address_bounds.iter_mut()) {
            address.commit_producers();
        }

        if let Some(backing) = &mut self.owned_backing
            && backing.targets.iter().any(Target::is_staged)
        {
            Arc::make_mut(backing).commit_producers();
        }
    }

    /// Keeps known possible regions after a write can replace the owning value.
    pub fn forget_owned_backing(&mut self) {
        if let Some(backing) = &mut self.owned_backing {
            Arc::make_mut(backing).forget_value();
        }
    }

    /// Forgets the descriptor and its bounds without claiming an empty payload.
    pub fn clear_address(&mut self) {
        if self.no_payload {
            self.lose_information();
        }

        self.address = None;
        self.address_bounds = None;
        self.borrow_capability = None;
    }

    /// Drops value precision and completeness while retaining possible dependencies.
    pub fn lose_information(&mut self) {
        if self.no_payload {
            *self = Self {
                completeness: StorageDependencyCompleteness::Partial,
                ..Self::default()
            };
        }

        for address in self.references_mut() {
            address.forget_value();
        }

        self.completeness.lose_completeness();
        self.borrow_capability = None;

        if let Some(report) = &mut self.report {
            report.complete = false;
        }
    }

    /// Demotes a value snapshot to possible dependency information only.
    pub fn into_dependency_bounds(mut self) -> Self {
        self.observations.clear();
        self.borrow_capability = None;

        if let Some(report) = &mut self.report {
            report.complete = false;
        }

        // Dependency bounds describe no payload presence or absence.
        if self.no_payload {
            self = Self { completeness: self.completeness, ..Self::default() };
        }

        if let Some(address) = self.address.take() {
            self.include_address_bound(&address);
        }

        if let Some(backing) = &mut self.owned_backing {
            Arc::make_mut(backing).bound();
        }

        self
    }

    fn include_address_bound(&mut self, incoming: &StorageAddressValue) {
        let bounds = self.address_bounds.get_or_insert_with(StorageAddressValue::default);

        bounds.merge(incoming);
        bounds.bound();
    }

    /// A feasible predecessor without address information contributes an unknown alternative. When the join names
    /// a path, each carried dependency keeps the guard of the side that carried it.
    pub fn join(&mut self, incoming: &Self, path: Option<u32>) {
        if !self.merge_presence(incoming) {
            return;
        }

        self.merge_report_dependencies(incoming, true, path);

        if self.borrow_capability != incoming.borrow_capability {
            self.borrow_capability = None;
        }

        let missing_address = self.address.is_none() || incoming.address.is_none();
        let missing_bounds = self.address_bounds.is_none() || incoming.address_bounds.is_none();
        let missing_backing = self.owned_backing.is_none() || incoming.owned_backing.is_none();

        self.observations.retain(|kind| incoming.observations.contains(kind));

        self.merge_backing(incoming, false);
        self.merge_descriptor(incoming);
        self.merge_contents(incoming, self.completeness.join(incoming.completeness));

        if missing_address && let Some(address) = &mut self.address {
            address.forget_value();
        }

        if missing_bounds && let Some(bounds) = &mut self.address_bounds {
            bounds.forget_value();
        }

        if missing_backing && let Some(backing) = &mut self.owned_backing {
            Arc::make_mut(backing).forget_value();
        }
    }

    /// Attach conservative dependency information to an already prepared produced value.
    pub fn include_carried(&mut self, incoming: &Self) {
        if self.no_payload || incoming.no_payload {
            return;
        }

        self.sources.extend(incoming.sources.iter().cloned());
        self.merge_report_dependencies(incoming, true, None);

        if let Some(support) = incoming.dependency_support() {
            self.include_dependency_support(support);
        }

        self.completeness = self.completeness.include(incoming.completeness);

        for incoming in incoming.address.iter().chain(incoming.address_bounds.iter()) {
            self.include_address_bound(incoming);
        }

        if incoming.owned_backing.is_some() {
            self.merge_backing(incoming, true);
        }
    }

    /// Join alternative evaluated values, including missing generic information.
    pub fn merge(&mut self, incoming: &Self) {
        if self.merge_presence(incoming) {
            self.merge_report_dependencies(incoming, true, None);

            if self.borrow_capability != incoming.borrow_capability {
                self.borrow_capability = None;
            }

            self.observations.retain(|kind| incoming.observations.contains(kind));
            self.merge_backing(incoming, self.completeness.tracked() || incoming.completeness.tracked());
            self.merge_descriptor(incoming);
            self.merge_contents(incoming, self.completeness.join(incoming.completeness));
        }
    }

    /// Assemble captured contents whose explicit reference slots supplement opaque lineage.
    pub fn include_value(&mut self, incoming: &Self) {
        if self.merge_presence(incoming) {
            self.include_present_value(incoming, false);
        }
    }

    /// Supplement a published result with another capture of the same value.
    pub fn complete_published_value(&mut self, capture: &Self) {
        if self.no_payload || capture.no_payload {
            return;
        }

        self.include_present_value(capture, true);
    }

    fn include_present_value(&mut self, incoming: &Self, published: bool) {
        self.merge_report_dependencies(incoming, false, None);

        // Physical staging already selected the result's descriptor and backing alternatives.
        if !published || self.address.as_ref().is_none_or(StorageAddressValue::is_unknown) {
            if self.address.is_none() {
                self.borrow_capability = incoming.borrow_capability;
            } else if incoming.address.is_some() && self.borrow_capability != incoming.borrow_capability {
                self.borrow_capability = None;
            }

            self.merge_descriptor(incoming);
        }

        if !published || self.owned_backing.as_ref().is_none_or(|backing| backing.is_unknown()) {
            self.merge_backing(incoming, false);
        }

        if self.observations.is_empty() {
            self.observations.clone_from(&incoming.observations);
        }

        self.merge_contents(incoming, self.completeness.include(incoming.completeness));
    }

    fn merge_presence(&mut self, incoming: &Self) -> bool {
        if self.no_payload {
            // Live alternatives own descriptors and share immutable target paths.
            *self = if incoming.no_payload {
                Self::no_payload()
            } else {
                incoming.clone()
            };

            return false;
        }

        !incoming.no_payload
    }

    fn merge_descriptor(&mut self, incoming: &Self) {
        match (&mut self.address, &incoming.address) {
            (Some(current), Some(incoming)) => {
                current.merge(incoming);
            }
            (None, Some(incoming)) => {
                // Each captured binding owns alternatives and shares immutable target paths.
                let mut address = incoming.clone();

                if self.completeness.tracked() || self.address_bounds.is_some() {
                    address.bound();
                }

                self.address = Some(address);
            }
            (Some(current), None) if incoming.completeness.tracked() || incoming.address_bounds.is_some() => {
                current.bound()
            }
            _ => {}
        }

        if let Some(bounds) = &incoming.address_bounds {
            self.include_address_bound(bounds);
        }
    }

    fn merge_contents(&mut self, incoming: &Self, completeness: StorageDependencyCompleteness) {
        self.sources.extend(incoming.sources.iter().cloned());

        if let Some(support) = incoming.dependency_support() {
            self.include_dependency_support(support);
        }

        self.completeness = completeness;
    }

    fn merge_backing(&mut self, incoming: &Self, conservative: bool) {
        match (&mut self.owned_backing, &incoming.owned_backing) {
            (Some(backing), Some(incoming)) if backing.as_ref() != incoming.as_ref() => {
                Arc::make_mut(backing).merge(incoming);
            }
            (Some(backing), None) if conservative => Arc::make_mut(backing).bound(),
            (None, Some(backing)) => {
                let mut backing = Arc::clone(backing);

                if conservative {
                    Arc::make_mut(&mut backing).bound();
                }

                self.owned_backing = Some(backing);
            }
            _ => {}
        }
    }
}

impl From<StorageAddressValue> for StorageValueBinding {
    fn from(mut address: StorageAddressValue) -> Self {
        // A published known value with no nonempty target is explicitly empty.
        if address.has_values() && address.targets.is_empty() {
            address.nullable = true;
        }

        Self { address: Some(address), ..Self::default() }
    }
}
