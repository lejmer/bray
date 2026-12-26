use super::support::artifacts::{
    assert_source_emits_valid_native_units, generated_artifacts, generated_artifacts_of_kind,
    generated_artifacts_of_kind_with_options, library_ir,
};
use super::support::compilation::{
    codegen_compilation, development_native_plan, source_request_with_runtime, test_product_identity,
};
use super::support::dependencies::{GenericDependencyFixture, generic_dependency_from_fixture};
use super::support::linker::test_linker;
use super::support::runtime::{runtime_artifact, runtime_native_plan};
use crate::{CompilationOptions, CompilationRequest, SelectedTarget, WorkerBudget};
use bray_codegen::{
    BackendArtifactKind, CodeGenerator, CodeGeneratorRegistry, CodegenConfiguration, DebugInformationMode,
    OptimizationLevel,
};
use bray_ir::{MirOperand, MirOperationKind, MirProjectionKind};
use bray_runtime_interface::{ExecutableEntryResult, RootExecution};
use bray_symbols::{ConstantValueKind, ProductKind};
use bray_testing::TemporaryFile;
use std::sync::Arc;

const DIRECT_CALLABLE_TUPLE_INFERENCE_SOURCE: &str = concat!(
    "module app;\n",
    "\n",
    "func alternate() -> never\n",
    "{\n",
    "    loop {}\n",
    "}\n",
    "\n",
    "func identity<T>(pos value: T) -> T\n",
    "{\n",
    "    return value;\n",
    "}\n",
    "\n",
    "func exercise() -> func() -> never\n",
    "{\n",
    "    return identity<(func() -> never,)>(value = (alternate,)).0;\n",
    "}\n",
);

#[test]
#[ignore = "tier:native"]
fn synchronous_i32_executable_hosts_emit_native_units() {
    let backend = Arc::new(
        bray_codegen_llvm::LlvmCodeGenerator::try_new()
            .unwrap_or_else(|error| panic!("LLVM backend must initialize: {error:?}")),
    );

    let registry = CodeGeneratorRegistry::try_new([Arc::clone(&backend) as Arc<dyn CodeGenerator>])
        .unwrap_or_else(|error| panic!("LLVM backend must register: {error:?}"));

    let codegen = CodegenConfiguration::try_new(registry, backend.identity().clone())
        .unwrap_or_else(|error| panic!("LLVM backend must select: {error:?}"));

    let request = CompilationRequest::with_options(
        crate::test_support::package_identity(),
        vec![crate::test_support::source_input(
            concat!("module app;\n", "\n", "func main() -> i32\n", "{\n", "    return 42;\n", "}\n",),
            0,
        )],
        CompilationOptions::new(WorkerBudget::serial(), ProductKind::Executable, SelectedTarget::baseline()),
    );

    let compilation = crate::Compilation::load_with_codegen(request, codegen);

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:#?}",
        compilation.check_diagnostics()
    );

    let product = test_product_identity();
    let archive = TemporaryFile::write("libbray_runtime.a", b"!<arch>\n");
    let available_runtime = runtime_artifact(&compilation, archive.path());

    let plan = compilation
        .native_product_plan(
            product.clone(),
            crate::BuildConfiguration::Development,
            Some(available_runtime.clone()),
            [],
            Some((&test_linker(), bray_linker::LinkedProductKind::Executable)),
        )
        .unwrap_or_else(|error| panic!("native plan must resolve: {error:?}"));

    assert!(plan.native_links().is_empty());

    let release = compilation
        .native_product_plan(
            product.clone(),
            crate::BuildConfiguration::Release,
            Some(available_runtime.clone()),
            [],
            Some((&test_linker(), bray_linker::LinkedProductKind::Executable)),
        )
        .unwrap_or_else(|error| panic!("release native plan must resolve: {error:?}"));

    let host = plan
        .executable_host()
        .unwrap_or_else(|| panic!("executable must retain its host"));

    assert!(!host.requirements().requires_implementation());
    assert!(host.runtime_artifact().is_none());

    compilation
        .native_product_plan(
            product,
            crate::BuildConfiguration::Development,
            Some(available_runtime),
            [],
            Some((&test_linker(), bray_linker::LinkedProductKind::Executable)),
        )
        .unwrap_or_else(|error| panic!("available runtime must remain reusable: {error:?}"));

    assert_eq!(plan.options().optimization(), OptimizationLevel::Basic);

    assert_eq!(plan.options().debug_information(), DebugInformationMode::LineTables);

    assert_eq!(release.options().optimization(), OptimizationLevel::Full);

    assert_eq!(release.options().debug_information(), DebugInformationMode::None);

    assert!(!Arc::ptr_eq(&plan, &release));

    assert!(plan.mappings().iter().any(|mappings| {
        mappings
            .debug_locations()
            .iter()
            .any(|location| location.file().path() == "source-0" && location.line().get() > 1)
    }));

    assert!(release.mappings().iter().all(|mappings| mappings.debug_locations().is_empty()));

    let host = plan.executable_host().unwrap_or_else(|| panic!("executable must own a host"));

    assert_eq!(host.entries()[0].root(), RootExecution::Synchronous);
    assert_eq!(host.entries()[0].result(), ExecutableEntryResult::I32);

    assert!(generated_artifacts(&backend, &plan).iter().all(|artifact| !artifact.is_empty()));
}

#[test]
#[ignore = "tier:native"]
fn borrowed_literal_identity_remains_reachable_for_every_representation() {
    let (_, compilation) = codegen_compilation(source_request_with_runtime(
        &[concat!(
            "module app;\n",
            "\n",
            "func owned() -> string\n",
            "{\n",
            "    return \"shared literal\";\n",
            "}\n",
            "\n",
            "func borrowed() -> &string\n",
            "{\n",
            "    return &\"shared literal\";\n",
            "}\n",
        )],
        CompilationOptions::new(WorkerBudget::serial(), ProductKind::Library, SelectedTarget::baseline()),
    ));

    let plan = development_native_plan(&compilation)
        .unwrap_or_else(|error| panic!("borrowed literal must remain reachable: {error:?}"));

    let mappings = plan
        .mappings()
        .iter()
        .flat_map(bray_codegen::CodegenMappings::constants)
        .filter(|mapping| {
            matches!(
                mapping.data().kind(),
                ConstantValueKind::String(text) if text.as_ref() == "shared literal"
            )
        })
        .collect::<Vec<_>>();

    let borrowed = mappings
        .iter()
        .copied()
        .find(|mapping| mapping.semantic_type() != mapping.representation())
        .unwrap_or_else(|| panic!("borrow representation must be materialized"));

    assert!(
        mappings.iter().any(|mapping| {
            mapping.value() == borrowed.value() && mapping.semantic_type() == mapping.representation()
        })
    );
}

#[test]
#[ignore = "tier:native"]
fn inlined_callee_parameter_remains_valid_across_blocks() {
    assert_source_emits_valid_native_units(
        concat!(
            "module app;\n",
            "func choose(pos value: i32) -> bool\n",
            "{\n",
            "    if value == 1 { return true; }\n",
            "    return false;\n",
            "}\n",
            "func entry(pos value: i32) -> bool\n",
            "{\n",
            "    return choose(value);\n",
            "}\n",
        ),
        crate::BuildConfiguration::Release,
    );
}

#[test]
#[ignore = "tier:native"]
fn borrowed_union_patterns_emit_valid_native_units() {
    assert_source_emits_valid_native_units(
        concat!(
            "module app;\n",
            "union Choice { First; Second; }\n",
            "func select(pos value: &Choice) -> bool\n",
            "{\n",
            "    match value\n",
            "    {\n",
            "        case .First { return true; }\n",
            "        case .Second { return false; }\n",
            "    }\n",
            "}\n",
        ),
        crate::BuildConfiguration::Development,
    );
}

#[test]
#[ignore = "tier:native"]
fn indexed_static_accesses_emit_valid_native_units() {
    assert_source_emits_valid_native_units(
        r#"trusted module app;

using core.atomic;
internal static VALUES: [core.atomic.Atomic<usize>; 1] = [
    core.atomic.initialize<usize>(7)
];
trusted func read() -> usize
{
    return core.atomic.load<usize, 0>(&VALUES[0]);
}
"#,
        crate::BuildConfiguration::Development,
    );
}

#[test]
#[ignore = "tier:native"]
fn aggregate_static_borrows_emit_valid_native_units_in_either_declaration_order() {
    let types = r#"
            module app;

            using core.atomic;
            struct Counter { value: core.atomic.Atomic<usize>; }
            struct Guard { count: usize; counter: &Counter; }
        "#;

    let counter = "static COUNTER: Counter = Counter { value = core.atomic.initialize<usize>(7) };";

    let guards = r#"
            static FIRST: Guard = Guard { count = 1, counter = &COUNTER };
            static SECOND: Guard = Guard { count = 2, counter = &COUNTER };
        "#;

    let root = r#"
            func read() -> usize
            {
                return FIRST.count + SECOND.count + core.atomic.load<usize, 0>(&COUNTER.value);
            }
        "#;

    for declarations in [
        format!("{guards}\n{counter}"),
        format!("{counter}\n{guards}"),
    ] {
        let source = format!("{types}\n{declarations}\n{root}");

        assert_source_emits_valid_native_units(&source, crate::BuildConfiguration::Development);
    }
}

#[test]
#[ignore = "tier:native"]
fn imported_aggregate_static_borrows_emit_valid_native_units() {
    let dependency = generic_dependency_from_fixture(
        true,
        false,
        GenericDependencyFixture {
            source: r#"
                    module templates;

                    using core.atomic;
                    struct Counter { value: core.atomic.Atomic<usize>; }
                    static COUNTER: Counter = Counter
                    {
                        value = core.atomic.initialize<usize>(7)
                    };
                "#,
            runtime_frames: &[],
            executable_templates: 1,
            platform_service: None,
        },
    );

    let source = r#"
            module app;
            using example.dependency.templates;
            struct Guard
            {
                count: usize;
                counter: &example.dependency.templates.Counter;
            }
            static FIRST: Guard = Guard
            {
                count = 1,
                counter = &example.dependency.templates.COUNTER
            };
            static SECOND: Guard = Guard
            {
                count = 2,
                counter = &example.dependency.templates.COUNTER
            };
            func read() -> usize
            {
                return FIRST.count + SECOND.count;
            }
        "#;

    let backend =
        Arc::new(bray_codegen_llvm::LlvmCodeGenerator::try_new().expect("fixture llvm code generator must be valid"));

    let registry = CodeGeneratorRegistry::try_new([Arc::clone(&backend) as Arc<dyn CodeGenerator>])
        .expect("fixture code generator registry must be valid");

    let codegen = CodegenConfiguration::try_new(registry, backend.identity().clone())
        .expect("fixture codegen configuration must be valid");

    let target = SelectedTarget::baseline();

    let request = CompilationRequest::with_options(
        crate::test_support::package_identity(),
        vec![crate::test_support::source_input(source, 0)],
        CompilationOptions::new(WorkerBudget::serial(), ProductKind::Library, target.clone()),
    )
    .with_dependency_interfaces([
        dependency,
        crate::test_support::runtime_standard_library_dependency(&target),
    ]);

    let compilation = crate::Compilation::load_with_codegen(request, codegen);

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:#?}",
        compilation.check_diagnostics()
    );

    let plan = development_native_plan(&compilation).expect("fixture product must reach native planning");

    assert!(generated_artifacts(&backend, &plan).iter().all(|artifact| !artifact.is_empty()));
}

#[test]
#[ignore = "tier:native"]
fn aggregate_static_relocation_preserves_native_export_names() {
    let source = r#"
            module app;
            @layout(c)
            struct Counter { value: usize; }
            struct Guard { count: usize; counter: &Counter; }
            static FIRST: Guard = Guard { count = 1, counter = &COUNTER };
            @symbol(name = "counter")
            static COUNTER: Counter = Counter { value = 7 };
            @symbol(name = "counter.unresolved")
            static OTHER: usize = 9;
            func read() -> usize
            {
                return FIRST.count + OTHER;
            }
        "#;

    let (backend, compilation) = codegen_compilation(source_request_with_runtime(
        &[source],
        CompilationOptions::new(WorkerBudget::serial(), ProductKind::Library, SelectedTarget::baseline()),
    ));

    let plan = development_native_plan(&compilation).expect("fixture product must reach native planning");

    let ir = generated_artifacts_of_kind(&backend, &plan, BackendArtifactKind::BackendIr);

    assert!(
        ir.iter()
            .any(|artifact| { String::from_utf8_lossy(artifact).contains("@counter.unresolved =") }),
        "the explicit native export must retain its exact symbol"
    );
}

#[test]
#[ignore = "tier:native"]
fn imports_request_their_symbol_version() {
    let source = r#"
            trusted module app;
            using core.memory;
            @link(name = "versioned")
            @symbol(name = "read", version = "V1")
            @abi(c)
            extern trusted func read() -> i32
                uses(foreign_call);
            @link(name = "versioned")
            @symbol(name = "state", version = "V2")
            extern trusted static STATE: i32;
            trusted func check() -> bool
                uses(foreign_call)
            {
                return trusted read() == 1 && core.memory.is_null<i32>(STATE);
            }
        "#;

    let target = SelectedTarget::for_native(bray_target::NativeTarget::X86_64LinuxGnu);

    let link = bray_symbols::NativeLinkRequirement::new(
        bray_base::NonEmptySharedStr::try_new("versioned").expect("fixture library name must be nonempty"),
        bray_symbols::NativeLinkKind::Dynamic,
    );

    let (backend, compilation) = codegen_compilation(source_request_with_runtime(
        &[source],
        CompilationOptions::new(WorkerBudget::serial(), ProductKind::Library, target).with_native_link_inputs([link]),
    ));

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:#?}",
        compilation.check_diagnostics()
    );

    let plan = development_native_plan(&compilation).expect("fixture product must reach native planning");

    let ir = generated_artifacts_of_kind(&backend, &plan, BackendArtifactKind::BackendIr)
        .iter()
        .map(|artifact| String::from_utf8_lossy(artifact).into_owned())
        .collect::<String>();

    assert!(ir.contains("@\"read@V1\"("), "{ir}");
    assert!(ir.contains("@\"state@V2\" ="), "{ir}");
}

#[test]
#[ignore = "tier:native"]
fn never_calls_in_typed_return_paths_emit_valid_native_units() {
    assert_source_emits_valid_native_units(
        r#"trusted module app;

using core.target;
trusted func terminate() -> never uses(intrinsic)
{
    trusted core.target.abort();
}
trusted func select(pos terminate_now: bool) -> u64
{
    if terminate_now
    {
        return terminate();
    }

    return 7;
}
"#,
        crate::BuildConfiguration::Development,
    );
}

/// Checks that a library emits native units when it instantiates the generic functions of another package.
fn assert_consumer_emits_native_units(provider: &'static str, executable_templates: usize, consumer: &str) {
    let dependency = generic_dependency_from_fixture(
        true,
        false,
        GenericDependencyFixture {
            source: provider,
            runtime_frames: &[],
            executable_templates,
            platform_service: None,
        },
    );

    let backend =
        Arc::new(bray_codegen_llvm::LlvmCodeGenerator::try_new().expect("fixture llvm code generator must be valid"));

    let registry = CodeGeneratorRegistry::try_new([Arc::clone(&backend) as Arc<dyn CodeGenerator>])
        .expect("fixture code generator registry must be valid");

    let codegen = CodegenConfiguration::try_new(registry, backend.identity().clone())
        .expect("fixture codegen configuration must be valid");

    let target = SelectedTarget::baseline();

    let request = CompilationRequest::with_options(
        crate::test_support::package_identity(),
        vec![crate::test_support::source_input(consumer, 0)],
        CompilationOptions::new(WorkerBudget::serial(), ProductKind::Library, target.clone()),
    )
    .with_dependency_interfaces([
        dependency,
        crate::test_support::runtime_standard_library_dependency(&target),
    ]);

    let compilation = crate::Compilation::load_with_codegen(request, codegen);

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:?}",
        compilation.check_diagnostics()
    );

    let plan = development_native_plan(&compilation).expect("fixture product must reach native planning");

    let artifacts = generated_artifacts(&backend, &plan);

    assert!(!artifacts.is_empty());
    assert!(artifacts.iter().all(|artifact| !artifact.is_empty()));
}

#[test]
#[ignore = "tier:native"]
fn imported_execution_guarantees_emit_native_units() {
    assert_consumer_emits_native_units(
        "module templates; func helper<T>() -> bool executes(pure, total) when(true) { ensures(result) } { return true; } func certified<T>() -> bool executes(pure, total) when(true) { ensures(result) } { return helper<T>(); }",
        2,
        "module app; using example.dependency.templates.certified; func root() -> bool executes(pure, total) when(true) { ensures(result) } { return example.dependency.templates.certified<bool>(); }",
    );
}

#[test]
#[ignore = "tier:native"]
fn imported_contract_assertions_check_the_predicates_of_the_consumer() {
    assert_consumer_emits_native_units(
        r#"
            module templates;

            trait Limit
            {
                predicate fits(value: u32);
                predicate small(value: &Self);
                predicate both(value: &Self) = small(value) && fits(3);
            }

            func check<T>(pos value: &T, pos count: u32)
                with(T: Limit)
                requires(assert(T(Limit).fits(count)), assert(T(Limit).both(value)))
            {
            }

            func pass<T>(pos value: &T, pos count: u32) with(T: Limit) { check(value, count); }
        "#,
        2,
        r#"
            module app;

            using example.dependency.templates;

            struct Small { size: u32; }

            impl SmallLimit = Small(example.dependency.templates.Limit)
            {
                predicate fits(value: u32) = value < 1234;
                predicate small(value: &Self) = value.size < 2345;
            }

            func caller(pos value: &Small, pos count: u32)
            {
                example.dependency.templates.pass(value, count);
                example.dependency.templates.check(value, count);
            }
        "#,
    );
}

#[test]
#[ignore = "tier:native"]
fn weakened_callable_execution_contract_emits_native_units() {
    assert_source_emits_valid_native_units(
        r#"
                module app;
                callable Strong = func() -> bool executes(pure, total);
                callable Plain = func() -> bool;

                func supplied() -> bool executes(pure, total)
                {
                    return true;
                }

                func root() -> bool
                {
                    let provided: Strong = supplied;
                    let weakened = provided as Plain;
                    return weakened();
                }
            "#,
        crate::BuildConfiguration::Development,
    );
}

#[test]
#[ignore = "tier:native"]
fn explicit_generic_tuple_expectations_reach_direct_callable_elements() {
    let _ = codegen_compilation(source_request_with_runtime(
        &[DIRECT_CALLABLE_TUPLE_INFERENCE_SOURCE],
        CompilationOptions::new(WorkerBudget::serial(), ProductKind::Library, SelectedTarget::baseline()),
    ));
}

#[test]
#[ignore = "tier:native"]
fn concrete_literal_array_length_reaches_native_codegen() {
    let source = r#"
            module app;
            struct Guard
            {
                id: i32;

                destruct() {}
            }
            func make_guard(pos id: i32) -> Guard
            {
                return Guard { id = id };
            }
            func main()
            {
                let guards = box([
                    [make_guard(1), make_guard(2)],
                    [make_guard(3), make_guard(4)],
                ]);
            }
        "#;

    let (backend, plan) = runtime_native_plan(source);

    let artifacts = generated_artifacts(&backend, &plan);

    assert!(!artifacts.is_empty());

    assert!(artifacts.iter().all(|artifact| !artifact.is_empty()));
}

#[test]
#[ignore = "tier:native"]
fn compile_only_emission_preserves_specialized_cleanup_mir() {
    let source = r#"
            module app;
            struct Guard {}
            impl Guard
            {
                finalize() {}
            }
            func dispose<T>(pos value: T) -> i32 with(disposable<T>())
            {
                return 7;
            }
            func main() -> i32
            {
                return dispose<[Guard; 2]>([Guard {}, Guard {}]);
            }
        "#;

    let (_, compilation) = codegen_compilation(source_request_with_runtime(
        &[source],
        CompilationOptions::new(WorkerBudget::serial(), ProductKind::Executable, SelectedTarget::baseline()),
    ));

    let archive = TemporaryFile::write("libbray_runtime.a", b"!<arch>\n");
    let runtime = runtime_artifact(&compilation, archive.path());
    let linker = test_linker();

    let plan = compilation
        .native_product_plan(
            test_product_identity(),
            crate::BuildConfiguration::Development,
            Some(runtime),
            [],
            Some((&linker, bray_linker::LinkedProductKind::Executable)),
        )
        .expect("generic cleanup native plan must prepare");

    let profile = compilation.selected_target().profile().clone();

    let name = bray_target::TargetOutputName::try_new(bray_target::TargetOutputKind::BackendIr, "", ".ll")
        .expect("backend IR output name must validate");

    let outputs = bray_target::TargetOutputDescription::try_new(profile.clone(), [name])
        .expect("backend IR outputs must validate");

    let destination = bray_testing::temporary_directory();

    let request = bray_emitter::EmissionRequest::try_new(
        test_product_identity(),
        ProductKind::Executable,
        plan.executable_host().cloned(),
        profile.identity().clone(),
        bray_emitter::RequestedArtifactDestination::FilesystemDirectory(destination.path().into()),
        [bray_emitter::RequestedArtifact::new(
            bray_emitter::ArtifactKind::BackendIr,
            bray_emitter::ArtifactRequirement::Required,
        )],
        bray_emitter::ReplacementPolicy::RequireAbsent,
    )
    .expect("compile-only request must validate");

    let linking = plan.link().expect("native plan must retain link inputs");

    let composed = crate::ProductEmissionInputs::new(&outputs)
        .with_native_codegen(&plan)
        .with_linking(&linker, linking);

    let error = compilation
        .emit_product(request.clone(), composed)
        .expect_err("compile-only requests must reject explicitly supplied linking");

    assert!(matches!(error.kind(), crate::ProductEmissionErrorKind::UnexpectedLinker));

    let outcome = compilation
        .emit_product(request, crate::ProductEmissionInputs::new(&outputs).with_native_codegen(&plan))
        .expect("compile-only emission must consume specialized cleanup MIR");

    assert!(matches!(outcome.status(), bray_emitter::EmissionStatus::Complete));

    assert_eq!(outcome.artifacts().artifacts().len(), plan.units().len());

    assert!(
        outcome
            .artifacts()
            .artifacts()
            .iter()
            .all(|artifact| artifact.id().kind() == bray_emitter::ArtifactKind::BackendIr)
    );
}

#[test]
#[ignore = "tier:native"]
fn tuple_destructuring_projects_each_initializer_field_once() {
    let (_, compilation) = codegen_compilation(source_request_with_runtime(
        &[concat!(
            "module app;\n",
            "func sum(pos value: (u64, u64)) -> u64\n",
            "{\n",
            "    let(first, second) = value;\n",
            "    return first + second;\n",
            "}\n",
        )],
        CompilationOptions::new(WorkerBudget::serial(), ProductKind::Library, SelectedTarget::baseline()),
    ));

    let lowered = compilation
        .lowered_unit(crate::test_support::source_function_body_key(&compilation, "sum"))
        .unwrap_or_else(|error| panic!("tuple destructuring must lower: {error:?}"));

    let mir = lowered
        .value()
        .as_ref()
        .and_then(bray_lowering::LoweredUnit::mir)
        .unwrap_or_else(|| panic!("tuple destructuring must produce MIR: {lowered:#?}"));

    let fields = mir
        .operations()
        .iter()
        .filter_map(|operation| match operation.kind() {
            MirOperationKind::Store {
                value: MirOperand::Copy(place) | MirOperand::Move(place),
                ..
            } => match place.projections() {
                [projection] => match projection.kind() {
                    MirProjectionKind::TupleField(field) => Some(*field),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        })
        .collect::<Vec<_>>();

    assert_eq!(fields, [0, 1]);
}

#[test]
#[ignore = "tier:native"]
fn returned_padded_tuple_destructuring_preserves_the_aggregate_payload() {
    let (backend, compilation) = codegen_compilation(source_request_with_runtime(
        &[r#"
module app;

@copy
@layout(c)
struct Records
{
    head: usize;
    tail: usize;
    count: usize;
}

func admit(pos records: Records) -> (u32, Records)
{
    return (7, records);
}

func update(pos records: Records) -> Records
{
    let (status, updated) = admit(records);

    assert(status == 7);
    return updated;
}
"#],
        CompilationOptions::new(WorkerBudget::serial(), ProductKind::Library, SelectedTarget::baseline()),
    ));

    let plan = development_native_plan(&compilation)
        .unwrap_or_else(|error| panic!("padded tuple source must realize: {error:?}"));

    let options = plan.options().with_optimization(OptimizationLevel::None);

    let artifacts = generated_artifacts_of_kind_with_options(&backend, &plan, BackendArtifactKind::BackendIr, &options);

    let ir = artifacts
        .iter()
        .map(|artifact| String::from_utf8_lossy(artifact))
        .collect::<Vec<_>>()
        .join("\n");

    assert!(ir.contains("alloca { i32, { i64, i64, i64"), "{ir}");
    assert!(ir.contains("@llvm.memmove"), "{ir}");

    assert!(
        ir.lines().any(|line| line.contains("getelementptr inbounds")
            && line.contains("<{ [8 x i8], i8 }>")
            && line.contains("i32 0, i32 1")),
        "the records payload must be addressed after tuple padding: {ir}"
    );
}

#[test]
#[ignore = "tier:native"]
fn packed_values_emit_valid_native_units() {
    assert_source_emits_valid_native_units(
        r#"
        module app;

        @layout(stable, pack = 1)
        struct Packet
        {
            tag: u8;
            mut value: u32;
        }

        @layout(stable, pack = 2)
        struct Envelope
        {
            tag: u8;
            packet: Packet;
            total: u64;
        }

        func read(pos packet: &Packet) -> u32 { return packet.value; }

        func write(pos packet: &mut Packet, pos value: u32) { packet.value = value; }

        func wrap(pos packet: Packet) -> Envelope
        {
            return Envelope { tag = 1, packet = packet, total = 2 };
        }

        func total(pos envelope: &Envelope) -> u64 { return envelope.total; }

        @layout(stable, pack = 1, tag = u32)
        union Shape
        {
            Empty;
            Sized(size: u32);
            Moved(tag: u8, packets: [Packet; 4]);
        }

        @layout(stable, pack = 1)
        struct Large
        {
            tag: u8;
            mut numbers: [u64; 4];
            mut shape: Shape;
        }

        func pick(pos large: &Large, pos index: usize) -> u64
            requires(index < 4)
        {
            return large.numbers[index];
        }

        func fill(pos large: &mut Large, pos numbers: [u64; 4])
        {
            large.numbers = numbers;
            large.numbers[1] = 3;
            large.numbers[2] += 1;
            large.shape = Shape.Sized(size = 7);
        }

        func size_of_shape(pos large: &Large) -> u32
        {
            match large.shape
            {
                case .Sized(size = size) { return size; }
                case .Moved(tag = _, packets = packets) { return packets[2].value; }
                case .Empty { return 0; }
            }
        }
        "#,
        crate::BuildConfiguration::Development,
    );
}

#[test]
#[ignore = "tier:native"]
fn packed_fields_are_read_and_written_without_assuming_alignment() {
    let source = r#"
        module app;

        @layout(stable, pack = 1)
        struct Packet
        {
            tag: u8;
            mut value: u32;
        }

        func read(pos packet: &Packet) -> u32 { return packet.value; }

        func write(pos packet: &mut Packet, pos value: u32) { packet.value = value; }
    "#;

    let (backend, compilation) = codegen_compilation(source_request_with_runtime(
        &[source],
        CompilationOptions::new(WorkerBudget::serial(), ProductKind::Library, SelectedTarget::baseline()),
    ));

    let plan = development_native_plan(&compilation).expect("fixture product must reach native planning");
    let ir = generated_artifacts_of_kind(&backend, &plan, BackendArtifactKind::BackendIr);

    let instructions = ir
        .iter()
        .flat_map(|artifact| String::from_utf8_lossy(artifact).lines().map(str::to_owned).collect::<Vec<_>>())
        .collect::<Vec<_>>();

    for access in ["load i32, ", "store i32 "] {
        assert!(
            instructions
                .iter()
                .any(|line| line.contains(access) && line.contains("align 1")),
            "{access}: {instructions:#?}"
        );
    }
}

#[test]
#[ignore = "tier:native"]
fn constant_slice_places_emit_valid_native_units() {
    for (ty, body) in [
        ("&[u8]", "return value[0];"),
        ("&[u8; 3]", "match value { case [first, ..] { return first; } }"),
        ("&[u8; 3]", "match value { case [.., last] { return last; } }"),
    ] {
        assert_source_emits_valid_native_units(
            &format!("module app; func read(pos value: {ty}) -> u8 {{ {body} }}"),
            crate::BuildConfiguration::Development,
        );
    }
}

#[test]
#[ignore = "tier:native"]
fn predicate_complement_preserves_the_declared_integer_width() {
    for (ty, bits) in [
        ("u8", 8),
        ("u16", 16),
        ("u32", 32),
        ("u64", 64),
        ("i8", 8),
        ("i16", 16),
        ("i32", 32),
        ("i64", 64),
    ] {
        let source = format!(
            r#"
            module app;

            const INVERTED_ZERO: {ty} = ~0;
            const INVERTED_ONE: {ty} = ~1;

            func check(pos value: {ty}) -> bool
                requires(assert(~value == INVERTED_ZERO), assert(~(value | 1) == INVERTED_ONE))
            {{
                return true;
            }}

            func caller(pos value: {ty}) -> bool
            {{
                return check(value);
            }}
        "#
        );

        let ir = library_ir(&source, bray_codegen::OptimizationLevel::None);

        assert!(ir.contains(&format!("xor i{bits} ")), "{ty}: {ir}");
        assert!(!ir.contains(&format!("xor i{} ", bits + 1)), "{ty}: {ir}");
    }
}

#[test]
#[ignore = "tier:native"]
fn predicate_power_handles_zero_and_one_bit_counts_without_full_width_shifts() {
    for maximum in [0, 1, 2, 64] {
        let source = format!(
            r#"
            module app;

            func check(pos base: u8, pos count: u8) -> bool
                requires(assert(count <= {maximum} && base ** count == base))
            {{
                return true;
            }}

            func caller(pos base: u8, pos count: u8) -> bool
            {{
                return check(base, count);
            }}
        "#
        );

        let ir = library_ir(&source, bray_codegen::OptimizationLevel::None);

        assert!(!ir.contains("lshr i1 "), "maximum {maximum}: {ir}");

        if maximum <= 1 {
            assert!(ir.contains("select i1 "), "maximum {maximum}: {ir}");
        }
    }
}

#[test]
#[ignore = "tier:native"]
fn predicate_signed_complement_preserves_exact_intermediates() {
    for (ty, bits, maximum) in [
        ("i8", 8, i64::from(i8::MAX)),
        ("i16", 16, i64::from(i16::MAX)),
        ("i32", 32, i64::from(i32::MAX)),
        ("i64", 64, i64::MAX),
    ] {
        let source = format!(
            r#"
            module app;

            const func check(pos value: {ty}) -> bool
                requires(assert(~(value + {maximum}) < 0), assert(~(-value) == value - 1))
            {{
                return true;
            }}

            const EXPECTED: bool = check(1);

            func caller(pos value: {ty}) -> bool
            {{
                return check(value);
            }}
        "#
        );

        let ir = library_ir(&source, bray_codegen::OptimizationLevel::None);

        assert!(ir.contains(&format!("xor i{} ", bits + 1)), "{ty}: {ir}");
        assert!(!ir.contains(&format!("xor i{bits} ")), "{ty}: {ir}");
    }
}

#[test]
#[ignore = "tier:native"]
fn closed_array_extents_reach_native_layout_and_cleanup() {
    let source = r#"
        module app;

        const BUFFER_CAPACITY: usize = 512;

        const func count(pos value: usize) -> usize
        {
            return value;
        }

        const func extent<const length: usize>() -> usize
        {
            return length;
        }

        const func retain<const length: usize>(
            pos values: [u8; extent<length + 1>()],
        ) -> [u8; extent<length + 1>()]
        {
            return values;
        }

        const PAIR: [u8; 2] = retain<1>([2, 3]);

        func sample() -> u8
        {
            let mut buffer: bytes<BUFFER_CAPACITY> = [0; BUFFER_CAPACITY];
            let pair: [u8; count(2)] = retain<1>(PAIR);

            buffer[0] = pair[1];

            return buffer[0];
        }
    "#;

    assert_source_emits_valid_native_units(source, crate::BuildConfiguration::Development);
}

#[test]
#[ignore = "tier:native"]
fn contract_assertions_call_methods_of_generic_types() {
    let items = r#"
        module app;

        struct Items<T> { values: &[T]; }

        struct Walk<T> { values: &[T]; mut index: usize; }

        trait Counted { const func amount() -> usize executes(pure, total); }

        impl Items<T> { const func as_slice() -> &[T] { return self.values; } }

        impl Items<T>(Counted)
        {
            const func amount() -> usize executes(pure, total) { return self.values.length(); }
        }

        impl WalkIterator = Walk<T>(Iterator)
        {
            type Element = &T;

            const mut func next() -> (&T)? borrows(self)
            {
                let index: usize = self.index;

                if index >= self.values.length() { return none; }

                self.index = index + 1;

                return &self.values[index];
            }
        }

        impl WalkFinite = Walk<T>(FiniteIterator) {}

        impl ItemsIterable = &Items<T>(Iterable)
        {
            type Element = &T;
            type Cursor = Walk<T>;

            const consume func iterate() -> Walk<T>
            {
                return Walk<T> { values = self.as_slice(), index = 0 };
            }
        }
    "#;

    for check in [
        "func check(pos values: &Items<i32>) requires(assert(values.as_slice().length() > 0)) {}",
        "func check(pos values: &Items<i32>) requires(assert(values(Counted).amount() > 0)) {}",
        "func check<S>(pos values: &S) with(S: Counted) requires(assert(values(Counted).amount() > 0)) {}",
        "predicate positive(values: &Items<i32>) = all({ each value in move values { yield value.* > 0; } });

        func check(pos values: &Items<i32>) requires(assert(positive(values = values))) {}",
    ] {
        let source = format!("{items} {check} func caller(pos values: &Items<i32>) {{ check(values); }}");
        let ir = library_ir(&source, bray_codegen::OptimizationLevel::None);

        assert!(ir.contains("define "), "{check}: {ir}");
    }
}

#[test]
#[ignore = "tier:native"]
fn contract_assertions_check_the_predicates_of_the_selected_implementation() {
    let source = r#"
        module app;

        trait Limit
        {
            predicate fits(value: u32);
            predicate small(value: &Self);
            predicate both(value: &Self) = small(value) && fits(3);
        }

        struct Small { size: u32; }

        impl SmallLimit = Small(Limit)
        {
            predicate fits(value: u32) = value < 1234;
            predicate small(value: &Self) = value.size < 2345;
        }

        struct Wrap<T> { item: T; }

        impl WrapLimit = Wrap<T>(Limit)
            with(T: Limit)
        {
            predicate fits(value: u32) = T(Limit).fits(value) && value > 3456;
            predicate small(value: &Self) = T(Limit).small(&value.item);
        }

        func check<T>(pos value: &T, pos count: u32)
            with(T: Limit)
            requires(assert(T(Limit).fits(count)), assert(T(Limit).both(value)))
        {
        }

        func pass<T>(pos value: &T, pos count: u32) with(T: Limit) { check(value, count); }

        func caller(pos value: &Wrap<Small>, pos count: u32) { pass(value, count); }
    "#;

    let ir = library_ir(source, bray_codegen::OptimizationLevel::None);

    for limit in ["1234", "2345", "3456"] {
        assert!(ir.contains(limit), "{limit}: {ir}");
    }
}
