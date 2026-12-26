use std::sync::Arc;

use bray_codegen::{
    BackendArtifactRequest, CodegenCallableSignature, CodegenMappings, CodegenOptions, CodegenOutcome, CodegenRequest,
    CodegenTarget, CodegenUnit,
};
#[cfg(test)]
use bray_codegen::{
    CodegenLinkage, CodegenResultMapping, CodegenSymbolKey, CodegenSymbolMapping, demanded_runtime_references,
};
use bray_diagnostics::DiagnosticBag;
#[cfg(test)]
use bray_ir::MirUnitKind;
use bray_ir::{MirCapacityError, MirUnit, MirUnitKey};
#[cfg(test)]
use bray_runtime_interface::{BinarySymbolName, ExecutableHostContract, ProtectedFrameOperation};
#[cfg(test)]
use bray_symbols::CallableAbi;

use super::Compilation;
use crate::fact::{CancellationToken, CodegenArtifactQueryKey, CompilationFactKey, FactQueryError};

impl Compilation {
    /// Fails with the errors of the package when it has any. Code generation reaches a declaration before its own check
    /// has reported what is wrong with it.
    pub(super) fn reject_package_errors(
        &self,
        cancellation: &CancellationToken,
    ) -> Result<(), CodegenPreparationError> {
        let package = self.check_diagnostics_with_cancellation(cancellation)?;

        if package.has_errors() {
            return Err(CodegenPreparationError::Diagnostics(package.clone()));
        }

        Ok(())
    }

    /// Returns the MIR of a source body or an imported body. Every other template generates its MIR from its instance.
    pub(in crate::compilation) fn codegen_body_mir(
        &self,
        instance: &bray_codegen::CodegenInstanceKey,
        cancellation: &CancellationToken,
    ) -> Result<MirUnit, CodegenPreparationError> {
        let mir = match instance.template() {
            MirUnitKey::Bound(key) => {
                let output = self.source_output_unit(key.clone(), cancellation)?;

                if output.has_errors() {
                    return Err(CodegenPreparationError::Diagnostics(output.diagnostic_bag()));
                }

                let lowered = output
                    .lowered
                    .as_ref()
                    .expect("valid source output must have a lowering result");

                let Some(mir) = lowered.value().as_ref().and_then(bray_lowering::LoweredUnit::mir) else {
                    if lowered.diagnostics().has_errors() {
                        return Err(CodegenPreparationError::Diagnostics(lowered.diagnostics().clone()));
                    }

                    // A body that uses a declaration with an error leaves the error to that declaration.
                    self.reject_package_errors(cancellation)?;

                    panic!("checked native MirUnavailable contract failed: {:?}", key);
                };

                // The instance owns the immutable MIR independently of the query borrow.
                mir.clone()
            }
            MirUnitKey::ImportedExecutable(key) => self
                .imported_executable_mir(*key, instance.target().clone(), cancellation)?
                .unwrap_or_else(|| panic!("checked native MirUnavailable contract failed: {:?}", instance.template())),
            MirUnitKey::ExecutableHost(_)
            | MirUnitKey::GeneratedLifecycle(_)
            | MirUnitKey::CompilerProvidedCallable(_)
            | MirUnitKey::Predicate(_)
            | MirUnitKey::ExternalCallable(_)
            | MirUnitKey::ExternalRuntimeDefault(_) => {
                panic!("checked native MirUnavailable contract failed: {:?}", instance.template())
            }
        };

        if instance.runs_entry_checks() {
            return Ok(mir);
        }

        bray_lowering::enter_directly(mir).map_err(CodegenPreparationError::MirCapacity)
    }

    /// Returns the lazily generated outcome for one exact code generation contribution.
    pub fn codegen_artifact(
        &self,
        unit: &CodegenUnit,
        mappings: &CodegenMappings,
        target: &CodegenTarget,
        options: &CodegenOptions,
        artifacts: &BackendArtifactRequest,
    ) -> Result<Arc<CodegenOutcome>, CodegenPreparationError> {
        self.codegen_artifact_with_cancellation(unit, mappings, target, options, artifacts, &self.state.cancellation)
    }

    /// Returns one code generation contribution while observing caller cancellation.
    pub fn codegen_artifact_with_cancellation(
        &self,
        unit: &CodegenUnit,
        mappings: &CodegenMappings,
        target: &CodegenTarget,
        options: &CodegenOptions,
        artifacts: &BackendArtifactRequest,
        cancellation: &CancellationToken,
    ) -> Result<Arc<CodegenOutcome>, CodegenPreparationError> {
        let Some(codegen) = &self.state.codegen else {
            return Err(CodegenPreparationError::CodegenUnavailable);
        };

        let backend = codegen.selected();
        let capability_revision = codegen.selected_capabilities().revision();
        let product = self.product_kind();

        let key = CodegenArtifactQueryKey::new(
            unit.key().clone(),
            mappings.clone(),
            target.clone(),
            backend.clone(),
            capability_revision,
            product,
            *options,
            artifacts.clone(),
        );

        let cell = self.state.codegen_artifacts.cell(key.clone());

        let outcome = cell.get_or_compute_requested(
            &self.state.fact_runtime,
            CompilationFactKey::CodegenArtifact(Arc::new(key)),
            cancellation,
            |shared_cancellation| {
                self.record_codegen_configuration();

                let request = CodegenRequest::new(
                    unit,
                    backend,
                    capability_revision,
                    product,
                    target,
                    mappings,
                    options,
                    artifacts,
                    shared_cancellation,
                );

                let span = self
                    .state
                    .fact_runtime
                    .profile()
                    .map(|profile| profile.start(bray_profile::ProfileOperation::CodeGeneration, None));

                let result = codegen.generate(request);

                if let Some(span) = span {
                    span.finish(crate::profile::result_outcome(&result));
                }

                if result.is_ok()
                    && let Some(profile) = self.state.fact_runtime.profile()
                {
                    profile.record_metric(bray_profile::ProfileMetricKind::CodegenUnits, 1);

                    profile.record_metric(
                        bray_profile::ProfileMetricKind::ConcreteInstances,
                        u64::try_from(unit.instances().len()).unwrap_or(u64::MAX),
                    );
                }

                result.map(Arc::new).map_err(|cause| {
                    FactQueryError::from(super::product::ProductQueryFailure::CodegenBackendSelection {
                        unit: unit.key().clone(),
                        cause,
                    })
                })
            },
        )?;

        Ok(Arc::clone(outcome))
    }
}

#[cfg(test)]
fn codegen_mappings(
    unit: &CodegenUnit,
    executable_host: Option<&ExecutableHostContract>,
    target: &CodegenTarget,
) -> Result<CodegenMappings, CodegenPreparationError> {
    let mut symbols = Vec::new();

    for instance in unit.instances() {
        let (name, linkage) = match instance.mir().kind() {
            MirUnitKind::ExecutableHost(host) => {
                // The mapping owns the selected process-entry spelling past the MIR borrow.
                (host.native_entry().clone(), CodegenLinkage::Export)
            }
            MirUnitKind::Synchronous | MirUnitKind::ProtectedAsyncFrame(_) => (
                super::product::generated_symbol_name(target, CodegenLinkage::Internal, "instance", instance.key())?,
                CodegenLinkage::Internal,
            ),
        };

        // The mapping owns the concrete instance identity independently of the unit.
        symbols.push(symbol_mapping(
            CodegenSymbolKey::Instance(instance.key().clone()),
            name,
            linkage,
        ));
    }

    for instance in unit.external_instances() {
        // Imported mappings own identities independently of the unit's dependency recipe.
        symbols.push(symbol_mapping(
            CodegenSymbolKey::Instance(instance.clone()),
            super::product::generated_symbol_name(target, CodegenLinkage::Import, "instance", instance)?,
            CodegenLinkage::Import,
        ));
    }

    for reference in demanded_runtime_references(unit) {
        let symbol_name = bray_runtime_interface::selected_runtime_role_symbol(executable_host, reference.role())
            .unwrap_or_else(|| panic!("checked native MissingRuntimeRole contract failed: {:?}", reference.role(),));

        // The mapping owns the selected runtime spelling past the host-contract borrow.
        symbols.push(symbol_mapping(
            CodegenSymbolKey::Runtime(reference),
            symbol_name,
            CodegenLinkage::Import,
        ));
    }

    for instance in unit.instances() {
        let Some(frame) = instance.protected_frame_identity() else {
            continue;
        };

        symbols.push(symbol_mapping(
            CodegenSymbolKey::CleanupStorage(instance.key().clone()),
            super::product::generated_symbol_name(target, CodegenLinkage::LinkOnce, "cleanup_storage", instance.key())?,
            CodegenLinkage::LinkOnce,
        ));

        symbols.push(symbol_mapping(
            CodegenSymbolKey::FrameFactory(instance.key().clone()),
            super::product::generated_symbol_name(target, CodegenLinkage::LinkOnce, "frame_factory", instance.key())?,
            CodegenLinkage::LinkOnce,
        ));

        for operation in ProtectedFrameOperation::ALL {
            symbols.push(symbol_mapping(
                CodegenSymbolKey::ProtectedFrame { frame, operation },
                super::product::generated_frame_symbol_name(target, frame, operation)?,
                CodegenLinkage::Internal,
            ));
        }
    }

    Ok(CodegenMappings::new(
        unit,
        target,
        [],
        [],
        symbols,
        [],
        [],
        [],
        [],
        [],
        [],
        [],
        [],
    ))
}

#[cfg(test)]
fn symbol_mapping(key: CodegenSymbolKey, name: BinarySymbolName, linkage: CodegenLinkage) -> CodegenSymbolMapping {
    CodegenSymbolMapping::new(
        key,
        name,
        linkage,
        CodegenCallableSignature::new([], CodegenResultMapping::Void, CallableAbi::Bray, false),
    )
}

/// A failure to prepare one lazy code generation contribution.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum CodegenPreparationError {
    /// This compilation was composed without a code generation backend.
    CodegenUnavailable,
    /// A demanded operation requires a standard-library dependency that was not supplied.
    MissingStandardLibrary,
    /// A MIR identity table exceeded its compact representation.
    MirCapacity(MirCapacityError),
    /// Exact contract arithmetic requires a wider backend integer.
    ExactIntegerCapacity {
        minimum_bits: u64,
    },
    /// A build-bound Bray runtime implementation does not match its closed role ABI.
    InvalidRuntimeRoleSourceBinding {
        /// Closed runtime role selected by build metadata.
        role: bray_runtime_interface::RuntimeAbiRole,
        /// Target-classified ABI required by the role.
        expected: Box<CodegenCallableSignature>,
        /// Target-classified ABI produced by the source declaration.
        actual: Box<CodegenCallableSignature>,
    },
    /// A runtime source entry lacks the authority contract granted by its native boundary.
    InvalidRuntimeRoleSourceContract {
        /// Closed runtime role selected by build metadata.
        role: bray_runtime_interface::RuntimeAbiRole,
        /// Source implementation whose contract was rejected.
        instance: bray_codegen::CodegenInstanceKey,
    },
    /// The selected backend cannot represent a demanded semantic type.
    UnsupportedType(bray_symbols::TypeId),
    /// Structured diagnostics prevent a demanded code generation result from being produced.
    Diagnostics(DiagnosticBag),
    /// A demanded type layout exceeds the selected target's representable size.
    LayoutOverflow(bray_symbols::TypeId),
    /// The compilation query runtime could not complete the request.
    Query(FactQueryError),
}

impl From<MirCapacityError> for CodegenPreparationError {
    fn from(error: MirCapacityError) -> Self {
        Self::MirCapacity(error)
    }
}

impl From<bray_symbols::SemanticValueStoreError> for CodegenPreparationError {
    fn from(error: bray_symbols::SemanticValueStoreError) -> Self {
        FactQueryError::from(error).into()
    }
}

impl From<FactQueryError> for CodegenPreparationError {
    fn from(error: FactQueryError) -> Self {
        Self::Query(error)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Condvar, Mutex};

    use bray_codegen::test_support::{codegen_backend_capabilities, codegen_request};
    use bray_codegen::{
        BackendCapabilities, CodeGenerator, CodeGeneratorRegistry, CodegenConfiguration, CodegenFailure,
        CodegenOutcome, CodegenRequest,
    };
    use bray_diagnostics::DiagnosticBag;

    use super::{Compilation, codegen_mappings};
    use crate::CompilationRequest;
    use crate::test_support::{package_identity, source_function_body_key, source_input};

    #[test]
    fn mapping_free_units_construct_exact_realization_inputs() {
        let fixture = codegen_request();
        let request = fixture.request();

        let mappings = codegen_mappings(request.unit(), None, request.target())
            .unwrap_or_else(|error| panic!("mapping-free unit must realize: {error:?}"));

        assert_eq!(mappings.unit(), request.unit().key());
        assert_eq!(mappings.target(), request.target());
    }

    #[test]
    fn exact_codegen_requests_are_generated_once_and_reused_by_updated_snapshots() {
        let fixture = codegen_request();
        let request = fixture.request();
        let invocations = Arc::new(AtomicUsize::new(0));
        let compilation = compilation_with_counter(request, Arc::clone(&invocations), None);

        let first = generate(&compilation, request);
        let second = generate(&compilation, request);

        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(invocations.load(Ordering::SeqCst), 1);

        let updated = compilation.updated(compilation_request());

        let reused = generate(&updated, request);

        assert!(Arc::ptr_eq(&first, &reused));
        assert_eq!(invocations.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn cancelled_codegen_requests_do_not_invoke_or_publish_the_backend() {
        let fixture = codegen_request();
        let request = fixture.request();
        let invocations = Arc::new(AtomicUsize::new(0));
        let compilation = compilation_with_counter(request, Arc::clone(&invocations), None);
        let cancellation = crate::CancellationToken::new();

        cancellation.cancel();

        let result = compilation.codegen_artifact_with_cancellation(
            request.unit(),
            request.mappings(),
            request.target(),
            request.options(),
            request.artifacts(),
            &cancellation,
        );

        assert!(matches!(
            result,
            Err(super::CodegenPreparationError::Query(crate::FactQueryError::Cancelled))
        ));

        assert_eq!(invocations.load(Ordering::SeqCst), 0);

        let _ = generate(&compilation, request);

        assert_eq!(invocations.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn concurrent_same_key_requests_share_one_backend_invocation() {
        let fixture = Arc::new(codegen_request());
        let invocations = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new(GenerationGate::default());

        let compilation =
            compilation_with_counter(fixture.request(), Arc::clone(&invocations), Some(Arc::clone(&gate)));

        let first_compilation = compilation.clone();
        let first_fixture = Arc::clone(&fixture);

        let first = std::thread::spawn(move || generate(&first_compilation, first_fixture.request()));

        gate.wait_until_entered();

        let second_compilation = compilation.clone();
        let second_fixture = Arc::clone(&fixture);

        let (started, receiver) = std::sync::mpsc::channel();

        let second = std::thread::spawn(move || {
            started
                .send(())
                .unwrap_or_else(|_| panic!("test request start must be observed"));

            generate(&second_compilation, second_fixture.request())
        });

        receiver.recv().unwrap_or_else(|_| panic!("concurrent test request must start"));

        gate.release();

        let first = first
            .join()
            .unwrap_or_else(|_| panic!("first code generation request must finish"));

        let second = second
            .join()
            .unwrap_or_else(|_| panic!("second code generation request must finish"));

        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(invocations.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn checks_before_code_generation_keep_the_lowered_bodies() {
        let fixture = codegen_request();
        let compilation = compilation_with_counter(fixture.request(), Arc::new(AtomicUsize::new(0)), None);

        let compilation = compilation.updated(CompilationRequest::new(
            package_identity(),
            vec![source_input("module app;\n\nfunc run()\n{\n}\n", 0)],
        ));

        let key = source_function_body_key(&compilation, "run");

        assert!(compilation.check_diagnostics().is_empty());

        assert!(
            compilation
                .state
                .lowered_units
                .is_published(&key)
                .expect("lowering lookup must succeed")
        );
    }

    fn compilation_with_counter(
        request: CodegenRequest<'_>,
        invocations: Arc<AtomicUsize>,
        gate: Option<Arc<GenerationGate>>,
    ) -> Compilation {
        let generator = Arc::new(CountingCodeGenerator {
            identity: request.backend().clone(),
            capabilities: capabilities(request),
            invocations,
            gate,
        });

        let selected = generator.identity().clone();

        let registry = CodeGeneratorRegistry::try_new([generator as Arc<dyn CodeGenerator>])
            .unwrap_or_else(|error| panic!("test backend must register: {error:?}"));

        let codegen = CodegenConfiguration::try_new(registry, selected)
            .unwrap_or_else(|error| panic!("test backend must select: {error:?}"));

        Compilation::load_with_codegen(compilation_request(), codegen)
    }

    fn compilation_request() -> CompilationRequest {
        CompilationRequest::new(package_identity(), vec![source_input("module app;", 0)])
    }

    fn generate(compilation: &Compilation, request: CodegenRequest<'_>) -> Arc<CodegenOutcome> {
        compilation
            .codegen_artifact(
                request.unit(),
                request.mappings(),
                request.target(),
                request.options(),
                request.artifacts(),
            )
            .unwrap_or_else(|error| panic!("code generation result must publish: {error:?}"))
    }

    fn capabilities(_request: CodegenRequest<'_>) -> BackendCapabilities {
        codegen_backend_capabilities()
    }

    struct CountingCodeGenerator {
        identity: bray_codegen::BackendIdentity,
        capabilities: BackendCapabilities,
        invocations: Arc<AtomicUsize>,
        gate: Option<Arc<GenerationGate>>,
    }

    impl CodeGenerator for CountingCodeGenerator {
        fn identity(&self) -> &bray_codegen::BackendIdentity {
            &self.identity
        }

        fn capabilities(&self) -> &BackendCapabilities {
            &self.capabilities
        }

        fn validate_target(&self, _target: &bray_codegen::CodegenTarget) -> Result<(), CodegenFailure> {
            Ok(())
        }

        fn generate(&self, request: CodegenRequest<'_>) -> CodegenOutcome {
            self.invocations.fetch_add(1, Ordering::SeqCst);

            if let Some(gate) = &self.gate {
                gate.enter_and_wait();
            }

            CodegenOutcome::failed(
                request,
                CodegenFailure::backend_library("backend test failure"),
                DiagnosticBag::new(),
            )
        }
    }

    #[derive(Default)]
    struct GenerationGate {
        state: Mutex<GenerationGateState>,
        changed: Condvar,
    }

    #[derive(Default)]
    struct GenerationGateState {
        entered: bool,
        released: bool,
    }

    impl GenerationGate {
        fn enter_and_wait(&self) {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(|_| panic!("generation gate must remain available"));

            state.entered = true;
            self.changed.notify_all();

            while !state.released {
                state = self
                    .changed
                    .wait(state)
                    .unwrap_or_else(|_| panic!("generation gate must remain available"));
            }
        }

        fn wait_until_entered(&self) {
            let state = self
                .state
                .lock()
                .unwrap_or_else(|_| panic!("generation gate must remain available"));

            let waited = self
                .changed
                .wait_while(state, |state| !state.entered)
                .unwrap_or_else(|_| panic!("generation gate must remain available"));

            drop(waited);
        }

        fn release(&self) {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(|_| panic!("generation gate must remain available"));

            state.released = true;
            self.changed.notify_all();
        }
    }
}
