use bray_codegen::{CodegenFailure, CodegenOptions, CodegenRequest, OptimizationLevel, SizePreference};
use inkwell::module::Module;

use crate::machine::LlvmTargetMachine;
use crate::translation::assume_empty_entry_outcomes;

pub(crate) fn optimize_module(
    module: &Module<'_>,
    machine: &LlvmTargetMachine,
    request: CodegenRequest<'_>,
) -> Result<(), CodegenFailure> {
    let Some(pipeline) = optimization_pipeline(*request.options()) else {
        return Ok(());
    };

    assume_empty_entry_outcomes(module, request.mappings())?;

    machine.run_passes(module, pipeline)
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
            optimization_pipeline(options(OptimizationLevel::Basic, SizePreference::MinimumSize)),
            Some("default<Oz>")
        );
    }

    const fn options(optimization: OptimizationLevel, size_preference: SizePreference) -> CodegenOptions {
        CodegenOptions::new(
            optimization,
            size_preference,
            DebugInformationMode::None,
            bray_codegen::ReproducibilityLevel::ByteForByte,
            bray_codegen::RuntimeObservationMode::None,
        )
    }
}
