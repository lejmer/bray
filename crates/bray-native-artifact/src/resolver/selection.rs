use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bray_symbols::{NativeSymbolContract, NativeSymbolIdentity};

use crate::{NativeContentDigest, NativeRoot};

pub(super) type SymbolKey = (NativeSymbolIdentity, Option<String>);
pub(super) type StaticAccesses = BTreeMap<SymbolKey, Arc<[[u8; 32]]>>;

pub(super) fn symbol_key(symbol: &NativeSymbolContract) -> SymbolKey {
    (symbol.identity().clone(), symbol.version().map(str::to_owned))
}

/// Identifies a unit within one artifact in a resolver's ordered dependency set.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct NativeUnitLocation {
    /// Ordinal of the artifact supplied to the resolver.
    pub artifact: usize,
    /// Authenticated content identity within that artifact.
    pub digest: NativeContentDigest,
}

/// A reason that one indivisible native unit belongs to the selected product.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum NativeUnitInclusion {
    /// The publisher identified this unit as an owned entry to close transitively.
    Seed,
    /// A concrete program demand names a definition in the unit.
    Demand(NativeSymbolContract),
    /// A selected unit refers to a definition in this unit.
    Reference {
        /// Referring unit.
        from: NativeUnitLocation,
        /// Required native symbol.
        symbol: NativeSymbolContract,
    },
    /// Native initialization or finalization requires the unit.
    Lifecycle(NativeRoot),
    /// Another selected unit requires this unit to be retained with it.
    CoRetention(NativeUnitLocation),
    /// The unit has no exact symbol summary and remains a conservative link input.
    Opaque,
}

/// Closed native units in deterministic dependency-compatible order, with inclusion reasons.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NativeUnitSelection {
    pub(super) units: Vec<NativeUnitLocation>,
    pub(super) reasons: BTreeMap<NativeUnitLocation, BTreeSet<NativeUnitInclusion>>,
    pub(super) statics: Vec<crate::NativeStatic>,
    pub(super) static_accesses: StaticAccesses,
}

impl NativeUnitSelection {
    /// Referencing units precede their providers, except within unavoidable cycles.
    pub fn units(&self) -> &[NativeUnitLocation] {
        &self.units
    }

    /// Returns the complete lifecycle metadata, including statics whose storage the product supplies.
    pub fn statics(&self) -> &[crate::NativeStatic] {
        &self.statics
    }

    /// Returns resolved static accesses for a requested symbol or retained static host entry.
    pub fn static_accesses(&self, symbol: &NativeSymbolContract) -> Option<&[[u8; 32]]> {
        self.static_accesses.get(&symbol_key(symbol)).map(AsRef::as_ref)
    }

    /// Returns all distinct reasons for retaining one unit.
    pub fn reasons(&self, unit: NativeUnitLocation) -> Option<&BTreeSet<NativeUnitInclusion>> {
        self.reasons.get(&unit)
    }
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum SelectionDependency {
    Unit(usize),
    Static([u8; 32]),
}

#[derive(Default)]
pub(super) struct SelectionState {
    pub(super) pending_statics: BTreeSet<[u8; 32]>,
    pub(super) statics: BTreeMap<[u8; 32], crate::NativeStatic>,
    pub(super) external_links: bool,
    pub(super) reasons: BTreeMap<usize, BTreeSet<NativeUnitInclusion>>,
    pub(super) pending: BTreeSet<usize>,
    pub(super) members: BTreeSet<(usize, usize)>,
    pub(super) pending_members: BTreeSet<(usize, usize)>,
    pub(super) edges: BTreeMap<SelectionDependency, BTreeSet<SelectionDependency>>,
    pub(super) roots: BTreeMap<SymbolKey, BTreeSet<SelectionDependency>>,
}

impl SelectionState {
    pub(super) fn include_member(&mut self, unit: usize, member: usize) {
        if self.members.insert((unit, member)) {
            self.pending_members.insert((unit, member));
        }
    }

    pub(super) fn include(&mut self, unit: usize, reason: NativeUnitInclusion, from: Option<SelectionDependency>) {
        match self.reasons.entry(unit) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert([reason].into());
                self.pending.insert(unit);
            }
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                entry.get_mut().insert(reason);
            }
        }

        if let Some(from) = from {
            self.edges.entry(from).or_default().insert(SelectionDependency::Unit(unit));
        }
    }

    pub(super) fn connect(
        &mut self,
        symbol: &NativeSymbolContract,
        from: Option<SelectionDependency>,
        to: SelectionDependency,
    ) {
        match from {
            Some(from) => self.edges.entry(from).or_default().insert(to),
            None => self.roots.entry(symbol_key(symbol)).or_default().insert(to),
        };
    }

    pub(super) fn close_dependencies(&self) -> (Vec<usize>, StaticAccesses) {
        let components = bray_base::strongly_connected_components(
            self.reasons
                .keys()
                .copied()
                .map(SelectionDependency::Unit)
                .chain(self.statics.keys().copied().map(SelectionDependency::Static)),
            |node| self.edges.get(&node).into_iter().flatten().copied(),
        );

        let component_of = components
            .iter()
            .enumerate()
            .flat_map(|(component, members)| members.iter().map(move |&node| (node, component)))
            .collect::<BTreeMap<_, _>>();

        let mut summaries = vec![Arc::<[[u8; 32]]>::from([]); components.len()];

        for (component, members) in components.iter().enumerate().rev() {
            let mut accesses = BTreeSet::new();
            let mut dependencies = BTreeSet::new();

            for node in members {
                if let SelectionDependency::Static(identity) = node {
                    accesses.insert(*identity);
                }

                dependencies.extend(
                    self.edges
                        .get(node)
                        .into_iter()
                        .flatten()
                        .map(|successor| component_of[successor])
                        .filter(|&next| next != component),
                );
            }

            for dependency in dependencies {
                accesses.extend(summaries[dependency].iter().copied());
            }

            summaries[component] = accesses.into_iter().collect::<Vec<_>>().into();
        }

        let accesses = self
            .roots
            .iter()
            .map(|(symbol, nodes)| {
                let identities = nodes
                    .iter()
                    .flat_map(|node| summaries[component_of[node]].iter().copied())
                    .collect::<BTreeSet<_>>();

                (symbol.clone(), identities.into_iter().collect::<Vec<_>>().into())
            })
            .collect();

        let order = components
            .into_iter()
            .flatten()
            .filter_map(|node| match node {
                SelectionDependency::Unit(unit) => Some(unit),
                SelectionDependency::Static(_) => None,
            })
            .collect();

        (order, accesses)
    }
}
