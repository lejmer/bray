use std::collections::BTreeSet;

use bray_bound_tree::MemoryLayoutQueryKind;
use bray_compiler_known::RepresentationRole;
use bray_symbols::{
    CallableInstanceData, ConstantBinaryOperation, ConstantTermData, ConstantTermId, ConstantUnaryOperation,
    ConstantValueData, ConstantValueKind, DependencyContractTemplateData, GenericArgument, IntegerConstant,
    IntegerSign,
};

use crate::constant::operator::binary_operator;
use crate::{CheckerQueryError, CheckerRequestContext, CheckerUnitView};

/// Settles the conditions of a callee's outcomes that ask for the layout of a known type.
///
/// Outcomes that need a different layout cannot happen and are left out. The remaining ones state
/// the layouts they asked for, such as `size_of<u8>() == 1`, because callers can rely on them.
/// Only layouts that are the same on every target count, because a caller's contract can be
/// exported and must not carry one target's layout to another.
pub(super) fn settle_layout_conditions<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    template: DependencyContractTemplateData,
) -> Result<DependencyContractTemplateData, CheckerQueryError<C::UpstreamError>> {
    let failures = template.failure_outcomes();

    let mut layouts = Layouts { request, facts: BTreeSet::new() };

    let normal = template
        .captured_values()
        .iter()
        .map(|outcome| layouts.settle(outcome.guard))
        .collect::<Result<Vec<_>, _>>()?;

    let failed = failures
        .unwrap_or_default()
        .iter()
        .map(|outcome| layouts.settle(outcome.guard))
        .collect::<Result<Vec<_>, _>>()?;

    let unchanged = normal.iter().chain(&failed).all(|guard| matches!(guard, Guard::Unchanged));

    // A contract without a normal outcome means that its outcomes are unknown.
    let unreachable = !normal.is_empty() && normal.iter().all(|guard| matches!(guard, Guard::Impossible));

    if unchanged || unreachable {
        return Ok(template);
    }

    let outcomes = template
        .captured_values()
        .iter()
        .zip(normal)
        .filter_map(|(outcome, guard)| {
            // Outcomes share their contents through reference counts.
            let mut outcome = outcome.clone();

            outcome.guard = layouts.guard(outcome.guard, guard)?;

            Some(outcome)
        })
        .collect::<Vec<_>>();

    let failures = failures.map(|failures| {
        failures
            .iter()
            .zip(failed)
            .filter_map(|(outcome, guard)| {
                let mut outcome = outcome.clone();

                outcome.guard = layouts.guard(outcome.guard, guard)?;

                Some(outcome)
            })
            .collect::<Vec<_>>()
    });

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
    /// Every integer type on every target holds a nonnegative value with this many bits.
    const PORTABLE_BITS: u32 = 7;

    fn settle(&mut self, guard: Option<ConstantTermId>) -> Result<Guard, CheckerQueryError<C::UpstreamError>> {
        let values = self.request.semantic_values();
        let mut pending = Vec::from_iter(guard);
        let mut open = BTreeSet::new();
        let mut facts = BTreeSet::new();
        let mut settled = false;

        while let Some(term) = pending.pop() {
            if let ConstantTermData::Binary {
                operation: ConstantBinaryOperation::LogicalAnd,
                left,
                right,
            } = values.constant_term_data(term)
            {
                pending.extend([*left, *right]);

                continue;
            }

            match self.value(term, &mut facts)? {
                Some(ConstantValueKind::Boolean(true)) => settled = true,
                Some(ConstantValueKind::Boolean(false)) => return Ok(Guard::Impossible),
                _ => {
                    open.insert(term);
                }
            }
        }

        if !settled {
            return Ok(Guard::Unchanged);
        }

        // Only outcomes that can happen decide which facts the others state.
        self.facts.append(&mut facts);

        Ok(Guard::Open(open))
    }

    /// Returns the condition of an outcome that can happen.
    fn guard(&self, original: Option<ConstantTermId>, guard: Guard) -> Option<Option<ConstantTermId>> {
        match guard {
            Guard::Unchanged => Some(original),
            Guard::Open(open) => Some(
                self.request
                    .semantic_values()
                    .intern_conjunction(open.union(&self.facts).copied()),
            ),
            Guard::Impossible => None,
        }
    }

    /// Returns the value of a condition or of an integer it uses, or none when it stays open.
    fn value(
        &self,
        term: ConstantTermId,
        facts: &mut BTreeSet<ConstantTermId>,
    ) -> Result<Option<ConstantValueKind>, CheckerQueryError<C::UpstreamError>> {
        let values = self.request.semantic_values();

        Ok(match values.constant_term_data(term) {
            ConstantTermData::Typed { term, .. } => self.value(*term, facts)?,
            ConstantTermData::Call { callable, .. } => {
                let layout = self.layout(*values.callable_instance_data(*callable))?;

                layout.map(|layout| {
                    let layout = ConstantValueKind::Integer(IntegerConstant::from_u64(layout));

                    // Integer constants are immutable, Arc-backed payloads.
                    facts.insert(self.fact(term, layout.clone()));

                    layout
                })
            }
            ConstantTermData::Unary {
                operation: ConstantUnaryOperation::LogicalNot,
                operand,
            } => match self.value(*operand, facts)? {
                Some(ConstantValueKind::Boolean(value)) => Some(ConstantValueKind::Boolean(!value)),
                _ => None,
            },
            // A shift by at least the operand's width has no defined result.
            ConstantTermData::Binary {
                operation: ConstantBinaryOperation::ShiftLeft | ConstantBinaryOperation::ShiftRight,
                ..
            } => None,
            ConstantTermData::Binary { operation, left, right } => {
                let left = self.value(*left, facts)?;
                let right = self.value(*right, facts)?;

                // One side can decide the result while the other stays open.
                let decisive = match operation {
                    ConstantBinaryOperation::LogicalAnd => Some(ConstantValueKind::Boolean(false)),
                    ConstantBinaryOperation::LogicalOr => Some(ConstantValueKind::Boolean(true)),
                    _ => None,
                };

                if decisive.is_some() && (left == decisive || right == decisive) {
                    return Ok(decisive);
                }

                let (Some(left), Some(right)) = (left, right) else {
                    return Ok(None);
                };

                let value =
                    crate::constant::fold_binary(binary_operator(*operation), &left, &right, Self::PORTABLE_BITS).ok();

                // Unsigned subtraction overflows below zero.
                value.filter(|value| !matches!(value, ConstantValueKind::Integer(value) if value.sign() == IntegerSign::Negative))
            }
            _ => values.constant_term_integer(term).map(ConstantValueKind::Integer),
        })
    }

    /// Returns the answer of a layout query that is the same on every target.
    fn layout(&self, callable: CallableInstanceData) -> Result<Option<u64>, CheckerQueryError<C::UpstreamError>> {
        let hook = self.request.context().implementation_hook(callable.definition().symbol())?;

        let Some(kind) = hook
            .filter(|hook| hook.is_available())
            .and_then(|hook| MemoryLayoutQueryKind::for_implementation_hook(hook.hook()))
        else {
            return Ok(None);
        };

        let [binding] = self
            .request
            .semantic_values()
            .generic_substitution_data(callable.substitution())
            .bindings()
        else {
            panic!("a layout query has one type argument: {callable:?}");
        };

        let GenericArgument::Type(ty) = binding.argument() else {
            panic!("a layout query has a type argument: {callable:?}");
        };

        Ok(crate::constant::portable_layout_answer(self.request.context(), kind, ty))
    }

    /// Returns the condition that a layout query has this answer.
    fn fact(&self, query: ConstantTermId, layout: ConstantValueKind) -> ConstantTermId {
        let values = self.request.semantic_values();
        let ty = crate::representation::representation_type(self.request, RepresentationRole::ScalarUsize);

        let layout = values
            .intern_constant_value(ConstantValueData::new(ty, layout))
            .and_then(|layout| values.intern_constant_term(ConstantTermData::Value(layout)));

        layout
            .and_then(|right| {
                values.intern_constant_term(ConstantTermData::Binary {
                    operation: ConstantBinaryOperation::Equal,
                    left: query,
                    right,
                })
            })
            .expect("a layout condition belongs to the current semantic store")
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use bray_bound_tree::BoundUnitId;
    use bray_symbols::{
        ConstantBinaryOperation, ConstantTermData, ConstantTermId, ConstantValueKind, IntegerConstant,
        TargetSizedIntegerType,
    };

    use super::Layouts;
    use crate::CheckerUnitView;
    use crate::test_support::{TestCheckerContext, callable_entry, integer_expression_unit, semantic_values};

    #[test]
    fn results_that_could_overflow_on_some_target_stay_open() {
        let (unit, _) = integer_expression_unit(BoundUnitId::new(1), 1);

        let context = TestCheckerContext::new(false);
        let entry = callable_entry(unit.key());

        let layouts = Layouts {
            request: CheckerUnitView::new(&unit, &entry, &context),
            facts: BTreeSet::new(),
        };

        let literal = |value| {
            term(ConstantTermData::IntegerLiteral {
                ty: TargetSizedIntegerType::Usize,
                value: IntegerConstant::from_u64(value),
            })
        };

        let cases = [
            (ConstantBinaryOperation::Multiply, 3, 0, 0, Some(true)),
            (ConstantBinaryOperation::Multiply, 3, 2, 5, Some(false)),
            (ConstantBinaryOperation::Add, 3, 2, 5, Some(true)),
            (ConstantBinaryOperation::Multiply, 64, 2, 128, None),
            (ConstantBinaryOperation::Subtract, 1, 2, 0, None),
            (ConstantBinaryOperation::ShiftRight, 1, 64, 0, None),
        ];

        for (operation, left, right, expected, settled) in cases {
            let condition = binary(
                ConstantBinaryOperation::Equal,
                binary(operation, literal(left), literal(right)),
                literal(expected),
            );

            assert_eq!(
                layouts.value(condition, &mut BTreeSet::new()),
                Ok(settled.map(ConstantValueKind::Boolean)),
                "{left} {operation:?} {right} == {expected}"
            );
        }
    }

    fn binary(operation: ConstantBinaryOperation, left: ConstantTermId, right: ConstantTermId) -> ConstantTermId {
        term(ConstantTermData::Binary { operation, left, right })
    }

    fn term(data: ConstantTermData) -> ConstantTermId {
        semantic_values()
            .intern_constant_term(data)
            .expect("test term belongs to the test store")
    }
}
