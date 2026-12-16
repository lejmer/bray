use bray_bound_tree::BoundOperator;
use bray_symbols::ConstantValueData;
use std::cmp::Ordering;
use std::collections::HashSet;
use std::sync::{Arc, OnceLock};

use super::operands::ExecutionOperands;
use super::traversal::{NodeIdentity, visit_once};

/// How a current observation relates to the storage or value that retains it.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ExecutionObservationKind {
    /// Current contents belong to this complete owned value.
    Owned,
    /// Current reached data is observed through a retained reference value.
    Reference,
    /// Copied scalar data is observed at an independently identified storage place.
    Scalar,
}

/// Whether a descriptor is supplied directly or read through a view of its storage.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ExecutionDescriptorKind {
    /// Retain a reference descriptor independently of its reached contents.
    Reference,
    /// Read the current value before selecting its descriptor.
    Value,
}

/// The control-flow boundary that joins observations of current storage.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ExecutionJoinSite {
    /// A CFG block with converging predecessors.
    Block(bray_bound_tree::BoundUnitId, u32),
    /// A publication that joins possible outcomes of the same expression.
    Publication(bray_bound_tree::BoundExpressionId),
}

/// The type that a call returns.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ExecutionCallResult {
    pub(crate) ty: bray_symbols::TypeId,
    /// A returned reference identifies its referent without owning it.
    pub(crate) is_reference: bool,
}

impl ExecutionCallResult {
    /// Describes a result of the given type.
    pub fn new(values: &bray_symbols::SemanticValueStore, ty: bray_symbols::TypeId) -> Self {
        Self {
            ty,
            is_reference: matches!(values.type_data(ty), bray_symbols::TypeData::Borrow { .. }),
        }
    }

    /// Replaces the type.
    pub fn map<E>(
        self,
        values: &bray_symbols::SemanticValueStore,
        map: impl FnOnce(bray_symbols::TypeId) -> Result<bray_symbols::TypeId, E>,
    ) -> Result<Self, E> {
        Ok(Self::new(values, map(self.ty)?))
    }
}

/// A bounded, source-independent value used to compare entry and completion conditions.
#[derive(Clone, Debug, Eq, Hash, PartialEq, PartialOrd)]
pub enum ExecutionConditionKind {
    /// A checked Boolean value.
    Boolean(bool),
    /// An active union tag in a checked aggregate snapshot.
    Variant(bray_symbols::UnionVariantSymbolId),
    /// A constructed union snapshot with its exact active tag.
    Tagged(bray_symbols::UnionVariantSymbolId, Arc<ExecutionCondition>),
    /// A test of a union tag, independent of its payload.
    VariantTest(bray_symbols::UnionVariantSymbolId, Arc<ExecutionCondition>),
    /// An immutable nullable presence or union tag, without payload data or authority.
    Discriminant(Arc<ExecutionCondition>),
    /// Immutable descriptor data, independently of current reached contents.
    Descriptor(ExecutionDescriptorKind, Arc<ExecutionCondition>),
    /// A checked literal value.
    Literal(Arc<ConstantValueData>),
    /// The value of a supplied input before execution begins.
    Input(crate::execution_guarantees::ValueName),
    /// The value produced by normal completion.
    Result,
    /// The value produced by one runtime expression, without inventing its contents.
    Expression(bray_bound_tree::BoundExpressionId),
    /// The capability produced by successful entry at one actual with occurrence.
    ScopedCapability(bray_bound_tree::BoundExpressionId),
    /// The present branch of a nullable value, retaining its contained owner.
    Present(Arc<ExecutionCondition>),
    /// An aggregate snapshot with checked component values over its immutable base.
    /// Unlisted components retain the base identity, but explicit unknown components do not.
    Constructed(
        Arc<ExecutionCondition>,
        Arc<[(bray_bound_tree::StorageProjection, ExecutionCondition)]>,
    ),
    /// A checked whole-value storage operation over actual captured operands.
    StorageValue(
        bray_symbols::CapturedValueOperation<bray_bound_tree::StorageProjection>,
        ExecutionOperands,
    ),
    /// One evaluated value and the inline physical information captured with it.
    CapturedValue {
        value: Arc<ExecutionCondition>,
        storage: Arc<bray_bound_tree::StorageCapturedValue>,
    },
    /// The actual future or task value and its complete latent environment.
    DeferredValue {
        value: Arc<ExecutionCondition>,
        frame: Arc<crate::execution_guarantees::ExecutionDeferredValue>,
    },
    /// Current data retains its identity independently of its observation role.
    /// Reference contents never transfer ownership of the reached storage.
    Observation {
        owner: Arc<ExecutionCondition>,
        contents: Arc<ExecutionCondition>,
        kind: ExecutionObservationKind,
    },
    /// Fresh contents of one value identity after a checked mutation.
    /// The identity carries no previous contents or new guarantee.
    PostState(bray_bound_tree::StorageMutation, Arc<ExecutionCondition>),
    /// The current value of storage where control-flow predecessors meet.
    Joined(ExecutionJoinSite, crate::execution_guarantees::ExecutionPlace),
    /// Whether the numbered join was reached from its incoming side rather than from the side it already held.
    /// Each join along one execution takes a new number, so a fact that holds on only one side survives the join
    /// as "this side implies the fact".
    JoinPath(u32),
    /// A produced opaque scalar datum with an immutable execution identity and no owner authority.
    ScalarValue(Arc<ExecutionCondition>),
    /// A proof-only correspondence between the same immutable data observations.
    /// This is not numeric equality and carries no ownership or trusted evidence.
    ValueAlias(Arc<ExecutionCondition>, Arc<ExecutionCondition>),
    /// Immutable initialized-state observation at an ownership join. The value
    /// identity distinguishes incarnations without becoming access authority.
    InitializedSnapshot(
        crate::execution_guarantees::ExecutionPlace,
        Arc<ExecutionCondition>,
        Arc<ExecutionCondition>,
    ),
    /// A selected built-in operation on other known values.
    Operation(BoundOperator, ExecutionOperands),
    /// A checked predicate application, compared by declaration and selected arguments.
    Predicate(
        bray_symbols::PredicateDefinitionSymbolId,
        bray_symbols::GenericSubstitutionId,
        ExecutionOperands,
    ),
    /// A checked deterministic callable application with stable declaration and argument identity.
    Call(
        bray_symbols::CallableInstanceData,
        Option<bray_symbols::CallImplementation>,
        Arc<[bray_symbols::ImplementationInstanceId]>,
        ExecutionOperands,
        Option<ExecutionCallResult>,
    ),
    /// One component of an observed immutable value.
    Projection(bray_bound_tree::StorageProjection, Arc<ExecutionCondition>),
    /// The element of a sequence at an index that isn't a constant.
    Element(Arc<ExecutionCondition>, Arc<ExecutionCondition>),
    /// Elements that are all this value, such as those of a repeated array.
    Repeated(Arc<ExecutionCondition>),
    /// A predicate occurrence that must be established by trusted evidence.
    Trusted(Arc<ExecutionCondition>),
    /// The contents reached through a borrowed predicate argument, rather than an immutable value snapshot.
    Borrowed(Arc<ExecutionCondition>),
    /// A conditional guarantee's entry guard. Captured guards have already been substituted at entry.
    Entry {
        condition: Arc<ExecutionCondition>,
        captured: bool,
    },
    /// An opaque value of the MIR body being checked, with its type.
    BodyValue(crate::body::BodyValueName, bray_symbols::TypeId),
    /// The same value, where a trusted condition speaks of its owner. Another value that contains the same is not equal
    /// to it.
    BodyOwner(crate::body::BodyValueName, bray_symbols::TypeId),
    /// Meaning that cannot currently be established.
    Unknown,
}

/// An immutable execution condition with shared structure and a cached structural hash.
#[derive(Clone)]
pub struct ExecutionCondition(pub(super) Arc<ConditionNode>);

pub(in crate::execution_guarantees) struct ConditionNode {
    pub(super) kind: ExecutionConditionKind,
    pub(super) hash: u64,
    contains_deferred: bool,
    contains_storage: bool,
    contains_redundant_reference_context: bool,
    may_observe_live_value: bool,
    prefix_starts_empty: bool,
    // Each identified value or storage root sets one bit. A subterm can equal
    // another condition only if this node's bits include all of that condition's bits.
    roots: u64,
    // Each storage mutation that can invalidate a subterm sets one bit. A
    // mutation whose bit is absent cannot invalidate this condition.
    mutations: u64,
    // The highest join path number that this condition names, or zero.
    join_path: u32,
    depth: u32,
    // The two caches below are memos of the fields above. Hashing, equality and
    // ordering must never read them, because conditions are map and set keys and
    // `clippy.toml` exempts this type from `mutable_key_type` on that basis.
    //
    // A stripped value is a rebuilt descendant tree, so retaining it here cannot
    // form a cycle. None records that stripping leaves this node unchanged.
    without_storage: OnceLock<Option<ExecutionCondition>>,
    values: OnceLock<Box<[u64]>>,
    // Only a published canonical node owns an interner entry.
    interned: bool,
}

impl Drop for ConditionNode {
    fn drop(&mut self) {
        if self.interned {
            super::interning::release(self);
        }
    }
}

impl std::fmt::Debug for ConditionNode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ConditionNode")
            .field("kind", &self.kind)
            .field("hash", &self.hash)
            .finish()
    }
}

impl ConditionNode {
    fn new(kind: ExecutionConditionKind) -> Self {
        let hash = super::hashing::structural_hash(&kind);
        let may_observe_live_value = kind.may_observe_live_value();

        let mut contains_deferred = matches!(kind, ExecutionConditionKind::DeferredValue { .. });
        let mut contains_storage = contains_deferred || matches!(kind, ExecutionConditionKind::CapturedValue { .. });

        let mut contains_redundant_reference_context = match &kind {
            ExecutionConditionKind::Observation {
                owner,
                contents,
                kind: super::ExecutionObservationKind::Reference,
            } => ExecutionCondition::redundant_reference_contents(owner, contents).is_some(),
            ExecutionConditionKind::DeferredValue { value, .. } => value.contains_redundant_reference_context(),
            _ => false,
        };

        let mut roots = kind.root_bit();
        let mut mutations = kind.mutation_bits();

        let mut join_path = match &kind {
            ExecutionConditionKind::JoinPath(path) => *path,
            _ => 0,
        };

        let mut depth = 1;

        // One pass keeps node construction to a single child iterator.
        let _ = kind.try_for_each_structural_child(&mut |child| {
            contains_deferred |= child.contains_deferred();
            contains_storage |= child.contains_storage();
            contains_redundant_reference_context |= child.contains_redundant_reference_context();
            roots |= child.0.roots;
            mutations |= child.0.mutations;
            join_path = join_path.max(child.0.join_path);
            depth = depth.max(child.0.depth + 1);

            std::ops::ControlFlow::Continue(())
        });

        let prefix_starts_empty = match &kind {
            ExecutionConditionKind::StorageValue(bray_symbols::CapturedValueOperation::EmptyPrefix, _) => true,
            ExecutionConditionKind::StorageValue(bray_symbols::CapturedValueOperation::Append, operands) => {
                operands[0].prefix_starts_empty()
            }
            _ => false,
        };

        Self {
            kind,
            hash,
            contains_deferred,
            contains_storage,
            contains_redundant_reference_context,
            may_observe_live_value,
            prefix_starts_empty,
            roots,
            mutations,
            join_path,
            depth,
            without_storage: OnceLock::new(),
            values: OnceLock::new(),
            interned: false,
        }
    }

    #[cfg(test)]
    fn with_test_hash(kind: ExecutionConditionKind, hash: u64) -> Self {
        let mut node = Self::new(kind);

        node.hash = hash;

        node
    }

    pub(super) const fn hash(&self) -> u64 {
        self.hash
    }

    pub(super) fn mark_interned(&mut self) {
        self.interned = true;
    }

    /// Whether this node and a node with canonical children have equal fields,
    /// identical children and the same storage and frame records.
    ///
    /// Captured storage and deferred frames compare by contents, but state
    /// transitions map each record by identity, so equal records stay distinct.
    pub(super) fn same_node(&self, other: &Self) -> bool {
        let same_records = match (&self.kind, &other.kind) {
            (
                ExecutionConditionKind::CapturedValue { storage, .. },
                ExecutionConditionKind::CapturedValue { storage: other, .. },
            ) => Arc::ptr_eq(storage, other),
            (
                ExecutionConditionKind::DeferredValue { frame, .. },
                ExecutionConditionKind::DeferredValue { frame: other, .. },
            ) => Arc::ptr_eq(frame, other),
            _ => true,
        };

        same_records
            && self.shallow_cmp(other).is_eq()
            && self
                .cmp_parts(other, &mut |left, right| {
                    if Arc::ptr_eq(&left.0, &right.0) {
                        Ordering::Equal
                    } else {
                        Ordering::Less
                    }
                })
                .is_eq()
    }
}

impl ExecutionCondition {
    /// Creates a condition from its checked structural kind.
    pub fn new(kind: ExecutionConditionKind) -> Self {
        Self(super::interning::intern(ConditionNode::new(kind)))
    }

    /// Returns the condition's structural kind.
    pub fn kind(&self) -> &ExecutionConditionKind {
        &self.0.kind
    }

    /// How many operations are nested in the condition.
    pub(in crate::execution_guarantees) fn depth(&self) -> u32 {
        self.0.depth
    }

    pub(in crate::execution_guarantees) fn address(&self) -> usize {
        Arc::as_ptr(&self.0).addr()
    }

    /// Hashes of the values and the called functions in this condition. Conditions that have none in common say
    /// nothing about each other.
    pub(in crate::execution_guarantees) fn values(&self) -> &[u64] {
        self.0.values.get_or_init(|| {
            let call = self.0.kind.call_hash();
            let mut values = self.0.kind.root_hash().into_iter().chain(call).collect::<Vec<_>>();

            for child in self.children() {
                values.extend_from_slice(child.values());
            }

            values.sort_unstable();
            values.dedup();

            values.into()
        })
    }

    pub(super) fn contains_deferred(&self) -> bool {
        self.0.contains_deferred
    }

    /// The highest join path number that this condition names, or zero when it names none.
    pub(crate) fn last_join_path(&self) -> u32 {
        self.0.join_path
    }

    /// The root bits of every identified value or storage root in this condition.
    pub(crate) fn roots(&self) -> u64 {
        self.0.roots
    }

    /// The memoized result of a pure rewrite of this node into a value without its own root.
    pub(super) fn without_storage_memo(&self, rewrite: impl FnOnce(&Self) -> Self) -> Self {
        self.0
            .without_storage
            .get_or_init(|| {
                let rewritten = rewrite(self);

                (!Arc::ptr_eq(&rewritten.0, &self.0)).then_some(rewritten)
            })
            .clone()
            .unwrap_or_else(|| self.clone())
    }

    /// Whether a subterm can equal an input with these root bits. `u64::MAX`
    /// admits every subterm, including inputs that have no identified root.
    pub(crate) fn may_contain(&self, roots: u64) -> bool {
        roots == u64::MAX || self.0.roots & roots != 0
    }

    /// Whether a subterm can equal a condition with exactly these root bits. A
    /// condition without identified roots can equal any subterm.
    pub(super) fn may_contain_all(&self, roots: u64) -> bool {
        roots & !self.0.roots == 0
    }

    pub(super) fn may_depend_on(&self, mutation: bray_bound_tree::StorageMutation) -> bool {
        self.0.mutations & super::traversal::mutation_bit(mutation.occurrence()) != 0
    }

    pub(super) fn contains_storage(&self) -> bool {
        self.0.contains_storage
    }

    pub(super) fn contains_redundant_reference_context(&self) -> bool {
        self.0.contains_redundant_reference_context
    }
    pub(super) fn may_observe_live_value(&self) -> bool {
        self.0.may_observe_live_value
    }

    /// The prefix was built from an empty buffer, so it covers all initialized elements.
    pub(crate) fn prefix_starts_empty(&self) -> bool {
        self.computed_value().0.prefix_starts_empty
    }

    /// Returns a shared Boolean condition.
    pub fn boolean(value: bool) -> Self {
        static TRUE: std::sync::LazyLock<ExecutionCondition> =
            std::sync::LazyLock::new(|| ExecutionCondition::new(ExecutionConditionKind::Boolean(true)));

        static FALSE: std::sync::LazyLock<ExecutionCondition> =
            std::sync::LazyLock::new(|| ExecutionCondition::new(ExecutionConditionKind::Boolean(false)));

        if value {
            TRUE.clone()
        } else {
            FALSE.clone()
        }
    }

    /// Returns the shared unknown condition.
    pub fn unknown() -> Self {
        static UNKNOWN: std::sync::LazyLock<ExecutionCondition> =
            std::sync::LazyLock::new(|| ExecutionCondition::new(ExecutionConditionKind::Unknown));

        UNKNOWN.clone()
    }

    /// Returns the shared completion result condition.
    pub fn result() -> Self {
        static RESULT: std::sync::LazyLock<ExecutionCondition> =
            std::sync::LazyLock::new(|| ExecutionCondition::new(ExecutionConditionKind::Result));

        RESULT.clone()
    }

    pub(super) fn cached_hash(&self) -> u64 {
        self.0.hash
    }

    #[cfg(test)]
    pub(super) fn with_test_hash(kind: ExecutionConditionKind, hash: u64) -> Self {
        Self(Arc::new(ConditionNode::with_test_hash(kind, hash)))
    }
}

impl ExecutionCondition {
    // Limits walks over values, owners and joined paths. Proofs have no such limit.
    pub(crate) const WORK_LIMIT: usize = bray_symbols::EXECUTION_CONDITION_WORK_LIMIT;

    pub(crate) fn is_unknown(&self) -> bool {
        let mut condition = self;

        loop {
            match condition.kind() {
                ExecutionConditionKind::Unknown => return true,
                ExecutionConditionKind::Trusted(value)
                | ExecutionConditionKind::CapturedValue { value, .. }
                | ExecutionConditionKind::DeferredValue { value, .. }
                | ExecutionConditionKind::Borrowed(value)
                | ExecutionConditionKind::Discriminant(value)
                | ExecutionConditionKind::Descriptor(_, value)
                | ExecutionConditionKind::Present(value)
                | ExecutionConditionKind::Projection(_, value)
                | ExecutionConditionKind::VariantTest(_, value)
                | ExecutionConditionKind::Entry { condition: value, .. } => condition = value,
                _ => return false,
            }
        }
    }
    pub(crate) fn contains_trusted(&self) -> bool {
        if let ExecutionConditionKind::Operation(_, operands)
        | ExecutionConditionKind::Predicate(_, _, operands)
        | ExecutionConditionKind::Call(_, _, _, operands, _) = self.kind()
        {
            return operands.contains_trusted();
        }

        self.contains_trusted_in(&mut HashSet::new(), false)
    }

    fn contains_trusted_in<'a>(&'a self, seen: &mut HashSet<NodeIdentity<'a>>, pending: bool) -> bool {
        if !visit_once(seen, NodeIdentity(self), pending) {
            return false;
        }

        match self.kind() {
            ExecutionConditionKind::ValueAlias(left, right) | ExecutionConditionKind::Element(left, right) => {
                left.contains_trusted_in(seen, true) || right.contains_trusted_in(seen, pending)
            }
            ExecutionConditionKind::Trusted(_) => true,
            ExecutionConditionKind::Operation(_, operands)
            | ExecutionConditionKind::StorageValue(_, operands)
            | ExecutionConditionKind::Predicate(_, _, operands)
            | ExecutionConditionKind::Call(_, _, _, operands, _) => operands.contains_trusted(),
            ExecutionConditionKind::Tagged(_, value)
            | ExecutionConditionKind::CapturedValue { value, .. }
            | ExecutionConditionKind::DeferredValue { value, .. }
            | ExecutionConditionKind::VariantTest(_, value)
            | ExecutionConditionKind::Discriminant(value)
            | ExecutionConditionKind::Descriptor(_, value)
            | ExecutionConditionKind::Present(value)
            | ExecutionConditionKind::Repeated(value)
            | ExecutionConditionKind::Projection(_, value)
            | ExecutionConditionKind::Borrowed(value)
            | ExecutionConditionKind::Entry { condition: value, .. } => value.contains_trusted_in(seen, pending),
            ExecutionConditionKind::Observation { owner, contents: value, .. } => {
                owner.contains_trusted_in(seen, true) || value.contains_trusted_in(seen, pending)
            }
            ExecutionConditionKind::Constructed(base, fields) => {
                base.contains_trusted_in(seen, pending || !fields.is_empty())
                    || fields
                        .iter()
                        .enumerate()
                        .any(|(index, (_, value))| value.contains_trusted_in(seen, pending || index + 1 < fields.len()))
            }
            ExecutionConditionKind::Boolean(_)
            | ExecutionConditionKind::Variant(_)
            | ExecutionConditionKind::Literal(_)
            | ExecutionConditionKind::Input(_)
            | ExecutionConditionKind::Result
            | ExecutionConditionKind::Expression(_)
            | ExecutionConditionKind::ScopedCapability(_)
            | ExecutionConditionKind::PostState(_, _)
            | ExecutionConditionKind::Joined(..)
            | ExecutionConditionKind::JoinPath(_)
            | ExecutionConditionKind::ScalarValue(_)
            | ExecutionConditionKind::InitializedSnapshot(_, _, _)
            | ExecutionConditionKind::BodyValue(..)
            | ExecutionConditionKind::BodyOwner(..)
            | ExecutionConditionKind::Unknown => false,
        }
    }

    pub(crate) fn contains_unknown(&self) -> bool {
        if let ExecutionConditionKind::Operation(_, operands) = self.kind() {
            return operands.contains_unknown();
        }

        self.contains_unknown_in(&mut HashSet::new(), false)
    }

    fn contains_unknown_in<'a>(&'a self, seen: &mut HashSet<NodeIdentity<'a>>, pending: bool) -> bool {
        if !visit_once(seen, NodeIdentity(self), pending) {
            return false;
        }

        match self.kind() {
            ExecutionConditionKind::ValueAlias(left, right) | ExecutionConditionKind::Element(left, right) => {
                left.contains_unknown_in(seen, true) || right.contains_unknown_in(seen, pending)
            }
            ExecutionConditionKind::Operation(_, operands) => operands.contains_unknown(),
            ExecutionConditionKind::StorageValue(_, operands) => operands.contains_unknown(),
            ExecutionConditionKind::Observation { owner, contents: value, .. } => {
                owner.contains_unknown_in(seen, true) || value.contains_unknown_in(seen, pending)
            }
            ExecutionConditionKind::Trusted(value)
            | ExecutionConditionKind::CapturedValue { value, .. }
            | ExecutionConditionKind::DeferredValue { value, .. }
            | ExecutionConditionKind::Borrowed(value)
            | ExecutionConditionKind::Discriminant(value)
            | ExecutionConditionKind::Descriptor(_, value)
            | ExecutionConditionKind::Present(value)
            | ExecutionConditionKind::Projection(_, value)
            | ExecutionConditionKind::VariantTest(_, value)
            | ExecutionConditionKind::Entry { condition: value, .. } => value.contains_unknown_in(seen, pending),
            _ => self.is_unknown(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::Arc;

    use bray_bound_tree::BoundOperator::LogicalOr;
    use bray_symbols::{SymbolId, UnionVariantSymbolId};

    use super::{ExecutionCondition as C, ExecutionConditionKind as K};

    #[test]
    fn property_queries_visit_shared_nodes_once_without_crossing_opaque_boundaries() {
        let mut shared = C::boolean(false);

        for _ in 0..20 {
            shared = C::new(K::Operation(LogicalOr, vec![shared.clone(), shared].into()));
        }

        let mut seen = HashSet::new();

        assert!(!shared.contains_trusted_in(&mut seen, false));

        assert!(
            seen.len() <= 41,
            "qualification work follows the graph rather than its expanded tree"
        );

        seen.clear();

        assert!(!shared.contains_unknown_in(&mut seen, false));

        assert!(
            seen.len() <= 41,
            "unknown detection follows the graph rather than its expanded tree"
        );

        let qualified = C::new(K::Trusted(Arc::new(C::unknown())));

        let tagged = C::new(K::Tagged(
            UnionVariantSymbolId::from_symbol_id(SymbolId::new(900)),
            Arc::new(qualified.clone()),
        ));

        assert!(tagged.contains_trusted());
        assert!(!tagged.contains_unknown(), "tagged payloads are opaque to unknown detection");

        let scalar = C::new(K::ScalarValue(Arc::new(qualified.clone())));

        assert!(
            !scalar.contains_trusted(),
            "scalar observations do not carry qualified authority"
        );

        assert!(!scalar.contains_unknown());

        let later = C::new(K::Operation(LogicalOr, vec![shared, qualified].into()));

        assert!(later.contains_trusted());

        assert!(
            later.contains_unknown(),
            "an earlier false shared subtree cannot hide a later unknown"
        );
    }
}
