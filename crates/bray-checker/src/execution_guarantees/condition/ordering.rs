use std::cmp::Ordering;
use std::sync::Arc;

use super::model::{ConditionNode, ExecutionCondition, ExecutionConditionKind};

fn compare_operands(
    left: &[ExecutionCondition],
    right: &[ExecutionCondition],
    child: &mut impl FnMut(&ExecutionCondition, &ExecutionCondition) -> Ordering,
) -> Ordering {
    left.iter()
        .zip(right)
        .map(|(left, right)| child(left, right))
        .find(|order| !order.is_eq())
        .unwrap_or_else(|| left.len().cmp(&right.len()))
}

impl ConditionNode {
    /// Compares variant declaration order, then structural hashes, without traversal.
    pub(super) fn shallow_cmp(&self, other: &Self) -> Ordering {
        if std::mem::discriminant(&self.kind) != std::mem::discriminant(&other.kind) {
            return self
                .kind
                .partial_cmp(&other.kind)
                .expect("execution condition variants retain their declaration order");
        }

        self.hash.cmp(&other.hash)
    }

    /// Compare exact root fields in declaration order, delegating recursive identity to the caller.
    pub(super) fn cmp_parts(
        &self,
        other: &Self,
        child: &mut impl FnMut(&ExecutionCondition, &ExecutionCondition) -> Ordering,
    ) -> Ordering {
        use ExecutionConditionKind as C;

        match (&self.kind, &other.kind) {
            (C::Boolean(a), C::Boolean(b)) => a.cmp(b),
            (C::Variant(a), C::Variant(b)) => a.cmp(b),
            (C::Literal(a), C::Literal(b)) => a.cmp(b),
            (C::Input(a), C::Input(b)) => a.cmp(b),
            (C::Expression(a), C::Expression(b)) => a.cmp(b),
            (C::Result, C::Result) | (C::Unknown, C::Unknown) => Ordering::Equal,
            (C::BodyValue(a, a_type), C::BodyValue(b, b_type)) | (C::BodyOwner(a, a_type), C::BodyOwner(b, b_type)) => {
                a.cmp(b).then_with(|| a_type.cmp(b_type))
            }
            (C::Tagged(tag, a), C::Tagged(other_tag, b)) | (C::VariantTest(tag, a), C::VariantTest(other_tag, b)) => {
                tag.cmp(other_tag).then_with(|| child(a, b))
            }
            (C::Discriminant(a), C::Discriminant(b))
            | (C::Present(a), C::Present(b))
            | (C::Repeated(a), C::Repeated(b))
            | (C::Trusted(a), C::Trusted(b))
            | (C::Borrowed(a), C::Borrowed(b)) => child(a, b),
            (C::Descriptor(kind, a), C::Descriptor(other_kind, b)) => kind.cmp(other_kind).then_with(|| child(a, b)),
            (C::Constructed(base, fields), C::Constructed(other_base, other_fields)) => child(base, other_base)
                .then_with(|| {
                    fields
                        .iter()
                        .zip(other_fields.iter())
                        .map(|((field, value), (other_field, other_value))| {
                            field.cmp(other_field).then_with(|| child(value, other_value))
                        })
                        .find(|order| !order.is_eq())
                        .unwrap_or_else(|| fields.len().cmp(&other_fields.len()))
                }),
            (
                C::Observation { owner, contents, kind },
                C::Observation {
                    owner: other_owner,
                    contents: other_contents,
                    kind: other_kind,
                },
            ) => child(owner, other_owner)
                .then_with(|| child(contents, other_contents))
                .then_with(|| kind.cmp(other_kind)),
            (C::JoinPath(a), C::JoinPath(b)) => a.cmp(b),
            (C::ValueAlias(left, right), C::ValueAlias(other_left, other_right))
            | (C::Element(left, right), C::Element(other_left, other_right))
            | (C::Offset(left, right), C::Offset(other_left, other_right)) => {
                child(left, other_left).then_with(|| child(right, other_right))
            }
            (
                C::Updated { sequence, index, element },
                C::Updated {
                    sequence: other_sequence,
                    index: other_index,
                    element: other_element,
                },
            ) => child(sequence, other_sequence)
                .then_with(|| child(index, other_index))
                .then_with(|| child(element, other_element)),
            (
                C::Slice { sequence, start, end },
                C::Slice {
                    sequence: other_sequence,
                    start: other_start,
                    end: other_end,
                },
            ) => {
                let mut bound = |bound: &Option<Arc<_>>, other: &Option<Arc<_>>| match (bound, other) {
                    (Some(bound), Some(other)) => child(bound, other),
                    _ => bound.is_some().cmp(&other.is_some()),
                };

                bound(start, other_start)
                    .then_with(|| bound(end, other_end))
                    .then_with(|| child(sequence, other_sequence))
            }
            (
                C::Every { position, start, end, condition },
                C::Every {
                    position: other_position,
                    start: other_start,
                    end: other_end,
                    condition: other_condition,
                },
            ) => position
                .cmp(other_position)
                .then_with(|| child(start, other_start))
                .then_with(|| child(end, other_end))
                .then_with(|| child(condition, other_condition)),
            (C::Position(a), C::Position(b)) => a.cmp(b),
            (C::Operation(operator, operands), C::Operation(other_operator, other_operands)) => operator
                .cmp(other_operator)
                .then_with(|| compare_operands(operands, other_operands, child)),
            (C::Predicate(predicate, operands), C::Predicate(other_predicate, other_operands)) => predicate
                .cmp(other_predicate)
                .then_with(|| compare_operands(operands, other_operands, child)),
            (
                C::Call(callable, implementation, witnesses, operands, returned),
                C::Call(other_callable, other_implementation, other_witnesses, other_operands, other_returned),
            ) => (callable, implementation, witnesses)
                .cmp(&(other_callable, other_implementation, other_witnesses))
                .then_with(|| compare_operands(operands, other_operands, child))
                .then_with(|| returned.cmp(other_returned)),
            (C::Projection(field, value), C::Projection(other_field, other_value)) => {
                field.cmp(other_field).then_with(|| child(value, other_value))
            }
            (
                C::Entry { condition, captured },
                C::Entry {
                    condition: other_condition,
                    captured: other_captured,
                },
            ) => child(condition, other_condition).then_with(|| captured.cmp(other_captured)),
            // Different variants need only their derived declaration order, with no operand traversal.
            (
                C::Boolean(_)
                | C::Variant(_)
                | C::Literal(_)
                | C::Input(_)
                | C::Expression(_)
                | C::Result
                | C::BodyValue(..)
                | C::BodyOwner(..)
                | C::Unknown
                | C::Tagged(..)
                | C::VariantTest(..)
                | C::Discriminant(_)
                | C::Present(_)
                | C::Trusted(_)
                | C::Borrowed(_)
                | C::Descriptor(..)
                | C::Constructed(..)
                | C::Observation { .. }
                | C::JoinPath(_)
                | C::ValueAlias(..)
                | C::Operation(..)
                | C::Predicate(..)
                | C::Call(..)
                | C::Projection(..)
                | C::Element(..)
                | C::Slice { .. }
                | C::Updated { .. }
                | C::Repeated(_)
                | C::Offset(..)
                | C::Every { .. }
                | C::Position(_)
                | C::Entry { .. },
                _,
            ) => self
                .kind
                .partial_cmp(&other.kind)
                .expect("execution condition variants retain their declaration order"),
        }
    }
}

// Input nodes and their children remain alive throughout one comparison.
type ComparedPairs = hashbrown::HashSet<(*const ConditionNode, *const ConditionNode)>;

/// Orders conditions by variant, then by cached structural hash. Variant order
/// keeps simple terms such as literals and inputs before compound terms. Unequal
/// trees of one variant almost always differ by hash, so only equal hashes need
/// a structural traversal.
fn compare_nodes(left: &ConditionNode, right: &ConditionNode) -> Ordering {
    if std::ptr::eq(left, right) {
        return Ordering::Equal;
    }

    left.shallow_cmp(right)
        .then_with(|| compare_structure(left, right, &mut ComparedPairs::default()))
}

fn compare_structure(left: &ConditionNode, right: &ConditionNode, pairs: &mut ComparedPairs) -> Ordering {
    if std::ptr::eq(left, right) {
        return Ordering::Equal;
    }

    let order = left.shallow_cmp(right);

    if !order.is_eq() {
        return order;
    }

    let pair = (left as *const ConditionNode, right as *const ConditionNode);

    if pairs.contains(&pair) {
        return Ordering::Equal;
    }

    let mut descended = false;

    let result = left.cmp_parts(right, &mut |left, right| {
        descended = true;

        compare_structure(&left.0, &right.0, pairs)
    });

    // Only equal pairs can be visited again. A difference ends the comparison.
    if descended && result.is_eq() {
        pairs.insert(pair);
    }

    result
}

impl Ord for ExecutionCondition {
    fn cmp(&self, other: &Self) -> Ordering {
        compare_nodes(&self.0, &other.0)
    }
}

impl std::fmt::Debug for ExecutionCondition {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self.kind(), formatter)
    }
}

impl PartialEq for ExecutionCondition {
    fn eq(&self, other: &Self) -> bool {
        compare_nodes(&self.0, &other.0).is_eq()
    }
}

impl Eq for ExecutionCondition {}

impl PartialOrd for ExecutionCondition {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[cfg(test)]
mod tests {

    use std::sync::Arc;

    use bray_bound_tree::BoundOperator::LogicalOr;

    use super::{ExecutionCondition as C, ExecutionConditionKind as K};

    #[test]
    fn independent_shared_graphs_compare_with_bounded_node_pairs() {
        let graph = || {
            let mut value = C::boolean(false);

            for _ in 0..20 {
                value = C::new(K::Operation(LogicalOr, vec![value.clone(), value].into()));
            }

            value
        };

        let left = graph();
        let right = graph();
        let mut pairs = super::ComparedPairs::new();

        assert!(super::compare_structure(&left.0, &right.0, &mut pairs).is_eq());
        assert!(pairs.len() <= 20, "comparison must visit shared node pairs once");
        assert_eq!(left, right);
        assert_eq!(left.cmp(&right), std::cmp::Ordering::Equal);
    }

    #[test]
    fn ordering_is_total_and_agrees_with_structural_equality() {
        use crate::execution_guarantees::ExecutionObservationKind::{Reference, Scalar};
        use bray_bound_tree::BoundOperator::LogicalAnd;

        let mut shared = C::boolean(false);

        for _ in 0..7 {
            shared = C::new(K::Operation(LogicalOr, vec![shared.clone(), shared].into()));
        }

        let mut terms = vec![
            C::unknown(),
            C::result(),
            C::boolean(false),
            C::boolean(true),
            shared.clone(),
        ];

        for value in [C::boolean(false), C::boolean(true), shared] {
            let value = Arc::new(value);

            for other in [
                Arc::new(C::boolean(false)),
                Arc::new(C::boolean(true)),
                Arc::clone(&value),
            ] {
                terms.extend([
                    C::new(K::ValueAlias(Arc::clone(&value), Arc::clone(&other))),
                    C::new(K::Observation {
                        owner: Arc::clone(&value),
                        contents: Arc::clone(&other),
                        kind: Scalar,
                    }),
                    C::new(K::Observation {
                        owner: Arc::clone(&other),
                        contents: Arc::clone(&value),
                        kind: Reference,
                    }),
                    C::new(K::Entry { condition: Arc::clone(&value), captured: false }),
                    C::new(K::Entry { condition: Arc::clone(&other), captured: true }),
                    C::new(K::Constructed(
                        Arc::clone(&value),
                        vec![(bray_bound_tree::StorageProjection::NullableValue, (*other).clone())].into(),
                    )),
                    C::new(K::Operation(LogicalOr, vec![(*value).clone(), (*other).clone()].into())),
                    C::new(K::Operation(
                        LogicalAnd,
                        vec![(*other).clone(), (*value).clone(), C::unknown()].into(),
                    )),
                ]);
            }
        }

        for left in &terms {
            for right in &terms {
                assert_eq!(left == right, left.kind() == right.kind());
                assert_eq!(left == right, left.cmp(right).is_eq());
                assert_eq!(left.cmp(right), right.cmp(left).reverse());

                for third in &terms {
                    if left <= right && right <= third {
                        assert!(left <= third, "condition ordering must be transitive");
                    }
                }
            }
        }
    }
}
