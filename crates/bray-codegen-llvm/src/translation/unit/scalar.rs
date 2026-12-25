use super::core::UnitTranslator;
use super::packed::PlacePointer;
use super::support::{float_predicate, int_value, integer_predicate, llvm, nonzero_integer, pointer_value};
use bray_codegen::{CodegenFailure, CodegenTypeKind};
use bray_ir::{MirBinaryOperator, MirOperand, MirUnaryOperator};
use inkwell::values::{BasicValueEnum, IntValue};

impl<'context, 'module, 'request, 'types> UnitTranslator<'context, 'module, 'request, 'types> {
    pub(super) fn nullable_present(
        &mut self,
        subject: BasicValueEnum<'context>,
        subject_type: bray_symbols::TypeId,
    ) -> Result<IntValue<'context>, CodegenFailure> {
        let mapping = self
            .type_mapping(subject_type)
            .expect("checked MIR translation requires an established mapping or value");

        match (mapping.kind(), subject) {
            (CodegenTypeKind::Pointer { .. }, BasicValueEnum::PointerValue(pointer)) => {
                llvm(self.builder.build_is_not_null(pointer, "nullable.present"))
            }
            (CodegenTypeKind::Aggregate(fields), subject) if fields.len() > 1 => {
                let tag = self.aggregate_field_value(subject, subject_type, 0)?;

                let tag = int_value(tag).expect("checked MIR translation requires an established mapping or value");

                nonzero_integer(&self.builder, tag, "nullable.present")
            }
            unexpected => panic!("checked MIR translation violated an established compiler contract: {unexpected:?}"),
        }
    }

    pub(super) fn nullable_present_at(
        &mut self,
        subject: PlacePointer<'context>,
        subject_type: bray_symbols::TypeId,
    ) -> Result<IntValue<'context>, CodegenFailure> {
        let mapping = self
            .type_mapping(subject_type)
            .expect("checked MIR translation requires an established mapping or value");

        match mapping.kind() {
            CodegenTypeKind::Pointer { .. } => {
                let ty = self.types.map(subject_type)?;
                let value = self.load(subject, ty, "nullable.state")?;

                let pointer =
                    pointer_value(value).expect("checked MIR translation requires an established mapping or value");

                llvm(self.builder.build_is_not_null(pointer, "nullable.present"))
            }
            CodegenTypeKind::Aggregate(fields) if fields.len() > 1 => {
                let state = fields
                    .first()
                    .expect("checked MIR translation requires an established mapping or value");

                let state_pointer = llvm(self.builder.build_struct_gep(
                    self.types.map(subject_type)?,
                    subject.pointer,
                    self.aggregate_element(fields, 0)?,
                    "nullable.state.address",
                ))?;

                let ty = self.types.map(state.ty())?;
                let state = self.load(subject.part(state_pointer), ty, "nullable.state")?;

                let state = int_value(state).expect("checked MIR translation requires an established mapping or value");

                nonzero_integer(&self.builder, state, "nullable.present")
            }
            unexpected => panic!("checked MIR translation violated an established compiler contract: {unexpected:?}"),
        }
    }

    fn intrinsic_operand(
        &mut self,
        ty: bray_symbols::TypeId,
        value: BasicValueEnum<'context>,
    ) -> Result<(bray_symbols::TypeId, BasicValueEnum<'context>), CodegenFailure> {
        let mapping = self
            .type_mapping(ty)
            .expect("checked MIR translation requires an established mapping or value");

        let CodegenTypeKind::Pointer { target, .. } = mapping.kind() else {
            return Ok((ty, value));
        };

        let target = *target;

        let pointer = pointer_value(value).expect("checked MIR translation requires an established mapping or value");

        let value = self.place_value(pointer, target, "intrinsic.operand")?;

        Ok((target, value))
    }

    pub(super) fn translate_unary(
        &mut self,
        operator: MirUnaryOperator,
        operand: &MirOperand,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let operand_type = self.operand_type(operand);
        let value = self.operand(operand)?;

        let (operand_type, value) = self.intrinsic_operand(operand_type, value)?;

        self.translate_unary_value(operator, value, operand_type)
    }

    fn translate_unary_value(
        &mut self,
        operator: MirUnaryOperator,
        value: BasicValueEnum<'context>,
        operand_type: bray_symbols::TypeId,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        if self.is_complex_operand(operand_type) {
            assert_eq!(
                operator,
                MirUnaryOperator::Negate,
                "checked complex unary operation is negation"
            );

            return self.complex_negate(value, operand_type);
        }

        match (operator, value) {
            (MirUnaryOperator::Negate, BasicValueEnum::IntValue(value)) => {
                llvm(self.builder.build_int_neg(value, "negate")).map(Into::into)
            }
            (MirUnaryOperator::Negate, BasicValueEnum::FloatValue(value)) => {
                llvm(self.builder.build_float_neg(value, "negate")).map(Into::into)
            }
            (MirUnaryOperator::Not | MirUnaryOperator::BitwiseNot, BasicValueEnum::IntValue(value)) => {
                llvm(self.builder.build_not(value, "not")).map(Into::into)
            }
            unexpected => panic!("checked MIR translation violated an established compiler contract: {unexpected:?}"),
        }
    }

    pub(super) fn translate_binary(
        &mut self,
        operator: MirBinaryOperator,
        left: &MirOperand,
        right: &MirOperand,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let operand_type = self.operand_type(left);
        let right_type = self.operand_type(right);
        let left = self.operand(left)?;
        let right = self.operand(right)?;

        let (operand_type, left) = self.intrinsic_operand(operand_type, left)?;

        let (_, right) = self.intrinsic_operand(right_type, right)?;

        self.translate_binary_values(operator, left, right, operand_type)
    }

    fn translate_binary_values(
        &mut self,
        operator: MirBinaryOperator,
        left: BasicValueEnum<'context>,
        right: BasicValueEnum<'context>,
        operand_type: bray_symbols::TypeId,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        if self.is_complex_operand(operand_type) {
            return self.complex_binary(operator, left, right, operand_type);
        }

        match (left, right) {
            (BasicValueEnum::IntValue(left), BasicValueEnum::IntValue(right)) => {
                self.integer_binary(operator, left, right, self.signed_integer(operand_type))
            }
            (BasicValueEnum::FloatValue(left), BasicValueEnum::FloatValue(right)) => {
                self.float_binary(operator, left, right)
            }
            unexpected => panic!("checked MIR translation violated an established compiler contract: {unexpected:?}"),
        }
    }

    pub(super) fn integer_binary(
        &self,
        operator: MirBinaryOperator,
        left: inkwell::values::IntValue<'context>,
        right: inkwell::values::IntValue<'context>,
        signed: bool,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        use MirBinaryOperator as Operator;

        let value = match operator {
            Operator::Add => llvm(self.builder.build_int_add(left, right, "add"))?.into(),
            Operator::Subtract => llvm(self.builder.build_int_sub(left, right, "subtract"))?.into(),
            Operator::Multiply => llvm(self.builder.build_int_mul(left, right, "multiply"))?.into(),
            Operator::Exponentiate => self.integer_power(left, right)?.into(),
            Operator::RealExponentiate
            | Operator::ComplexMultiply
            | Operator::ComplexDivide
            | Operator::ComplexExponentiate => {
                panic!("numeric helper operator has its selected real or complex operands")
            }
            Operator::Divide => {
                if signed {
                    llvm(self.builder.build_int_signed_div(left, right, "divide"))?.into()
                } else {
                    llvm(self.builder.build_int_unsigned_div(left, right, "divide"))?.into()
                }
            }
            Operator::Remainder => {
                if signed {
                    llvm(self.builder.build_int_signed_rem(left, right, "remainder"))?.into()
                } else {
                    llvm(self.builder.build_int_unsigned_rem(left, right, "remainder"))?.into()
                }
            }
            Operator::BitwiseAnd => llvm(self.builder.build_and(left, right, "and"))?.into(),
            Operator::BitwiseOr => llvm(self.builder.build_or(left, right, "or"))?.into(),
            Operator::BitwiseXor => llvm(self.builder.build_xor(left, right, "xor"))?.into(),
            Operator::ShiftLeft => llvm(self.builder.build_left_shift(left, right, "shift.left"))?.into(),
            Operator::ShiftRight => llvm(self.builder.build_right_shift(left, right, signed, "shift.right"))?.into(),
            Operator::Equal
            | Operator::NotEqual
            | Operator::LessThan
            | Operator::LessThanOrEqual
            | Operator::GreaterThan
            | Operator::GreaterThanOrEqual => {
                llvm(
                    self.builder
                        .build_int_compare(integer_predicate(operator, signed), left, right, "compare"),
                )?
                .into()
            }
            Operator::AddOverflows => self.integer_overflow("add", left, right, signed)?.into(),
            Operator::SubtractOverflows => self.integer_overflow("sub", left, right, signed)?.into(),
            Operator::MultiplyOverflows => self.integer_overflow("mul", left, right, signed)?.into(),
        };

        Ok(value)
    }

    /// Tells whether the exact result of `operation` is outside the operand type.
    ///
    /// The test carries no hint that it is unlikely, because the optimization after linking doesn't remove
    /// `llvm.expect` and can't simplify a test behind it.
    fn integer_overflow(
        &self,
        operation: &str,
        left: IntValue<'context>,
        right: IntValue<'context>,
        signed: bool,
    ) -> Result<IntValue<'context>, CodegenFailure> {
        let sign = if signed {
            's'
        } else {
            'u'
        };

        let name = format!("llvm.{sign}{operation}.with.overflow");

        let function = inkwell::intrinsics::Intrinsic::find(&name)
            .unwrap_or_else(|| panic!("LLVM supplies {name}"))
            .get_declaration(self.module, &[left.get_type().into()])
            .unwrap_or_else(|| panic!("{name} is overloaded on one type"));

        let result = llvm(self.builder.build_call(function, &[left.into(), right.into()], "checked"))?
            .try_as_basic_value()
            .unwrap_basic()
            .into_struct_value();

        llvm(self.builder.build_extract_value(result, 1, "overflows")).map(BasicValueEnum::into_int_value)
    }

    fn integer_power(
        &self,
        base: IntValue<'context>,
        exponent: IntValue<'context>,
    ) -> Result<IntValue<'context>, CodegenFailure> {
        let count_type = exponent.get_type();

        if count_type.get_bit_width() == 1 {
            return llvm(self.builder.build_select(
                exponent,
                base,
                base.get_type().const_int(1, false),
                "power.selected",
            ))
            .map(BasicValueEnum::into_int_value);
        }

        let entry = self.builder.get_insert_block().expect("integer power has an emitting block");

        let context = self.module.get_context();
        let header = context.append_basic_block(self.function, "power.header");
        let body = context.append_basic_block(self.function, "power.body");
        let multiply = context.append_basic_block(self.function, "power.multiply");
        let advanced = context.append_basic_block(self.function, "power.advanced");
        let square = context.append_basic_block(self.function, "power.square");
        let done = context.append_basic_block(self.function, "power.done");
        let value_type = base.get_type();

        llvm(self.builder.build_unconditional_branch(header))?;
        self.builder.position_at_end(header);

        let remaining = llvm(self.builder.build_phi(count_type, "power.remaining"))?;
        let result = llvm(self.builder.build_phi(value_type, "power.result"))?;
        let factor = llvm(self.builder.build_phi(value_type, "power.factor"))?;

        remaining.add_incoming(&[(&exponent, entry)]);
        result.add_incoming(&[(&value_type.const_int(1, false), entry)]);
        factor.add_incoming(&[(&base, entry)]);

        let count = remaining.as_basic_value().into_int_value();
        let accumulated = result.as_basic_value().into_int_value();
        let current_factor = factor.as_basic_value().into_int_value();

        let active = llvm(self.builder.build_int_compare(
            inkwell::IntPredicate::NE,
            count,
            count_type.const_zero(),
            "power.active",
        ))?;

        llvm(self.builder.build_conditional_branch(active, body, done))?;

        self.builder.position_at_end(body);

        let low_bit = llvm(self.builder.build_and(count, count_type.const_int(1, false), "power.low"))?;

        let odd = llvm(self.builder.build_int_compare(
            inkwell::IntPredicate::NE,
            low_bit,
            count_type.const_zero(),
            "power.odd",
        ))?;

        llvm(self.builder.build_conditional_branch(odd, multiply, advanced))?;

        self.builder.position_at_end(multiply);

        let product = llvm(self.builder.build_int_mul(accumulated, current_factor, "power.product"))?;

        llvm(self.builder.build_unconditional_branch(advanced))?;

        self.builder.position_at_end(advanced);

        let selected = llvm(self.builder.build_phi(value_type, "power.selected"))?;

        selected.add_incoming(&[(&accumulated, body), (&product, multiply)]);

        let selected_value = selected.as_basic_value().into_int_value();

        let next_count =
            llvm(
                self.builder
                    .build_right_shift(count, count_type.const_int(1, false), false, "power.next_count"),
            )?;

        let active = llvm(self.builder.build_int_compare(
            inkwell::IntPredicate::NE,
            next_count,
            count_type.const_zero(),
            "power.more",
        ))?;

        llvm(self.builder.build_conditional_branch(active, square, done))?;

        self.builder.position_at_end(square);

        let next_factor = llvm(self.builder.build_int_mul(current_factor, current_factor, "power.next_factor"))?;

        llvm(self.builder.build_unconditional_branch(header))?;
        remaining.add_incoming(&[(&next_count, square)]);
        result.add_incoming(&[(&selected_value, square)]);
        factor.add_incoming(&[(&next_factor, square)]);

        self.builder.position_at_end(done);

        let completed = llvm(self.builder.build_phi(value_type, "power.completed"))?;

        completed.add_incoming(&[(&accumulated, header), (&selected_value, advanced)]);

        Ok(completed.as_basic_value().into_int_value())
    }

    pub(super) fn float_binary(
        &mut self,
        operator: MirBinaryOperator,
        left: inkwell::values::FloatValue<'context>,
        right: inkwell::values::FloatValue<'context>,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        use MirBinaryOperator as Operator;

        let value = match operator {
            Operator::Add => llvm(self.builder.build_float_add(left, right, "add"))?.into(),
            Operator::Subtract => llvm(self.builder.build_float_sub(left, right, "subtract"))?.into(),
            Operator::Multiply => llvm(self.builder.build_float_mul(left, right, "multiply"))?.into(),
            Operator::Divide => llvm(self.builder.build_float_div(left, right, "divide"))?.into(),
            Operator::Remainder => llvm(self.builder.build_float_rem(left, right, "remainder"))?.into(),
            Operator::RealExponentiate => {
                let [result] =
                    self.numeric_arithmetic(bray_runtime_interface::RuntimeAbiRole::RealPower, [left], [right])?;

                result.into()
            }
            Operator::Equal
            | Operator::NotEqual
            | Operator::LessThan
            | Operator::LessThanOrEqual
            | Operator::GreaterThan
            | Operator::GreaterThanOrEqual => {
                llvm(
                    self.builder
                        .build_float_compare(float_predicate(operator), left, right, "compare"),
                )?
                .into()
            }
            Operator::ComplexMultiply
            | Operator::ComplexDivide
            | Operator::ComplexExponentiate
            | Operator::Exponentiate
            | Operator::BitwiseAnd
            | Operator::BitwiseOr
            | Operator::BitwiseXor
            | Operator::ShiftLeft
            | Operator::ShiftRight
            | Operator::AddOverflows
            | Operator::SubtractOverflows
            | Operator::MultiplyOverflows => {
                panic!("checked MIR translation violated an established compiler contract")
            }
        };

        Ok(value)
    }
}
