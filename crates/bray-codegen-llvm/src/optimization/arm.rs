//! What an arm of a branch does before both arms meet again.

use std::collections::HashMap;

use bray_codegen::CodegenFailure;
use inkwell::IntPredicate;
use inkwell::basic_block::BasicBlock;
use inkwell::builder::Builder;
use inkwell::intrinsics::Intrinsic;
use inkwell::llvm_sys::core::LLVMBuildFreeze;
use inkwell::module::Module;
use inkwell::values::{
    AsValueRef, BasicValue, BasicValueEnum, CallSiteValue, FunctionValue, InstructionOpcode, InstructionValue, IntValue,
};

use crate::translation::llvm;

/// The most instructions of an arm that are worth running where its condition does not hold.
const CHEAP_ARM: usize = 8;

/// Blocks that run one after the other under a condition, where only failed checks leave.
pub(super) struct Arm<'context> {
    pub(super) blocks: Vec<BasicBlock<'context>>,
    pub(super) additions: Vec<CheckedAddition<'context>>,
    /// The block where the other arm continues too.
    pub(super) join: BasicBlock<'context>,
}

/// An addition or subtraction whose overflow ends the block that contains it.
pub(super) struct CheckedAddition<'context> {
    pub(super) block: BasicBlock<'context>,
    /// The instruction that starts the check.
    pub(super) check: InstructionValue<'context>,
    /// The operation of LLVM that returns the result and whether it overflows.
    pub(super) intrinsic: &'static str,
    pub(super) operands: [IntValue<'context>; 2],
    /// The instructions of the arm that compute the result.
    pub(super) results: Vec<InstructionValue<'context>>,
}

/// Where an addition adds its second operand and not zero.
#[derive(Clone, Copy)]
pub(super) enum Added {
    WhereItHolds,
    WhereItFails,
}

impl<'context> Arm<'context> {
    /// Returns the arm that starts with a block, unless it does something that has to depend on the condition.
    pub(super) fn starting_at(
        start: BasicBlock<'context>,
        predecessors: &HashMap<BasicBlock<'context>, usize>,
    ) -> Option<Self> {
        let mut arm = Self {
            blocks: Vec::new(),
            additions: Vec::new(),
            join: start,
        };

        let mut work = 0;

        while predecessors.get(&arm.join) == Some(&1) {
            let block = arm.join;

            for instruction in block.get_instructions().filter(|instruction| !instruction.is_terminator()) {
                work += usize::from(instruction.get_opcode() != InstructionOpcode::ExtractValue);

                if work > CHEAP_ARM || !is_harmless(instruction) {
                    return None;
                }
            }

            arm.blocks.push(block);

            arm.join = match branch(block)? {
                Branch::Always(next) => next,
                Branch::If { condition, fails: next, .. } => {
                    arm.additions.push(CheckedAddition::new(block, condition)?);

                    next
                }
            };
        }

        for addition in &mut arm.additions {
            addition.results = arm
                .blocks
                .iter()
                .flat_map(|block| block.get_instructions())
                .filter(|instruction| addition.is_computed_by(*instruction))
                .collect();
        }

        Some(arm)
    }

    /// Whether the new result of every addition can stand in front of its check, where the old one is not used yet.
    pub(super) fn can_always_add(&self) -> bool {
        self.additions.iter().all(|addition| {
            let mut before = addition
                .block
                .get_instructions()
                .take_while(|instruction| *instruction != addition.check);

            !before.any(|instruction| addition.results.contains(&instruction))
        })
    }

    /// Returns the last block before the join, which is the block of the branch for an arm without blocks.
    pub(super) fn end(&self, branch: BasicBlock<'context>) -> BasicBlock<'context> {
        self.blocks.last().copied().unwrap_or(branch)
    }

    /// Lets the operand of a sum that is `kept` without the sum be the first one.
    pub(super) fn keep_first(&mut self, value: BasicValueEnum<'context>, kept: BasicValueEnum<'context>) {
        let sum = self
            .additions
            .iter_mut()
            .find(|addition| addition.adds() && addition.returns(value));

        if let Some(sum) = sum
            && kept == sum.operands[1]
        {
            sum.operands.swap(0, 1);
        }
    }

    /// Whether a value of the arm is `kept` where its additions add zero.
    pub(super) fn keeps(&self, value: BasicValueEnum<'context>, kept: BasicValueEnum<'context>) -> bool {
        self.additions
            .iter()
            .any(|addition| addition.returns(value) && kept == addition.operands[0])
    }
}

impl<'context> CheckedAddition<'context> {
    /// Recognizes the check of an addition from the condition under which it fails.
    fn new(block: BasicBlock<'context>, condition: IntValue<'context>) -> Option<Self> {
        let condition = condition.as_instruction_value()?;

        if condition.get_parent() != Some(block) {
            return None;
        }

        let (check, intrinsic, operands) = match condition.get_opcode() {
            InstructionOpcode::ExtractValue if condition.get_indices() == [1] => {
                let check = operand(condition, 0)?.as_instruction_value()?;
                let callee = called_function(check)?;
                let intrinsic = overflow_intrinsic(callee)?;

                (check, intrinsic, [int_operand(check, 0)?, int_operand(check, 1)?])
            }
            // LLVM checks an addition of one with a comparison with the limit that it would pass.
            InstructionOpcode::ICmp if condition.get_icmp_predicate() == Some(IntPredicate::EQ) => {
                let value = int_operand(condition, 0)?;
                let intrinsic = step_intrinsic(int_operand(condition, 1)?)?;

                (condition, intrinsic, [value, value.get_type().const_int(1, false)])
            }
            _ => return None,
        };

        (check.get_parent() == Some(block)).then_some(Self {
            block,
            check,
            intrinsic,
            operands,
            results: Vec::new(),
        })
    }

    /// Whether an instruction computes the sum or the difference that the check is about.
    fn is_computed_by(&self, instruction: InstructionValue<'context>) -> bool {
        let [value, step] = self.operands;

        let operands = || Some([int_operand(instruction, 0)?, int_operand(instruction, 1)?]);

        match instruction.get_opcode() {
            InstructionOpcode::ExtractValue => {
                instruction.get_indices() == [0]
                    && operand(instruction, 0).and_then(|value| value.as_instruction_value()) == Some(self.check)
            }
            InstructionOpcode::Add if self.adds() => {
                operands().is_some_and(|operands| operands == [value, step] || operands == [step, value])
            }
            // LLVM writes the subtraction of a constant as the addition of its negation.
            InstructionOpcode::Add => step.get_sign_extended_constant().is_some_and(|step| {
                operands().is_some_and(|[left, right]| {
                    left == value && right.get_sign_extended_constant() == step.checked_neg()
                })
            }),
            InstructionOpcode::Sub if !self.adds() => operands() == Some([value, step]),
            _ => false,
        }
    }

    fn returns(&self, value: BasicValueEnum<'context>) -> bool {
        value
            .as_instruction_value()
            .is_some_and(|instruction| self.results.contains(&instruction))
    }

    /// Runs the addition where it stands, with zero instead of its second operand where `added` says so.
    pub(super) fn run_always(
        &self,
        module: &Module<'context>,
        builder: &Builder<'context>,
        condition: IntValue<'context>,
        added: Added,
    ) -> Result<(), CodegenFailure> {
        let [value, step] = self.operands;

        let ty = value.get_type();
        let zero = ty.const_zero();

        let (held, failed) = match added {
            Added::WhereItHolds => (step, zero),
            Added::WhereItFails => (zero, step),
        };

        builder.position_before(&self.check);

        let step = llvm(builder.build_select(condition, held, failed, "added"))?;

        // The result of an operation can be undefined where the condition does not hold. Any other value plus zero fits.
        let value = build_defined_value(builder, value);

        let function = Intrinsic::find(self.intrinsic)
            .expect("LLVM supplies checked additions")
            .get_declaration(module, &[ty.into()])
            .expect("a checked addition accepts every integer type");

        let checked = llvm(builder.build_call(function, &[value.into(), step.into()], "checked"))?
            .try_as_basic_value()
            .expect_basic("a checked addition returns its result and its overflow")
            .into_struct_value();

        let result = llvm(builder.build_extract_value(checked, 0, "sum"))?;
        let overflows = llvm(builder.build_extract_value(checked, 1, "overflows"))?.into_int_value();

        let result = result
            .as_instruction_value()
            .expect("a part of a call result is an instruction");

        for previous in &self.results {
            previous.replace_all_uses_with(&result);
        }

        let replaced = self
            .block
            .get_terminator()
            .expect("the check of an addition ends its block")
            .set_operand(0, overflows);

        assert!(replaced, "a conditional branch has a condition");

        Ok(())
    }

    fn adds(&self) -> bool {
        matches!(self.intrinsic, UNSIGNED_ADD | SIGNED_ADD)
    }
}

const UNSIGNED_ADD: &str = "llvm.uadd.with.overflow";
const SIGNED_ADD: &str = "llvm.sadd.with.overflow";
const UNSIGNED_SUBTRACT: &str = "llvm.usub.with.overflow";
const SIGNED_SUBTRACT: &str = "llvm.ssub.with.overflow";

/// Returns the checked addition or subtraction that a function of LLVM stands for.
fn overflow_intrinsic(function: FunctionValue<'_>) -> Option<&'static str> {
    let name = function.get_name().to_str().ok()?;

    [UNSIGNED_ADD, SIGNED_ADD, UNSIGNED_SUBTRACT, SIGNED_SUBTRACT]
        .into_iter()
        .find(|intrinsic| name.starts_with(intrinsic))
}

/// Returns the operation that overflows with a step of one exactly at a limit of the integer type.
fn step_intrinsic(limit: IntValue<'_>) -> Option<&'static str> {
    let width = limit.get_type().get_bit_width();
    let limit = limit.get_sign_extended_constant()?;
    let minimum = i64::MIN >> (64 - width);

    match limit {
        -1 => Some(UNSIGNED_ADD),
        0 => Some(UNSIGNED_SUBTRACT),
        limit if limit == minimum => Some(SIGNED_SUBTRACT),
        limit if limit == !minimum => Some(SIGNED_ADD),
        _ => None,
    }
}

/// Whether an instruction only computes a value and is as cheap as an addition.
fn is_harmless(instruction: InstructionValue<'_>) -> bool {
    match instruction.get_opcode() {
        InstructionOpcode::Add
        | InstructionOpcode::Sub
        | InstructionOpcode::And
        | InstructionOpcode::Or
        | InstructionOpcode::Xor
        | InstructionOpcode::Shl
        | InstructionOpcode::LShr
        | InstructionOpcode::AShr
        | InstructionOpcode::ZExt
        | InstructionOpcode::SExt
        | InstructionOpcode::Trunc
        | InstructionOpcode::ICmp
        | InstructionOpcode::Select
        | InstructionOpcode::ExtractValue => true,
        InstructionOpcode::Call => called_function(instruction).and_then(overflow_intrinsic).is_some(),
        _ => false,
    }
}

/// How a block ends that leads to one or two others.
pub(super) enum Branch<'context> {
    Always(BasicBlock<'context>),
    If {
        condition: IntValue<'context>,
        holds: BasicBlock<'context>,
        fails: BasicBlock<'context>,
    },
}

pub(super) fn branch(block: BasicBlock<'_>) -> Option<Branch<'_>> {
    let terminator = block.get_terminator()?;
    let successor = |index| terminator.get_operand(index)?.block();

    match terminator.get_opcode() {
        InstructionOpcode::UncondBr => Some(Branch::Always(successor(0)?)),
        InstructionOpcode::CondBr => Some(Branch::If {
            condition: int_operand(terminator, 0)?,
            holds: successor(1)?,
            fails: successor(2)?,
        }),
        _ => None,
    }
}

fn called_function(instruction: InstructionValue<'_>) -> Option<FunctionValue<'_>> {
    if instruction.get_opcode() != InstructionOpcode::Call {
        return None;
    }

    CallSiteValue::try_from(instruction).ok()?.get_called_fn_value()
}

fn operand(instruction: InstructionValue<'_>, index: u32) -> Option<BasicValueEnum<'_>> {
    instruction.get_operand(index)?.value()
}

fn int_operand(instruction: InstructionValue<'_>, index: u32) -> Option<IntValue<'_>> {
    match operand(instruction, index)? {
        BasicValueEnum::IntValue(value) => Some(value),
        _ => None,
    }
}

/// Returns the same integer, or any fixed one if the integer is undefined.
#[expect(unsafe_code, reason = "Inkwell 0.11.0 does not offer the freeze instruction")]
fn build_defined_value<'context>(builder: &Builder<'context>, value: IntValue<'context>) -> IntValue<'context> {
    let block = builder.get_insert_block().expect("a positioned builder has a block");

    assert_eq!(
        block.get_context(),
        value.get_type().get_context(),
        "a function and its values share a context"
    );

    // SAFETY: The builder has a position, and its function belongs to the context of the value. LLVM accepts every
    // integer and returns a value of the same type.
    unsafe { IntValue::new(LLVMBuildFreeze(builder.as_mut_ptr(), value.as_value_ref(), c"kept".as_ptr())) }
}
