use bray_codegen::{CodegenFailure, CodegenOptions, OptimizationLevel, SizePreference};
use inkwell::module::Module;

use crate::machine::LlvmTargetMachine;

pub(crate) fn optimize_module(
    module: &Module<'_>,
    machine: &LlvmTargetMachine,
    options: CodegenOptions,
) -> Result<(), CodegenFailure> {
    let Some(pipeline) = optimization_pipeline(options) else {
        return Ok(());
    };

    machine.run_passes(module, pipeline)?;
    fold_cleanup_shield_pairs(module);

    Ok(())
}

/// Removes cleanup shield transitions that nothing can observe. A shield only counts
/// nested cleanup, and delivery happens at cancellation checkpoints inside calls. A leave
/// directly followed by an enter, or an enter directly followed by a leave, with no
/// call between them, therefore leaves every observable shield state unchanged.
fn fold_cleanup_shield_pairs(module: &Module<'_>) {
    use bray_runtime_interface::RuntimeAbiRole;
    use inkwell::values::{CallSiteValue, InstructionOpcode, InstructionValue};

    let symbol = |role: RuntimeAbiRole| {
        role.native_symbol()
            .expect("cleanup shield roles have native symbols")
            .as_bytes()
    };

    let enter = symbol(RuntimeAbiRole::CleanupShieldEnter);
    let leave = symbol(RuntimeAbiRole::CleanupShieldLeave);

    // Returns whether a call enters a shield, or `None` for other calls.
    let shield = |instruction: InstructionValue<'_>| {
        let callee = CallSiteValue::try_from(instruction)
            .ok()?
            .get_called_fn_value()?;

        let name = callee.get_name().to_bytes();

        (name == enter || name == leave).then_some(name == enter)
    };

    let mut function = module.get_first_function();

    while let Some(current) = function {
        for block in current.get_basic_blocks() {
            let mut pending: Option<(InstructionValue<'_>, bool)> = None;
            let mut instruction = block.get_first_instruction();

            while let Some(current_instruction) = instruction {
                instruction = current_instruction.get_next_instruction();

                if current_instruction.get_opcode() != InstructionOpcode::Call {
                    continue;
                }

                pending = match (pending, shield(current_instruction)) {
                    (Some((previous, previous_enter)), Some(entering))
                        if previous_enter != entering =>
                    {
                        previous.erase_from_basic_block();
                        current_instruction.erase_from_basic_block();

                        None
                    }
                    (_, Some(entering)) => Some((current_instruction, entering)),
                    (_, None) => None,
                };
            }
        }

        function = current.get_next_function();
    }
}

const fn optimization_pipeline(options: CodegenOptions) -> Option<&'static str> {
    match (options.optimization(), options.size_preference()) {
        (_, SizePreference::MinimumSize) => Some("default<Oz>"),
        (_, SizePreference::Size) => Some("default<Os>"),
        // Development builds keep Bray's bounded MIR optimizations and skip LLVM's pipeline.
        (OptimizationLevel::None | OptimizationLevel::Basic, SizePreference::None) => None,
        // Expose small successful paths to inlining while retaining cold panic construction.
        (OptimizationLevel::Full, SizePreference::None) => Some("default<O2>,hotcoldsplit"),
    }
}

#[cfg(test)]
mod shield_tests {
    use bray_runtime_interface::RuntimeAbiRole;
    use inkwell::context::Context;

    use super::fold_cleanup_shield_pairs;

    fn calls(sequence: &[&str]) -> Vec<String> {
        let context = Context::create();
        let module = context.create_module("shield");
        let void = context.void_type().fn_type(&[], false);

        let declare = |name: &str| {
            module
                .get_function(name)
                .unwrap_or_else(|| module.add_function(name, void, None))
        };

        let enter = RuntimeAbiRole::CleanupShieldEnter
            .native_symbol()
            .expect("shield roles have native symbols");

        let leave = RuntimeAbiRole::CleanupShieldLeave
            .native_symbol()
            .expect("shield roles have native symbols");

        let function = module.add_function("cleanup", void, None);
        let builder = context.create_builder();

        builder.position_at_end(context.append_basic_block(function, "entry"));

        for name in sequence {
            let callee = match *name {
                "enter" => enter,
                "leave" => leave,
                other => other,
            };

            builder
                .build_call(declare(callee), &[], "")
                .expect("fixture calls build");
        }

        builder.build_return(None).expect("fixture return builds");
        fold_cleanup_shield_pairs(&module);

        function
            .get_first_basic_block()
            .expect("fixture keeps its block")
            .get_instructions()
            .filter_map(|instruction| {
                inkwell::values::CallSiteValue::try_from(instruction)
                    .ok()?
                    .get_called_fn_value()
                    .map(|callee| callee.get_name().to_string_lossy().into_owned())
            })
            .map(|name| match name.as_str() {
                name if name == enter => "enter".to_owned(),
                name if name == leave => "leave".to_owned(),
                other => other.to_owned(),
            })
            .collect()
    }

    #[test]
    fn adjacent_shield_transitions_fold_away() {
        assert_eq!(
            calls(&["enter", "destroy", "leave", "enter", "destroy", "leave"]),
            ["enter", "destroy", "destroy", "leave"]
        );

        assert!(calls(&["enter", "leave"]).is_empty());
    }

    #[test]
    fn calls_between_transitions_keep_them() {
        assert_eq!(
            calls(&["leave", "observe", "enter"]),
            ["leave", "observe", "enter"]
        );
    }
}

#[cfg(test)]
mod tests {
    use bray_codegen::{CodegenOptions, DebugInformationMode, OptimizationLevel, SizePreference};

    use super::optimization_pipeline;

    #[test]
    fn optimization_intent_selects_canonical_llvm_pipelines() {
        assert_eq!(
            optimization_pipeline(options(OptimizationLevel::None, SizePreference::None)),
            None
        );

        assert_eq!(
            optimization_pipeline(options(OptimizationLevel::Basic, SizePreference::None)),
            None
        );

        assert_eq!(
            optimization_pipeline(options(OptimizationLevel::Full, SizePreference::None)),
            Some("default<O2>,hotcoldsplit")
        );

        assert_eq!(
            optimization_pipeline(options(OptimizationLevel::Full, SizePreference::Size)),
            Some("default<Os>")
        );

        assert_eq!(
            optimization_pipeline(options(
                OptimizationLevel::Basic,
                SizePreference::MinimumSize
            )),
            Some("default<Oz>")
        );
    }

    const fn options(
        optimization: OptimizationLevel,
        size_preference: SizePreference,
    ) -> CodegenOptions {
        CodegenOptions::new(
            optimization,
            size_preference,
            DebugInformationMode::None,
            bray_codegen::ReproducibilityLevel::ByteForByte,
            bray_codegen::RuntimeObservationMode::None,
        )
    }
}
