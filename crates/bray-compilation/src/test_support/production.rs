use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use bray_bound_tree::BoundUnitKey;
use bray_diagnostics::DiagnosticResult;
use bray_lowering::LoweredUnit;
use bray_source::SourceInput;
use bray_symbols::PackageIdentity;

use super::{native_library, source_input, source_module_function_body_key};
use crate::{Compilation, CompilationRequest};

// The cache owns immutable snapshots. Each revised probe uses normal dependency invalidation.
pub(crate) type ProductionFixtureCache = OnceLock<Mutex<HashMap<crate::SelectedTarget, Arc<OnceLock<Compilation>>>>>;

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

    baseline.updated_sources(sources)
}

/// Independent cases that share one revision of a fixture. A revision of the production sources takes seconds, so a test
/// with several cases checks them all in one revision.
pub(crate) struct FixtureCases {
    compilation: Compilation,
    sources: Vec<String>,
}

impl FixtureCases {
    /// Adds each case to the fixture. The module `app` of a case becomes a module of its own, so all cases can declare
    /// the same names.
    pub(crate) fn new(baseline: &Compilation, cases: impl IntoIterator<Item = String>) -> Self {
        let sources = cases
            .into_iter()
            .enumerate()
            .map(|(case, source)| {
                assert_eq!(
                    source.matches("module app;").count(),
                    1,
                    "a fixture case declares the module app"
                );

                source.replace("module app;", &format!("module {};", case_module(case)))
            })
            .collect::<Vec<_>>();

        let compilation = with_fixture_callers(baseline, &sources.iter().map(String::as_str).collect::<Vec<_>>());

        Self { compilation, sources }
    }

    /// Returns the source of a case as the compilation contains it.
    pub(crate) fn compilation(&self) -> &Compilation {
        &self.compilation
    }

    pub(crate) fn source(&self, case: usize) -> &str {
        &self.sources[case]
    }

    pub(crate) fn function_body_key(&self, case: usize, function: &str) -> BoundUnitKey {
        source_module_function_body_key(&self.compilation, &[&case_module(case)], function)
    }

    /// Lowers a function of a case.
    pub(crate) fn function_lowering(&self, case: usize, function: &str) -> Arc<DiagnosticResult<Option<LoweredUnit>>> {
        self.compilation
            .lowered_unit(self.function_body_key(case, function))
            .unwrap_or_else(|error| panic!("{function} of case {case} must lower: {error:?}"))
    }
}

fn case_module(case: usize) -> String {
    format!("case_{case}")
}

/// Loads the production standard-library source for focused body checks.
pub(crate) fn production_standard_library_compilation(target: crate::SelectedTarget, caller: &str) -> Compilation {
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
            pending.extend(
                std::fs::read_dir(path)
                    .expect("production source directory is readable")
                    .map(|entry| entry.expect("production source entry is readable").path()),
            );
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

    sources.push(source_input(caller, u32::try_from(paths.len()).expect("source count fits")));

    sources
}

/// Supplies native declarations used by the production source fixtures.
pub(crate) fn production_native_link_inputs(
    extra: impl IntoIterator<Item = &'static str>,
) -> impl Iterator<Item = bray_symbols::NativeLinkRequirement> {
    ["c", "pthread", "dl", "Kernel32"]
        .into_iter()
        .chain(extra)
        .map(|name| {
            bray_symbols::NativeLinkRequirement::new(
                bray_base::NonEmptySharedStr::try_new(name).expect("production native library name is nonempty"),
                if name == "dl" {
                    bray_symbols::NativeLinkKind::Dynamic
                } else {
                    bray_symbols::NativeLinkKind::System
                },
            )
        })
        .chain([native_library()])
}

fn build_production_standard_library(caller: &str, target: crate::SelectedTarget) -> Compilation {
    let sources = production_source_inputs(&["standard-library/std/src"], caller);

    let options =
        crate::CompilationOptions::new(crate::WorkerBudget::serial(), bray_symbols::ProductKind::Library, target)
            .with_native_link_inputs(production_native_link_inputs([]));

    Compilation::load(
        CompilationRequest::with_options(
            PackageIdentity::try_new("std").expect("fixture package identity must be valid"),
            sources,
            options,
        )
        .with_standard_library_source_authority(),
    )
}

#[cfg(test)]
mod fixture_tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Barrier, OnceLock};

    use super::{ProductionFixtureCache, production_fixture};
    use crate::test_support::{package_identity, source_function_body_key, source_input};
    use crate::{Compilation, CompilationOptions, CompilationRequest, SelectedTarget, WorkerBudget};

    fn build(caller: &str, target: SelectedTarget) -> Compilation {
        let request = CompilationRequest::with_options(
            package_identity(),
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
            CompilationOptions::new(WorkerBudget::serial(), bray_symbols::ProductKind::Library, target),
        );

        Compilation::load(request)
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

                production_fixture(&fixtures, "module app;", target.clone(), counted_build)
            });

            let second = scope.spawn(|| {
                barrier.wait();

                production_fixture(&fixtures, "module app;", target.clone(), counted_build)
            });

            (
                first.join().expect("first fixture caller"),
                second.join().expect("second fixture caller"),
            )
        });

        assert_eq!(constructions.load(Ordering::Relaxed), 1);

        let key = source_function_body_key(&first, "unchanged");
        let bound = first.bound_unit(key.clone()).expect("base bound unit");

        assert!(Arc::ptr_eq(&bound, &second.bound_unit(key).expect("shared bound unit")));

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
            counted_build,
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
            counted_build,
        );

        assert!(!revised.check_diagnostics().has_errors());

        assert!(std::ptr::eq(
            first.source_unit_syntax(bray_source::SourceId::new(1)).expect("base syntax"),
            revised
                .source_unit_syntax(bray_source::SourceId::new(1))
                .expect("reused syntax"),
        ));

        assert_eq!(constructions.load(Ordering::Relaxed), 1);

        let windows = production_fixture(
            &fixtures,
            "module app;",
            SelectedTarget::for_native(bray_target::NativeTarget::X86_64WindowsMsvc),
            counted_build,
        );

        assert_eq!(constructions.load(Ordering::Relaxed), 2);

        assert_ne!(first.options().selected_target(), windows.options().selected_target());
    }
}
