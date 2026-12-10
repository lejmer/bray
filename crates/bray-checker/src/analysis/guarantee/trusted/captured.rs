use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use bray_symbols::{
    CapturedValueOperation as Op, CapturedValueOutcome, CapturedValueTemplate as Value, DependencySubject,
    DependencySubjectRoot,
};

use super::super::{flow::ExecutionFlowDomain, state::ExecutionState};
use crate::{CheckerRequestContext, ExecutionCondition, ExecutionConditionKind as K, PlaceRoot, ValueOrigin};

/// The writes into entry referents that reach an exit.
#[derive(Clone, Copy)]
pub(in crate::analysis) struct ExitWrites<'a> {
    /// Writes on every path to the exit.
    pub(in crate::analysis) every_path: &'a crate::analysis::storage_flow::ReachedInputWrites,
    /// Writes on only some paths. The exit facts can still describe their values.
    pub(in crate::analysis) some_paths: &'a crate::analysis::storage_flow::ReachedInputWrites,
}

/// The facts that hold at an exit, and the written values that they describe through the outputs of the call.
pub(super) struct ExitGuards {
    pub(super) guards: Vec<bray_symbols::ConstantTermId>,
    outputs: BTreeMap<ExecutionCondition, bray_symbols::ConstantTermId>,
}

pub(super) fn captured_outcome<C: CheckerRequestContext + ?Sized>(
    domain: &ExecutionFlowDomain<'_, '_, C>,
    state: &ExecutionState,
    result: &ExecutionCondition,
    writes: ExitWrites<'_>,
    guards: &ExitGuards,
) -> CapturedValueOutcome {
    CapturedValueOutcome::new(
        domain
            .request
            .semantic_values()
            .intern_conjunction(guards.guards.iter().copied()),
        captured_bindings(domain, state, Some(result), writes, guards),
    )
}

pub(super) fn captured_bindings<C: CheckerRequestContext + ?Sized>(
    domain: &ExecutionFlowDomain<'_, '_, C>,
    state: &ExecutionState,
    result: Option<&ExecutionCondition>,
    writes: ExitWrites<'_>,
    guards: &ExitGuards,
) -> BTreeMap<DependencySubject, Value> {
    let mut memo = HashMap::new();
    let mut values = BTreeMap::new();

    if let Some(result) = result {
        values.insert(
            DependencySubject::root(DependencySubjectRoot::Result),
            captured(domain, state, result, &mut memo),
        );
    }

    let writes = writes
        .every_path
        .iter()
        .map(|write| (write, true))
        .chain(writes.some_paths.iter().map(|write| (write, false)));

    for ((subject, target), every_path) in writes {
        let Some(value) = domain.current_target_value(state, &target.target, target.pointee) else {
            continue;
        };

        // A value that the exit facts describe keeps the output that names it. A write on only some paths has no
        // other meaning for callers.
        let value = match guards.outputs.get(&value.without_captured_storage()) {
            Some(output) => Value::Input(*output),
            None if every_path => captured(domain, state, &value, &mut memo),
            None => continue,
        };

        values.insert(subject.clone(), value);
    }

    values
}

/// The values of written inputs at an exit that have no portable form, each named as the output of the call for its
/// input. Facts about such a value reach callers through that name.
fn exit_outputs<C: CheckerRequestContext + ?Sized>(
    domain: &ExecutionFlowDomain<'_, '_, C>,
    state: &ExecutionState,
    writes: ExitWrites<'_>,
) -> BTreeMap<ExecutionCondition, ExecutionCondition> {
    let Some(inputs) = domain.request.trusted_contracts() else {
        return BTreeMap::new();
    };

    let mut outputs = BTreeMap::new();
    let mut shared = BTreeSet::new();

    for target in writes.every_path.values().chain(writes.some_paths.values()) {
        let Some(ty) = target.pointee else {
            continue;
        };

        let Some(value) = domain.current_target_value(state, &target.target, Some(ty)) else {
            continue;
        };

        let value = value.without_captured_storage();

        if value.is_unknown() || super::carriers::portable(domain.request, &value).is_some() {
            continue;
        }

        let (place, _) = domain.current_target_place(&target.target, ty);

        let PlaceRoot::Binding(reference) = place.root else {
            continue;
        };

        let Some(input) = inputs.inputs.iter().position(|input| *input == reference) else {
            continue;
        };

        let ordinal = crate::execution_guarantees::output_ordinal(input, inputs.inputs.len());

        let name = place
            .projections
            .iter()
            .fold(crate::ValueName::argument(ordinal), |name, projection| {
                name.component(*projection)
            });

        if outputs.insert(value.clone(), ExecutionCondition::new(K::Input(name))).is_some() {
            shared.insert(value);
        }
    }

    // One value in two written places has no single output.
    outputs.retain(|value, _| !shared.contains(value));

    outputs
}

pub(super) fn exit_guards<C: CheckerRequestContext + ?Sized>(
    domain: &ExecutionFlowDomain<'_, '_, C>,
    state: &ExecutionState,
    result: &ExecutionCondition,
    entry_conditions: &std::collections::BTreeSet<(ExecutionCondition, bool)>,
    return_substitution: &impl Fn(&ExecutionCondition) -> ExecutionCondition,
    writes: ExitWrites<'_>,
) -> ExitGuards {
    let outputs = exit_outputs(domain, state, writes);

    let restored = outputs
        .iter()
        .filter_map(|(value, output)| match output.kind() {
            K::Input(name) => Some((name.clone(), value.clone())),
            _ => None,
        })
        .collect::<BTreeMap<_, _>>();

    let mut named = BTreeSet::new();
    let mut guards = Vec::new();
    let proof = state.ordinary_proof();

    for (condition, holds) in state.assumptions.difference(entry_conditions) {
        let formal = matches!(condition.kind(), crate::ExecutionConditionKind::Input(name)
                if name.is_callable_input() && name.reference().is_some_and(|reference|
                    domain.request.trusted_contracts().is_some_and(|inputs| inputs.inputs.contains(&reference))));

        let condition = if formal {
            condition.clone()
        } else {
            if condition.contains_trusted() {
                continue;
            }

            // An atom about a value that the exit no longer names keeps the truth that the exit decides for it.
            let mapped = condition.boolean_consequence(*holds, &mut |atom| {
                let decided = || proof.decide(atom).map(ExecutionCondition::boolean);

                let mapped = return_substitution(atom);

                let output = if outputs.is_empty() {
                    mapped.clone()
                } else {
                    mapped.with_joined_values(&outputs, &BTreeMap::new())
                };

                if super::carriers::portable(domain.request, &output).is_none() {
                    return decided();
                }

                let actual = output.substitute(
                    &|name| {
                        restored.get(name).cloned().unwrap_or_else(|| {
                            ExecutionCondition::new(crate::ExecutionConditionKind::Input(name.clone()))
                        })
                    },
                    result,
                );

                // A fact about a value holds whatever inline storage the value captured.
                if actual.without_captured_storage() != atom.without_captured_storage() {
                    return decided();
                }

                named.extend(
                    output
                        .observations()
                        .filter(|part| matches!(part.kind(), K::Input(name) if restored.contains_key(name)))
                        .cloned(),
                );

                Some(output)
            });

            if matches!(mapped.kind(), K::Boolean(_) | K::Unknown) {
                continue;
            }

            mapped
        };

        let condition = if !formal || *holds {
            condition
        } else {
            ExecutionCondition::operation(bray_bound_tree::BoundOperator::LogicalNot, vec![condition])
        };

        let condition = match super::carriers::portable(domain.request, &condition) {
            Some(condition) => condition,
            None if formal => unreachable!("formal Boolean exit condition is portable"),
            None => continue,
        };

        guards.push(condition);
    }

    if let Some(variant) = result.known_variant()
        && let Some(guard) =
            super::carriers::portable(domain.request, &ExecutionCondition::result().matches_variant(variant))
    {
        guards.push(guard);
    }

    guards.sort_unstable();
    guards.dedup();

    let outputs = outputs
        .into_iter()
        .filter(|(_, output)| named.contains(output))
        .filter_map(|(value, output)| Some((value, super::carriers::portable(domain.request, &output)?)))
        .collect();

    ExitGuards { guards, outputs }
}

fn captured<C: CheckerRequestContext + ?Sized>(
    domain: &ExecutionFlowDomain<'_, '_, C>,
    state: &ExecutionState,
    value: &ExecutionCondition,
    memo: &mut HashMap<(ExecutionCondition, bool), Value>,
) -> Value {
    captured_data(domain, state, value, false, memo)
}

fn captured_data<C: CheckerRequestContext + ?Sized>(
    domain: &ExecutionFlowDomain<'_, '_, C>,
    state: &ExecutionState,
    value: &ExecutionCondition,
    descriptor: bool,
    memo: &mut HashMap<(ExecutionCondition, bool), Value>,
) -> Value {
    let key = (value.clone(), descriptor);

    if let Some(value) = memo.get(&key) {
        return value.clone();
    }

    let encoded = match value.kind() {
        K::CapturedValue { value, .. } => captured_data(domain, state, value, descriptor, memo),
        K::DeferredValue { value, frame }
            if frame.producers.is_empty()
                && frame.unknown.is_some()
                && matches!(value.computed_value().kind(), K::Input(name) if name.is_callable_input()) =>
        {
            captured_data(domain, state, value, descriptor, memo)
        }
        K::DeferredValue { frame, .. } => captured_deferred(domain, state, frame, memo),
        K::Input(crate::ValueName {
            root: ValueOrigin::Initial(PlaceRoot::Static(selection)),
            projections,
        }) => {
            let mut value = Value::Static(selection.as_ref().clone());

            for projection in projections.iter() {
                let Some(projection) = value_projection(domain, *projection) else {
                    return Value::Unknown;
                };

                value = Value::Operation(Op::Select(projection), [value].into());
            }

            value
        }
        K::Input(name) if name.is_callable_input() => captured_input(domain, state, value, name, descriptor),
        K::Observation { owner, contents, kind } => Value::Operation(
            match kind {
                crate::execution_guarantees::ExecutionObservationKind::Owned => Op::Owned,
                crate::execution_guarantees::ExecutionObservationKind::Reference => Op::Reference,
                crate::execution_guarantees::ExecutionObservationKind::Scalar => Op::Scalar,
            },
            [
                captured_data(
                    domain,
                    state,
                    owner,
                    *kind != crate::execution_guarantees::ExecutionObservationKind::Owned,
                    memo,
                ),
                captured(domain, state, contents, memo),
            ]
            .into(),
        ),
        K::Borrowed(contents) => {
            let descriptor = match contents.kind() {
                K::Input(name)
                    if name.projections.is_empty()
                        && name.reference().is_some_and(|input| domain.borrowed_inputs.contains(&input)) =>
                {
                    captured_data(domain, state, contents, true, memo)
                }
                _ => Value::Unknown,
            };

            if descriptor != Value::Unknown {
                descriptor
            } else {
                Value::Operation(Op::Reference, [descriptor, captured(domain, state, contents, memo)].into())
            }
        }
        K::Tagged(variant, contents) => Value::Tagged(*variant, Arc::new(captured(domain, state, contents, memo))),
        K::StorageValue(operation, operands) => {
            let operation = match operation {
                Op::Select(field) => {
                    let Some(field) = value_projection(domain, *field) else {
                        return Value::Unknown;
                    };

                    Op::Select(field)
                }
                Op::OwningStorage(field) => Op::OwningStorage(
                    value_projection(domain, *field).expect("checked owning storage retains its descriptor selector"),
                ),
                Op::Read => Op::Read,
                Op::Reference => Op::Reference,
                Op::Owned => Op::Owned,
                Op::Scalar => Op::Scalar,
                Op::Inline => Op::Inline,
                Op::Present => Op::Present,
                Op::Add => Op::Add,
                Op::Subtract => Op::Subtract,
                Op::EmptyPrefix => Op::EmptyPrefix,
                Op::Append => Op::Append,
                Op::Last => Op::Last,
                Op::Remainder => Op::Remainder,
            };

            Value::Operation(
                operation,
                operands.iter().map(|value| captured(domain, state, value, memo)).collect(),
            )
        }
        K::Operation(
            operator @ (bray_bound_tree::BoundOperator::Add | bray_bound_tree::BoundOperator::Subtract),
            operands,
        ) if operands.len() == 2 => Value::Operation(
            if *operator == bray_bound_tree::BoundOperator::Add {
                Op::Add
            } else {
                Op::Subtract
            },
            operands.iter().map(|value| captured(domain, state, value, memo)).collect(),
        ),
        K::Constructed(base, fields) => {
            let fields = fields
                .iter()
                .map(|(field, value)| Some((value_projection(domain, *field)?, captured(domain, state, value, memo))))
                .collect::<Option<Arc<[_]>>>();

            match fields {
                Some(fields) => Value::Aggregate {
                    base: Arc::new(captured(domain, state, base, memo)),
                    fields,
                },
                None => {
                    // An unrepresentable write may overlap other children of this value.
                    // Retain its established owner while asserting no old contents.
                    let Some((role, owner)) = base.ownership_identity() else {
                        return Value::Unknown;
                    };

                    Value::Operation(
                        match role {
                            crate::execution_guarantees::ExecutionObservationKind::Owned => Op::Owned,
                            crate::execution_guarantees::ExecutionObservationKind::Reference => Op::Reference,
                            crate::execution_guarantees::ExecutionObservationKind::Scalar => Op::Scalar,
                        },
                        [
                            captured_data(domain, state, owner, true, memo),
                            Value::Unknown,
                        ]
                        .into(),
                    )
                }
            }
        }
        K::Present(value) => Value::Operation(Op::Present, [captured(domain, state, value, memo)].into()),
        _ => super::carriers::portable(domain.request, value.copied_value()).map_or(Value::Unknown, Value::Data),
    };

    memo.insert(key, encoded.clone());

    encoded
}

fn captured_deferred<C: CheckerRequestContext + ?Sized>(
    domain: &ExecutionFlowDomain<'_, '_, C>,
    state: &ExecutionState,
    frame: &crate::execution_guarantees::ExecutionDeferredValue,
    memo: &mut HashMap<(ExecutionCondition, bool), Value>,
) -> Value {
    let values = domain.request.semantic_values();
    let proof = state.ordinary_proof();

    let alternatives = frame
        .producers
        .values()
        .filter(|producer| super::super::deferred::possible(&producer.selection, &proof))
        .map(|producer| {
            let entry = &producer.entry;
            let call = producer.callee.clone();

            let guard = values.intern_conjunction(producer.selection.iter().filter_map(|(condition, holds)| {
                let condition = if *holds {
                    condition.clone()
                } else {
                    ExecutionCondition::operation(bray_bound_tree::BoundOperator::LogicalNot, vec![condition.clone()])
                };

                super::carriers::portable(domain.request, &condition)
            }));

            let captures = entry
                .positional_arguments()
                .enumerate()
                .map(|(index, (ordinal, value))| {
                    assert_eq!(
                        ordinal.to_index(),
                        Some(index),
                        "deferred entry retains all receiver-first captures"
                    );

                    captured(domain, state, value, memo)
                })
                .collect();

            bray_symbols::CapturedDeferredInvocation {
                guard,
                call,
                captures,
                owned_inputs: Arc::clone(&entry.owned_inputs),
            }
        })
        .collect();

    Value::Deferred {
        alternatives,
        unknown: frame.unknown_possible(&proof),
    }
}

fn captured_input<C: CheckerRequestContext + ?Sized>(
    domain: &ExecutionFlowDomain<'_, '_, C>,
    state: &ExecutionState,
    value: &ExecutionCondition,
    name: &crate::ValueName,
    descriptor: bool,
) -> Value {
    let Some(term) = super::carriers::portable(domain.request, value) else {
        return Value::Unknown;
    };

    let mut root = name.clone();

    root.projections = Arc::new([]);

    let borrowed = name.reference().is_some_and(|input| domain.borrowed_inputs.contains(&input));
    let root = ExecutionCondition::new(K::Input(root));

    if descriptor || !borrowed {
        return Value::Input(term);
    }

    let root = super::carriers::portable(domain.request, &root)
        .expect("a portable formal projection retains its declared root");

    let mut value_expression = Value::Operation(Op::Read, [Value::Input(root)].into());

    for projection in name.projections.iter() {
        let Some(projection) = value_projection(domain, *projection) else {
            return Value::Unknown;
        };

        value_expression = Value::Operation(Op::Select(projection), [value_expression].into());
    }

    if state
        .owned_result(value)
        .guaranteed_transfers()
        .iter()
        .any(|transfer| transfer.output().is_empty())
    {
        Value::Operation(Op::Owned, [value_expression.clone(), value_expression].into())
    } else {
        value_expression
    }
}

fn value_projection<C: CheckerRequestContext + ?Sized>(
    domain: &ExecutionFlowDomain<'_, '_, C>,
    projection: bray_bound_tree::StorageProjection,
) -> Option<bray_symbols::DependencyProjection> {
    match projection {
        bray_bound_tree::StorageProjection::AnyElement | bray_bound_tree::StorageProjection::AddressTarget => None,
        projection => crate::storage::dependency_projection(domain.request, projection),
    }
}
