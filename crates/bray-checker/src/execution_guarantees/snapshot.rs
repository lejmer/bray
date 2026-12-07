use super::{ExecutionCondition, ExecutionProof};
use crate::execution_guarantees::ExecutionObservationKind as ObservationKind;
use bray_bound_tree::BoundOperator;
use bray_symbols::ConstantValueKind;

pub(crate) fn common_components(
    left: &ExecutionCondition,
    right: &ExecutionCondition,
    result: Option<ExecutionCondition>,
    conditions: (&ExecutionProof<'_>, &ExecutionProof<'_>),
    facts: &mut Vec<(ExecutionCondition, bool)>,
    budget: &mut usize,
) -> ExecutionCondition {
    if left == right {
        return left.clone();
    }

    use crate::ExecutionConditionKind::CapturedValue;

    match (left.kind(), right.kind()) {
        (CapturedValue { value: left, storage }, CapturedValue { value: right, storage: incoming }) => {
            return common_components(left, right, result, conditions, facts, budget)
                .captured_value(storage.merged(incoming));
        }
        (CapturedValue { value, storage }, _) => {
            return common_components(value, right, result, conditions, facts, budget)
                .captured_value(storage.with_unknown_alternative());
        }
        (_, CapturedValue { value, storage }) => {
            return common_components(left, value, result, conditions, facts, budget)
                .captured_value(storage.with_unknown_alternative());
        }
        _ => {}
    }

    if matches!(left.kind(), crate::ExecutionConditionKind::DeferredValue { .. })
        || matches!(right.kind(), crate::ExecutionConditionKind::DeferredValue { .. })
    {
        // An extraction view keeps its nullable owner and reads its existing payload.
        if [left, right].iter().any(|value| {
            value
                .nullable_payload_snapshot()
                .is_some_and(|payload| payload.deferred_value().is_some())
        }) {
            return common_data_components(left, right, result, conditions, facts, budget);
        }

        let holder = result.as_ref().and_then(ExecutionCondition::selector_name);

        let split = |value: &ExecutionCondition, proof: &ExecutionProof<'_>, other: &ExecutionProof<'_>| {
            let guard = proof.distinguishing_facts(other);

            match value.kind() {
                crate::ExecutionConditionKind::DeferredValue { value, frame } => {
                    let mut frame = holder.clone().map_or_else(
                        || frame.as_ref().clone(),
                        |holder| std::sync::Arc::unwrap_or_clone(frame.rebase_inputs(holder, Some(proof))),
                    );

                    frame.constrain_selection(&guard);

                    (value.as_ref().clone(), frame)
                }
                _ => (value.clone(), super::ExecutionDeferredValue::unknown(&guard)),
            }
        };

        let (left, mut frame) = split(left, conditions.0, conditions.1);

        let (right, incoming) = split(right, conditions.1, conditions.0);

        let fallback = super::ExecutionProofCache::default();

        frame.merge(&incoming, conditions.0.cache().unwrap_or(&fallback));

        return common_components(&left, &right, result, conditions, facts, budget)
            .with_deferred_value(std::sync::Arc::new(frame));
    }

    common_data_components(left, right, result, conditions, facts, budget)
}

fn common_data_components(
    left: &ExecutionCondition,
    right: &ExecutionCondition,
    result: Option<ExecutionCondition>,
    conditions: (&ExecutionProof<'_>, &ExecutionProof<'_>),
    facts: &mut Vec<(ExecutionCondition, bool)>,
    budget: &mut usize,
) -> ExecutionCondition {
    for (candidate, other, proof, other_proof) in [
        (left, right, conditions.0, conditions.1),
        (right, left, conditions.1, conditions.0),
    ] {
        if candidate.ownership_identity().is_none()
            && candidate.observation_kind().is_none_or(|kind| kind == ObservationKind::Scalar)
            && let crate::ExecutionConditionKind::Boolean(value) = other.kind()
        {
            if proof.decide(candidate) == Some(*value) {
                return other.clone();
            }

            if !other_proof.can_assume(candidate, !*value) {
                return candidate.clone();
            }
        }
    }

    let Some(next) = budget.checked_sub(1) else {
        return ExecutionCondition::unknown();
    };

    *budget = next;

    if left == &ExecutionCondition::unknown() || right == &ExecutionCondition::unknown() {
        return ExecutionCondition::unknown();
    }

    if left.nullable_payload_snapshot().is_some() || right.nullable_payload_snapshot().is_some() {
        return common_components(
            left.nullable_payload_snapshot().unwrap_or(left),
            right.nullable_payload_snapshot().unwrap_or(right),
            result,
            conditions,
            facts,
            budget,
        );
    }

    if let Some(joined) = common_scalar_components(left, right, result.as_ref(), conditions, facts, budget) {
        return joined;
    }

    let left_owner = left.ownership_identity();
    let right_owner = right.ownership_identity();
    let left_role = left.observation_kind().or_else(|| left_owner.map(|(role, _)| role));
    let right_role = right.observation_kind().or_else(|| right_owner.map(|(role, _)| role));
    let same_owner = matches!((left_owner, right_owner), (Some((role, owner)), Some((other_role, other))) if role == other_role && owner == other);

    // Carrier roles can differ inside structural values such as present/none.
    // Normalize only actual wrappers, so recursion strictly removes structure.
    if left_role != right_role
        && matches!(
            (left.kind(), right.kind()),
            (
                crate::ExecutionConditionKind::Observation { .. } | crate::ExecutionConditionKind::Borrowed(_),
                _
            ) | (
                _,
                crate::ExecutionConditionKind::Observation { .. } | crate::ExecutionConditionKind::Borrowed(_)
            )
        )
    {
        return mixed_role_components(left, right, result, conditions, facts, budget);
    }

    if left_role == Some(ObservationKind::Reference) && (left.is_reference() || right.is_reference()) {
        let contents = common_components(
            &left.clone().into_referent(),
            &right.clone().into_referent(),
            if same_owner {
                result.clone()
            } else {
                None
            },
            conditions,
            facts,
            budget,
        );

        return if same_owner {
            ExecutionCondition::reference_value(left_owner.expect("shared reference owner exists").1.clone(), contents)
        } else if let Some(identity) = result {
            ExecutionCondition::reference_value(identity, contents)
        } else {
            ExecutionCondition::unknown()
        };
    }

    if same_owner
        && (left.observation_kind() == Some(ObservationKind::Owned)
            || right.observation_kind() == Some(ObservationKind::Owned))
    {
        let contents = |value: &ExecutionCondition| match value.kind() {
            crate::ExecutionConditionKind::Observation { contents, kind: ObservationKind::Owned, .. } => {
                contents.as_ref().clone()
            }
            _ => value.clone(),
        };

        return ExecutionCondition::owned_value(
            left_owner.expect("shared owned context exists").1.clone(),
            common_components(&contents(left), &contents(right), result, conditions, facts, budget),
        );
    }

    let mut projections = left.component_projections();

    projections.extend(right.component_projections());

    let discriminant = left.common_retained_discriminant(right);

    if projections.is_empty() {
        let joined = result.map_or_else(ExecutionCondition::unknown, |identity| {
            if left_owner.is_none() && right_owner.is_none() {
                ExecutionCondition::opaque_scalar(identity)
            } else {
                identity
            }
        });

        if joined != ExecutionCondition::unknown()
            && let (crate::ExecutionConditionKind::Literal(left), crate::ExecutionConditionKind::Literal(right)) =
                (left.kind(), right.kind())
            && matches!(
                (left.kind(), right.kind()),
                (ConstantValueKind::Integer(_), ConstantValueKind::Integer(_))
            )
            && let Ok(ConstantValueKind::Boolean(ordered)) = crate::constant::fold_binary(
                BoundOperator::LessEqual,
                left.kind(),
                right.kind(),
                crate::ConstantEvaluationLimits::default().integer_bits(),
            )
        {
            // A yielded result keeps these bounds for this evaluation. Literals
            // remain independent values and are never renamed to the result.
            let (lower, upper) = if ordered {
                (left, right)
            } else {
                (right, left)
            };

            for (operator, bound) in [
                (BoundOperator::GreaterEqual, lower),
                (BoundOperator::LessEqual, upper),
            ] {
                facts.push((
                    ExecutionCondition::operation(
                        operator,
                        vec![
                            joined.clone(),
                            ExecutionCondition::new(crate::ExecutionConditionKind::Literal(std::sync::Arc::clone(
                                bound,
                            ))),
                        ],
                    ),
                    true,
                ));
            }
        }

        return match discriminant.or_else(|| left.common_known_discriminant(right)) {
            Some(tag) => tagged_join(joined, tag, [].into()),
            None => joined,
        };
    }

    // A changed observation does not replace its existing descriptor or loan.
    // Distinct owners instead acquire the selected result region's identity.
    let identity = if same_owner {
        left_owner.expect("shared owner exists").1.clone()
    } else {
        result.clone().unwrap_or_else(ExecutionCondition::unknown)
    };

    let fields = projections
        .into_iter()
        .map(|projection| {
            let left_inactive = inactive_component(left, projection, conditions.0);
            let right_inactive = inactive_component(right, projection, conditions.1);

            if left_inactive != right_inactive {
                // Only the active predecessor initializes this payload. Retain
                // its components under the joined conditional owner.
                let (initialized, proof) = if left_inactive {
                    (right, conditions.1)
                } else {
                    (left, conditions.0)
                };

                let payload = initialized.clone().project(projection);

                // A retained physical tag selects the same existing payload.
                // Joining an inactive path does not move that payload's owner.
                if discriminant.is_some() {
                    return (projection, payload);
                }

                return (
                    projection,
                    owned_snapshot_with_proof(&payload, identity.clone().project(projection), budget, Some(proof)),
                );
            }

            let left = left.clone().project(projection);
            let right = right.clone().project(projection);

            let result = result
                .as_ref()
                .or_else(|| (identity != ExecutionCondition::unknown()).then_some(&identity))
                .map(|result| {
                    if projection == bray_bound_tree::StorageProjection::OwnedTarget {
                        // Contents have their own current identity. OwnedTarget is
                        // not a source-level projection of the retained descriptor.
                        result.clone()
                    } else {
                        result.clone().project(projection)
                    }
                });

            (projection, common_components(&left, &right, result, conditions, facts, budget))
        })
        .collect();

    match discriminant.or_else(|| left.common_known_discriminant(right)) {
        Some(tag) => tagged_join(identity, tag, fields),
        None => ExecutionCondition::constructed(identity, fields),
    }
}

/// Whether the proven tag of a value rules out this component.
pub(crate) fn inactive_component(
    value: &ExecutionCondition,
    projection: bray_bound_tree::StorageProjection,
    conditions: &ExecutionProof<'_>,
) -> bool {
    match projection {
        bray_bound_tree::StorageProjection::NullableValue => {
            value.known_presence() == Some(false)
                || conditions.ordinary_facts().any(|(condition, holds)| {
                    condition
                        .nullable_absence(*holds)
                        .is_some_and(|(subject, _)| subject == value || subject == value.owner_identity())
                })
        }
        bray_bound_tree::StorageProjection::ActiveUnionPayloadField { variant, .. } => {
            conditions.decide(&value.clone().matches_variant(variant)) == Some(false)
        }
        _ => false,
    }
}

fn tagged_join(
    identity: ExecutionCondition,
    tag: ExecutionCondition,
    fields: std::sync::Arc<[(bray_bound_tree::StorageProjection, ExecutionCondition)]>,
) -> ExecutionCondition {
    // The initialized destination and its immutable tag have separate identities.
    let contents = ExecutionCondition::constructed(tag, fields);

    if identity == ExecutionCondition::unknown() {
        contents
    } else {
        identity.with_current_contents(contents)
    }
}

fn common_scalar_components(
    left: &ExecutionCondition,
    right: &ExecutionCondition,
    result: Option<&ExecutionCondition>,
    conditions: (&ExecutionProof<'_>, &ExecutionProof<'_>),
    facts: &mut Vec<(ExecutionCondition, bool)>,
    budget: &mut usize,
) -> Option<ExecutionCondition> {
    if let (
        crate::ExecutionConditionKind::Observation {
            owner: left_owner,
            contents: left_value,
            kind: left_kind,
        },
        crate::ExecutionConditionKind::Observation {
            owner: right_owner,
            contents: right_value,
            kind: right_kind,
        },
    ) = (left.kind(), right.kind())
        && left_owner == right_owner
        && matches!(
            (*left_kind, *right_kind),
            (ObservationKind::Owned, ObservationKind::Scalar) | (ObservationKind::Scalar, ObservationKind::Owned)
        )
    {
        // A partial write changes the data view, not the referent selected by
        // an existing loan. Retain only common contents under that same owner.
        let owner = left_owner.as_ref().clone();

        return Some(ExecutionCondition::scalar_observation(
            owner.clone(),
            common_components(left_value, right_value, Some(owner), conditions, facts, budget),
        ));
    }

    if let (
        crate::ExecutionConditionKind::Observation {
            owner: left_owner,
            contents: left_value,
            kind: ObservationKind::Scalar,
        },
        crate::ExecutionConditionKind::Observation {
            owner: right_owner,
            contents: right_value,
            kind: ObservationKind::Scalar,
        },
    ) = (left.kind(), right.kind())
    {
        let identity = if left_owner == right_owner {
            Some(left_owner.as_ref().clone())
        } else {
            result.cloned()
        };

        return Some(match identity {
            Some(identity) => ExecutionCondition::scalar_observation(
                identity,
                common_components(left_value, right_value, result.cloned(), conditions, facts, budget),
            ),
            None => ExecutionCondition::unknown(),
        });
    }

    let left_owner = left.ownership_identity();
    let right_owner = right.ownership_identity();
    let left_role = left.observation_kind().or_else(|| left_owner.map(|(role, _)| role));
    let right_role = right.observation_kind().or_else(|| right_owner.map(|(role, _)| role));

    if left_owner.is_none()
        && right_owner.is_none()
        && !matches!(left_role, Some(ObservationKind::Reference | ObservationKind::Owned))
        && !matches!(right_role, Some(ObservationKind::Reference | ObservationKind::Owned))
        && (left.observation_kind() == Some(ObservationKind::Scalar)
            || right.observation_kind() == Some(ObservationKind::Scalar))
    {
        let data = |value: &ExecutionCondition| match value.kind() {
            crate::ExecutionConditionKind::Observation { contents, kind: ObservationKind::Scalar, .. } => {
                contents.as_ref().clone()
            }
            _ => value.clone(),
        };

        let Some(identity) = result.cloned() else {
            return Some(ExecutionCondition::unknown());
        };

        return Some(ExecutionCondition::scalar_observation(
            identity,
            common_components(&data(left), &data(right), result.cloned(), conditions, facts, budget),
        ));
    }

    None
}

fn mixed_role_components(
    left: &ExecutionCondition,
    right: &ExecutionCondition,
    result: Option<ExecutionCondition>,
    conditions: (&ExecutionProof<'_>, &ExecutionProof<'_>),
    facts: &mut Vec<(ExecutionCondition, bool)>,
    budget: &mut usize,
) -> ExecutionCondition {
    let Some(identity) = result else {
        return ExecutionCondition::unknown();
    };

    let data = |value: &ExecutionCondition| match value.kind() {
        crate::ExecutionConditionKind::Observation { contents, .. } => contents.as_ref().clone(),
        crate::ExecutionConditionKind::Borrowed(_) => value.clone().into_referent(),
        _ => value.clone(),
    };

    let common = common_components(&data(left), &data(right), Some(identity.clone()), conditions, facts, budget);

    // This finite phi region owns the selected object. Equal copied data never
    // makes the original source carrier common to both predecessors.
    let joined = owned_snapshot(&common, identity.clone(), budget);

    if joined.ownership_identity() == Some((ObservationKind::Owned, &identity)) {
        joined
    } else {
        ExecutionCondition::owned_value(identity, joined)
    }
}

/// Reanchor initialized owned components under their destination owner.
pub(crate) fn owned_snapshot(
    source: &ExecutionCondition,
    identity: ExecutionCondition,
    budget: &mut usize,
) -> ExecutionCondition {
    owned_snapshot_with_proof(source, identity, budget, None)
}

fn owned_snapshot_with_proof(
    source: &ExecutionCondition,
    identity: ExecutionCondition,
    budget: &mut usize,
    proof: Option<&ExecutionProof<'_>>,
) -> ExecutionCondition {
    // A snapshot already owned by this destination keeps its nested producers.
    // Reanchoring it again would move children despite no owner transfer.
    if matches!(source.kind(), crate::ExecutionConditionKind::Observation { owner, kind: ObservationKind::Owned, .. }
        if owner.as_ref() == &identity)
    {
        return source.clone();
    }

    let Some(remaining) = budget.checked_sub(1) else {
        return ExecutionCondition::unknown();
    };

    *budget = remaining;

    if let Some(snapshot) = source.nullable_payload_snapshot() {
        return owned_snapshot_with_proof(snapshot, identity, budget, proof);
    }

    if source
        .ownership_identity()
        .is_some_and(|(role, _)| role == ObservationKind::Reference)
    {
        return source.clone();
    }

    match source.kind() {
        crate::ExecutionConditionKind::DeferredValue { value, frame } => {
            let frame = identity
                .selector_name()
                .map_or_else(|| std::sync::Arc::clone(frame), |holder| frame.rebase_inputs(holder, proof));

            owned_snapshot_with_proof(value, identity, budget, proof).with_deferred_value(frame)
        }
        crate::ExecutionConditionKind::CapturedValue { value, storage } => {
            owned_snapshot_with_proof(value, identity, budget, proof).captured_value(storage.clone())
        }
        crate::ExecutionConditionKind::Observation { contents, kind: ObservationKind::Scalar, .. }
            if contents.ownership_identity().is_none() =>
        {
            ExecutionCondition::scalar_observation(identity, contents.as_ref().clone())
        }
        crate::ExecutionConditionKind::Observation { kind: ObservationKind::Scalar, .. } => source.clone(),
        crate::ExecutionConditionKind::Observation { contents, kind: ObservationKind::Reference, .. } => {
            ExecutionCondition::reference_value(identity, contents.as_ref().clone())
        }
        crate::ExecutionConditionKind::Observation { contents, kind: ObservationKind::Owned, .. } => {
            let data = owned_snapshot_with_proof(contents, identity.clone(), budget, proof);

            ExecutionCondition::owned_value(identity, data)
        }
        crate::ExecutionConditionKind::Constructed(base, fields) => {
            let base = if **base == ExecutionCondition::unknown() {
                identity.clone()
            } else {
                owned_snapshot_with_proof(base, identity.clone(), budget, proof)
            };

            // A tag describes contents. Its initialized fields still belong to the supplied owner.
            let parent = base
                .ownership_identity()
                .filter(|(role, _)| *role == ObservationKind::Owned)
                .or_else(|| {
                    matches!(base.kind(), crate::ExecutionConditionKind::Tagged(..))
                        .then(|| {
                            identity
                                .ownership_identity()
                                .filter(|(role, _)| *role == ObservationKind::Owned)
                        })
                        .flatten()
                })
                .map(|(_, owner)| owner.clone())
                .unwrap_or_else(ExecutionCondition::unknown);

            let fields = fields
                .iter()
                .map(|(field, value)| {
                    (
                        *field,
                        owned_snapshot_with_proof(value, parent.clone().project(*field), budget, proof),
                    )
                })
                .collect();

            ExecutionCondition::constructed(base, fields)
        }
        crate::ExecutionConditionKind::Tagged(variant, value) => {
            ExecutionCondition::new(crate::ExecutionConditionKind::Tagged(
                *variant,
                std::sync::Arc::new(owned_snapshot_with_proof(value, identity, budget, proof)),
            ))
        }
        crate::ExecutionConditionKind::Present(value) => {
            let payload = owned_snapshot_with_proof(
                value,
                identity.clone().project(bray_bound_tree::StorageProjection::NullableValue),
                budget,
                proof,
            );

            ExecutionCondition::owned_value(
                identity,
                ExecutionCondition::new(crate::ExecutionConditionKind::Present(std::sync::Arc::new(payload))),
            )
        }
        crate::ExecutionConditionKind::Discriminant(_) => ExecutionCondition::owned_value(identity, source.clone()),
        crate::ExecutionConditionKind::Borrowed(_)
        | crate::ExecutionConditionKind::Boolean(_)
        | crate::ExecutionConditionKind::Descriptor(..)
        | crate::ExecutionConditionKind::Literal(_)
        | crate::ExecutionConditionKind::InitializedSnapshot(_, _, _)
        | crate::ExecutionConditionKind::Unknown => source.clone(),
        _ => identity,
    }
}
