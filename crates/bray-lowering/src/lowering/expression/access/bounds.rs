use bray_bound_tree::BoundExpressionId;
use bray_compiler_known::RepresentationRole;
use bray_ir::{MirBinaryOperator, MirBlockId, MirOperand, MirOperationKind, MirPlace, MirProjectionKind};
use bray_symbols::{ConstantValueKind, TypeData, TypeId};

use crate::lowering::LoweringError;
use crate::lowering::lowerer::Lowerer;
use crate::operand::integer_constant;

impl Lowerer<'_> {
    /// Checks that what an index or a range selects lies in its array or slice, and returns the block where it does.
    /// Otherwise the access panics. A check that constants already decide is left out.
    ///
    /// The checks compare numbers directly instead of calling a condition, because element accesses are frequent and
    /// code without optimization would pay for each call.
    pub(super) fn lower_bounds_checks(
        &mut self,
        expression: BoundExpressionId,
        mut block: MirBlockId,
        sequence: &MirPlace,
        selected: &MirProjectionKind,
    ) -> Result<MirBlockId, LoweringError> {
        let Some(reports) = self.input.bounds_reports() else {
            return Ok(block);
        };

        let ordinal;
        let integer = self.representation_type(RepresentationRole::ScalarUsize)?;
        let boolean = self.representation_type(RepresentationRole::ScalarBool)?;

        // Each check compares a number with the limit after it, or with the length.
        let checks = match selected {
            MirProjectionKind::Index(index) => {
                vec![(index, MirBinaryOperator::LessThan, None, reports.index)]
            }
            MirProjectionKind::ElementFromStart(position) => {
                ordinal = integer_constant(self.input.semantic_values(), integer, u64::from(*position))?;

                vec![(&ordinal, MirBinaryOperator::LessThan, None, reports.index)]
            }
            MirProjectionKind::Slice { start, end } => [
                start.as_ref().map(|start| (start, end.as_ref(), reports.start)),
                end.as_ref().map(|end| (end, None, reports.end)),
            ]
            .into_iter()
            .flatten()
            .map(|(limit, next, report)| (limit, MirBinaryOperator::LessThanOrEqual, next, report))
            .collect(),
            _ => return Ok(block),
        };

        let source = self.expression_source(expression);

        for (left, operator, right, report) in checks {
            let left = Self::retained_operand(left);

            // A value belongs to one block, so each check reads the length itself.
            let right = match right {
                Some(right) => Self::retained_operand(right),
                None => self.sequence_length(expression, block, sequence, integer)?,
            };

            if self.constants_satisfy(&left, operator, &right) {
                continue;
            }

            let condition = self.push_typed_value_operation(
                expression,
                block,
                Self::retained_source(&source),
                MirOperationKind::Binary { operator, left, right },
                boolean,
            )?;

            let (success, failure) = self.branch_on_assertion(block, &source, condition)?;

            let message = self.assertion_message(Some(report))?;

            self.finish_assertion_report(expression, failure, &source, message)?;
            block = success;
        }

        Ok(block)
    }

    /// Returns how many elements an array or a slice has.
    pub(in crate::lowering) fn sequence_length(
        &mut self,
        expression: BoundExpressionId,
        block: MirBlockId,
        sequence: &MirPlace,
        integer: TypeId,
    ) -> Result<MirOperand, LoweringError> {
        match self.input.semantic_values().type_data(sequence.ty()) {
            TypeData::Array { length, .. } => Ok(MirOperand::ConstantTerm { term: *length, ty: integer }),
            TypeData::Slice(_) => {
                let source = self.expression_source(expression);
                let length = MirOperationKind::SliceLength(Self::retained_place(sequence));

                self.push_typed_value_operation(expression, block, source, length, integer)
            }
            other => panic!("only an array or a slice has elements to select, not {other:?}"),
        }
    }

    /// Whether two operands are constants that are in the given order.
    fn constants_satisfy(&self, left: &MirOperand, operator: MirBinaryOperator, right: &MirOperand) -> bool {
        let (Some(left), Some(right)) = (self.known_size(left), self.known_size(right)) else {
            return false;
        };

        match operator {
            MirBinaryOperator::LessThan => left < right,
            MirBinaryOperator::LessThanOrEqual => left <= right,
            other => panic!("a selected part is compared with its limit, not by {other:?}"),
        }
    }

    fn known_size(&self, operand: &MirOperand) -> Option<u64> {
        let values = self.input.semantic_values();

        match operand {
            MirOperand::Constant { value, .. } => match values.constant_value_data(*value).kind() {
                ConstantValueKind::Integer(integer) => integer.to_u64(),
                _ => None,
            },
            MirOperand::ConstantTerm { term, .. } => values.constant_term_integer(*term)?.to_u64(),
            _ => None,
        }
    }
}
