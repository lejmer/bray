use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::ops::ControlFlow;
use std::sync::Arc;

use bray_symbols::ConstantValueKind;

use super::{ExecutionCondition, ExecutionConditionKind as K};

/// Physical sharing only, never semantic value or owner identity.
#[derive(Clone, Copy)]
pub(in crate::execution_guarantees) struct NodeIdentity<'a>(pub(in crate::execution_guarantees) &'a ExecutionCondition);

impl PartialEq for NodeIdentity<'_> {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.0, other.0)
    }
}

impl Eq for NodeIdentity<'_> {}

impl Hash for NodeIdentity<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        std::ptr::hash(self.0, state);
    }
}

/// Acyclic value graphs need remembered nodes only while another path is pending.
pub(super) fn visit_once<K: Eq + Hash>(visited: &mut HashSet<K>, node: K, has_pending: bool) -> bool {
    if has_pending {
        visited.insert(node)
    } else {
        !visited.contains(&node)
    }
}

impl ExecutionCondition {
    /// Rebuild one node from its mapped children, retaining the established constructors.
    pub(crate) fn map_children(&self, mut map: impl FnMut(&Self) -> Self) -> Self {
        match self.kind() {
            K::Discriminant(value) => map(value).discriminant(),
            K::Descriptor(kind, value) => map(value).descriptor(*kind),
            K::ValueAlias(left, right) => Self::value_alias(map(left), map(right)),
            K::Call(callable, implementation, witnesses, operands, returned) => Self::call(
                *callable,
                *implementation,
                witnesses.iter().copied(),
                operands.iter().map(&mut map).collect(),
                *returned,
            ),
            K::Predicate(predicate, operands) => Self::predicate(*predicate, operands.iter().map(&mut map).collect()),
            K::Trusted(value) => self.map_wrapped_child(value, &mut map, K::Trusted),
            K::Borrowed(value) => map(value).borrowed(),
            K::Present(value) => self.map_wrapped_child(value, &mut map, K::Present),
            K::Repeated(value) => self.map_wrapped_child(value, &mut map, K::Repeated),
            K::Tagged(variant, value) => self.map_wrapped_child(value, &mut map, |value| K::Tagged(*variant, value)),
            K::VariantTest(variant, value) => map(value).matches_variant(*variant),
            K::Entry { condition, captured } => {
                self.map_wrapped_child(condition, &mut map, |condition| K::Entry { condition, captured: *captured })
            }
            K::Projection(field, value) => map(value).project(*field),
            K::Element(sequence, index) => map(sequence).element(map(index)),
            K::Updated { sequence, index, element } => map(sequence).updated(map(index), map(element)),
            K::Slice { sequence, start, end } => {
                let sequence = map(sequence);

                let [start, end] = [start, end].map(|bound| bound.as_deref().map(&mut map));

                sequence.slice(start, end)
            }
            K::Offset(pointer, count) => map(pointer).offset(map(count)),
            K::Every { position, start, end, condition } => {
                Self::every_position(*position, map(start), map(end), map(condition))
            }
            K::Observation { owner, contents, kind } => {
                Self::observe_retaining(map(owner), map(contents), *kind, Some(self))
            }
            K::Constructed(base, fields) => self.map_constructed(base, fields, |_, value| map(value)),
            K::Operation(operator, operands) => Self::operation(*operator, operands.iter().map(&mut map).collect()),
            K::Boolean(_)
            | K::Variant(_)
            | K::Literal(_)
            | K::Input(_)
            | K::Result
            | K::Expression(_)
            | K::JoinPath(_)
            | K::BodyValue(..)
            | K::BodyOwner(..)
            | K::Position(_)
            | K::Unknown => self.clone(),
        }
    }

    pub(super) fn map_wrapped_child(
        &self,
        child: &Self,
        map: impl FnOnce(&Self) -> Self,
        wrap: impl FnOnce(Arc<Self>) -> K,
    ) -> Self {
        let value = map(child);

        if &value == child {
            self.clone()
        } else {
            Self::new(wrap(Arc::new(value)))
        }
    }

    pub(super) fn map_constructed(
        &self,
        base: &Self,
        fields: &Arc<[(bray_bound_tree::StorageProjection, Self)]>,
        mut map: impl FnMut(Option<bray_bound_tree::StorageProjection>, &Self) -> Self,
    ) -> Self {
        let base = map(None, base);
        let mut updated = Arc::clone(fields);

        for (index, (field, old)) in fields.iter().enumerate() {
            let value = map(Some(*field), old);

            if &value != old {
                Arc::make_mut(&mut updated)[index].1 = value;
            }
        }

        Self::construct_retaining(base, updated, Some(self))
    }

    pub(crate) fn children(&self) -> impl Iterator<Item = &Self> {
        self.kind().children()
    }

    /// Adds the components that the condition selects from its values, and the types of its calls and of the values
    /// inside them.
    pub(crate) fn collect_types(
        &self,
        components: &mut std::collections::BTreeSet<bray_bound_tree::StorageProjection>,
        types: &mut std::collections::BTreeSet<bray_symbols::TypeId>,
    ) {
        match self.kind() {
            K::Input(name) => components.extend(name.projections.iter()),
            K::Projection(component, _) => {
                components.insert(*component);
            }
            K::Element(..) | K::Slice { .. } | K::Updated { .. } => {
                components.insert(bray_bound_tree::StorageProjection::AnyElement);
            }
            K::Call(_, _, _, _, returned) => types.extend(returned.map(|returned| returned.ty)),
            K::BodyValue(_, ty) | K::BodyOwner(_, ty) | K::Position(super::ConditionPosition { ty, .. }) => {
                types.insert(*ty);
            }
            _ => {}
        }

        for child in self.children() {
            child.collect_types(components, types);
        }
    }
}

impl super::ExecutionConditionKind {
    pub(super) fn may_observe_live_value(&self) -> bool {
        // These are the places a by-value observation can enter a live view.
        match self {
            K::Borrowed(_)
            | K::Entry { captured: false, .. }
            | K::Observation {
                kind: super::ExecutionObservationKind::Reference, ..
            } => true,
            K::Descriptor(..) | K::Entry { captured: true, .. } => false,
            _ => self.children().any(ExecutionCondition::may_observe_live_value),
        }
    }

    fn children(&self) -> impl Iterator<Item = &ExecutionCondition> {
        let mut third = None;

        let (first, second, operands, fields) = match self {
            K::ValueAlias(left, right) | K::Element(left, right) | K::Offset(left, right) => {
                (Some(left.as_ref()), Some(right.as_ref()), &[][..], &[][..])
            }
            K::Updated { sequence, index, element } => {
                third = Some(element.as_ref());

                (Some(sequence.as_ref()), Some(index.as_ref()), &[][..], &[][..])
            }
            K::Every { start, end, condition, .. } => {
                third = Some(condition.as_ref());

                (Some(start.as_ref()), Some(end.as_ref()), &[][..], &[][..])
            }
            K::Slice { sequence, start, end } => {
                third = end.as_deref();

                (Some(sequence.as_ref()), start.as_deref(), &[][..], &[][..])
            }
            K::Observation { owner, contents, .. } => (Some(owner.as_ref()), Some(contents.as_ref()), &[][..], &[][..]),
            K::Constructed(base, fields) => (Some(base.as_ref()), None, &[][..], fields.as_ref()),
            K::Discriminant(value)
            | K::Descriptor(_, value)
            | K::Tagged(_, value)
            | K::VariantTest(_, value)
            | K::Projection(_, value)
            | K::Trusted(value)
            | K::Borrowed(value)
            | K::Present(value)
            | K::Repeated(value)
            | K::Entry { condition: value, .. } => (Some(value.as_ref()), None, &[][..], &[][..]),
            K::Operation(_, operands) | K::Predicate(_, operands) | K::Call(_, _, _, operands, _) => {
                (None, None, operands.as_ref(), &[][..])
            }
            K::Boolean(_)
            | K::Variant(_)
            | K::Literal(_)
            | K::Input(_)
            | K::Result
            | K::Expression(_)
            | K::JoinPath(_)
            | K::BodyValue(..)
            | K::BodyOwner(..)
            | K::Position(_)
            | K::Unknown => (None, None, &[][..], &[][..]),
        };

        first
            .into_iter()
            .chain(second)
            .chain(third)
            .chain(operands)
            .chain(fields.iter().map(|(_, value)| value))
    }

    /// One bit for an identified value or storage root. Input paths share their
    /// root bit with every prefix, because rewriting also matches input prefixes.
    pub(super) fn root_bit(&self) -> u64 {
        self.root_hash().map_or(0, |hash| 1 << (hash % 64))
    }

    pub(super) fn root_hash(&self) -> Option<u64> {
        let mut hash = std::hash::DefaultHasher::new();

        match self {
            K::Input(name) => (0_u8, &name.root).hash(&mut hash),
            K::Expression(expression) => (2_u8, expression).hash(&mut hash),
            K::Result => 5_u8.hash(&mut hash),
            K::JoinPath(path) => (6_u8, path).hash(&mut hash),
            K::BodyValue(name, _) => (8_u8, name).hash(&mut hash),
            K::BodyOwner(name, _) => (9_u8, name).hash(&mut hash),
            _ => return None,
        }

        Some(hash.finish())
    }

    /// Identifies the called function. Calls with equal arguments have equal results.
    pub(super) fn call_hash(&self) -> Option<u64> {
        let mut hash = std::hash::DefaultHasher::new();

        match self {
            K::Predicate(predicate, ..) => (6_u8, predicate).hash(&mut hash),
            K::Call(callable, ..) => (7_u8, callable).hash(&mut hash),
            _ => return None,
        }

        Some(hash.finish())
    }

    /// Identifies a constant whose parts conditions can speak of. Every other constant has the same meaning everywhere.
    pub(super) fn compound_constant_hash(&self) -> Option<u64> {
        let K::Literal(value) = self else {
            return None;
        };

        if !matches!(
            value.kind(),
            ConstantValueKind::NullablePresent(_)
                | ConstantValueKind::Tuple(_)
                | ConstantValueKind::Array(_)
                | ConstantValueKind::Product(_)
                | ConstantValueKind::Union { .. }
        ) {
            return None;
        }

        let mut hash = std::hash::DefaultHasher::new();

        (10_u8, value).hash(&mut hash);

        Some(hash.finish())
    }

    /// Visits the operands until `visit` breaks.
    pub(super) fn try_for_each_structural_child<'a>(
        &'a self,
        visit: &mut dyn FnMut(&'a ExecutionCondition) -> ControlFlow<()>,
    ) -> ControlFlow<()> {
        for child in self.children() {
            visit(child)?;
        }

        ControlFlow::Continue(())
    }
}
