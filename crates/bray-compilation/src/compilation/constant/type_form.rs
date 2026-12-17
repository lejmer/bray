use std::cmp::Ordering;

use bray_checker::{ConstantCallRequest, ConstantCallTarget, ConstantEvaluationLimits, EvaluatedConstantCall};
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_symbols::{CallableInstanceData, ConstantValueData, ConstantValueId, ConstantValueKind, TypeData, TypeId};

use super::super::Compilation;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Evaluates a built-in comparison of a type form on constant operands. It compares the parts from left to right
    /// through their own constant comparisons and stops at the first pair that decides the result, as the comparison
    /// does at run time.
    pub(super) fn type_form_constant_call(
        &self,
        callable: CallableInstanceData,
        arguments: &[ConstantValueId],
        result_type: TypeId,
        limits: ConstantEvaluationLimits,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<Option<EvaluatedConstantCall>>, FactQueryError> {
        let binding_context = self.binding_context(cancellation)?;

        let parts = self
            .type_form_parts(&binding_context, callable)?
            .expect("a type form comparison has parts");

        let (parts, mut diagnostics) = parts.into_parts();

        let Some(calls) = parts
            .iter()
            .map(|part| self.part_call(&binding_context, *part))
            .collect::<Result<Option<Vec<_>>, _>>()?
        else {
            return Ok(DiagnosticResult::new(None, diagnostics));
        };

        let values = self.semantic_value_store()?;

        let &[left, right] = arguments else {
            panic!("a type form comparison has two operands, not {arguments:?}");
        };

        // A borrow has its target as its one part.
        let borrow = match (parts.as_slice(), values.type_data(values.constant_value_data(left).ty())) {
            ([part], TypeData::Borrow { target, .. }) => *target == part.requirement.subject(),
            _ => false,
        };

        let pairs = if borrow {
            let [left, right] = [left, right].map(|operand| match values.constant_value_data(operand).kind() {
                ConstantValueKind::Borrowed(target) => *target,
                _ => operand,
            });

            Some((vec![(0, left, right)], Ordering::Equal))
        } else {
            constant_pairs(
                values,
                values.observed_constant_value(left),
                values.observed_constant_value(right),
            )
        };

        let Some((pairs, rest)) = pairs else {
            return Ok(DiagnosticResult::new(None, diagnostics));
        };

        let compare = matches!(values.type_data(result_type), TypeData::Nullable(_));

        // Two values that differ in their shape, such as an absent and a present value, are unequal at once.
        if !compare && rest != Ordering::Equal {
            return self.decided(Decision::Boolean(false), result_type, diagnostics);
        }

        for (position, left, right) in pairs {
            let (fulfillment, witness) = calls[position];

            let request = ConstantCallRequest::new(
                ConstantCallTarget::Declaration(fulfillment),
                Some(witness),
                [left, right],
                result_type,
                limits,
            )
            .with_implementation_witnesses([witness]);

            let result = self.constant_call_with_cancellation(&request, cancellation)?;

            diagnostics.add_range(result.diagnostics().iter().cloned());

            let Some(evaluated) = result.value() else {
                return Ok(DiagnosticResult::new(None, diagnostics));
            };

            let value = evaluated.value();

            let decides = match values.constant_value_data(value).kind() {
                ConstantValueKind::Boolean(equal) => !equal,
                ConstantValueKind::NullableAbsent => true,
                ConstantValueKind::NullablePresent(ordering) => {
                    let ConstantValueKind::Union { variant, .. } = values.constant_value_data(*ordering).kind() else {
                        panic!("`compare` returns an `Ordering`, not {ordering:?}");
                    };

                    *variant != self.ordering_representation().equal_variant()
                }
                kind => panic!("a part comparison returns `bool` or `Ordering?`, not {kind:?}"),
            };

            if decides {
                return self.decided(Decision::Value(value), result_type, diagnostics);
            }
        }

        let decision = if compare {
            Decision::Ordering(rest)
        } else {
            Decision::Boolean(true)
        };

        self.decided(decision, result_type, diagnostics)
    }

    fn decided(
        &self,
        decision: Decision,
        result_type: TypeId,
        diagnostics: DiagnosticBag,
    ) -> Result<DiagnosticResult<Option<EvaluatedConstantCall>>, FactQueryError> {
        let values = self.semantic_value_store()?;

        let value = match decision {
            Decision::Value(value) => value,
            Decision::Boolean(holds) => values
                .intern_constant_value(ConstantValueData::new(result_type, ConstantValueKind::Boolean(holds)))
                .map_err(FactQueryError::SemanticValueStore)?,
            Decision::Ordering(ordering) => {
                let TypeData::Nullable(ordering_type) = values.type_data(result_type) else {
                    panic!("`compare` returns `Ordering?`, not {result_type:?}");
                };

                let representation = self.ordering_representation();

                let variant = match ordering {
                    Ordering::Less => representation.less_variant(),
                    Ordering::Equal => representation.equal_variant(),
                    Ordering::Greater => representation.greater_variant(),
                };

                let ordering = values
                    .intern_constant_value(ConstantValueData::new(
                        *ordering_type,
                        ConstantValueKind::Union { variant, fields: Default::default() },
                    ))
                    .map_err(FactQueryError::SemanticValueStore)?;

                values
                    .intern_constant_value(ConstantValueData::new(
                        result_type,
                        ConstantValueKind::NullablePresent(ordering),
                    ))
                    .map_err(FactQueryError::SemanticValueStore)?
            }
        };

        Ok(DiagnosticResult::new(
            Some(EvaluatedConstantCall::new(value, Default::default())),
            diagnostics,
        ))
    }

    fn ordering_representation(&self) -> bray_symbols::CompilerKnownOrderingRepresentation {
        self.available_compiler_known_symbols()
            .ordering_representation()
            .expect("a comparison has the built-in `Ordering`")
    }
}

/// What a type form comparison returns without comparing another pair of parts.
enum Decision {
    /// What the comparison of a pair of parts returned.
    Value(ConstantValueId),
    /// The result of `equals`.
    Boolean(bool),
    /// The order of two values whose compared parts are all equal.
    Ordering(Ordering),
}

/// Two values of one part, with the position of the part whose comparison compares them.
type PartPair = (usize, ConstantValueId, ConstantValueId);

/// The pairs of parts that a comparison of two constant values of a nullable type, a tuple, an array or a slice
/// compares in order, each with the position of its part, and how the values compare once all those pairs are equal.
/// Returns nothing when the values don't have one of those shapes.
fn constant_pairs(
    values: &bray_symbols::SemanticValueStore,
    left: ConstantValueId,
    right: ConstantValueId,
) -> Option<(Vec<PartPair>, Ordering)> {
    use ConstantValueKind::{Array, NullableAbsent, NullablePresent, Tuple};

    let pairs = match (
        values.constant_value_data(left).kind(),
        values.constant_value_data(right).kind(),
    ) {
        (NullableAbsent, NullableAbsent) => (Vec::new(), Ordering::Equal),
        (NullableAbsent, NullablePresent(_)) => (Vec::new(), Ordering::Less),
        (NullablePresent(_), NullableAbsent) => (Vec::new(), Ordering::Greater),
        (NullablePresent(left), NullablePresent(right)) => (vec![(0, *left, *right)], Ordering::Equal),
        (Tuple(left), Tuple(right)) => (
            left.iter()
                .zip(right.iter())
                .enumerate()
                .map(|(position, (left, right))| (position, *left, *right))
                .collect(),
            Ordering::Equal,
        ),
        (Array(left), Array(right)) => (
            left.iter().zip(right.iter()).map(|(left, right)| (0, *left, *right)).collect(),
            left.len().cmp(&right.len()),
        ),
        _ => return None,
    };

    Some(pairs)
}
