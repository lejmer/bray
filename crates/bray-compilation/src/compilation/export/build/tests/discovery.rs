use std::sync::Arc;

use bray_compiler_known::CompilerKnownDeclarationKey;
use bray_package_interface::{InterfaceConstantValueKind, InterfaceSymbolReference, encode_package_interface};
use bray_symbols::{
    ExternalSymbolKey, IntegerConstant, ModulePathKey, PackageIdentity, ProductKind, SymbolKey, SymbolKind, SymbolName,
};

use crate::{Compilation, CompilationProfileConfiguration, CompilationProfileMode, WorkerBudget};

use super::fixtures::{
    DISABLED_TARGET_GATED_MODULE, compilation, compilation_from_sources, compilation_from_sources_for_product,
    compilation_from_sources_for_product_with_platform_services_and_worker_budget, export,
};

#[test]
#[ignore = "tier:proof"]
fn export_reuses_resolved_contracts_after_the_query_cache_working_set() {
    use std::fmt::Write;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use bray_symbols::SymbolQueryKind;

    use crate::fact::{CompilationFactKey, FactEvaluationTestObserver};

    let mut source = String::from("module api;\n");
    let count = 4_100;

    for index in 0..count {
        writeln!(
            source,
            r#"
            func item{index}()
            {{
            }}
            "#,
        )
        .expect("fixture source must be constructed");
    }

    let unchecked = compilation(&source);
    let checked = compilation(&source);
    let evaluations = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&evaluations);

    unchecked
        .state
        .fact_runtime
        .set_test_observer(FactEvaluationTestObserver::new(move |key| {
            if matches!(key, CompilationFactKey::Symbol(query)
                if query.kind() == SymbolQueryKind::CallableContracts)
            {
                observed.fetch_add(1, Ordering::SeqCst);
            }
        }))
        .expect("fixture task observer must be installed");

    let bundle = export(&unchecked);

    assert_eq!(bundle.semantics().callable_contracts().len(), count);
    assert_eq!(evaluations.load(Ordering::SeqCst), count);

    let dependencies = unchecked
        .state
        .fact_runtime
        .dependencies(&CompilationFactKey::PackageInterfaceExportBundle)
        .expect("fixture `dependencies` call must succeed")
        .expect("successful fixture query must contain its expected result");

    assert_eq!(
        dependencies
            .iter()
            .filter(|key| matches!(
                key, CompilationFactKey::Symbol(query)
                    if query.kind() == SymbolQueryKind::CallableContracts
            ))
            .count(),
        count
    );

    let checked_evaluations = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&checked_evaluations);

    checked
        .state
        .fact_runtime
        .set_test_observer(FactEvaluationTestObserver::new(move |key| {
            if matches!(key, CompilationFactKey::Symbol(query)
            if query.kind() == SymbolQueryKind::CallableContracts)
            {
                observed.fetch_add(1, Ordering::SeqCst);
            }
        }))
        .expect("fixture task observer must be installed");

    assert!(checked.check_diagnostics().is_empty());
    assert_eq!(checked_evaluations.load(Ordering::SeqCst), count);

    let checked_bundle = export(&checked);

    assert_eq!(checked_evaluations.load(Ordering::SeqCst), count);
    assert_eq!(bundle, checked_bundle);

    assert_eq!(
        encode_package_interface(bundle)
            .expect("fixture package interface must encode")
            .bytes(),
        encode_package_interface(checked_bundle)
            .expect("fixture package interface must encode")
            .bytes()
    );

    let dependencies = checked
        .state
        .fact_runtime
        .dependencies(&CompilationFactKey::PackageInterfaceExportBundle)
        .expect("fixture `dependencies` call must succeed")
        .expect("successful fixture query must contain its expected result");

    assert_eq!(
        dependencies
            .iter()
            .filter(|key| matches!(
                key, CompilationFactKey::Symbol(query)
                    if query.kind() == SymbolQueryKind::CallableContracts
            ))
            .count(),
        count
    );
}

#[test]
fn module_only_library_exports_are_cached_on_demand() {
    let compilation = compilation(
        r#"
            module app;
        "#,
    );

    assert!(compilation.state.package_interface_export_bundle.get().is_none());

    let first = export(&compilation);
    let second = export(&compilation);

    assert!(std::ptr::eq(first, second));
    assert_eq!(first.surface().symbols().symbols().len(), 2);

    assert!(compilation.state.package_interface_export_bundle.get().is_some());
}

#[test]
fn library_interfaces_exclude_test_only_block_module_suffixes() {
    let compilation = compilation(
        r#"
            module net;

            func parse_packet()
            {
            }

            @test
            module net.tests
            {
                @test
                func parses_minimal_packet()
                {
                }
            }
        "#,
    );

    let bundle = export(&compilation);

    let package = ExternalSymbolKey::package(
        PackageIdentity::try_new("example.package").unwrap_or_else(|| panic!("test package identity must be valid")),
    );

    let production_module = ExternalSymbolKey::module(
        package.clone(),
        ModulePathKey::try_new(["net"]).unwrap_or_else(|_| panic!("production module path must be valid")),
    )
    .unwrap_or_else(|| panic!("production module key must be valid"));

    let production_function = ExternalSymbolKey::named(
        production_module,
        SymbolKind::Function,
        SymbolName::try_new("parse_packet").unwrap_or_else(|| panic!("production function name must be valid")),
    )
    .unwrap_or_else(|| panic!("production function key must be valid"));

    let test_module = ExternalSymbolKey::module(
        package,
        ModulePathKey::try_new(["net", "tests"]).unwrap_or_else(|_| panic!("test module path must be valid")),
    )
    .unwrap_or_else(|| panic!("test module key must be valid"));

    assert!(
        bundle
            .surface()
            .symbols()
            .symbol_by_external_key(&production_function)
            .is_some()
    );

    assert!(bundle.surface().symbols().symbol_by_external_key(&test_module).is_none());
}

#[test]
fn internal_owner_chains_retain_identity_and_declared_visibility() {
    let compilation = compilation(
        r#"
            module app;

            internal struct Hidden
            {
                func method()
                {
                }
            }
        "#,
    );

    let bundle = export(&compilation);

    let surface = bundle.surface();
    let package = ExternalSymbolKey::package(surface.symbols().package().clone());

    let module = ExternalSymbolKey::module(package, ModulePathKey::try_new(["app"]).expect("valid app module path"))
        .expect("module belongs to the fixture package");

    let hidden = ExternalSymbolKey::named(
        module.clone(),
        SymbolKind::Struct,
        SymbolName::try_new("Hidden").expect("valid struct name"),
    )
    .expect("struct has a named interface identity");

    let method = ExternalSymbolKey::named(
        hidden.clone(),
        SymbolKind::TypeCallableMember,
        SymbolName::try_new("method").expect("valid method name"),
    )
    .expect("method has a named interface identity");

    let module = surface.symbols().symbol_by_external_key(&module).expect("exported module");

    let hidden = surface
        .symbols()
        .symbol_by_external_key(&hidden)
        .expect("retained internal struct");

    let method = surface
        .symbols()
        .symbol_by_external_key(&method)
        .expect("retained internal method");

    assert_eq!(
        surface.symbols().symbol(method).and_then(|symbol| symbol.container()),
        Some(hidden)
    );

    assert!(surface.exports().iter().any(|edge| edge.owner() == module
        && edge.name().as_str() == "Hidden"
        && edge.target() == &InterfaceSymbolReference::Local(hidden)
        && edge.visibility() == bray_symbols::MemberVisibility::Internal));
}

#[test]
fn public_module_re_exports_enter_the_interface_lookup_surface() {
    let compilation = compilation_from_sources([
        r#"
            module a;
        "#,
        r#"
            module b;

            using a;

            export a;
        "#,
    ]);

    let bundle = export(&compilation);

    let surface = bundle.surface();
    let package = ExternalSymbolKey::package(surface.symbols().package().clone());

    let [target, owner] = ["a", "b"].map(|name| {
        let key = ExternalSymbolKey::module(
            package.clone(),
            ModulePathKey::try_new([name]).expect("valid fixture module path"),
        )
        .expect("module belongs to the fixture package");

        surface
            .symbols()
            .symbol_by_external_key(&key)
            .expect("exported module identity")
    });

    let [edge] = surface.exports() else {
        panic!("expected one module re-export: {:?}", surface.exports());
    };

    assert_eq!(edge.owner(), owner);
    assert_eq!(edge.target(), &InterfaceSymbolReference::Local(target));
    assert_eq!(edge.name().as_str(), "a");

    assert_eq!(edge.kind(), bray_package_interface::ExportedLookupKind::ReExport);
}

#[test]
fn parallel_interface_discovery_preserves_encoded_identity() {
    use std::sync::{Condvar, Mutex};
    use std::time::Duration;

    use bray_profile::ProfileOperation;

    let sources = [
        r#"
            trusted module app.first;

            struct Boxed<T>
            {
                value: T;
            }

            func first(pos value: Boxed<i32>) -> Boxed<i32>
            {
                return value;
            }

            func pack<T>(pos left: T, pos right: T) -> (T, T)
            {
                return (left, right);
            }

            trusted predicate ready0(value: &Boxed<i32>);

            func observe0(pos value: &Boxed<i32>)
                requires(trusted ready0(value))
            {
            }
        "#,
        r#"
            module app.second;

            using app.first;

            func second(pos value: app.first.Boxed<i32>) -> app.first.Boxed<i32>
            {
                return value;
            }

            func swap<T>(pos left: T, pos right: T) -> (T, T)
            {
                return (right, left);
            }

            func observe0(pos value: &app.first.Boxed<i32>)
                requires(trusted app.first.ready0(value))
            {
            }
        "#,
    ];

    let serial = compilation_from_sources_with_worker_budget(sources, WorkerBudget::serial());

    let parallel_budget =
        WorkerBudget::new(4).unwrap_or_else(|error| panic!("parallel worker budget must be valid: {error:?}"));

    let parallel = profiled_compilation_from_sources_with_worker_budget(sources, parallel_budget);

    let rendezvous = (Mutex::new(0), Condvar::new());

    parallel
        .state
        .fact_runtime
        .profile()
        .expect("parallel compilation must retain its profile session")
        .set_test_observer(move |operation| {
            if operation != ProfileOperation::InterfaceFragmentDiscovery {
                return;
            }

            // Hold the first fragment span open until another scheduled worker enters one.
            let (arrivals, ready) = &rendezvous;

            let mut arrivals = arrivals.lock().expect("fragment rendezvous must remain available");

            if *arrivals >= 2 {
                return;
            }

            *arrivals += 1;
            ready.notify_all();

            let (arrivals, _) = ready
                .wait_timeout_while(arrivals, Duration::from_secs(10), |arrivals| *arrivals < 2)
                .expect("fragment rendezvous must remain available");

            assert_eq!(*arrivals, 2, "two fragment workers must reach the rendezvous");
        });

    let serial_artifact = encode_package_interface(export(&serial))
        .unwrap_or_else(|error| panic!("serial interface must encode: {error:?}"));

    let parallel_artifact = encode_package_interface(export(&parallel))
        .unwrap_or_else(|error| panic!("parallel interface must encode: {error:?}"));

    assert_eq!(serial_artifact.shared_bytes(), parallel_artifact.shared_bytes());

    let profile = parallel
        .profile_report()
        .unwrap_or_else(|| panic!("parallel compilation must retain its profile"));

    let fragment = profile
        .descriptors
        .operations
        .iter()
        .find(|operation| operation.name == "compiler.interface.fragment")
        .and_then(|descriptor| profile.operations.iter().find(|operation| operation.id == descriptor.id))
        .unwrap_or_else(|| panic!("parallel fragment discovery must be profiled"));

    assert!(fragment.maximum_active_workers > 1);
}

#[test]
fn non_library_products_cannot_export_package_interfaces() {
    for (product_kind, source) in [
        (ProductKind::Executable, "module app; func main() {}"),
        (ProductKind::Test, "module app; @test func probe() {}"),
    ] {
        let compilation = compilation_from_sources_for_product([source], product_kind);

        assert!(
            !compilation.check_diagnostics().has_errors(),
            "{:?}",
            compilation.check_diagnostics()
        );

        assert_eq!(
            compilation.package_interface_export_bundle(),
            Some(&Err(super::super::super::PackageInterfaceExportError::InvalidCompilationCause(
                crate::PackageInterfaceInvalidCompilationCause::ExportRequestMismatch(
                    crate::PackageInterfaceRequestMismatch::CompilationNotLibrary,
                ),
            )))
        );
    }
}

#[test]
fn export_failures_carry_the_first_source_diagnostic() {
    let compilation = compilation(
        r#"
            module app;

            internal struct Hidden
            {
            }

            func expose(pos value: Hidden)
            {
            }
        "#,
    );

    let Some(Err(super::super::super::PackageInterfaceExportError::SourceDiagnostic(diagnostic))) =
        compilation.package_interface_export_bundle()
    else {
        panic!(
            "export of a product with a source error must carry that diagnostic: {:?}",
            compilation.package_interface_export_bundle()
        );
    };

    assert_eq!(
        diagnostic.kind(),
        bray_diagnostics::DiagnosticKind::CheckingExportDependsOnInternalDeclaration
    );
}

#[test]
fn implementations_with_an_internal_header_can_name_internal_types() {
    let compilation = compilation(
        r#"
            module app;

            internal struct Hidden
            {
                number: u64;
            }

            impl HiddenEquatable = Hidden(Equatable<Hidden>)
            {
                func equals(pos rhs: &Hidden) -> bool
                {
                    return self.number == rhs.number;
                }
            }

            impl Hidden
            {
                func same() -> &Hidden
                {
                    return &self;
                }
            }

            struct Shown
            {
                number: u64;
            }

            trait Source<Value>
            {
                func value(pos value: Value) -> bool;
            }

            impl ShownSource = Shown(Source<Hidden>)
            {
                func value(pos value: Hidden) -> bool
                {
                    return value.number == self.number;
                }
            }
        "#,
    );

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:?}",
        compilation.check_diagnostics()
    );
}

#[test]
fn a_public_implementation_cannot_expose_an_internal_type() {
    let compilation = compilation(
        r#"
            module app;

            internal struct Hidden
            {
            }

            struct Shown
            {
            }

            trait Source
            {
                type Value;
            }

            impl ShownSource = Shown(Source)
            {
                type Value = Hidden;
            }
        "#,
    );

    let diagnostics = compilation.check_diagnostics();

    assert!(
        diagnostics.iter().any(|diagnostic| diagnostic.kind()
            == bray_diagnostics::DiagnosticKind::CheckingExportDependsOnInternalDeclaration),
        "{diagnostics:?}"
    );
}

#[test]
fn export_reports_an_implementation_of_a_missing_trait() {
    let compilation = compilation(
        r#"
            module app;

            struct Item
            {
            }

            impl ItemMissing = Item(Missing)
            {
            }
        "#,
    );

    let Some(Err(super::super::super::PackageInterfaceExportError::SourceDiagnostic(diagnostic))) =
        compilation.package_interface_export_bundle()
    else {
        panic!("export of an implementation with an error must carry its diagnostic");
    };

    assert_eq!(diagnostic.kind(), bray_diagnostics::DiagnosticKind::BindingUnresolvedName);
}

#[test]
fn target_gated_contributions_do_not_invalidate_package_interface_export() {
    let compilation = compilation_from_sources([
        DISABLED_TARGET_GATED_MODULE,
        r#"
            @target(target.pointer.BITS == 64)
            module app;

            func enabled()
            {
            }
        "#,
    ]);

    let bundle = export(&compilation);

    assert_eq!(bundle.surface().symbols().symbols().len(), 3);

    let [dependency] = bundle.semantics().target_dependencies() else {
        panic!("selected contribution must retain one exact target dependency");
    };

    let package = ExternalSymbolKey::package(
        PackageIdentity::try_new("example.package").unwrap_or_else(|| panic!("test package identity must be valid")),
    );

    let module = ExternalSymbolKey::module(
        package,
        ModulePathKey::try_new(["app"]).unwrap_or_else(|_| panic!("test module path must be valid")),
    )
    .unwrap_or_else(|| panic!("test module key must be valid"));

    let enabled = ExternalSymbolKey::named(
        module,
        SymbolKind::Function,
        SymbolName::try_new("enabled").unwrap_or_else(|| panic!("test function name must be valid")),
    )
    .unwrap_or_else(|| panic!("test function key must be valid"));

    let owner = bundle
        .surface()
        .symbols()
        .symbol_by_external_key(&enabled)
        .unwrap_or_else(|| panic!("enabled function must be exported"));

    assert_eq!(dependency.owner(), &InterfaceSymbolReference::Local(owner));

    let bray_symbols::TargetDependency::Property(property) = dependency.dependency() else {
        panic!("a target gate depends on a target property");
    };

    let InterfaceSymbolReference::CompilerKnown(semantics) = property.property() else {
        panic!("target dependency must retain its compiler-known semantics");
    };

    let declaration = CompilerKnownDeclarationKey::try_new("TargetPointerBits")
        .unwrap_or_else(|| panic!("target pointer-bits key must be valid"));

    let semantic_key = SymbolKey::compiler_known_declaration(declaration, SymbolKind::Constant)
        .unwrap_or_else(|| panic!("target pointer-bits symbol key must be valid"));

    assert_eq!(semantics.key(), &semantic_key);

    let value = bundle
        .semantics()
        .constant_values()
        .get(
            usize::try_from(property.value().raw())
                .unwrap_or_else(|_| panic!("target dependency value ID must fit usize")),
        )
        .unwrap_or_else(|| panic!("target dependency value must be exported"));

    assert_eq!(
        value.kind(),
        &InterfaceConstantValueKind::Integer(IntegerConstant::from_u64(64))
    );
}

fn compilation_from_sources_with_worker_budget<const N: usize>(
    sources: [&str; N],
    worker_budget: WorkerBudget,
) -> Compilation {
    compilation_from_sources_for_product_with_platform_services_and_worker_budget(
        sources,
        ProductKind::Library,
        std::iter::empty(),
        worker_budget,
        None,
        [],
    )
}

fn profiled_compilation_from_sources_with_worker_budget<const N: usize>(
    sources: [&str; N],
    worker_budget: WorkerBudget,
) -> Compilation {
    compilation_from_sources_for_product_with_platform_services_and_worker_budget(
        sources,
        ProductKind::Library,
        std::iter::empty(),
        worker_budget,
        Some(CompilationProfileConfiguration::new(CompilationProfileMode::Summary)),
        [],
    )
}
