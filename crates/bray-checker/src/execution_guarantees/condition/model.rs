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

/// What a call in a condition evaluates.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ExecutionCallee {
    /// A `const` function.
    Function(bray_symbols::CallableInstanceData),
    /// The value that a call to a `const` function uses for an argument it omits, with the generic arguments of that
    /// function. It is computed from the receiver and the arguments before that one.
    Default(bray_symbols::DefaultValueProvider, bray_symbols::GenericSubstitutionId),
}

impl ExecutionCallee {
    /// Returns the declaration that has the body.
    pub fn symbol(&self) -> bray_symbols::AnySymbolId {
        match self {
            Self::Function(function) => function.definition().symbol(),
            Self::Default(provider, _) => provider.symbol(),
        }
    }

    /// Returns the generic arguments.
    pub fn substitution(&self) -> bray_symbols::GenericSubstitutionId {
        match self {
            Self::Function(function) => function.substitution(),
            Self::Default(_, substitution) => *substitution,
        }
    }
}

impl From<bray_symbols::CallableInstanceData> for ExecutionCallee {
    fn from(function: bray_symbols::CallableInstanceData) -> Self {
        Self::Function(function)
    }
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
}

/// The integer that a condition about each integer of a range speaks of.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ConditionPosition {
    /// Counts the conditions about ranges that are nested in this one, from 1. Equal conditions then name their integers
    /// alike.
    pub(crate) level: u32,
    pub(crate) ty: bray_symbols::TypeId,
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
    /// The present branch of a nullable value, retaining its contained owner.
    Present(Arc<ExecutionCondition>),
    /// An aggregate snapshot with checked component values over its immutable base.
    /// Unlisted components retain the base identity, but explicit unknown components do not.
    Constructed(
        Arc<ExecutionCondition>,
        Arc<[(bray_bound_tree::StorageProjection, ExecutionCondition)]>,
    ),
    /// Current data retains its identity independently of its observation role.
    /// Reference contents never transfer ownership of the reached storage.
    Observation {
        owner: Arc<ExecutionCondition>,
        contents: Arc<ExecutionCondition>,
        kind: ExecutionObservationKind,
    },
    /// Whether the numbered join was reached from its incoming side rather than from the side it already held.
    /// Each join along one execution takes a new number, so a fact that holds on only one side survives the join
    /// as "this side implies the fact".
    JoinPath(u32),
    /// A proof-only correspondence between the same immutable data observations.
    /// This is not numeric equality and carries no ownership or trusted evidence.
    ValueAlias(Arc<ExecutionCondition>, Arc<ExecutionCondition>),
    /// A selected built-in operation on other known values.
    Operation(BoundOperator, ExecutionOperands),
    /// A checked predicate application, compared by declaration and selected arguments.
    Predicate(bray_symbols::PredicateInstanceData, ExecutionOperands),
    /// A checked deterministic callable application with stable declaration and argument identity.
    Call(
        ExecutionCallee,
        Option<bray_symbols::CallImplementation>,
        Arc<[bray_symbols::ImplementationInstanceId]>,
        ExecutionOperands,
        Option<ExecutionCallResult>,
    ),
    /// One component of an observed immutable value.
    Projection(bray_bound_tree::StorageProjection, Arc<ExecutionCondition>),
    /// The element of a sequence at an index that isn't a constant.
    Element(Arc<ExecutionCondition>, Arc<ExecutionCondition>),
    /// The elements of a sequence from `start` up to `end`. Without them, the slice starts with the first element and
    /// goes on to the last one.
    Slice {
        sequence: Arc<ExecutionCondition>,
        start: Option<Arc<ExecutionCondition>>,
        end: Option<Arc<ExecutionCondition>>,
    },
    /// The elements of a sequence, with another one at an index that isn't a constant.
    Updated {
        sequence: Arc<ExecutionCondition>,
        index: Arc<ExecutionCondition>,
        element: Arc<ExecutionCondition>,
    },
    /// Elements that are all this value, such as those of a repeated array.
    Repeated(Arc<ExecutionCondition>),
    /// The raw pointer a number of elements after another one.
    Offset(Arc<ExecutionCondition>, Arc<ExecutionCondition>),
    /// The condition holds for every integer from `start` up to, but not including, `end`.
    Every {
        position: ConditionPosition,
        start: Arc<ExecutionCondition>,
        end: Arc<ExecutionCondition>,
        condition: Arc<ExecutionCondition>,
    },
    /// The integer that the condition of the nearest [`Self::Every`] with this position is about.
    Position(ConditionPosition),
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
    BodyValue(crate::flow::BodyValueName, bray_symbols::TypeId),
    /// The same value, where a trusted condition speaks of its owner. Another value that contains the same is not equal
    /// to it.
    BodyOwner(crate::flow::BodyValueName, bray_symbols::TypeId),
    /// Meaning that cannot currently be established.
    Unknown,
}

/// An immutable execution condition with shared structure and a cached structural hash.
#[derive(Clone)]
pub struct ExecutionCondition(pub(super) Arc<ConditionNode>);

pub(in crate::execution_guarantees) struct ConditionNode {
    pub(super) kind: ExecutionConditionKind,
    pub(super) hash: u64,
    may_observe_live_value: bool,
    // Each identified value or storage root sets one bit. A subterm can equal
    // another condition only if this node's bits include all of that condition's bits.
    roots: u64,
    // The highest join path number that this condition names, or zero.
    join_path: u32,
    depth: u32,
    names_slice: bool,
    names_position: bool,
    // The cache below is a memo of the fields above. Hashing, equality and
    // ordering must never read it, because conditions are map and set keys and
    // `clippy.toml` exempts this type from `mutable_key_type` on that basis.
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

        let mut roots = kind.root_bit();

        let mut join_path = match &kind {
            ExecutionConditionKind::JoinPath(path) => *path,
            _ => 0,
        };

        let mut depth = 1;
        let mut names_slice = matches!(kind, ExecutionConditionKind::Slice { .. });
        let mut names_position = matches!(kind, ExecutionConditionKind::Position(_));

        // One pass keeps node construction to a single child iterator.
        let _ = kind.try_for_each_structural_child(&mut |child| {
            roots |= child.0.roots;
            join_path = join_path.max(child.0.join_path);
            depth = depth.max(child.0.depth + 1);
            names_slice |= child.0.names_slice;
            names_position |= child.0.names_position;

            std::ops::ControlFlow::Continue(())
        });

        Self {
            kind,
            hash,
            may_observe_live_value,
            roots,
            join_path,
            depth,
            names_slice,
            names_position,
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

    /// Whether this node and a node with canonical children have equal fields and identical children.
    pub(super) fn same_node(&self, other: &Self) -> bool {
        self.shallow_cmp(other).is_eq()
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

    /// Whether some part of the condition is a slice of a sequence.
    pub(crate) fn names_slice(&self) -> bool {
        self.0.names_slice
    }

    /// Whether some part of the condition is about each integer of a range, or names such an integer.
    pub(crate) fn names_position(&self) -> bool {
        self.0.names_position
    }

    pub(in crate::execution_guarantees) fn address(&self) -> usize {
        Arc::as_ptr(&self.0).addr()
    }

    /// Hashes of the values, the called functions and the constants with parts in this condition. Conditions that have
    /// none in common say nothing about each other.
    pub(in crate::execution_guarantees) fn values(&self) -> &[u64] {
        self.0.values.get_or_init(|| {
            let kind = &self.0.kind;

            let mut values = [
                kind.root_hash(),
                kind.call_hash(),
                kind.compound_constant_hash(),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();

            for child in self.children() {
                values.extend_from_slice(child.values());
            }

            values.sort_unstable();
            values.dedup();

            values.into()
        })
    }

    pub(super) fn may_observe_live_value(&self) -> bool {
        self.0.may_observe_live_value
    }

    /// Returns a shared Boolean condition.
    pub fn boolean(value: bool) -> Self {
        // rust-style: allow(global-mutable-state, reason = "the value never changes after its first use builds it")
        static TRUE: std::sync::LazyLock<ExecutionCondition> =
            std::sync::LazyLock::new(|| ExecutionCondition::new(ExecutionConditionKind::Boolean(true)));

        // rust-style: allow(global-mutable-state, reason = "the value never changes after its first use builds it")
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
        // rust-style: allow(global-mutable-state, reason = "the value never changes after its first use builds it")
        static UNKNOWN: std::sync::LazyLock<ExecutionCondition> =
            std::sync::LazyLock::new(|| ExecutionCondition::new(ExecutionConditionKind::Unknown));

        UNKNOWN.clone()
    }

    /// Returns the shared completion result condition.
    pub fn result() -> Self {
        // rust-style: allow(global-mutable-state, reason = "the value never changes after its first use builds it")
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
    pub(crate) fn is_unknown(&self) -> bool {
        let mut condition = self;

        loop {
            match condition.kind() {
                ExecutionConditionKind::Unknown => return true,
                ExecutionConditionKind::Trusted(value)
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
        | ExecutionConditionKind::Predicate(_, operands)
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
            ExecutionConditionKind::ValueAlias(left, right)
            | ExecutionConditionKind::Element(left, right)
            | ExecutionConditionKind::Offset(left, right) => {
                left.contains_trusted_in(seen, true) || right.contains_trusted_in(seen, pending)
            }
            ExecutionConditionKind::Updated { sequence, index, element } => {
                sequence.contains_trusted_in(seen, true)
                    || index.contains_trusted_in(seen, true)
                    || element.contains_trusted_in(seen, pending)
            }
            ExecutionConditionKind::Slice { sequence, start, end } => {
                let bounds = start.iter().chain(end);

                sequence.contains_trusted_in(seen, true)
                    || bounds.into_iter().any(|bound| bound.contains_trusted_in(seen, true))
            }
            ExecutionConditionKind::Trusted(_) => true,
            ExecutionConditionKind::Every { start, end, condition, .. } => {
                start.contains_trusted_in(seen, true)
                    || end.contains_trusted_in(seen, true)
                    || condition.contains_trusted_in(seen, pending)
            }
            ExecutionConditionKind::Operation(_, operands)
            | ExecutionConditionKind::Predicate(_, operands)
            | ExecutionConditionKind::Call(_, _, _, operands, _) => operands.contains_trusted(),
            ExecutionConditionKind::Tagged(_, value)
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
            | ExecutionConditionKind::JoinPath(_)
            | ExecutionConditionKind::BodyValue(..)
            | ExecutionConditionKind::BodyOwner(..)
            | ExecutionConditionKind::Position(_)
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
            ExecutionConditionKind::ValueAlias(left, right)
            | ExecutionConditionKind::Element(left, right)
            | ExecutionConditionKind::Offset(left, right) => {
                left.contains_unknown_in(seen, true) || right.contains_unknown_in(seen, pending)
            }
            ExecutionConditionKind::Operation(_, operands) => operands.contains_unknown(),
            ExecutionConditionKind::Observation { owner, contents: value, .. } => {
                owner.contains_unknown_in(seen, true) || value.contains_unknown_in(seen, pending)
            }
            ExecutionConditionKind::Trusted(value)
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

        let later = C::new(K::Operation(LogicalOr, vec![shared, qualified].into()));

        assert!(later.contains_trusted());

        assert!(
            later.contains_unknown(),
            "an earlier false shared subtree cannot hide a later unknown"
        );
    }
}
