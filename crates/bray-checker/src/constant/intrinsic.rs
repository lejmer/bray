use bray_compiler_known::{ImplementationHook, IntegerRepresentation};
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{
    CallableInstanceData, ConstantValueData, ConstantValueId, ConstantValueKind, SemanticValueStore,
    SemanticValueStoreError, TypeData, TypeId,
};
use num_bigint::BigInt;

use super::call::EvaluatedConstantCall;
use super::integer::{fits_integer_representation, from_big_integer, to_big_integer};
use super::limits::{ConstantEvaluationLimits, ConstantEvaluationUsage, EvaluationBudget};
use super::sequence;
use crate::{CheckerOutcome, CheckerQueryError, CheckerRequestContext};

/// Evaluates fixed compiler-known value operations through the owning constant semantics.
/// The coordinator remains responsible for the exact call cache and checked signature.
pub fn evaluate_constant_intrinsic<C>(
    context: &C,
    callable: CallableInstanceData,
    hook: ImplementationHook,
    arguments: &[ConstantValueId],
    memory: Option<ConstantValueId>,
    result_type: TypeId,
    limits: ConstantEvaluationLimits,
) -> CheckerOutcome<Option<EvaluatedConstantCall>, C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
    C::UpstreamError: From<SemanticValueStoreError>,
{
    let values = context.semantic_values();
    let mut budget = EvaluationBudget::from_limits(limits);
    let usage = ConstantEvaluationUsage::new(string_work(values, hook, arguments), 0, 0);

    let charged = budget
        .try_charge_usage(&usage)
        .and_then(|()| budget.try_charge_elements(sequence::copied_elements(values, hook, arguments)));

    if let Err(problem) = charged {
        return match problem.render(context, None, || Ok(result_type)) {
            Ok(diagnostic) => {
                let mut diagnostics = DiagnosticBag::new();

                diagnostics.add(diagnostic);

                CheckerOutcome::complete(None, diagnostics)
            }
            Err(CheckerQueryError::Cancelled) => CheckerOutcome::Cancelled,
            Err(CheckerQueryError::Upstream(error)) => CheckerOutcome::UpstreamFailure(error),
        };
    }

    let evaluated = match (hook, arguments) {
        (ImplementationHook::SequenceNext | ImplementationHook::ArrayMoveNext, [cursor]) => {
            sequence::next(context, hook, *cursor, memory, result_type).map(|step| {
                step.map(|(element, memory)| {
                    EvaluatedConstantCall::new(element, budget.usage(limits)).with_memory(Some(memory))
                })
            })
        }
        _ => intrinsic_value(context, &budget, callable, hook, arguments, result_type)
            .map(|value| value.map(|value| EvaluatedConstantCall::new(value, budget.usage(limits)))),
    };

    match evaluated {
        Ok(evaluated) => CheckerOutcome::without_diagnostics(evaluated),
        Err(error) => CheckerOutcome::UpstreamFailure(error.into()),
    }
}

fn string_work(values: &SemanticValueStore, hook: ImplementationHook, arguments: &[ConstantValueId]) -> u64 {
    let length = |value| {
        let value = values.constant_value_data(values.observed_constant_value(value));

        match value.kind() {
            ConstantValueKind::String(text) => u64::try_from(text.len()).expect("bounded UTF-8 size fits u64"),
            _ => 0,
        }
    };

    match (hook, arguments) {
        (ImplementationHook::StringScalarCount | ImplementationHook::StringScalarAt, [value, ..]) => length(*value),
        (ImplementationHook::StringEquals, [left, right]) => {
            let (left, right) = (length(*left), length(*right));

            if left == right {
                left
            } else {
                0
            }
        }
        (ImplementationHook::StringCompare, [left, right]) => length(*left).min(length(*right)),
        _ => 0,
    }
}

/// Returns how many elements a range still gives, or `none` when `usize` can't hold the number.
fn range_remaining<C: CheckerRequestContext + ?Sized>(
    context: &C,
    budget: &EvaluationBudget,
    range: ConstantValueId,
    result: TypeId,
) -> Result<Option<ConstantValueId>, SemanticValueStoreError> {
    let values = context.semantic_values();

    let ConstantValueKind::Tuple(bounds) = values.constant_value_data(values.observed_constant_value(range)).kind()
    else {
        return Ok(None);
    };

    let [start, end] = bounds[..] else {
        panic!("a constant range has two bounds, not {bounds:?}");
    };

    let bound = |bound| match values.constant_value_data(bound).kind() {
        ConstantValueKind::Integer(bound) => Some(to_big_integer(bound)),
        _ => None,
    };

    let (Some(start), Some(end)) = (bound(start), bound(end)) else {
        return Ok(None);
    };

    let TypeData::Nullable(integer) = *values.type_data(result) else {
        panic!("the count of a range is a nullable value, not {result:?}");
    };

    let count = from_big_integer((end - start).max(BigInt::ZERO));

    let kind = if fits_integer_representation(&count, IntegerRepresentation::TargetUnsigned, || {
        budget.pointer_width_bits(context)
    }) {
        ConstantValueKind::NullablePresent(
            values.intern_constant_value(ConstantValueData::new(integer, ConstantValueKind::Integer(count)))?,
        )
    } else {
        ConstantValueKind::NullableAbsent
    };

    values.intern_constant_value(ConstantValueData::new(result, kind)).map(Some)
}

fn intrinsic_value<C: CheckerRequestContext + ?Sized>(
    context: &C,
    budget: &EvaluationBudget,
    callable: CallableInstanceData,
    hook: ImplementationHook,
    arguments: &[ConstantValueId],
    result_type: TypeId,
) -> Result<Option<ConstantValueId>, SemanticValueStoreError> {
    if hook.is_numeric_policy() {
        return numeric_value(context, budget, callable, hook, arguments, result_type);
    }

    let values = context.semantic_values();

    let value = match (hook, arguments) {
        (ImplementationHook::NullableIsPresent | ImplementationHook::NullableIsAbsent, [receiver]) => {
            let receiver = values.constant_value_data(values.observed_constant_value(*receiver));

            let receiver_type = values.type_data(receiver.ty());

            if !matches!(receiver_type, TypeData::Nullable(_)) {
                return Ok(None);
            }

            let is_present = match receiver.kind() {
                ConstantValueKind::NullableAbsent => false,
                ConstantValueKind::Error => return Ok(None),
                _ => true,
            };

            let value = if hook == ImplementationHook::NullableIsPresent {
                is_present
            } else {
                !is_present
            };

            values.intern_constant_value(ConstantValueData::new(result_type, ConstantValueKind::Boolean(value)))?
        }
        (ImplementationHook::SequenceLength | ImplementationHook::SequenceIsEmpty, [receiver]) => {
            let receiver = values.constant_value_data(values.observed_constant_value(*receiver));

            let count = match receiver.kind() {
                ConstantValueKind::Array(elements) => {
                    u64::try_from(elements.len()).expect("bounded constant sequence length fits u64")
                }
                ConstantValueKind::String(text) => {
                    u64::try_from(text.len()).expect("bounded UTF-8 byte length fits u64")
                }
                ConstantValueKind::StaticAddress(_) => {
                    let ty = values.type_data(values.unborrowed_type(receiver.ty()));

                    let TypeData::Array { length, .. } = ty else {
                        return Ok(None);
                    };

                    let length = values.substitute_constant_term(*length, callable.substitution())?;

                    let bray_symbols::ConstantTermData::Value(length) = *values.constant_term_data(length) else {
                        return Ok(None);
                    };

                    let length = values.constant_value_data(length);

                    let ConstantValueKind::Integer(length) = length.kind() else {
                        panic!("checked array extent is an integer");
                    };

                    length.to_u64().expect("checked target array extent fits u64")
                }
                _ => return Ok(None),
            };

            let kind = if hook == ImplementationHook::SequenceIsEmpty {
                ConstantValueKind::Boolean(count == 0)
            } else {
                ConstantValueKind::Integer(bray_symbols::IntegerConstant::from_u64(count))
            };

            values.intern_constant_value(ConstantValueData::new(result_type, kind))?
        }
        (ImplementationHook::SequenceIterate | ImplementationHook::ArrayMoveIterate, [source]) => {
            return sequence::cursor(context, hook, *source, result_type);
        }
        (ImplementationHook::SequenceRemaining | ImplementationHook::ArrayMoveRemaining, [cursor]) => {
            return sequence::remaining(context, *cursor, result_type);
        }
        (ImplementationHook::RangeRemaining, [range]) => {
            return range_remaining(context, budget, *range, result_type);
        }
        (ImplementationHook::UnknownRemaining, [_]) => {
            values.intern_constant_value(ConstantValueData::new(result_type, ConstantValueKind::NullableAbsent))?
        }
        (ImplementationHook::StringScalarCount | ImplementationHook::StringIsEmpty, [argument]) => {
            let argument = values.constant_value_data(values.observed_constant_value(*argument));

            let ConstantValueKind::String(text) = argument.kind() else {
                return Ok(None);
            };

            let kind = if hook == ImplementationHook::StringIsEmpty {
                ConstantValueKind::Boolean(text.is_empty())
            } else {
                ConstantValueKind::Integer(bray_symbols::IntegerConstant::from_u64(
                    u64::try_from(text.chars().count()).expect("bounded string scalar count fits u64"),
                ))
            };

            values.intern_constant_value(ConstantValueData::new(result_type, kind))?
        }
        (ImplementationHook::ScalarEquals, [left, right]) => {
            let Some(equal) = scalars_hold(values, bray_bound_tree::BoundOperator::Equal, *left, *right) else {
                return Ok(None);
            };

            values.intern_constant_value(ConstantValueData::new(result_type, ConstantValueKind::Boolean(equal)))?
        }
        (ImplementationHook::ScalarCompare | ImplementationHook::StringCompare, [left, right]) => {
            return scalar_ordering(context, *left, *right, result_type);
        }
        (ImplementationHook::OrderingReverse | ImplementationHook::OrderingThen, [receiver, next @ ..]) => {
            return ordering_method(context, *receiver, next.first().copied(), result_type);
        }
        (ImplementationHook::StringEquals, [left, right]) => {
            let left = values.constant_value_data(values.observed_constant_value(*left));
            let right = values.constant_value_data(values.observed_constant_value(*right));

            let (ConstantValueKind::String(left), ConstantValueKind::String(right)) = (left.kind(), right.kind())
            else {
                return Ok(None);
            };

            values
                .intern_constant_value(ConstantValueData::new(result_type, ConstantValueKind::Boolean(left == right)))?
        }
        (ImplementationHook::StringScalarAt, [argument, index]) => {
            let argument = values.constant_value_data(values.observed_constant_value(*argument));
            let index = values.constant_value_data(values.observed_constant_value(*index));

            let (ConstantValueKind::String(text), ConstantValueKind::Integer(index)) = (argument.kind(), index.kind())
            else {
                return Ok(None);
            };

            let index = index
                .to_u64()
                .and_then(|index| usize::try_from(index).ok())
                .expect("checked scalar index fits target and host");

            let kind = if let Some(character) = text.chars().nth(index) {
                let result = values.type_data(result_type);

                let TypeData::Nullable(element) = result else {
                    panic!("recognized scalar lookup retains its nullable character result");
                };

                let character = values
                    .intern_constant_value(ConstantValueData::new(*element, ConstantValueKind::Character(character)))?;

                ConstantValueKind::NullablePresent(character)
            } else {
                ConstantValueKind::NullableAbsent
            };

            values.intern_constant_value(ConstantValueData::new(result_type, kind))?
        }
        (ImplementationHook::RawPointerIsNull, [argument]) => {
            let argument = values.constant_value_data(values.observed_constant_value(*argument));

            let is_null = match argument.kind() {
                ConstantValueKind::StaticAddress(_) => false,
                ConstantValueKind::NullPointer => true,
                _ => return Ok(None),
            };

            values.intern_constant_value(ConstantValueData::new(result_type, ConstantValueKind::Boolean(is_null)))?
        }
        (ImplementationHook::RawPointerNull, []) => {
            values.intern_constant_value(ConstantValueData::new(result_type, ConstantValueKind::NullPointer))?
        }
        (ImplementationHook::RawPointerByteAddress, [argument]) => {
            let argument = values.constant_value_data(values.observed_constant_value(*argument));

            // Pointer representations share interned address identity, never the reached storage.
            values.intern_constant_value(ConstantValueData::new(result_type, argument.kind().clone()))?
        }
        (ImplementationHook::AtomicInitialize, [argument]) => {
            let mut argument = values.constant_value_data(*argument);

            // Atomic storage holds the scalar inside a transparent struct.
            while let ConstantValueKind::Product(fields) = argument.kind()
                && let [(_, field)] = fields.as_ref()
            {
                argument = values.constant_value_data(*field);
            }

            if !matches!(
                argument.kind(),
                ConstantValueKind::Boolean(_)
                    | ConstantValueKind::Integer(_)
                    | ConstantValueKind::StaticAddress(_)
                    | ConstantValueKind::NullPointer
            ) {
                return Ok(None);
            }

            // The accepted variants contain only scalar values or one interned static address.
            values.intern_constant_value(ConstantValueData::new(result_type, argument.kind().clone()))?
        }
        (ImplementationHook::UninitFrom, [argument]) => {
            let argument = values.constant_value_data(*argument);

            // Protected storage retains the value's representation. Aggregate children
            // are interned IDs, so this copies no represented payload or ownership.
            values.intern_constant_value(ConstantValueData::new(result_type, argument.kind().clone()))?
        }
        (ImplementationHook::GuardedNew, [argument]) => {
            let key = bray_compiler_known::CompilerKnownDeclarationKey::try_new("GuardedValue")
                .expect("the content of guarded storage has a catalog key");

            let content = context
                .available_compiler_known_symbols()
                .provider()
                .declaration_symbol(&key)
                .expect("guarded storage that a call makes has its content field");

            values.intern_constant_value(ConstantValueData::new(
                result_type,
                ConstantValueKind::product([(content, *argument)]),
            ))?
        }
        (ImplementationHook::UninitNew, []) => {
            values.intern_constant_value(ConstantValueData::new(result_type, ConstantValueKind::product([])))?
        }
        _ => return Ok(None),
    };

    Ok(Some(value))
}

/// Returns the value of `receiver.then(next)`, or of `receiver.reverse()` when there is no `next`.
fn ordering_method<C: CheckerRequestContext + ?Sized>(
    context: &C,
    receiver: ConstantValueId,
    next: Option<ConstantValueId>,
    result_type: TypeId,
) -> Result<Option<ConstantValueId>, SemanticValueStoreError> {
    let values = context.semantic_values();

    // The receiver is a borrow, and the result is the value that it reaches.
    let receiver = values.observed_constant_value(receiver);

    let ConstantValueKind::Union { variant, .. } = values.constant_value_data(receiver).kind() else {
        return Ok(None);
    };

    let representation = context
        .available_compiler_known_symbols()
        .ordering_representation()
        .expect("a method of `Ordering` has the built-in `Ordering`");

    if let Some(next) = next {
        let is_equal = *variant == representation.equal_variant();

        return Ok(Some(if is_equal {
            next
        } else {
            receiver
        }));
    }

    let reversed = if *variant == representation.less_variant() {
        representation.greater_variant()
    } else if *variant == representation.greater_variant() {
        representation.less_variant()
    } else {
        return Ok(Some(receiver));
    };

    let reversed = values.intern_constant_value(ConstantValueData::new(
        result_type,
        ConstantValueKind::Union { variant: reversed, fields: Default::default() },
    ))?;

    Ok(Some(reversed))
}

/// Returns whether `operator` holds between two scalar or string values, or nothing when one of them isn't known yet as
/// such a value.
fn scalars_hold(
    values: &SemanticValueStore,
    operator: bray_bound_tree::BoundOperator,
    left: ConstantValueId,
    right: ConstantValueId,
) -> Option<bool> {
    let left = values.constant_value_data(values.observed_constant_value(left));
    let right = values.constant_value_data(values.observed_constant_value(right));

    let is_scalar = |kind: &ConstantValueKind| {
        matches!(
            kind,
            ConstantValueKind::Integer(_)
                | ConstantValueKind::Boolean(_)
                | ConstantValueKind::Character(_)
                | ConstantValueKind::String(_)
                | ConstantValueKind::Real(_)
                | ConstantValueKind::Complex { .. }
        )
    };

    if !is_scalar(left.kind()) || !is_scalar(right.kind()) {
        return None;
    }

    let result = super::operation::fold_binary(operator, left.kind(), right.kind(), u32::MAX).unwrap_or_else(|error| {
        panic!("a checked comparison {operator:?} of {left:?} and {right:?} has a constant result: {error:?}")
    });

    let ConstantValueKind::Boolean(holds) = result else {
        panic!("a comparison {operator:?} returns `bool`, not {result:?}");
    };

    Some(holds)
}

/// Returns the `Ordering?` of two scalar or string values: no value when neither comes first and they aren't equal,
/// as for a real NaN.
fn scalar_ordering<C: CheckerRequestContext + ?Sized>(
    context: &C,
    left: ConstantValueId,
    right: ConstantValueId,
    result_type: TypeId,
) -> Result<Option<ConstantValueId>, SemanticValueStoreError> {
    use bray_bound_tree::BoundOperator::{Equal, Greater, Less};

    let values = context.semantic_values();

    let holds = [Less, Equal, Greater].map(|operator| scalars_hold(values, operator, left, right));

    let [Some(less), Some(equal), Some(greater)] = holds else {
        return Ok(None);
    };

    let representation = context
        .available_compiler_known_symbols()
        .ordering_representation()
        .expect("a comparison has the built-in `Ordering`");

    let variant = if less {
        Some(representation.less_variant())
    } else if equal {
        Some(representation.equal_variant())
    } else if greater {
        Some(representation.greater_variant())
    } else {
        None
    };

    // A comparison of values that can always be ordered returns `Ordering`, and one of reals returns `Ordering?`.
    let TypeData::Nullable(ordering) = values.type_data(result_type) else {
        let variant = variant.expect("a comparison that returns `Ordering` orders its operands");

        return values
            .intern_constant_value(ConstantValueData::new(
                result_type,
                ConstantValueKind::Union { variant, fields: Default::default() },
            ))
            .map(Some);
    };

    let kind = match variant {
        Some(variant) => {
            let ordering = values.intern_constant_value(ConstantValueData::new(
                *ordering,
                ConstantValueKind::Union { variant, fields: Default::default() },
            ))?;

            ConstantValueKind::NullablePresent(ordering)
        }
        None => ConstantValueKind::NullableAbsent,
    };

    values
        .intern_constant_value(ConstantValueData::new(result_type, kind))
        .map(Some)
}

fn numeric_value<C: CheckerRequestContext + ?Sized>(
    context: &C,
    budget: &EvaluationBudget,
    callable: CallableInstanceData,
    hook: ImplementationHook,
    arguments: &[ConstantValueId],
    result_type: TypeId,
) -> Result<Option<ConstantValueId>, SemanticValueStoreError> {
    let values = context.semantic_values();

    if !values.substitution_is_concrete(callable.substitution()) {
        return Ok(None);
    }

    let value = match (hook, arguments) {
        // A policy that branches isn't a `const` function.
        (hook, _) if hook.branches() => return Ok(None),
        (ImplementationHook::NumericTruncationSupported, []) => {
            let supported = bray_symbols::NumericTruncation::for_instance(
                values,
                context.available_compiler_known_symbols(),
                callable,
                budget.pointer_width_bits(context).get(),
            )
            .is_some();

            values.intern_constant_value(ConstantValueData::new(result_type, ConstantValueKind::Boolean(supported)))?
        }
        (hook, arguments) if hook.is_integer_bit_operation() => {
            let representation = bray_symbols::integer_policy_representation(
                values,
                context.available_compiler_known_symbols(),
                callable,
            )
            .expect("a checked bit operation satisfies its integer type constraint");

            let operands = arguments
                .iter()
                .map(|argument| {
                    let argument = values.constant_value_data(values.observed_constant_value(*argument));

                    let ConstantValueKind::Integer(operand) = argument.kind() else {
                        panic!("a checked bit operation has integer inputs");
                    };

                    // The value store shares constants, so the operand can't be borrowed past this argument.
                    operand.clone()
                })
                .collect::<Vec<_>>();

            let value = super::machine::fold_machine_integer_bits(
                hook,
                &operands,
                representation,
                budget.pointer_width_bits(context),
            );

            values.intern_constant_value(ConstantValueData::new(result_type, value))?
        }
        (ImplementationHook::NumericTruncationDomain, [argument]) => {
            let plan = bray_symbols::NumericTruncation::for_instance(
                values,
                context.available_compiler_known_symbols(),
                callable,
                budget.pointer_width_bits(context).get(),
            )
            .expect("checked domain query satisfies its scalar type constraint");

            let argument = values.constant_value_data(values.observed_constant_value(*argument));

            let valid = match plan {
                bray_symbols::NumericTruncation::RealToInteger { minimum, minimum_inclusive, maximum, .. } => {
                    let ConstantValueKind::Real(value) = argument.kind() else {
                        panic!("checked real domain query retains a real source");
                    };

                    let compare = |operator, bound| match super::floating::fold_real_binary(operator, *value, bound)
                        .expect("same-format ordered comparison is defined for every real bit pattern")
                    {
                        ConstantValueKind::Boolean(result) => result,
                        _ => unreachable!("ordered real comparison returns a Boolean"),
                    };

                    compare(
                        if minimum_inclusive {
                            bray_bound_tree::BoundOperator::GreaterEqual
                        } else {
                            bray_bound_tree::BoundOperator::Greater
                        },
                        minimum,
                    ) && compare(bray_bound_tree::BoundOperator::Less, maximum)
                }
                _ => true,
            };

            values.intern_constant_value(ConstantValueData::new(result_type, ConstantValueKind::Boolean(valid)))?
        }
        (ImplementationHook::NumericTruncate, [argument]) => {
            let argument = values.constant_value_data(values.observed_constant_value(*argument));

            let plan = bray_symbols::NumericTruncation::for_instance(
                values,
                context.available_compiler_known_symbols(),
                callable,
                budget.pointer_width_bits(context).get(),
            )
            .expect("checked truncation satisfies its scalar type constraint");

            let kind = match plan {
                bray_symbols::NumericTruncation::Integer { source, target } => {
                    let ConstantValueKind::Integer(value) = argument.kind() else {
                        panic!("checked integer truncation retains an integer source");
                    };

                    super::machine::fold_machine_integer_truncate(
                        value,
                        source,
                        target,
                        budget.pointer_width_bits(context),
                    )
                }
                bray_symbols::NumericTruncation::RealToInteger { target, .. } => {
                    let ConstantValueKind::Real(value) = argument.kind() else {
                        panic!("checked real truncation retains a real source");
                    };

                    super::floating::truncate_real(*value, target, budget.pointer_width_bits(context))
                        .expect("checked truncation requirement establishes the integer conversion domain")
                }
                bray_symbols::NumericTruncation::Lossless => {
                    let target = context
                        .available_compiler_known_symbols()
                        .type_representation(values, result_type)
                        .expect("checked lossless conversion retains a scalar target");

                    super::conversion::convert_scalar(argument.kind(), target, || budget.pointer_width_bits(context))
                        .expect("checked lossless scalar conversion preserves every source value")
                }
            };

            values.intern_constant_value(ConstantValueData::new(result_type, kind))?
        }
        _ => panic!(
            "checked numeric policy {hook:?} retains its declared argument count, actual: {}",
            arguments.len()
        ),
    };

    Ok(Some(value))
}
