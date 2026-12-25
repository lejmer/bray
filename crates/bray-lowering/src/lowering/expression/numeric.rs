use bray_bound_tree::{BoundExpressionId, SelectedArgument, SelectedCall};
use bray_compiler_known::ImplementationHook;
use bray_ir::{MirBlockId, MirImmediateValue, MirNumericConversionKind, MirOperand, MirOperationKind, MirSourceAnchor};
use bray_symbols::{CallableInstanceData, NumericTruncation};

use super::super::LoweringError;
use super::super::block::LoweredExpression;
use super::super::lowerer::Lowerer;
use super::core::operation_contract;

impl Lowerer<'_> {
    pub(super) fn lower_numeric_call(
        &mut self,
        id: BoundExpressionId,
        mut current: MirBlockId,
        source: MirSourceAnchor,
        selection: &SelectedCall,
    ) -> Result<Option<LoweredExpression>, LoweringError> {
        // Callable values invoke their demanded compiler-provided body through the ordinary call path.
        let (Some(hook), Some(contract)) = (selection.implementation_hook(), operation_contract(selection)) else {
            return Ok(None);
        };

        if hook == ImplementationHook::NumericTruncationSupported {
            return Ok(self.lower_truncation_query(id, current, source, contract.callable()));
        }

        if hook != ImplementationHook::NumericTruncate {
            return Ok(None);
        }

        let [argument @ SelectedArgument::Explicit { .. }] = selection.arguments() else {
            panic!("a checked truncation has one explicit scalar input");
        };

        let lowered = self.lower_selected_argument_input(id, argument, current, &source)?;

        let Some(block) = lowered.block else {
            return Ok(Some(lowered));
        };

        current = block;

        let operand = lowered.value.expect("checked numeric input retains its staged scalar value");

        current = self.lower_primitive_requirements(id, current, &source, selection, std::slice::from_ref(&operand))?;

        let value = self.push_typed_value_operation(
            id,
            current,
            Self::retained_source(&source),
            MirOperationKind::NumericConversion {
                kind: MirNumericConversionKind::Truncate,
                operand,
                contract: Some(contract),
            },
            self.expression_type(id),
        )?;

        Ok(Some(LoweredExpression::continuing(current, Some(value), source)))
    }

    /// Answers whether one type truncates to another, when the call names both.
    fn lower_truncation_query(
        &self,
        id: BoundExpressionId,
        current: MirBlockId,
        source: MirSourceAnchor,
        callable: CallableInstanceData,
    ) -> Option<LoweredExpression> {
        let values = self.input.semantic_values();

        if !values.substitution_is_concrete(callable.substitution()) {
            return None;
        }

        let truncation = NumericTruncation::for_instance(
            values,
            self.input.available_compiler_known_symbols(),
            callable,
            self.input.target().machine().pointer_width_bits().get(),
        );

        let value = MirOperand::Immediate {
            value: MirImmediateValue::Boolean(truncation.is_some()),
            ty: self.expression_type(id),
        };

        Some(LoweredExpression::continuing(current, Some(value), source))
    }
}
