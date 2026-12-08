use std::collections::BTreeSet;

use crate::storage::StorageProjection;
use crate::storage::target::StorageTarget as Target;

/// Which storage incarnation or lifetime a checked transition retires.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum StorageValueRetirement {
    /// Retire inline storage without following separately owned backing.
    Storage,
    /// Retire the producing storage namespace, including its backing descriptors.
    Producer,
    /// End the reached allocation's lifetime and its dependent access guarantees.
    Backing,
}

/// A storage target and the retirement a checked transition applies to it.
pub type StorageTargetRetirement = (Target, StorageValueRetirement);

impl StorageValueRetirement {
    /// Whether the target's stored descriptor belongs to the retired incarnation.
    pub fn contains(self, current: &Target, target: &Target) -> bool {
        match self {
            Self::Storage => current.contains_storage(target),
            Self::Producer => current.contains(target),
            Self::Backing => false,
        }
    }

    /// Whether an address into the reached allocation has lost its backing.
    pub fn ends_backing(self, current: &Target, target: &Target) -> bool {
        self == Self::Backing && current.contains_storage(target)
    }
}

/// One evaluated operand and its possible mutation region. Bounds never supply an address.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct StorageMutationTarget {
    /// The actual addressed location, absent when only a region is established.
    pub address: Option<Target>,
    /// Conservative region that execution may affect.
    pub footprint: Target,
}

impl StorageMutationTarget {
    /// Binds direct locations or the descriptors stored in them.
    pub fn resolve_locations(
        locations: Vec<Target>,
        indirect: bool,
        mut read: impl FnMut(Target) -> Option<Vec<Self>>,
    ) -> Option<Vec<Self>> {
        if !indirect {
            return Some(locations.into_iter().map(Self::location).collect());
        }

        let mut targets = Vec::new();

        for location in locations {
            targets.extend(read(location)?);
        }

        Some(targets)
    }

    /// Returns the conservative mutation region without asserting an actual address.
    pub fn footprint(&self) -> &Target {
        &self.footprint
    }

    /// Captures a checked storage location as an actual mutation operand.
    pub fn location(target: Target) -> Self {
        // The address owns its descriptor while both paths share immutable projections.
        Self {
            address: target.is_exact().then(|| target.clone()),
            footprint: target,
        }
    }

    /// Records a mutation region with no corresponding actual-address claim.
    pub fn bounded(footprint: Target) -> Self {
        Self { address: None, footprint }
    }

    /// Captures actual descriptor alternatives separately from their conservative regions.
    pub fn reference(address: Option<&StorageAddressValue>, regions: Vec<Target>) -> Vec<Self> {
        regions
            .into_iter()
            .map(|footprint| {
                let actual = address.filter(|address| {
                    address.has_values() && address.targets.contains(&footprint) && footprint.is_exact()
                });

                // A captured address owns its descriptor independently of later slot replacement.
                Self {
                    address: actual.map(|_| footprint.clone()),
                    footprint,
                }
            })
            .collect()
    }

    /// Selects a component of the captured operand without rereading its descriptor.
    pub fn project(self, suffix: &[StorageProjection]) -> Self {
        Self {
            address: self.address.map(|address| address.project(suffix)).filter(Target::is_exact),
            footprint: self.footprint.project(suffix),
        }
    }
}

/// Precision of an evaluated address, independent of allocation identity or authority.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
enum AddressKnowledge {
    #[default]
    Values,
    Regions,
    DisplacedValues,
    DisplacedRegions,
    Unknown,
}

impl AddressKnowledge {
    fn join(self, incoming: Self) -> Self {
        match (self, incoming) {
            (Self::Unknown, _) | (_, Self::Unknown) => Self::Unknown,
            (Self::DisplacedRegions, _)
            | (_, Self::DisplacedRegions)
            | (Self::Regions, Self::DisplacedValues)
            | (Self::DisplacedValues, Self::Regions) => Self::DisplacedRegions,
            (Self::DisplacedValues, _) | (_, Self::DisplacedValues) => Self::DisplacedValues,
            (Self::Regions, _) | (_, Self::Regions) => Self::Regions,
            (Self::Values, Self::Values) => Self::Values,
        }
    }
}

/// Evaluated address alternatives and their precision, separately from ownership or allocation freshness.
#[derive(Clone, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct StorageAddressValue {
    /// Address alternatives or region bounds, according to this value's retained precision.
    pub targets: BTreeSet<Target>,
    knowledge: AddressKnowledge,
    /// An actual empty alternative, independent of the nonempty targets.
    pub nullable: bool,
}

impl StorageAddressValue {
    /// Creates one actual evaluated address alternative.
    pub fn one(target: Target) -> Self {
        Self::from_targets([target])
    }

    /// Creates a complete set of evaluated nonempty address alternatives.
    pub fn from_targets(targets: impl IntoIterator<Item = Target>) -> Self {
        Self {
            targets: targets.into_iter().collect(),
            ..Self::default()
        }
    }

    /// Creates an actual empty address alternative.
    pub fn empty() -> Self {
        Self { nullable: true, ..Self::default() }
    }

    /// Creates an address with unknown value and unknown region.
    pub fn unknown() -> Self {
        Self {
            knowledge: AddressKnowledge::Unknown,
            ..Self::default()
        }
    }

    /// Whether the address has no established finite region.
    pub fn is_unknown(&self) -> bool {
        self.knowledge == AddressKnowledge::Unknown
    }

    /// Whether arithmetic has lost the addressed offset within its allocation.
    pub fn is_displaced(&self) -> bool {
        matches!(
            self.knowledge,
            AddressKnowledge::DisplacedValues | AddressKnowledge::DisplacedRegions
        )
    }

    /// Whether the targets only bound the possible addressed region.
    pub fn is_bounded(&self) -> bool {
        matches!(self.knowledge, AddressKnowledge::Regions | AddressKnowledge::DisplacedRegions)
    }

    /// Whether nonempty targets are actual address alternatives without an additional null alternative.
    pub fn has_values(&self) -> bool {
        self.is_value_set() && (!self.nullable || self.targets.is_empty())
    }

    /// These are evaluated address alternatives, including any known empty alternative.
    pub(super) fn is_value_set(&self) -> bool {
        self.knowledge == AddressKnowledge::Values
    }

    /// Whether an actual empty alternative remains possible.
    pub fn has_empty_alternative(&self) -> bool {
        !self.is_unknown() && self.nullable
    }

    /// Drops address precision without turning retained bounds into absence.
    pub fn forget_value(&mut self) {
        self.knowledge = AddressKnowledge::Unknown;
    }

    /// Demotes evaluated alternatives to conservative region information.
    pub fn bound(&mut self) {
        self.knowledge = self.knowledge.join(AddressKnowledge::Regions);
    }

    /// Loses offset knowledge after address arithmetic.
    pub fn displace(&mut self) {
        if self.nullable {
            // Arithmetic from a null alternative has no established allocation bound.
            self.forget_value();
            self.nullable = false;
        }

        self.knowledge = self.knowledge.join(AddressKnowledge::DisplacedValues);
    }

    /// Joins alternative address knowledge and retains possible empty alternatives.
    pub fn merge(&mut self, incoming: &Self) -> bool {
        let count = self.targets.len();
        let knowledge = self.knowledge;
        let nullable = self.nullable;

        // Each alternative set owns descriptors and shares immutable projection paths.
        self.targets.extend(incoming.targets.iter().cloned());
        self.knowledge = self.knowledge.join(incoming.knowledge);
        self.nullable |= incoming.nullable;

        self.targets.len() != count || self.knowledge != knowledge || self.nullable != nullable
    }

    /// Moves affected descriptors to the previous incarnation of the storage namespace.
    pub fn retire(&mut self, current: &Target, retirement: StorageValueRetirement) {
        let targets = self
            .targets
            .range(current.clone()..)
            .take_while(|target| current.contains(target))
            .filter(|target| retirement.contains(current, target))
            .cloned()
            .collect::<Vec<_>>();

        for target in targets {
            self.targets.remove(&target);

            self.targets.insert(Target { previous: true, ..target });
        }
    }

    pub(super) fn reaches_incarnation(&self, current: &Target, retirement: StorageValueRetirement) -> bool {
        self.targets
            .range(current.clone()..)
            .take_while(|target| current.contains(target))
            .any(|target| retirement.contains(current, target))
    }

    /// Installs the new incarnation in a descriptor's reached alternatives.
    pub(in crate::storage) fn commit_producers(&mut self) {
        if self.targets.iter().any(Target::is_staged) {
            self.targets = std::mem::take(&mut self.targets)
                .into_iter()
                .map(Target::commit_producer)
                .collect();
        }
    }

    /// Whether one current, undisplaced, nonempty address is established.
    pub fn is_exact(&self) -> bool {
        self.single_location().is_some_and(Target::is_exact)
    }

    /// Returns the only evaluated location when there is one nonempty alternative.
    pub fn single_location(&self) -> Option<&Target> {
        if self.has_values() && self.targets.len() == 1 {
            self.targets.first()
        } else {
            None
        }
    }

    /// Obtains the possible actual addresses of an evaluated descriptor.
    pub fn actual_targets(&self) -> Option<Vec<Target>> {
        (self.has_values() && self.targets.iter().all(Target::is_exact)).then(|| self.targets.iter().cloned().collect())
    }

    /// Projects evaluated addresses without turning a region into an actual address.
    pub fn project(mut self, projections: &[StorageProjection]) -> Self {
        if !projections.is_empty() {
            self.targets = self.targets.iter().map(|target| target.project(projections)).collect();
        }

        self
    }

    /// Returns conservative regions when their enclosing allocation boundaries are known.
    pub fn regions(&self) -> Option<Vec<Target>> {
        if self.is_unknown() {
            return None;
        }

        self.targets
            .iter()
            .map(|target| {
                if self.is_displaced() {
                    target.allocation_region()
                } else {
                    Some(target.clone())
                }
            })
            .collect()
    }
}
