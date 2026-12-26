//! Lets additions under a condition run without a jump.

use std::collections::HashMap;

use bray_codegen::CodegenFailure;
use inkwell::basic_block::BasicBlock;
use inkwell::builder::{Builder, BuilderError};
use inkwell::module::Module;
use inkwell::values::{BasicValueEnum, FunctionValue, InstructionValue, IntValue, PhiValue};

use super::arm::{Added, Arm, Branch, branch};
use crate::translation::llvm;

/// The most values that only depend on a condition and are worth selecting instead of jumping.
const CHEAP_SELECTIONS: usize = 2;

/// Runs additions under a condition in any case, and adds zero where the condition does not hold.
///
/// An addition can overflow, so LLVM does not move it in front of the condition, although a wrong guess of the processor
/// costs more than the addition. Adding zero never overflows, so the program still fails in exactly the same cases.
pub(super) fn add_without_jumps(module: &Module<'_>) -> Result<(), CodegenFailure> {
    for function in module.get_functions() {
        let predecessors = predecessors(function);

        for block in function.get_basic_blocks() {
            if let Some(choice) = Choice::made_by(block, &predecessors) {
                choice.unify(module)?;
            }
        }
    }

    Ok(())
}

/// Counts how many branches lead to each block.
fn predecessors(function: FunctionValue<'_>) -> HashMap<BasicBlock<'_>, usize> {
    let mut predecessors = HashMap::new();

    for terminator in function.get_basic_block_iter().filter_map(BasicBlock::get_terminator) {
        for successor in terminator.get_operands().filter_map(|operand| operand?.block()) {
            *predecessors.entry(successor).or_default() += 1;
        }
    }

    predecessors
}

/// A branch whose arms only add before they meet again.
struct Choice<'context> {
    block: BasicBlock<'context>,
    condition: IntValue<'context>,
    holds: Arm<'context>,
    fails: Arm<'context>,
    values: Vec<(PhiValue<'context>, Merged)>,
}

/// Which value continues after both arms ran.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Merged {
    Holds,
    Fails,
    Selected,
}

impl<'context> Choice<'context> {
    /// Returns the choice at the end of a block, if running both of its arms is likely faster.
    fn made_by(block: BasicBlock<'context>, predecessors: &HashMap<BasicBlock<'context>, usize>) -> Option<Self> {
        let Branch::If { condition, holds, fails } = branch(block)? else {
            return None;
        };

        // The program itself says which way such a branch goes, so the processor will guess that too.
        if block
            .get_terminator()?
            .get_metadata(block.get_context().get_kind_id("prof"))
            .is_some()
        {
            return None;
        }

        let mut holds = Arm::starting_at(holds, predecessors)?;
        let mut fails = Arm::starting_at(fails, predecessors)?;

        if holds.join != fails.join || (holds.additions.is_empty() && fails.additions.is_empty()) {
            return None;
        }

        let merged = holds
            .join
            .get_instructions()
            .map_while(|instruction| PhiValue::try_from(instruction).ok())
            .map(|phi| {
                let [held, failed] = [&holds, &fails].map(|arm| incoming(phi, arm.end(block)));

                (phi, held, failed)
            })
            .collect::<Vec<_>>();

        for (_, held, failed) in &merged {
            holds.keep_first(*held, *failed);
            fails.keep_first(*failed, *held);
        }

        let values = merged
            .into_iter()
            .map(|(phi, held, failed)| {
                if held == failed || holds.keeps(held, failed) {
                    (phi, Merged::Holds)
                } else if fails.keeps(failed, held) {
                    (phi, Merged::Fails)
                } else {
                    (phi, Merged::Selected)
                }
            })
            .collect::<Vec<_>>();

        let selections = values.iter().filter(|(_, merged)| *merged == Merged::Selected).count();

        (selections <= CHEAP_SELECTIONS && holds.can_always_add() && fails.can_always_add()).then_some(Self {
            block,
            condition,
            holds,
            fails,
            values,
        })
    }

    /// Leads the branch through both arms.
    fn unify(self, module: &Module<'context>) -> Result<(), CodegenFailure> {
        let builder = module.get_context().create_builder();
        let ends = [&self.holds, &self.fails].map(|arm| arm.end(self.block));

        for (arm, added) in [
            (&self.holds, Added::WhereItHolds),
            (&self.fails, Added::WhereItFails),
        ] {
            // A later addition can use an earlier sum, and gets the new one when that takes the place of the old one.
            for addition in arm.additions.iter().rev() {
                addition.run_always(module, &builder, self.condition, added)?;
            }
        }

        let starts = [&self.holds, &self.fails].map(|arm| arm.blocks.first().copied());

        if let [Some(_), Some(start)] = starts {
            continue_with(&builder, self.holds.end(self.block), start)?;
        }

        let start = starts.into_iter().flatten().next().expect("one of the arms adds");
        let end = self.fails.end(self.holds.end(self.block));

        replace_terminator(&builder, self.block, |builder| builder.build_unconditional_branch(start))?;

        for (phi, merged) in &self.values {
            self.merge(&builder, *phi, *merged, ends, end)?;
        }

        Ok(())
    }

    /// Gives a value of the join its new source, which is the `end` of the last arm.
    fn merge(
        &self,
        builder: &Builder<'context>,
        phi: PhiValue<'context>,
        merged: Merged,
        ends: [BasicBlock<'context>; 2],
        end: BasicBlock<'context>,
    ) -> Result<(), CodegenFailure> {
        let [held, failed] = ends.map(|end| incoming(phi, end));

        let value = match merged {
            Merged::Holds => held,
            Merged::Fails => failed,
            Merged::Selected => {
                builder.position_before(&end.get_terminator().expect("an arm leads to the join"));

                llvm(builder.build_select(self.condition, held, failed, "selected"))?
            }
        };

        builder.position_before(&phi.as_instruction());

        let joined = llvm(builder.build_phi(phi.as_basic_value().get_type(), "joined"))?;

        for (value, block) in phi.get_incomings().filter(|(_, block)| !ends.contains(block)) {
            joined.add_incoming(&[(&value, block)]);
        }

        joined.add_incoming(&[(&value, end)]);
        phi.replace_all_uses_with(&joined);
        phi.as_instruction().erase_from_basic_block();

        Ok(())
    }
}

/// Lets the end of an arm lead to another block than the join.
fn continue_with<'context>(
    builder: &Builder<'context>,
    end: BasicBlock<'context>,
    next: BasicBlock<'context>,
) -> Result<(), CodegenFailure> {
    replace_terminator(builder, end, |builder| match branch(end).expect("an arm ends with a branch") {
        Branch::Always(_) => builder.build_unconditional_branch(next),
        Branch::If { condition, holds: failure, .. } => builder.build_conditional_branch(condition, failure, next),
    })
}

/// Puts another branch at the end of a block, and keeps what the old one says about its likely direction.
fn replace_terminator<'context>(
    builder: &Builder<'context>,
    block: BasicBlock<'context>,
    build: impl FnOnce(&Builder<'context>) -> Result<InstructionValue<'context>, BuilderError>,
) -> Result<(), CodegenFailure> {
    let previous = block.get_terminator().expect("a finished block has a terminator");
    let likely = block.get_context().get_kind_id("prof");

    builder.position_before(&previous);

    let branch = llvm(build(builder))?;

    if let Some(weights) = previous.get_metadata(likely) {
        branch
            .set_metadata(weights, likely)
            .expect("branch weights are a metadata node");
    }

    previous.erase_from_basic_block();

    Ok(())
}

fn incoming<'context>(phi: PhiValue<'context>, block: BasicBlock<'context>) -> BasicValueEnum<'context> {
    phi.get_incomings()
        .find_map(|(value, source)| (source == block).then_some(value))
        .expect("a value of a join has a source for each block that leads there")
}

#[cfg(test)]
mod tests {
    use bray_codegen::CodegenTarget;
    use bray_target::NativeTarget;
    use inkwell::context::Context;
    use inkwell::memory_buffer::MemoryBuffer;
    use inkwell::values::AnyValue;

    use super::add_without_jumps;
    use crate::machine::LlvmTargetMachine;

    /// Checked additions of LLVM and the failure of an overflow.
    const DECLARATIONS: &str = "
        declare { i64, i1 } @llvm.uadd.with.overflow.i64(i64, i64)
        declare void @fail() noreturn
    ";

    #[test]
    fn a_checked_sum_under_a_condition_adds_zero_where_it_does_not_hold() {
        assert_eq!(
            rewritten(
                "define i64 @total(i64 %total, i64 %value, i1 %counts) {
                    br i1 %counts, label %adds, label %joins
                adds:
                    %checked = call { i64, i1 } @llvm.uadd.with.overflow.i64(i64 %value, i64 %total)
                    %overflows = extractvalue { i64, i1 } %checked, 1
                    br i1 %overflows, label %fails, label %continues
                continues:
                    %sum = extractvalue { i64, i1 } %checked, 0
                    br label %joins
                joins:
                    %next = phi i64 [ %total, %0 ], [ %sum, %continues ]
                    ret i64 %next
                fails:
                    call void @fail()
                    unreachable
                }"
            ),
            [
                "br label %adds",
                "%added = select i1 %counts, i64 %value, i64 0",
                "%kept = freeze i64 %total",
                "%checked1 = call { i64, i1 } @llvm.uadd.with.overflow.i64(i64 %kept, i64 %added)",
                "%sum2 = extractvalue { i64, i1 } %checked1, 0",
                "%overflows3 = extractvalue { i64, i1 } %checked1, 1",
                "br i1 %overflows3, label %fails, label %continues",
                "br label %joins",
                "%joined = phi i64 [ %sum2, %continues ]",
                "ret i64 %joined",
                "call void @fail()",
                "unreachable",
            ]
        );
    }

    #[test]
    fn both_arms_run_one_after_the_other_when_both_only_count() {
        assert_eq!(
            rewritten(
                "define i64 @merge(i64 %first, i32 %second, i1 %smaller) {
                    br i1 %smaller, label %advances, label %retreats
                advances:
                    %full = icmp eq i64 %first, -1
                    %next = add nuw i64 %first, 1
                    br i1 %full, label %fails, label %joins
                retreats:
                    %empty = icmp eq i32 %second, -2147483648
                    %previous = add nsw i32 %second, -1
                    br i1 %empty, label %fails, label %joins
                joins:
                    %left = phi i64 [ %next, %advances ], [ %first, %retreats ]
                    %right = phi i32 [ %second, %advances ], [ %previous, %retreats ]
                    %wide = sext i32 %right to i64
                    %both = xor i64 %left, %wide
                    ret i64 %both
                fails:
                    call void @fail()
                    unreachable
                }"
            ),
            [
                "br label %advances",
                "%added = select i1 %smaller, i64 1, i64 0",
                "%kept = freeze i64 %first",
                "%checked = call { i64, i1 } @llvm.uadd.with.overflow.i64(i64 %kept, i64 %added)",
                "%sum = extractvalue { i64, i1 } %checked, 0",
                "%overflows = extractvalue { i64, i1 } %checked, 1",
                "br i1 %overflows, label %fails, label %retreats",
                "%added1 = select i1 %smaller, i32 0, i32 1",
                "%kept2 = freeze i32 %second",
                "%checked3 = call { i32, i1 } @llvm.ssub.with.overflow.i32(i32 %kept2, i32 %added1)",
                "%sum4 = extractvalue { i32, i1 } %checked3, 0",
                "%overflows5 = extractvalue { i32, i1 } %checked3, 1",
                "br i1 %overflows5, label %fails, label %joins",
                "%joined = phi i64 [ %sum, %retreats ]",
                "%joined6 = phi i32 [ %sum4, %retreats ]",
                "%wide = sext i32 %joined6 to i64",
                "%both = xor i64 %joined, %wide",
                "ret i64 %both",
                "call void @fail()",
                "unreachable",
            ]
        );
    }

    #[test]
    fn a_sum_continues_from_the_sum_before_it() {
        let instructions = rewritten(
            "define i64 @total(i64 %total, i64 %first, i64 %second, i1 %counts) {
                br i1 %counts, label %adds, label %joins
            adds:
                %checked = call { i64, i1 } @llvm.uadd.with.overflow.i64(i64 %total, i64 %first)
                %overflows = extractvalue { i64, i1 } %checked, 1
                br i1 %overflows, label %fails, label %continues
            continues:
                %sum = add nuw i64 %total, %first
                %again = call { i64, i1 } @llvm.uadd.with.overflow.i64(i64 %sum, i64 %second)
                %passes = extractvalue { i64, i1 } %again, 1
                br i1 %passes, label %fails, label %ends
            ends:
                %both = add nuw i64 %sum, %second
                br label %joins
            joins:
                %next = phi i64 [ %total, %0 ], [ %both, %ends ]
                ret i64 %next
            fails:
                call void @fail()
                unreachable
            }",
        );

        let additions = instructions
            .iter()
            .filter(|instruction| instruction.contains("@llvm.uadd.with.overflow"))
            .count();

        assert_eq!(additions, 2, "{instructions:#?}");

        assert!(
            !instructions.iter().any(|instruction| instruction.contains("add nuw")),
            "{instructions:#?}"
        );
    }

    #[test]
    fn a_value_that_only_the_arm_changes_is_selected() {
        let instructions = rewritten(
            "define i64 @count(i64 %count, i64 %last, i64 %value, i1 %counts) {
                br i1 %counts, label %adds, label %joins
            adds:
                %full = icmp eq i64 %count, -1
                %next = add nuw i64 %count, 1
                %double = shl nuw i64 %value, 1
                br i1 %full, label %fails, label %joins
            joins:
                %counted = phi i64 [ %count, %0 ], [ %next, %adds ]
                %latest = phi i64 [ %last, %0 ], [ %double, %adds ]
                %both = xor i64 %counted, %latest
                ret i64 %both
            fails:
                call void @fail()
                unreachable
            }",
        );

        assert!(
            instructions.contains(&"%selected = select i1 %counts, i64 %double, i64 %last".to_owned()),
            "{instructions:#?}"
        );
    }

    #[test]
    fn arms_that_depend_on_their_condition_keep_the_jump() {
        let arm = |start: &str| {
            format!(
                "define i64 @count(i64 %count, ptr %memory, i64 %value, i1 %counts) {{
                    br i1 %counts, label %adds, label %joins
                adds:
                    {start}
                    %full = icmp eq i64 %count, -1
                    %next = add nuw i64 %count, 1
                    br i1 %full, label %fails, label %joins
                joins:
                    %counted = phi i64 [ %count, %0 ], [ %next, %adds ]
                    ret i64 %counted
                fails:
                    call void @fail()
                    unreachable
                }}"
            )
        };

        let expensive = (0..8)
            .map(|index| format!("%step{index} = xor i64 %value, {index}\n"))
            .collect::<String>();

        for (reason, source) in [
            ("a write", arm("store i64 1, ptr %memory")),
            ("a read of memory that may not exist", arm("%read = load i64, ptr %memory")),
            ("a division that may fail", arm("%part = udiv i64 1, %value")),
            ("too much work", arm(&expensive)),
        ] {
            let instructions = rewritten(&source);

            assert_eq!(
                instructions.first().map(String::as_str),
                Some("br i1 %counts, label %adds, label %joins"),
                "{reason} depends on the condition"
            );
        }
    }

    #[test]
    fn a_branch_with_a_likely_direction_keeps_the_jump() {
        let instructions = rewritten(
            "define i64 @count(i64 %count, i1 %counts) {
                br i1 %counts, label %adds, label %joins, !prof !0
            adds:
                %full = icmp eq i64 %count, -1
                %next = add nuw i64 %count, 1
                br i1 %full, label %fails, label %joins
            joins:
                %counted = phi i64 [ %count, %0 ], [ %next, %adds ]
                ret i64 %counted
            fails:
                call void @fail()
                unreachable
            }

            !0 = !{!\"branch_weights\", i32 1, i32 2000}",
        );

        assert!(instructions[0].starts_with("br i1 %counts"), "{instructions:#?}");
    }

    /// Returns the instructions of a function after the rewrite, without those that lost their use.
    fn rewritten(function: &str) -> Vec<String> {
        let context = Context::create();
        let source = format!("{DECLARATIONS}{function}");
        let buffer = MemoryBuffer::create_from_memory_range_copy(source.as_bytes(), "fixture");
        let module = context.create_module_from_ir(buffer).expect("fixture IR is valid");
        let target = CodegenTarget::for_native(NativeTarget::X86_64LinuxGnu);
        let machine = LlvmTargetMachine::create(&target).expect("native target is supported");

        machine.configure_module(&module);
        add_without_jumps(&module).expect("the fixture can be rewritten");

        machine
            .run_passes(&module, "verify,dce")
            .expect("the rewrite keeps the module valid");

        module
            .get_functions()
            .flat_map(|function| function.get_basic_blocks())
            .flat_map(|block| block.get_instructions())
            .map(|instruction| instruction.print_to_string().to_string().trim().to_owned())
            .collect()
    }
}
