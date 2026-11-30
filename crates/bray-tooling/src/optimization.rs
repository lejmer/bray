use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use bray_base::Cancellation;
use bray_codegen::{
    ArtifactContent, BackendArtifactKind, BackendBitcodeOptimizationOutcome,
    BackendBitcodeOptimizer, CodeGenerator, CodeGeneratorRegistry, CodegenConfiguration,
    CodegenFailure,
};
use bray_codegen_llvm::LlvmCodeGenerator;
use bray_compilation::{Compilation, CompilationRequest};
use bray_linker::{
    ExternalToolFailure, ExternalToolHost, ExternalToolInvocation, ExternalToolProcessBudget,
    NativeExternalToolHost,
};

use crate::product::LlvmCompilationLoadError;
use crate::toolchain::llvm_tool_path;

/// Loads a compilation configured with the LLVM code-generation backend.
pub fn load_llvm_compilation(
    request: CompilationRequest,
) -> Result<Compilation, LlvmCompilationLoadError> {
    let program = llvm_tool_path(bray_diagnostics::DiagnosticLlvmToolRole::Optimizer)
        .map_err(LlvmCompilationLoadError::Tool)?;

    let process_budget = request.options().worker_budget().nonzero();

    let host = Arc::new(NativeExternalToolHost::new(ExternalToolProcessBudget::new(
        process_budget,
    )));

    let optimizer = Arc::new(NativeBitcodeOptimizer::new(program, host));

    let generator = LlvmCodeGenerator::try_with_bitcode_optimizer(Some(optimizer))
        .map_err(LlvmCompilationLoadError::BackendInitialization)?;

    let identity = generator.identity().clone();

    let registry = CodeGeneratorRegistry::try_new([Arc::new(generator) as Arc<dyn CodeGenerator>])
        .unwrap_or_else(|cause| panic!("fixed LLVM registry construction failed: {cause:?}"));

    let codegen = CodegenConfiguration::try_new(registry, identity)
        .unwrap_or_else(|cause| panic!("fixed LLVM backend selection failed: {cause:?}"));

    Compilation::load_with_codegen(request, codegen).map_err(LlvmCompilationLoadError::Compilation)
}

pub(super) struct NativeBitcodeOptimizer {
    program: PathBuf,
    host: Arc<dyn ExternalToolHost>,
}

impl NativeBitcodeOptimizer {
    pub(super) fn new(program: PathBuf, host: Arc<dyn ExternalToolHost>) -> Self {
        Self { program, host }
    }
}

impl BackendBitcodeOptimizer for NativeBitcodeOptimizer {
    fn add_thin_lto_summary(
        &self,
        bitcode: &ArtifactContent,
        cancellation: &dyn Cancellation,
    ) -> Result<BackendBitcodeOptimizationOutcome, CodegenFailure> {
        if cancellation.is_cancelled() {
            return Ok(BackendBitcodeOptimizationOutcome::Cancelled);
        }

        let bitcode = bitcode
            .read_shared()
            .map_err(|error| CodegenFailure::ArtifactRead {
                artifact: BackendArtifactKind::BackendBitcode,
                operation: error.operation(),
                kind: error.source().map_or(io::ErrorKind::Other, io::Error::kind),
            })?;

        // The bitcode streams through `opt` so no scratch file is written.
        let invocation = ExternalToolInvocation::try_new(
            self.program.clone(),
            [
                OsString::from("-"),
                OsString::from("-module-summary"),
                OsString::from("-module-hash"),
                OsString::from("-o"),
                OsString::from("-"),
            ],
            [],
            None,
            [],
        )
        .map_err(CodegenFailure::invalid_configuration)?
        .with_standard_input(bitcode);

        let output = match self.host.run(&invocation, cancellation) {
            Ok(output) if output.success() => output,
            Err(ExternalToolFailure::Cancelled) => {
                return Ok(BackendBitcodeOptimizationOutcome::Cancelled);
            }
            Ok(output) => {
                return Err(CodegenFailure::BackendToolExited {
                    program: self.program.clone(),
                    exit: Box::new(bray_diagnostics::DiagnosticExternalToolExit::new(
                        output.exit_code(),
                        output.standard_output(),
                        output.standard_error(),
                    )),
                });
            }
            Err(error) => {
                return Err(CodegenFailure::backend_library(format!("{error:?}")));
            }
        };

        let content = ArtifactContent::try_memory(output.standard_output()).map_err(|cause| {
            CodegenFailure::InvalidArtifactContent {
                artifact: BackendArtifactKind::BackendBitcode,
                cause,
            }
        })?;

        Ok(BackendBitcodeOptimizationOutcome::Complete(content))
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroUsize;
    use std::sync::{Arc, Mutex};

    use bray_base::Cancellation;
    use bray_codegen::{ArtifactContent, BackendBitcodeOptimizationOutcome, BackendBitcodeOptimizer};
    use bray_linker::{
        ExternalToolFailure, ExternalToolHost, ExternalToolInvocation, ExternalToolOutput,
        ExternalToolProcessBudget, NativeExternalToolHost,
    };

    use super::NativeBitcodeOptimizer;
    use crate::toolchain::llvm_tool_path;

    /// Runs the native host while retaining each invocation for inspection.
    struct RecordingHost {
        native: NativeExternalToolHost,
        invocations: Mutex<Vec<ExternalToolInvocation>>,
    }

    impl ExternalToolHost for RecordingHost {
        fn run(
            &self,
            invocation: &ExternalToolInvocation,
            cancellation: &dyn Cancellation,
        ) -> Result<ExternalToolOutput, ExternalToolFailure> {
            self.invocations
                .lock()
                .expect("recorded invocations must be available")
                .push(invocation.clone());

            self.native.run(invocation, cancellation)
        }
    }

    #[test]
    fn thin_lto_summary_streams_through_the_optimizer_without_scratch_files() {
        let program = llvm_tool_path(bray_diagnostics::DiagnosticLlvmToolRole::Optimizer)
            .unwrap_or_else(|error| panic!("LLVM optimizer must be available: {error:?}"));

        let host = Arc::new(RecordingHost {
            native: NativeExternalToolHost::new(ExternalToolProcessBudget::new(NonZeroUsize::MIN)),
            invocations: Mutex::new(Vec::new()),
        });

        let optimizer = NativeBitcodeOptimizer::new(program, Arc::clone(&host) as Arc<dyn ExternalToolHost>);

        // `opt` reads textual IR from standard input in the same way as bitcode.
        let module = ArtifactContent::try_memory(b"define void @f() {\n  ret void\n}\n".as_slice())
            .unwrap_or_else(|error| panic!("test module content must be valid: {error:?}"));

        let outcome = optimizer
            .add_thin_lto_summary(&module, &|| false)
            .unwrap_or_else(|error| panic!("ThinLTO summary must complete: {error:?}"));

        let BackendBitcodeOptimizationOutcome::Complete(content) = outcome else {
            panic!("uncancelled ThinLTO summary must complete");
        };

        let bytes = content
            .read_shared()
            .unwrap_or_else(|error| panic!("summarized bitcode must be readable: {error:?}"));

        assert!(bytes.starts_with(b"BC\xC0\xDE"), "the summary output must be bitcode");

        let invocations = host
            .invocations
            .lock()
            .expect("recorded invocations must be available");

        let [invocation] = invocations.as_slice() else {
            panic!("one optimizer invocation must run: {invocations:?}");
        };

        assert_eq!(
            invocation.arguments(),
            ["-", "-module-summary", "-module-hash", "-o", "-"],
            "the optimizer must read and write standard streams instead of files"
        );

        assert!(invocation.response_files().is_empty());
        assert!(invocation.current_directory().is_none());
    }
}
