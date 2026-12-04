use std::collections::BTreeSet;

use bray_bound_tree::MemoryLayoutQueryKind;
use bray_compiler_known::{IntegerRepresentation, RepresentationRole};
use bray_symbols::{
    CallableInstanceData, ConstantBinaryOperation, ConstantTermData, ConstantTermId, ConstantUnaryOperation,
    ConstantValueData, ConstantValueKind, DependencyContractTemplateData, GenericArgument, IntegerConstant,
};

use crate::{CheckerQueryError, CheckerRequestContext, CheckerUnitView};

/// Settles the conditions of a callee's outcomes that ask for the layout of a known type.
///
/// Outcomes that need a different layout cannot happen and are left out. The remaining ones state
/// the layout as a shared fact, so outcomes that differed only in such conditions become equal.
/// Only layouts that are the same on every target count, because a caller's contract can be
/// exported and must not carry one target's layout to another.
pub(super) fn settle_layout_conditions<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    template: DependencyContractTemplateData,
) -> Result<DependencyContractTemplateData, CheckerQueryError<C::UpstreamError>> {
    let failures = template.failure_outcomes();

    let mut layouts = Layouts { request, facts: BTreeSet::new() };

    let normal = template.captured_values().iter().map(|outcome| layouts.settle(outcome.guard))
        .collect::<Result<Vec<_>, _>>()?;

    let failed = failures.unwrap_or_default().iter().map(|outcome| layouts.settle(outcome.guard))
        .collect::<Result<Vec<_>, _>>()?;

    let unchanged = normal.iter().chain(&failed).all(|guard| matches!(guard, Guard::Unchanged));

    // A contract without a normal outcome means that its outcomes are unknown.
    let unreachable = !normal.is_empty() && normal.iter().all(|guard| matches!(guard, Guard::Impossible));

    if unchanged || unreachable {
        return Ok(template);
    }

    let outcomes = template.captured_values().iter().zip(normal).filter_map(|(outcome, guard)| {
        // Outcomes share their contents through reference counts.
        let mut outcome = outcome.clone();

        outcome.guard = layouts.guard(outcome.guard, guard)?;

        Some(outcome)
    }).collect::<Vec<_>>();

    let failures = failures.map(|failures| failures.iter().zip(failed).filter_map(|(outcome, guard)| {
        let mut outcome = outcome.clone();

        outcome.guard = layouts.guard(outcome.guard, guard)?;

        Some(outcome)
    }).collect::<Vec<_>>());

    Ok(template.with_captured_values(outcomes).with_failure_outcomes(failures))
}

/// An outcome's condition after evaluating the layouts it asks for.
enum Guard {
    /// The condition asks for no layout that is the same on every target.
    Unchanged,
    /// The layout conditions hold, and these conditions remain.
    Open(BTreeSet<ConstantTermId>),
    /// A layout condition fails.
    Impossible,
}

struct Layouts<'unit, C: CheckerRequestContext + ?Sized> {
    request: CheckerUnitView<'unit, C>,
    facts: BTreeSet<ConstantTermId>,
}

impl<C: CheckerRequestContext + ?Sized> Layouts<'_, C> {
    fn settle(&mut self, guard: Option<ConstantTermId>) -> Result<Guard, CheckerQueryError<C::UpstreamError>> {
        let values = self.request.semantic_values();
        let mut pending = Vec::from_iter(guard);
        let mut open = BTreeSet::new();
        let mut settled = false;

        while let Some(term) = pending.pop() {
            if let ConstantTermData::Binary { operation: ConstantBinaryOperation::LogicalAnd, left, right } =
                values.constant_term_data(term)
            {
                pending.extend([*left, *right]);

                continue;
            }

            match self.condition(term)? {
                Some(true) => settled = true,
                Some(false) => return Ok(Guard::Impossible),
                None => {
                    open.insert(term);
                }
            }
        }

        Ok(if settled { Guard::Open(open) } else { Guard::Unchanged })
    }

    /// Returns the condition of an outcome that can happen.
    fn guard(&self, original: Option<ConstantTermId>, guard: Guard) -> Option<Option<ConstantTermId>> {
        match guard {
            Guard::Unchanged => Some(original),
            Guard::Open(open) => Some(conjunction(
                self.request.semantic_values(),
                open.union(&self.facts).copied(),
            )),
            Guard::Impossible => None,
        }
    }

    fn condition(&mut self, term: ConstantTermId) -> Result<Option<bool>, CheckerQueryError<C::UpstreamError>> {
        use ConstantBinaryOperation as Operation;

        Ok(match self.request.semantic_values().constant_term_data(term) {
            ConstantTermData::Typed { term, .. } => self.condition(*term)?,
            ConstantTermData::Unary { operation: ConstantUnaryOperation::LogicalNot, operand } =>
                self.condition(*operand)?.map(|value| !value),
            ConstantTermData::Binary { operation: operation @ (Operation::LogicalAnd | Operation::LogicalOr), left, right } => {
                let decisive = *operation == Operation::LogicalOr;

                match (self.condition(*left)?, self.condition(*right)?) {
                    (Some(value), _) | (_, Some(value)) if value == decisive => Some(decisive),
                    (Some(_), Some(_)) => Some(!decisive),
                    _ => None,
                }
            }
            ConstantTermData::Binary { operation, left, right } => {
                let (Some(left), Some(right)) = (self.integer(*left)?, self.integer(*right)?) else {
                    return Ok(None);
                };

                match operation {
                    Operation::Equal => Some(left == right),
                    Operation::NotEqual => Some(left != right),
                    Operation::Less => Some(left < right),
                    Operation::LessOrEqual => Some(left <= right),
                    Operation::Greater => Some(left > right),
                    Operation::GreaterOrEqual => Some(left >= right),
                    _ => None,
                }
            }
            _ => None,
        })
    }

    /// Returns the value of nonnegative integer literals, layout queries and their sums and products.
    fn integer(&mut self, term: ConstantTermId) -> Result<Option<u128>, CheckerQueryError<C::UpstreamError>> {
        let values = self.request.semantic_values();

        Ok(match values.constant_term_data(term) {
            ConstantTermData::Typed { term, .. } => self.integer(*term)?,
            ConstantTermData::Value(value) => match values.constant_value_data(*value).kind() {
                ConstantValueKind::Integer(value) => value.to_u128(),
                _ => None,
            },
            ConstantTermData::IntegerLiteral { value, .. } => value.to_u128(),
            ConstantTermData::Binary {
                operation: operation @ (ConstantBinaryOperation::Add | ConstantBinaryOperation::Multiply), left, right,
            } => {
                let (Some(left), Some(right)) = (self.integer(*left)?, self.integer(*right)?) else {
                    return Ok(None);
                };

                let result = match operation {
                    ConstantBinaryOperation::Add => left.checked_add(right),
                    _ => left.checked_mul(right),
                };

                // A result this small fits every integer type, so it cannot overflow on any target.
                result.filter(|result| *result <= 127)
            }
            ConstantTermData::Call { callable, .. } => {
                let Some(layout) = self.layout(*values.callable_instance_data(*callable))? else {
                    return Ok(None);
                };

                self.state(term, layout);

                Some(layout.into())
            }
            _ => None,
        })
    }

    /// Returns the answer of a layout query that is the same on every target.
    fn layout(&self, callable: CallableInstanceData) -> Result<Option<u64>, CheckerQueryError<C::UpstreamError>> {
        let hook = self.request.context().implementation_hook(callable.definition().symbol())?;

        let Some(kind) = hook.filter(|hook| hook.is_available())
            .and_then(|hook| MemoryLayoutQueryKind::for_implementation_hook(hook.hook()))
        else {
            return Ok(None);
        };

        let [binding] = self.request.semantic_values().generic_substitution_data(callable.substitution()).bindings() else {
            panic!("a layout query has one type argument: {callable:?}");
        };

        let GenericArgument::Type(ty) = binding.argument() else {
            panic!("a layout query has a type argument: {callable:?}");
        };

        let Some(IntegerRepresentation::Signed(bits) | IntegerRepresentation::Unsigned(bits)) =
            crate::representation::type_representation(self.request, ty).and_then(RepresentationRole::integer_representation)
        else {
            return Ok(None);
        };

        Ok(match (kind, bits) {
            (MemoryLayoutQueryKind::Size, bits) => Some(u64::from(bits / 8)),
            // Targets choose the alignment of wider integers.
            (MemoryLayoutQueryKind::Alignment | MemoryLayoutQueryKind::Stride, 8) => Some(1),
            _ => None,
        })
    }

    /// Records the answer of a layout query for every outcome that depends on layouts.
    fn state(&mut self, query: ConstantTermId, layout: u64) {
        let values = self.request.semantic_values();
        let ty = crate::representation::representation_type(self.request, RepresentationRole::ScalarUsize);

        let layout = values.intern_constant_value(ConstantValueData::new(
            ty,
            ConstantValueKind::Integer(IntegerConstant::from_u64(layout)),
        )).expect("a layout belongs to the current semantic store");

        let right = values.intern_constant_term(ConstantTermData::Value(layout))
            .expect("a layout belongs to the current semantic store");

        self.facts.insert(values.intern_constant_term(ConstantTermData::Binary {
            operation: ConstantBinaryOperation::Equal,
            left: query,
            right,
        }).expect("a layout condition belongs to the current semantic store"));
    }
}

/// Joins conditions into one that holds when all of them do, or none for no conditions.
pub(crate) fn conjunction(values: &bray_symbols::SemanticValueStore, terms: impl IntoIterator<Item = bray_symbols::ConstantTermId>)
    -> Option<bray_symbols::ConstantTermId>
{
    terms.into_iter().reduce(|left, right| values.intern_constant_term(bray_symbols::ConstantTermData::Binary {
        operation: bray_symbols::ConstantBinaryOperation::LogicalAnd, left, right,
    }).expect("checked outcome guards belong to their semantic store"))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use bray_bound_tree::BoundUnitId;
    use bray_symbols::{
        ConstantBinaryOperation, ConstantTermData, ConstantTermId, IntegerConstant, TargetSizedIntegerType,
    };

    use super::Layouts;
    use crate::CheckerUnitView;
    use crate::test_support::{TestCheckerContext, callable_entry, integer_expression_unit, semantic_values};

    #[test]
    fn results_that_could_overflow_on_some_target_stay_open() {
        let (unit, _) = integer_expression_unit(BoundUnitId::new(1), 1);

        let context = TestCheckerContext::new(false);
        let entry = callable_entry(unit.key());

        let mut layouts = Layouts { request: CheckerUnitView::new(&unit, &entry, &context), facts: BTreeSet::new() };

        let literal = |value| term(ConstantTermData::IntegerLiteral {
            ty: TargetSizedIntegerType::Usize,
            value: IntegerConstant::from_u64(value),
        });

        let cases = [
            (ConstantBinaryOperation::Multiply, 3, 0, 0, Some(true)),
            (ConstantBinaryOperation::Multiply, 3, 2, 5, Some(false)),
            (ConstantBinaryOperation::Add, 3, 2, 5, Some(true)),
            (ConstantBinaryOperation::Multiply, 64, 2, 128, None),
        ];

        for (operation, left, right, expected, settled) in cases {
            let condition = binary(
                ConstantBinaryOperation::Equal,
                binary(operation, literal(left), literal(right)),
                literal(expected),
            );

            assert_eq!(layouts.condition(condition), Ok(settled), "{left} {operation:?} {right} == {expected}");
        }
    }

    fn binary(operation: ConstantBinaryOperation, left: ConstantTermId, right: ConstantTermId) -> ConstantTermId {
        term(ConstantTermData::Binary { operation, left, right })
    }

    fn term(data: ConstantTermData) -> ConstantTermId {
        semantic_values().intern_constant_term(data).expect("test term belongs to the test store")
    }
}
