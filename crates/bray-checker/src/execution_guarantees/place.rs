use std::sync::Arc;

use bray_bound_tree::{BoundReferenceTarget, StorageProjection};
use bray_symbols::{AnySymbolId, ConstantTermData, ConstantTermId, SemanticValueStore};

/// Value observations used by construction and read-only normalization.
pub(crate) trait ExecutionValues<Root = PlaceRoot> {
    fn get_value(&self, place: &ComponentPath<Root>) -> Option<&super::ExecutionCondition>;

    fn value_at(&self, place: &ComponentPath<Root>) -> Option<super::ExecutionCondition>
    where
        Root: Clone,
    {
        for length in (0..=place.projections.len()).rev() {
            let prefix = ComponentPath {
                root: place.root.clone(),
                projections: place.projections[..length].into(),
            };

            if let Some(value) = self.get_value(&prefix) {
                return Some(
                    place.projections[length..]
                        .iter()
                        .copied()
                        .fold(value.clone(), super::ExecutionCondition::project),
                );
            }
        }

        None
    }

    /// Declaration normalization may introduce an unbound formal once. An
    /// execution-state reader must not recover an entry after losing its value.
    fn formal_input(&self, place: &ExecutionPlace) -> Option<super::ExecutionCondition> {
        if place.is_pointee() {
            return None;
        }

        Some(super::ExecutionCondition::new(super::ExecutionConditionKind::Input(
            ValueName::initial(place),
        )))
    }
}

impl<Root: Ord> ExecutionValues<Root> for std::collections::BTreeMap<ComponentPath<Root>, super::ExecutionCondition> {
    fn get_value(&self, place: &ComponentPath<Root>) -> Option<&super::ExecutionCondition> {
        self.get(place)
    }
}

/// A place or a value's name, including its selected component path.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ComponentPath<Root> {
    pub(crate) root: Root,
    pub(crate) projections: Arc<[StorageProjection]>,
}

/// A place that holds a value, such as a parameter, a local or a static.
pub type ExecutionPlace = ComponentPath<PlaceRoot>;

/// Names a value by its origin, independently of the place that holds it now.
pub type ValueName = ComponentPath<ValueOrigin>;

/// What holds a value.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum PlaceRoot {
    /// A declared parameter or local.
    Binding(BoundReferenceTarget),
    /// An associated constant.
    Constant(bray_symbols::ConstantTermId),
    /// A selected static instance.
    Static(Arc<bray_symbols::StaticReferenceSelection>),
    /// Storage without a declared name.
    Storage(bray_bound_tree::StorageIdentityId),
    /// Storage reached through a reference or pointer.
    Pointee {
        /// The reached storage.
        target: bray_bound_tree::StorageTarget,
        /// The type that this access reads.
        ty: bray_symbols::TypeId,
        /// The operation that produced the reached storage, when known.
        producer: Option<bray_bound_tree::BoundExecutionSite>,
    },
}

/// Where a value came from.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ValueOrigin {
    /// What the place held at entry, or when the body first read it.
    Initial(PlaceRoot),
    /// A call's argument, by position with the receiver first.
    Argument(bray_symbols::SymbolOrdinal),
    /// An input that an async frame captured.
    FrameInput {
        /// The value that contains the frame.
        holder: Arc<ValueName>,
        /// The position of the captured argument.
        argument: bray_symbols::SymbolOrdinal,
        /// The captured value.
        source: Arc<super::ExecutionCondition>,
    },
}

impl<Root> From<Root> for ComponentPath<Root> {
    fn from(root: Root) -> Self {
        Self { root, projections: Arc::new([]) }
    }
}

impl From<BoundReferenceTarget> for ExecutionPlace {
    fn from(binding: BoundReferenceTarget) -> Self {
        PlaceRoot::Binding(binding).into()
    }
}

impl From<BoundReferenceTarget> for ValueName {
    fn from(binding: BoundReferenceTarget) -> Self {
        ValueOrigin::Initial(PlaceRoot::Binding(binding)).into()
    }
}

impl ValueName {
    /// Names a call's argument by position with the receiver first.
    pub(crate) fn argument(ordinal: bray_symbols::SymbolOrdinal) -> Self {
        ValueOrigin::Argument(ordinal).into()
    }

    /// Names what this place held at entry, or when the body first read it.
    pub fn initial(place: &ExecutionPlace) -> Self {
        Self {
            root: ValueOrigin::Initial(place.root.clone()),
            projections: Arc::clone(&place.projections),
        }
    }

    pub(crate) const fn initial_root(&self) -> Option<&PlaceRoot> {
        match &self.root {
            ValueOrigin::Initial(root) => Some(root),
            ValueOrigin::Argument(_) | ValueOrigin::FrameInput { .. } => None,
        }
    }

    /// Names a constant whose value depends on generic parameters, or such a parameter itself.
    pub(crate) fn constant(values: &SemanticValueStore, term: ConstantTermId) -> Self {
        match values.constant_term_data(term) {
            ConstantTermData::Parameter(parameter) => BoundReferenceTarget::Surface((*parameter).into()).into(),
            _ => Self::initial(&ExecutionPlace::constant_reference(term)),
        }
    }

    /// Returns the constant that this name starts from.
    pub(crate) fn named_constant(&self, values: &SemanticValueStore) -> Option<ConstantTermId> {
        match self.reference() {
            Some(BoundReferenceTarget::Surface(AnySymbolId::GenericConstParameter(parameter))) => Some(
                values
                    .intern_constant_term(ConstantTermData::Parameter(parameter))
                    .expect("a parameter in a condition belongs to this semantic store"),
            ),
            _ => self.constant_term(),
        }
    }

    pub(crate) fn constant_term(&self) -> Option<ConstantTermId> {
        self.initial_root().and_then(PlaceRoot::constant_term)
    }

    /// Whether this is a constant whose value is only known for each instance.
    pub(crate) fn is_constant(&self) -> bool {
        self.constant_term().is_some()
            || matches!(
                self.reference(),
                Some(BoundReferenceTarget::Surface(AnySymbolId::GenericConstParameter(_)))
            )
    }

    /// Returns the binding whose initial value roots this name, when one does.
    pub fn reference(&self) -> Option<BoundReferenceTarget> {
        self.initial_root().and_then(PlaceRoot::reference)
    }
}

#[cfg(test)]
impl ExecutionPlace {
    pub(crate) fn slot(slot: u32) -> Self {
        BoundReferenceTarget::Surface(
            bray_symbols::StaticSymbolId::from_symbol_id(bray_symbols::SymbolId::new(slot)).into(),
        )
        .into()
    }
}

#[cfg(test)]
impl ValueName {
    pub(crate) fn slot(slot: u32) -> Self {
        Self::initial(&ExecutionPlace::slot(slot))
    }
}

impl PlaceRoot {
    const fn constant_term(&self) -> Option<bray_symbols::ConstantTermId> {
        match self {
            Self::Constant(term) => Some(*term),
            _ => None,
        }
    }

    const fn reference(&self) -> Option<BoundReferenceTarget> {
        match self {
            Self::Binding(reference) => Some(*reference),
            Self::Constant(_) | Self::Static(_) | Self::Storage(_) | Self::Pointee { .. } => None,
        }
    }
}

impl ExecutionPlace {
    pub(crate) fn is_pointee(&self) -> bool {
        matches!(self.root, PlaceRoot::Pointee { .. })
    }

    /// Identifies one associated constant application, including its generic arguments.
    pub fn constant_reference(term: bray_symbols::ConstantTermId) -> Self {
        PlaceRoot::Constant(term).into()
    }

    /// Identifies one selected static instance, including its substitution and witnesses.
    pub fn static_instance(selection: bray_symbols::StaticReferenceSelection) -> Self {
        PlaceRoot::Static(Arc::new(selection)).into()
    }

    pub(crate) const fn reference(&self) -> Option<BoundReferenceTarget> {
        self.root.reference()
    }

    pub(crate) fn storage_path(
        storage: &bray_bound_tree::StoragePlan,
        path: &bray_bound_tree::StoragePath,
    ) -> Option<Self> {
        Self::storage_identity(storage, path.root)?.project(&path.projections)
    }

    pub(crate) fn storage_identity(
        storage: &bray_bound_tree::StoragePlan,
        identity: bray_bound_tree::StorageIdentityId,
    ) -> Option<Self> {
        let root = match storage.identity(identity)? {
            bray_bound_tree::StorageIdentity::Static(selection) => {
                return Some(PlaceRoot::Static(selection).into());
            }
            bray_bound_tree::StorageIdentity::Parameter(parameter) => BoundReferenceTarget::Surface(parameter.into()),
            bray_bound_tree::StorageIdentity::PredicateParameter(parameter) => {
                BoundReferenceTarget::Surface(parameter.into())
            }
            bray_bound_tree::StorageIdentity::Receiver(receiver) => BoundReferenceTarget::Surface(receiver.into()),
            bray_bound_tree::StorageIdentity::ContractParameter(parameter) => {
                BoundReferenceTarget::Local(parameter.into())
            }
            bray_bound_tree::StorageIdentity::AnonymousParameter(parameter) => {
                BoundReferenceTarget::Local(parameter.into())
            }
            bray_bound_tree::StorageIdentity::PostconditionResult(result) => BoundReferenceTarget::Local(result.into()),
            kind => {
                if let Some(reference) = storage
                    .binding_targets(bray_bound_tree::StorageBinding::Identity(identity))
                    .find_map(bray_bound_tree::StorageBindingTarget::reference_target)
                    .or_else(|| {
                        storage.root_access(identity).and_then(|access| {
                            storage
                                .binding_targets(bray_bound_tree::StorageBinding::Access(access))
                                .find_map(bray_bound_tree::StorageBindingTarget::reference_target)
                        })
                    })
                {
                    reference
                } else if Self::tracks_local_storage(&kind) {
                    return Some(PlaceRoot::Storage(identity).into());
                } else {
                    return None;
                }
            }
        };

        Some(Self::from(root))
    }

    pub(crate) fn tracks_local_storage(kind: &bray_bound_tree::StorageIdentity) -> bool {
        matches!(
            kind,
            bray_bound_tree::StorageIdentity::LocalOwned(_)
                | bray_bound_tree::StorageIdentity::Temporary(_)
                | bray_bound_tree::StorageIdentity::Evaluated(_)
                | bray_bound_tree::StorageIdentity::Result(_)
                | bray_bound_tree::StorageIdentity::InvocationInput { .. }
                | bray_bound_tree::StorageIdentity::InvocationResult(_)
                | bray_bound_tree::StorageIdentity::ScopedCapability { .. }
                | bray_bound_tree::StorageIdentity::ScopedResultReplacement(_)
        )
    }
}

impl<Root: Clone> ComponentPath<Root> {
    pub(crate) fn value_in(&self, values: &(impl ExecutionValues<Root> + ?Sized)) -> Option<super::ExecutionCondition> {
        values.value_at(self)
    }

    pub(crate) fn project(self, projections: &[StorageProjection]) -> Option<Self> {
        let (place, observed) = self.project_observation(projections);

        (observed.len() == projections.len()).then_some(place)
    }

    /// Selects the nearest observable prefix of a checked physical path.
    pub(crate) fn project_observation(self, path: &[StorageProjection]) -> (Self, &[StorageProjection]) {
        if path.is_empty() {
            return (self, path);
        }

        let length = path.iter().take_while(|projection| projection.names_component()).count();
        let path = &path[..length];
        let projections = self.projections.iter().chain(path).copied().collect();

        (Self { root: self.root, projections }, path)
    }

    pub(crate) fn component(mut self, projection: StorageProjection) -> Self {
        assert!(projection.names_component(), "{projection:?} does not name one component");

        self.projections = self.projections.iter().copied().chain([projection]).collect();

        self
    }

    pub(crate) fn contains(&self, other: &Self) -> bool
    where
        Root: PartialEq,
    {
        self.root == other.root && other.projections.starts_with(&self.projections)
    }
}
