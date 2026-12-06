// rust-style: allow(module-too-large, reason = "test-only compiler fixtures and query-key helpers share one crate-wide support surface")

// The integration test targets include the same public-API fixtures.
#[path = "../tests/support/fixtures.rs"]
mod fixtures;

pub(crate) use fixtures::{
    AWAIT_IN_SYNCHRONOUS_CALLABLE_SOURCE, NULL_POINTER_SOURCE, assert_expression_representation,
    compilation, compilation_with_options,
    compilation_with_sources_and_options, compilation_with_sources_and_worker_budget,
    compilation_with_sources_product_and_worker_budget, compilation_with_target_operations,
    diagnostic_at_call, diagnostic_kinds, lowered_mir, only_call_selection, package_identity,
    pattern_compilation, source_callable_body_key, source_callable_body_key_from_symbols,
    source_constant_value, source_function, source_function_body_key,
    source_function_lowering, source_function_storage_flow, source_input,
    source_inputs, source_symbol_body_key, source_trait_callable_fulfillment_body_key,
    source_trait_callable_member_body_key, source_type_callable_member_body_key, valid_key,
};

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

use bray_bound_tree::{BoundSourceAnchor, BoundUnitKey};
use bray_declarations::{DeclarationId, discover_source_unit_declarations};
use bray_package_interface::{
    InterfaceLanguageRevision, InterfaceValidationPolicy,
    test_support::EncodedSemanticTestInterface,
};
use bray_parser::parse_source_unit;
use bray_source::{
    SourceId, SourceIdentity, SourceInput, SourceOrigin, SourceSnapshot, SourceVersion,
};
use bray_symbols::{
    ModulePathKey, PackageIdentity, PackageVersion, SymbolKey, SymbolKind, SymbolOrigin,
    SymbolRootKey,
};

use crate::fact::{
    CompilationFactKey, FactCellTestEvent, FactCellTestObserver, FactEvaluationTestObserver,
};
use crate::{
    Compilation, CompilationOptions, CompilationRequest, DependencyInterfaceInput,
    PackageInterfaceExportRequest, WorkerBudget,
};

const FACT_OBSERVATION_TIMEOUT: Duration = Duration::from_secs(5);

/// A trusted caller of a callee that uses `foreign_call`. The caller does not inherit the capability.
pub(crate) const TRUSTED_CALLER_OF_FOREIGN_CALL_SOURCE: &str = r#"
trusted module app;

trusted func outer()
{
    inner();
}

trusted func inner()
    uses(foreign_call) {}
"#;

/// An async callable that requires blocking execution.
pub(crate) const BLOCKING_ASYNC_REQUIREMENT_SOURCE: &str = r#"
module app;

async func wait()
    requires(blocking_execution()) {}
"#;

/// Two callables with indistinguishable arms in one overload family.
pub(crate) const INDISTINGUISHABLE_OVERLOAD_ARMS_SOURCE: &str = r#"
module app;

func first(pos value: bool) {}

func second(pos value: bool) {}

overload choose =
{
    first,
    second,
}
"#;

/// A valid platform service implementation. It satisfies the closed `StandardOutputFlush` ABI shape
/// as the trusted C function `app.flush`.
pub(crate) const PLATFORM_FLUSH_IMPLEMENTATION_SOURCE: &str = r#"
trusted module app;

@layout(c)
internal struct PlatformStatus
{
    category: u32;
    reserved: u32;
    native_code: i64;
}

@abi(c)
trusted internal func flush() -> PlatformStatus
{
    return
    {
        category = 0,
        reserved = 0,
        native_code = 0
    };
}
"#;

pub(crate) const RUNTIME_MEMORY_SOURCE: &str = r#"trusted internal module std.runtime.memory;

using core.memory;

trusted func allocate(pos bytes: usize, pos align: usize) -> DataPointer<u8>
{
    return core.memory.null<u8>();
}

trusted func deallocate(
    pos pointer: DataPointer<u8>,
    pos bytes: usize,
    pos align: usize,
) -> unit
{
}
"#;

pub(crate) const RUNTIME_TEXT_SOURCE: &str = r#"trusted internal module std.runtime.text;

using core.memory;

internal struct OwnedText
{
    data: DataPointer<u8>;
    length: usize;
    owner: DataPointer<u8>;
}

internal struct ValidatedText
{
    valid: bool;
    text: OwnedText;
}

trusted internal func scalar_count(pos data: DataPointer<u8>, pos length: usize) -> usize
{
    return 0;
}

trusted internal func equals(
    pos left_data: DataPointer<u8>,
    pos left_length: usize,
    pos right_data: DataPointer<u8>,
    pos right_length: usize,
) -> bool
{
    return false;
}

trusted internal func scalar_at(pos data: DataPointer<u8>, pos length: usize, pos index: usize) -> u32?
{
    return none;
}

trusted internal func scalar_slice(
    pos data: DataPointer<u8>,
    pos length: usize,
    pos start: usize,
    pos end: usize,
) -> OwnedText
{
    return empty_text();
}

trusted internal func from_utf8(pos data: DataPointer<u8>, pos length: usize) -> ValidatedText
{
    return
    {
        valid = true,
        text = empty_text(),
    };
}

internal func empty_text() -> OwnedText
{
    let empty: DataPointer<u8> = core.memory.null<u8>();

    return
    {
        data = empty,
        length = 0,
        owner = empty,
    };
}
"#;

pub(crate) const RUNTIME_CHARACTER_SOURCE: &str = r#"trusted internal module std.runtime.character;

trusted internal func scalar_value(pos value: u32) -> u32
{
    return value;
}

trusted internal func from_scalar_value(pos value: u32) -> u32?
{
    let mut result: u32? = none;

    result = value;

    return result;
}

trusted internal func utf8_length(pos value: u32) -> usize
{
    return 1;
}

trusted internal func utf8_byte(pos value: u32, pos index: usize) -> u8
{
    return 0;
}

trusted internal func is_alphabetic(pos value: u32) -> bool
{
    return false;
}

trusted internal func is_numeric(pos value: u32) -> bool
{
    return false;
}

trusted internal func is_whitespace(pos value: u32) -> bool
{
    return false;
}
"#;

static RUNTIME_STANDARD_LIBRARY_DEPENDENCIES: OnceLock<
    Mutex<HashMap<crate::SelectedTarget, DependencyInterfaceInput>>,
> = OnceLock::new();

// The cache owns immutable snapshots. Each revised probe uses normal dependency invalidation.
pub(crate) type ProductionFixtureCache =
    OnceLock<Mutex<HashMap<crate::SelectedTarget, Arc<OnceLock<Compilation>>>>>;

pub(crate) fn production_fixture(
    fixtures: &ProductionFixtureCache,
    caller: &str,
    target: crate::SelectedTarget,
    build: impl FnOnce(&str, crate::SelectedTarget) -> Compilation,
) -> Compilation {
    let fixture = {
        let mut fixtures = fixtures
            .get_or_init(Mutex::default)
            .lock()
            .expect("production fixture cache must remain available");

        Arc::clone(fixtures.entry(target.clone()).or_default())
    };

    let baseline = fixture.get_or_init(|| {
        let compilation = build("module app;", target);

        // Parse and discover each unchanged source once, before publishing the snapshot.
        compilation.declaration_table_result();

        compilation
    });

    with_fixture_caller(baseline, caller)
}

/// Revise the caller while retaining the fixture's unchanged source inputs.
pub(crate) fn with_fixture_caller(baseline: &Compilation, caller: &str) -> Compilation {
    if caller == "module app;" {
        // Identical requests share completed query values, including production proofs.
        return baseline.clone();
    }

    with_fixture_callers(baseline, &[caller])
}

/// Revise independent probe sources together so they share one set of checked declarations.
pub(crate) fn with_fixture_callers(baseline: &Compilation, callers: &[&str]) -> Compilation {
    let (first, remaining) = callers.split_first().expect("a fixture revision has a caller source");

    let sources = baseline
        .sources()
        .iter()
        .enumerate()
        .map(|(index, source)| {
            source_input(
                if source.text() == "module app;" {
                    first
                } else {
                    source.text()
                },
                u32::try_from(index).expect("production source index must fit"),
            )
        })
        .chain(remaining.iter().enumerate().map(|(offset, caller)| {
            let index = baseline.sources().len() + offset;

            source_input(caller, u32::try_from(index).expect("production source index must fit"))
        }))
        .collect();

    baseline
        .updated_sources(sources)
        .expect("production probe snapshot must load")
}

pub(crate) struct FactTestGate {
    held_event: FactCellTestEvent,
    shared: Arc<(Mutex<FactTestGateState>, Condvar)>,
}

#[derive(Clone, Default)]
pub(crate) struct FactEvaluationLog {
    keys: Arc<Mutex<Vec<CompilationFactKey>>>,
}

impl FactEvaluationLog {
    pub(crate) fn observer(&self) -> FactEvaluationTestObserver {
        let keys = Arc::clone(&self.keys);

        FactEvaluationTestObserver::new(move |key| {
            keys.lock()
                .unwrap_or_else(|_| panic!("fact evaluation log must remain available"))
                .push(key.clone());
        })
    }

    pub(crate) fn keys(&self) -> BTreeSet<CompilationFactKey> {
        self.keys
            .lock()
            .unwrap_or_else(|_| panic!("fact evaluation log must remain available"))
            .iter()
            .cloned()
            .collect()
    }
}

#[derive(Default)]
struct FactTestGateState {
    computing: usize,
    waiting: usize,
    computed: usize,
    abandoned: usize,
    released: bool,
}

impl FactTestGate {
    pub(crate) fn holding(held_event: FactCellTestEvent) -> Self {
        Self {
            held_event,
            shared: Arc::new((Mutex::new(FactTestGateState::default()), Condvar::new())),
        }
    }

    pub(crate) fn observer(&self) -> FactCellTestObserver {
        let held_event = self.held_event;
        let shared = Arc::clone(&self.shared);

        FactCellTestObserver::new(move |event| {
            let (state, changed) = &*shared;

            let mut state = state
                .lock()
                .unwrap_or_else(|_| panic!("fact test gate must remain available"));

            state.record(event);
            changed.notify_all();

            while event == held_event && !state.released {
                state = changed
                    .wait(state)
                    .unwrap_or_else(|_| panic!("fact test gate must remain available"));
            }
        })
    }

    pub(crate) fn wait_until_observed(&self, event: FactCellTestEvent, count: usize) {
        let (state, changed) = &*self.shared;

        let state = state
            .lock()
            .unwrap_or_else(|_| panic!("fact test gate must remain available"));

        let waited = changed
            .wait_timeout_while(state, FACT_OBSERVATION_TIMEOUT, |state| {
                state.count(event) < count
            })
            .unwrap_or_else(|_| panic!("fact test gate must remain available"));

        if waited.0.count(event) < count {
            drop(waited.0);
            self.release();

            panic!("fact test event was not observed before the timeout");
        }
    }

    pub(crate) fn release(&self) {
        let (state, changed) = &*self.shared;

        let mut state = state
            .lock()
            .unwrap_or_else(|_| panic!("fact test gate must remain available"));

        state.released = true;
        changed.notify_all();
    }
}

impl FactTestGateState {
    fn record(&mut self, event: FactCellTestEvent) {
        match event {
            FactCellTestEvent::Computing => self.computing += 1,
            FactCellTestEvent::Waiting => self.waiting += 1,
            FactCellTestEvent::Computed => self.computed += 1,
            FactCellTestEvent::Abandoned(_) => self.abandoned += 1,
        }
    }

    const fn count(&self, event: FactCellTestEvent) -> usize {
        match event {
            FactCellTestEvent::Computing => self.computing,
            FactCellTestEvent::Waiting => self.waiting,
            FactCellTestEvent::Computed => self.computed,
            FactCellTestEvent::Abandoned(_) => self.abandoned,
        }
    }
}

pub(crate) fn profile_context() -> crate::CompilationProfileContext {
    crate::CompilationProfileContext {
        package: bray_profile::ProfileText::of(
            &PackageIdentity::try_new("test.package").expect("fixture package identity is valid"),
        ),
        product: bray_profile::ProfileText::key("test"),
        target: bray_profile::ProfileText::of(
            &bray_target::TargetIdentity::try_new("test-target")
                .expect("fixture target identity is valid"),
        ),
    }
}

pub(crate) fn package_version() -> PackageVersion {
    PackageVersion::try_new("1.0.0").unwrap_or_else(|| panic!("test package version must be valid"))
}

pub(crate) fn runtime_standard_library_dependency(
    target: &crate::SelectedTarget,
) -> DependencyInterfaceInput {
    let dependencies = RUNTIME_STANDARD_LIBRARY_DEPENDENCIES.get_or_init(Mutex::default);

    let mut dependencies = dependencies
        .lock()
        .unwrap_or_else(|_| panic!("runtime standard-library fixture cache must remain available"));

    if let Some(dependency) = dependencies.get(target) {
        return dependency.clone();
    }

    let dependency = build_runtime_standard_library_dependency(target.clone());

    dependencies.insert(target.clone(), dependency.clone());

    dependency
}

fn build_runtime_standard_library_dependency(
    target: crate::SelectedTarget,
) -> DependencyInterfaceInput {
    let package =
        PackageIdentity::try_new(bray_standard_library::PUBLIC_STANDARD_LIBRARY_PACKAGE_IDENTITY)
            .unwrap_or_else(|| panic!("standard-library package identity must be valid"));

    let product = bray_package_interface::InterfaceProductIdentity::try_new(
        bray_standard_library::PUBLIC_STANDARD_LIBRARY_PRODUCT_IDENTITY,
    )
    .unwrap_or_else(|| panic!("standard-library product identity must be valid"));

    let identity = bray_package_interface::PackageInterfaceIdentity::try_new(
        package.clone(),
        package_version(),
        product.clone(),
        bray_package_interface::InterfaceProductKind::Library,
        bray_standard_library::PUBLIC_STANDARD_LIBRARY_SURFACE_IDENTITY,
    )
    .unwrap_or_else(|| panic!("standard-library interface identity must be valid"));

    let export = PackageInterfaceExportRequest::new(identity, InterfaceLanguageRevision::new(0));

    let request = CompilationRequest::with_options(
        package.clone(),
        [
            RUNTIME_MEMORY_SOURCE,
            RUNTIME_TEXT_SOURCE,
            RUNTIME_CHARACTER_SOURCE,
        ]
        .into_iter()
        .enumerate()
        .map(|(index, source)| {
            source_input(
                source,
                u32::try_from(index)
                    .unwrap_or_else(|_| panic!("runtime source identity must fit u32")),
            )
        })
        .collect(),
        CompilationOptions::new(
            WorkerBudget::serial(),
            bray_symbols::ProductKind::Library,
            target,
        ),
    )
    .with_standard_library_source_authority()
    .with_package_interface_export(export);

    let compilation = Compilation::load(request)
        .unwrap_or_else(|error| panic!("runtime standard-library fixture must load: {error:?}"));

    assert!(
        compilation.check_diagnostics().is_empty(),
        "runtime standard-library fixture diagnostics: {:#?}",
        compilation.check_diagnostics(),
    );

    let bundle = compilation
        .package_interface_export_bundle()
        .and_then(|bundle| bundle.as_ref().ok())
        .unwrap_or_else(|| panic!("runtime standard-library fixture must export"));

    let interface =
        bray_package_interface::encode_package_interface(bundle).unwrap_or_else(|error| {
            panic!("runtime standard-library interface must encode: {error:?}")
        });

    let policy = InterfaceValidationPolicy::new(InterfaceLanguageRevision::new(0));

    let validated =
        bray_package_interface::ValidatedPackageInterface::try_new(interface.bytes(), policy)
            .unwrap_or_else(|error| {
                panic!("runtime standard-library interface must validate: {error:?}")
            });

    let implementation = bray_package_interface::PackageImplementationArtifact::try_new(
        &validated,
        bundle.surface(),
        bundle.semantics(),
        bundle.implementation_configuration().clone(),
        [],
        bundle.executable_templates().iter().cloned(),
        [],
        [],
        bray_package_interface::InterfaceValidationLimits::default(),
    )
    .unwrap_or_else(|error| {
        panic!("runtime standard-library implementation must encode: {error:?}")
    });

    DependencyInterfaceInput::new(
        package,
        product,
        "std.brayi",
        interface.shared_bytes(),
        policy,
    )
    .with_implementation_artifact("std.brayimpl", Arc::new(implementation))
}

pub(crate) fn compilation_with_target_profile(
    source: &str,
    profile: bray_target::TargetProfile,
) -> Compilation {
    compilation_with_sources_and_target_profile(&[source], profile)
}

pub(crate) fn compilation_with_sources_and_target_profile(
    sources: &[&str],
    profile: bray_target::TargetProfile,
) -> Compilation {
    let baseline = crate::SelectedTarget::baseline();

    let options = CompilationOptions::new(
        WorkerBudget::serial(),
        bray_symbols::ProductKind::Library,
        crate::SelectedTarget::new(profile, baseline.runtime_abi()),
    );

    compilation_with_sources_and_options(sources, options)
}

pub(crate) fn compilation_with_dependencies(
    source: &str,
    dependencies: impl IntoIterator<Item = DependencyInterfaceInput>,
) -> Compilation {
    let request = CompilationRequest::new(package_identity(), vec![source_input(source, 0)])
        .with_dependency_interfaces(dependencies);

    match Compilation::load(request) {
        Ok(compilation) => compilation,
        Err(error) => panic!("test compilation must load: {error:?}"),
    }
}

pub(crate) fn encoded_semantic_dependency(
    fixture: &EncodedSemanticTestInterface,
) -> DependencyInterfaceInput {
    DependencyInterfaceInput::new(
        fixture.package.clone(),
        fixture.product.clone(),
        "dependency.brayi",
        Arc::<[u8]>::from(fixture.bytes.clone()),
        InterfaceValidationPolicy::new(InterfaceLanguageRevision::new(0)),
    )
}

pub(crate) fn compilation_with_product(
    source: &str,
    product_kind: bray_symbols::ProductKind,
) -> Compilation {
    compilation_with_sources_product_and_worker_budget(
        &[source],
        product_kind,
        WorkerBudget::serial(),
    )
}

/// Returns the symbol graph of a compilation whose symbols build.
pub(crate) fn symbol_graph(compilation: &Compilation) -> &bray_symbols::SymbolGraph {
    compilation
        .symbol_graph()
        .unwrap_or_else(|error| panic!("test symbol graph must build: {error:?}"))
}

/// Lowers a source function without errors and returns the type of its first parameter.
pub(crate) fn source_function_parameter_type(
    compilation: &Compilation,
    name: &str,
) -> bray_symbols::TypeId {
    let lowered = compilation
        .lowered_unit(source_function_body_key(compilation, name))
        .unwrap_or_else(|error| panic!("fixture `{name}` must lower: {error:?}"));

    assert!(!lowered.diagnostics().has_errors(), "{name}: {lowered:#?}");

    lowered_mir(&lowered)
        .storages()
        .iter()
        .find(|storage| matches!(storage.kind(), bray_ir::MirStorageKind::Parameter(0)))
        .unwrap_or_else(|| panic!("fixture `{name}` must retain its first parameter"))
        .ty()
}

pub(crate) fn source_module_function_body_key(
    compilation: &Compilation,
    module: &[&str],
    name: &str,
) -> BoundUnitKey {
    let symbols = compilation.symbol_graph().expect("source function declarations are available");

    let function = symbols.functions().iter().find(|function| {
        let symbol = function.id().into();

        function.origin() == SymbolOrigin::Source
            && symbols.member_name(symbol).is_some_and(|member| member.as_str() == name)
            && symbols.containing_module(symbol).is_some_and(|owner| {
                owner.path().segments().eq(module.iter().copied())
            })
    }).unwrap_or_else(|| panic!("source module {module:?} has no function {name}"));

    source_symbol_body_key(compilation, symbols, function.id().into())
}

pub(crate) fn source_named_trait_callable_fulfillment_body_key(
    compilation: &Compilation,
    implementation_name: &str,
    member_name: &str,
) -> BoundUnitKey {
    let symbols = compilation
        .symbol_graph()
        .unwrap_or_else(|error| panic!("symbol graph must be available: {error:?}"));

    let implementation = symbols
        .named_trait_implementations()
        .iter()
        .find(|implementation| {
            implementation.origin() == SymbolOrigin::Source
                && symbols
                    .member_name(implementation.id().into())
                    .is_some_and(|name| name.as_str() == implementation_name)
        })
        .unwrap_or_else(|| {
            panic!("source named trait implementation {implementation_name} must exist")
        });

    let member = symbols
        .trait_callable_fulfillments()
        .iter()
        .find(|member| {
            member.origin() == SymbolOrigin::Source
                && symbols.containing_symbol(member.id().into()) == Some(implementation.id().into())
                && symbols
                    .member_name(member.id().into())
                    .is_some_and(|name| name.as_str() == member_name)
        })
        .unwrap_or_else(|| {
            panic!(
                "source trait callable fulfillment {implementation_name}.{member_name} must exist"
            )
        });

    source_symbol_body_key(compilation, symbols, member.id().into())
}

pub(crate) fn callable_body_key(declaration: u32) -> BoundUnitKey {
    valid_key(BoundUnitKey::callable_body(
        symbol_key(SymbolKind::Function, declaration),
        source_anchor(),
    ))
}

fn source_anchor() -> BoundSourceAnchor {
    let snapshot = match SourceSnapshot::new(
        SourceId::new(0),
        SourceIdentity::new(0),
        SourceOrigin::virtual_source("compilation-test"),
        SourceVersion::new(1),
        "module example;",
    ) {
        Ok(snapshot) => snapshot,
        Err(error) => panic!("test source must be representable: {error:?}"),
    };

    let syntax = parse_source_unit(&snapshot);
    let declarations = discover_source_unit_declarations(syntax.source_unit());

    let [module] = declarations.chunk().module_parts() else {
        panic!("test source must produce one module part");
    };

    BoundSourceAnchor::new(module.syntax_anchor(), SourceVersion::new(1))
}

fn symbol_key(kind: SymbolKind, declaration: u32) -> SymbolKey {
    let Some(package) = PackageIdentity::try_new("example.package") else {
        panic!("test package identity must be valid");
    };

    let Some(path) = ModulePathKey::try_new(["example"]) else {
        panic!("test module path must be valid");
    };

    let owner = SymbolKey::module(SymbolRootKey::Package(package), path);

    let Some(key) = SymbolKey::source_declaration(owner, kind, DeclarationId::new(declaration))
    else {
        panic!("test declaration kind must be source-declared");
    };

    key
}

/// Loads the production standard-library source for focused body checks.
pub(crate) fn production_standard_library_compilation(
    target: crate::SelectedTarget,
    caller: &str,
) -> Compilation {
    static FIXTURES: ProductionFixtureCache = OnceLock::new();

    production_fixture(&FIXTURES, caller, target, build_production_standard_library)
}

/// Loads all Bray sources beneath the selected production roots in stable path order.
pub(crate) fn production_source_inputs(roots: &[&str], caller: &str) -> Vec<SourceInput> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut pending = roots.iter().map(|path| root.join(path)).collect::<Vec<_>>();
    let mut paths = Vec::new();

    while let Some(path) = pending.pop() {
        let metadata = path.metadata().expect("production source path exists");

        if metadata.is_dir() {
            pending.extend(std::fs::read_dir(path)
                .expect("production source directory is readable")
                .map(|entry| entry.expect("production source entry is readable").path()));
        } else if path.extension().is_some_and(|extension| extension == "bray") {
            paths.push(path);
        }
    }

    paths.sort();

    let mut sources: Vec<_> = paths
        .iter()
        .enumerate()
        .map(|(index, path)| {
            source_input(
                &std::fs::read_to_string(path).expect("production source is readable"),
                u32::try_from(index).expect("source count fits"),
            )
        })
        .collect();

    sources.push(source_input(
        caller,
        u32::try_from(paths.len()).expect("source count fits"),
    ));

    sources
}

/// Supplies native declarations used by the production source fixtures.
pub(crate) fn production_native_link_inputs(
    extra: impl IntoIterator<Item = &'static str>,
) -> impl Iterator<Item = bray_symbols::NativeLinkRequirement> {
    ["c", "pthread", "dl", "Kernel32"].into_iter().chain(extra).map(|name| {
        bray_symbols::NativeLinkRequirement::new(
            bray_base::NonEmptySharedStr::try_new(name).expect("production native library name is nonempty"),
            if name == "dl" { bray_symbols::NativeLinkKind::Dynamic }
            else { bray_symbols::NativeLinkKind::System },
        )
    })
}

fn build_production_standard_library(caller: &str, target: crate::SelectedTarget) -> Compilation {
    let sources = production_source_inputs(&["standard-library/std/src"], caller);

    let options = crate::CompilationOptions::new(
        crate::WorkerBudget::serial(),
        bray_symbols::ProductKind::Library,
        target,
    )
    .with_native_link_inputs(production_native_link_inputs([]));

    Compilation::load(
        CompilationRequest::with_options(
            PackageIdentity::try_new("std").expect("fixture package identity must be valid"),
            sources,
            options,
        )
        .with_standard_library_source_authority(),
    )
    .expect("production standard-library sources load")
}

pub(crate) fn finite_iterator_source(step: &str) -> String {
    format!(
        r#"
                module api;

                struct Items
                {{
                    count: u32;
                }}

                struct Cursor
                {{
                    mut remaining: u32;
                }}

                impl ItemsIterable = &Items(Iterable)
                {{
                    type Element = bool;
                    type Cursor = api.Cursor;

                    consume func iterate() -> api.Cursor
                    {{
                        return api.Cursor {{ remaining = self.count }};
                    }}
                }}

                impl CursorIterator = Cursor(Iterator)
                {{
                    type Element = bool;

                    mut func next() -> bool?
                    {{
                        if self.remaining == 0
                        {{
                            return none;
                        }}

                        {step}
                    }}
                }}

                predicate every(value: Items) = all(value);

                func root(pos value: Items)
                    requires(every(value = value))
                {{
                }}
                "#
    )
}

pub(crate) fn assert_boolean_constants(compilation: &Compilation, expected: &[(&str, bool)]) {
    let graph = compilation
        .symbol_graph()
        .expect("constant symbols must publish");

    let values = compilation
        .semantic_value_store()
        .expect("constant values must publish");

    for (name, expected) in expected {
        let constant = graph
            .constants()
            .iter()
            .find(|constant| {
                graph
                    .member_name(constant.id().into())
                    .is_some_and(|member| member.as_str() == *name)
            })
            .expect("expected source constant must exist");

        let definition = bray_symbols::AnyConstantDefinitionId::Constant(constant.id());

        let owner = bray_symbols::GenericOwnerId::try_new(definition.into_any())
            .expect("constant retains its generic owner");

        let substitution = bray_symbols::GenericSubstitutionData::try_new(owner, [], [])
            .expect("constant has no generic arguments");

        let substitution = values
            .intern_generic_substitution(substitution)
            .expect("non-generic constant has an empty substitution");

        let result = compilation
            .constant_instance(bray_symbols::ConstantInstanceKey::new(
                definition,
                substitution,
                None,
            ))
            .expect("constant instance must evaluate");

        assert!(
            result.diagnostics().is_empty(),
            "{name}: {:#?}",
            result.diagnostics()
        );

        assert_eq!(
            values.constant_value_data(result.value().value()).kind(),
            &bray_symbols::ConstantValueKind::Boolean(*expected),
            "{name}"
        );
    }
}

#[cfg(test)]
mod fixture_tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Barrier, OnceLock};

    use super::{
        ProductionFixtureCache, production_fixture, source_function_body_key, source_input,
    };
    use crate::{
        Compilation, CompilationOptions, CompilationRequest, SelectedTarget, WorkerBudget,
    };

    fn build(caller: &str, target: SelectedTarget) -> Compilation {
        let request = CompilationRequest::with_options(
            super::package_identity(),
            vec![
                source_input(caller, 0),
                source_input(
                    r#"
                module dependency;

                func unchanged() -> i32
                {
                    return 1;
                }
            "#,
                    1,
                ),
            ],
            CompilationOptions::new(
                WorkerBudget::serial(),
                bray_symbols::ProductKind::Library,
                target,
            ),
        );

        Compilation::load(request).expect("fixture input")
    }

    #[test]
    fn revised_probes_share_syntax_and_keep_diagnostics_isolated() {
        let fixtures: ProductionFixtureCache = OnceLock::new();
        let target = SelectedTarget::baseline();
        let constructions = AtomicUsize::new(0);

        let counted_build = |caller: &str, target: SelectedTarget| {
            constructions.fetch_add(1, Ordering::Relaxed);

            build(caller, target)
        };

        let barrier = Barrier::new(2);

        let (first, second) = std::thread::scope(|scope| {
            let first = scope.spawn(|| {
                barrier.wait();

                production_fixture(&fixtures, "module app;", target.clone(), &counted_build)
            });

            let second = scope.spawn(|| {
                barrier.wait();

                production_fixture(&fixtures, "module app;", target.clone(), &counted_build)
            });

            (
                first.join().expect("first fixture caller"),
                second.join().expect("second fixture caller"),
            )
        });

        assert_eq!(constructions.load(Ordering::Relaxed), 1);

        let key = source_function_body_key(&first, "unchanged");
        let bound = first.bound_unit(key.clone()).expect("base bound unit");

        assert!(Arc::ptr_eq(
            &bound,
            &second.bound_unit(key).expect("shared bound unit")
        ));

        let invalid = production_fixture(
            &fixtures,
            r#"
            module app;

            func probe() -> i32
            {
                return missing;
            }
        "#,
            target.clone(),
            &counted_build,
        );

        assert!(invalid.check_diagnostics().has_errors());
        assert!(!first.check_diagnostics().has_errors());

        let revised = production_fixture(
            &fixtures,
            r#"
            module app;

            func probe() -> i32
            {
                return 2;
            }
        "#,
            target,
            &counted_build,
        );

        assert!(!revised.check_diagnostics().has_errors());

        assert!(std::ptr::eq(
            first
                .source_unit_syntax(bray_source::SourceId::new(1))
                .expect("base syntax"),
            revised
                .source_unit_syntax(bray_source::SourceId::new(1))
                .expect("reused syntax"),
        ));

        assert_eq!(constructions.load(Ordering::Relaxed), 1);

        let windows = production_fixture(
            &fixtures,
            "module app;",
            SelectedTarget::for_native(bray_target::NativeTarget::X86_64WindowsMsvc),
            &counted_build,
        );

        assert_eq!(constructions.load(Ordering::Relaxed), 2);

        assert_ne!(
            first.options().selected_target(),
            windows.options().selected_target()
        );
    }
}

pub(crate) fn diagnostic_source_fragments(
    compilation: &Compilation,
    diagnostics: &bray_diagnostics::DiagnosticBag,
) -> Vec<(bray_source::SourceSpan, String)> {
    diagnostics
        .iter()
        .flat_map(|diagnostic| {
            diagnostic
                .primary_span()
                .into_iter()
                .chain(diagnostic.labels().iter().map(|label| label.span()))
        })
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .map(|span| {
            let source = compilation
                .source(span.source_id())
                .expect("test diagnostic source must exist");

            let text = source
                .text_slice(span.range())
                .expect("test diagnostic span must belong to its source");

            (span, text.to_owned())
        })
        .collect()
}

/// Provider declarations for address fields that keep independent origins. The caller supplies the
/// module header.
pub(crate) const FIELD_ORIGIN_ADDRESS_DECLARATIONS: &str = r#"
using core.memory;

struct Addresses
{
    mut left: DataPointer<u32>;
    mut right: DataPointer<u32>;
}

func empty() -> Addresses
{
    return
    {
        left = core.memory.null<u32>(),
        right = core.memory.null<u32>()
    };
}

trusted func set(pos values: &mut Addresses, pos left: &u32, pos right: &u32)
    ensures(
        trusted core.memory.valid_read<u32>(pointer = values.left, count = 1),
        trusted core.memory.valid_read<u32>(pointer = values.right, count = 1)
    )
{
    values.left = core.memory.address_of<u32>(left);
    values.right = core.memory.address_of<u32>(right);
}

func observe(pos pointer: DataPointer<u32>)
    requires(trusted core.memory.valid_read<u32>(pointer = pointer, count = 1)) {}

impl Addresses
{
    trusted mut func set(pos left: &u32, pos right: &u32)
        ensures(
            trusted core.memory.valid_read<u32>(pointer = self.left, count = 1),
            trusted core.memory.valid_read<u32>(pointer = self.right, count = 1)
        )
    {
        set(&mut self, left, right);
    }
}

trusted func produce(pos left: &u32, pos right: &u32) -> Addresses
    ensures(
        trusted core.memory.valid_read<u32>(pointer = result.left, count = 1),
        trusted core.memory.valid_read<u32>(pointer = result.right, count = 1)
    )
{
    return
    {
        left = core.memory.address_of<u32>(left),
        right = core.memory.address_of<u32>(right)
    };
}

trusted func copy_owned(pos values: &mut Addresses, pos sources: Addresses)
    requires(
        trusted core.memory.valid_read<u32>(pointer = sources.left, count = 1),
        trusted core.memory.valid_read<u32>(pointer = sources.right, count = 1)
    )
    ensures(
        trusted core.memory.valid_read<u32>(pointer = values.left, count = 1),
        trusted core.memory.valid_read<u32>(pointer = values.right, count = 1)
    )
{
    values.left = sources.left;
    values.right = sources.right;
}

trusted func copy_borrowed(pos values: &mut Addresses, pos sources: &Addresses)
    requires(
        trusted core.memory.valid_read<u32>(pointer = sources.left, count = 1),
        trusted core.memory.valid_read<u32>(pointer = sources.right, count = 1)
    )
    ensures(
        trusted core.memory.valid_read<u32>(pointer = values.left, count = 1),
        trusted core.memory.valid_read<u32>(pointer = values.right, count = 1)
    )
{
    values.left = sources.left;
    values.right = sources.right;
}

trusted func copy_from(pos sources: &Addresses) -> Addresses
    requires(
        trusted core.memory.valid_read<u32>(pointer = sources.left, count = 1),
        trusted core.memory.valid_read<u32>(pointer = sources.right, count = 1)
    )
    ensures(
        trusted core.memory.valid_read<u32>(pointer = result.left, count = 1),
        trusted core.memory.valid_read<u32>(pointer = result.right, count = 1)
    )
{
    return
    {
        left = sources.left,
        right = sources.right
    };
}

trusted func derive_owned(pos values: &mut Addresses, pos sources: Addresses)
    requires(
        trusted core.memory.valid_read<u32>(pointer = sources.left, count = 1),
        trusted core.memory.valid_read<u32>(pointer = sources.right, count = 1)
    )
    ensures(
        trusted core.memory.valid_read<u32>(pointer = values.left, count = 1),
        trusted core.memory.valid_read<u32>(pointer = values.right, count = 1)
    )
{
    values.left = core.memory.offset<u32>(sources.left, elements = 0);
    values.right = core.memory.offset<u32>(sources.right, elements = 0);
}

trusted func derive_borrowed(pos values: &mut Addresses, pos sources: &Addresses)
    requires(
        trusted core.memory.valid_read<u32>(pointer = sources.left, count = 1),
        trusted core.memory.valid_read<u32>(pointer = sources.right, count = 1)
    )
    ensures(
        trusted core.memory.valid_read<u32>(pointer = values.left, count = 1),
        trusted core.memory.valid_read<u32>(pointer = values.right, count = 1)
    )
{
    values.left = core.memory.offset<u32>(sources.left, elements = 0);
    values.right = core.memory.offset<u32>(sources.right, elements = 0);
}
"#;

/// Provider declarations for address sources that are mutated and transferred. The caller supplies
/// the module header.
pub(crate) const MUTATED_ADDRESS_SOURCE_DECLARATIONS: &str = r#"
using core.memory;

struct Addresses
{
    mut pointer: DataPointer<u32>;
}

func empty() -> Addresses
{
    return
    {
        pointer = core.memory.null<u32>()
    };
}

trusted func produce(pos payload: &u32) -> Addresses
    ensures(trusted core.memory.valid_read<u32>(pointer = result.pointer, count = 1))
{
    return
    {
        pointer = core.memory.address_of<u32>(payload)
    };
}

trusted func transfer(pos destination: &mut Addresses, pos source: &mut Addresses)
    requires(trusted core.memory.valid_read<u32>(pointer = source.pointer, count = 1))
    ensures(trusted core.memory.valid_read<u32>(pointer = destination.pointer, count = 1))
{
    destination.pointer = source.pointer;
    source.pointer = core.memory.null<u32>();
}

trusted func take(pos source: &mut Addresses) -> Addresses
    requires(trusted core.memory.valid_read<u32>(pointer = source.pointer, count = 1))
    ensures(trusted core.memory.valid_read<u32>(pointer = result.pointer, count = 1))
{
    let pointer = source.pointer;

    source.pointer = core.memory.null<u32>();

    return
    {
        pointer = pointer
    };
}

func observe(pos pointer: DataPointer<u32>)
    requires(trusted core.memory.valid_read<u32>(pointer = pointer, count = 1)) {}

impl Addresses
{
    trusted mut func take() -> Addresses
        requires(trusted core.memory.valid_read<u32>(pointer = self.pointer, count = 1))
        ensures(trusted core.memory.valid_read<u32>(pointer = result.pointer, count = 1))
    {
        return take(&mut self);
    }

    trusted mut func receive(pos source: &mut Addresses)
        requires(trusted core.memory.valid_read<u32>(pointer = source.pointer, count = 1))
        ensures(trusted core.memory.valid_read<u32>(pointer = self.pointer, count = 1))
    {
        transfer(&mut self, source);
    }
}
"#;
