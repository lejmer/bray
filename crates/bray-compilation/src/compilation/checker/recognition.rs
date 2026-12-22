use std::collections::BTreeMap;
use std::sync::Arc;

use bray_checker::ImplementationHookResolution;
use bray_compiler_known::{
    COMPILER_KNOWN_CATALOG, RecognizedStandardLibraryDeclarationDescriptor,
    RecognizedStandardLibraryDeclarationIdentity, RecognizedStandardLibraryDeclarationOwner,
};
use bray_standard_library::{PUBLIC_STANDARD_LIBRARY_PACKAGE_IDENTITY, is_public_standard_library_package};
use bray_symbols::{
    AnySymbolId, MemberLookupResult, PackageIdentity, SymbolGraph, SymbolRelationshipKind,
    catalog_declaration_symbol_kind,
};

use super::context::CompilationCheckerContext;
use crate::SelectedTarget;
use crate::compilation::Compilation;
use crate::compilation::standard_library::{ImportedStandardLibraryRecognition, source_standard_library_scope_owner};
use crate::fact::{CancellationToken, FactQueryError};

impl<'compilation> CompilationCheckerContext<'compilation> {
    /// Returns the implementation hooks of the public standard library that this compilation checks from source.
    pub(super) fn source_standard_library_hooks(
        &self,
    ) -> Option<&'compilation BTreeMap<AnySymbolId, ImplementationHookResolution>> {
        let compilation = self.binding_context.compilation();

        if !is_public_standard_library_source(compilation) {
            return None;
        }

        // Reading the target here records it as an input of every request, not only of the first one.
        let target = compilation.selected_target().target();

        Some(
            self.binding_context
                .source_implementation_hooks(|symbols| recognize_source_implementation_hooks(symbols, target)),
        )
    }
}

fn recognize_source_implementation_hooks(
    symbols: &SymbolGraph,
    target: &SelectedTarget,
) -> BTreeMap<AnySymbolId, ImplementationHookResolution> {
    let standard_library = standard_library_package_identity();

    let Some(package) = symbols
        .packages()
        .iter()
        .find(|package| package.identity() == &standard_library)
    else {
        return BTreeMap::new();
    };

    let mut implementations = BTreeMap::new();
    let mut declarations = BTreeMap::new();

    for descriptor in COMPILER_KNOWN_CATALOG.recognized_standard_library_declarations() {
        let owner = match descriptor.owner() {
            RecognizedStandardLibraryDeclarationOwner::Scope(scope) => {
                let Some(owner) = source_standard_library_scope_owner(symbols, package.id(), scope) else {
                    continue;
                };

                owner
            }
            RecognizedStandardLibraryDeclarationOwner::Declaration(owner) => {
                let Some(owner) = declarations.get(&owner).copied() else {
                    continue;
                };

                owner
            }
        };

        let Some(symbol) = source_standard_library_declaration(symbols, owner, descriptor) else {
            continue;
        };

        declarations.insert(descriptor.id(), symbol);

        let Some(hook) = descriptor.implementation_hook() else {
            continue;
        };

        implementations.insert(
            symbol,
            ImplementationHookResolution::new(hook, target.supports(descriptor.availability_rule())),
        );
    }

    implementations
}

fn source_standard_library_declaration(
    symbols: &SymbolGraph,
    owner: AnySymbolId,
    descriptor: &RecognizedStandardLibraryDeclarationDescriptor,
) -> Option<AnySymbolId> {
    let kind = catalog_declaration_symbol_kind(descriptor.kind(), owner.kind())?;

    match descriptor.identity() {
        RecognizedStandardLibraryDeclarationIdentity::Name(name) => {
            let MemberLookupResult::Found(symbol) = symbols.lookup_member(owner, name.as_ref()) else {
                return None;
            };

            (symbol.kind() == kind).then_some(symbol)
        }
        RecognizedStandardLibraryDeclarationIdentity::Ordinal(ordinal) => {
            let relationship = SymbolRelationshipKind::between(owner.kind(), kind)?;
            let ordinal = usize::try_from(*ordinal).ok()?;

            let symbol = symbols
                .declaration_children(owner)
                .iter()
                .copied()
                .filter(|member| SymbolRelationshipKind::between(owner.kind(), member.kind()) == Some(relationship))
                .nth(ordinal)?;

            (symbol.kind() == kind).then_some(symbol)
        }
    }
}

pub(super) fn is_public_standard_library_source(compilation: &Compilation) -> bool {
    compilation.package_source_authority().is_standard_library()
        && is_public_standard_library_package(compilation.package_identity())
}

fn standard_library_package_identity() -> PackageIdentity {
    PackageIdentity::try_new(PUBLIC_STANDARD_LIBRARY_PACKAGE_IDENTITY)
        .expect("the public standard library has a valid package identity")
}

impl Compilation {
    pub(in crate::compilation) fn imported_standard_library_recognition(
        &self,
        cancellation: &CancellationToken,
    ) -> Result<Option<&ImportedStandardLibraryRecognition>, FactQueryError> {
        self.query_with_cancellation(
            crate::fact::CompilationFactKey::ImportedStandardLibraryRecognition,
            &self.state.imported_standard_library_recognition,
            cancellation,
            |cancellation| {
                let imported = self.imported_symbol_skeleton_result_with_cancellation(cancellation)?;

                let Some(imported) = imported.value() else {
                    return Ok(None);
                };

                let standard_library = standard_library_package_identity();

                let target = self.selected_target().target();

                Ok(Some(ImportedStandardLibraryRecognition {
                    all: Arc::clone(imported).recognize_standard_library(&standard_library, |_| true),
                    available: Arc::clone(imported)
                        .recognize_standard_library(&standard_library, |rule| target.supports(rule)),
                }))
            },
        )
        .map(Option::as_ref)
    }
}

#[cfg(test)]
mod tests {

    use std::collections::BTreeMap;

    use bray_checker::{CheckerRequestContext, ImplementationHookResolution};
    use bray_compiler_known::ImplementationHook;
    use bray_diagnostics::DiagnosticKind;
    use bray_symbols::{AnySymbolId, PackageIdentity};

    use super::{Compilation, is_public_standard_library_source};
    use crate::request::CompilationRequest;
    use crate::test_support::{source_callable_body_key, source_function_body_key, source_input};

    #[test]
    fn source_standard_library_recognition_requires_exact_public_package_identity() {
        let public = standard_library_compilation("std");
        let support = standard_library_compilation("std.runtime");

        assert!(is_public_standard_library_source(&public));
        assert!(!is_public_standard_library_source(&support));
    }

    #[test]
    fn standard_library_source_facade_selects_checked_conversion() {
        let package =
            PackageIdentity::try_new("std").unwrap_or_else(|| panic!("standard library identity must be valid"));

        let request = CompilationRequest::new(
            package,
            vec![
                source_input(include_str!("../../../../../standard-library/std/src/std.bray"), 0),
                source_input(
                    r#"module std;
struct Number
{
    value: u8;
}

impl NumberConversion = Number(CheckedConvertTo<u8>)
{
    type Error = ConversionError;

    consume func convert_checked() -> Result<u8, ConversionError>
    {
        return Ok(self.value);
    }
}

func exercise(pos value: Number) -> Result<u8, ConversionError>
{
    return std.convert<u8>(value);
}
"#,
                    1,
                ),
            ],
        )
        .with_standard_library_source_authority();

        let compilation = Compilation::load(request)
            .unwrap_or_else(|error| panic!("standard library compilation must load: {error:?}"));

        let lowered = compilation
            .lowered_unit(source_function_body_key(&compilation, "exercise"))
            .unwrap_or_else(|error| panic!("source checked conversion must lower: {error:?}"));

        assert!(lowered.diagnostics().is_empty(), "{:#?}", lowered.diagnostics());

        assert!(lowered.value().is_some());
    }

    #[test]
    fn standard_library_source_facade_reports_unavailable_conversion() {
        let package =
            PackageIdentity::try_new("std").unwrap_or_else(|| panic!("standard library identity must be valid"));

        let request = CompilationRequest::new(
            package,
            vec![
                source_input(include_str!("../../../../../standard-library/std/src/std.bray"), 0),
                source_input(
                    r#"module std;
struct Missing {}

func exercise(pos value: Missing) -> Result<u8, ConversionError>
{
    return std.convert<u8>(value);
}
"#,
                    1,
                ),
            ],
        )
        .with_standard_library_source_authority();

        let compilation = Compilation::load(request)
            .unwrap_or_else(|error| panic!("standard library compilation must load: {error:?}"));

        let selections = compilation
            .semantic_selections(source_function_body_key(&compilation, "exercise"))
            .unwrap_or_else(|error| panic!("unavailable conversion must be checked: {error:?}"));

        let diagnostic = selections
            .diagnostics()
            .by_kind(DiagnosticKind::CheckingNoApplicableCandidate)
            .next()
            .unwrap_or_else(|| panic!("missing conversion must reject the call"));

        assert!(diagnostic.primary_span().is_some(), "{diagnostic:#?}");
    }

    #[test]
    fn source_standard_library_recognizes_numeric_truncation() {
        let package =
            PackageIdentity::try_new("std").unwrap_or_else(|| panic!("standard library identity must be valid"));

        let request = CompilationRequest::new(
            package,
            vec![
                source_input(include_str!("../../../../../standard-library/std/src/numeric/policy.bray"), 0),
                source_input(
                    concat!(
                        "module std.numeric;\n",
                        "func exercise(pos value: u128) -> u8\n",
                        "{\n",
                        "    return std.numeric.truncate_to<u8>(value);\n",
                        "}\n",
                    ),
                    1,
                ),
            ],
        )
        .with_standard_library_source_authority();

        let compilation = Compilation::load(request)
            .unwrap_or_else(|error| panic!("standard library compilation must load: {error:?}"));

        let key = source_callable_body_key(&compilation);

        let context = compilation
            .checker_context_for(&key, &compilation.state.cancellation)
            .unwrap_or_else(|error| panic!("checker context must be available: {error:?}"));

        let function = context
            .symbols()
            .functions()
            .iter()
            .find(|function| {
                context
                    .symbols()
                    .member_name(function.id().into())
                    .is_some_and(|name| name.as_ref() == "truncate_to")
            })
            .unwrap_or_else(|| panic!("truncate_to must be declared"));

        let hook = context
            .implementation_hook(function.id().into())
            .unwrap_or_else(|error| panic!("implementation hook must resolve: {error:?}"));

        assert!(hook.is_some_and(|hook| { hook.hook() == ImplementationHook::NumericTruncate && hook.is_available() }));
    }

    #[test]
    fn imported_hook_inventory_is_lazy_and_shared_across_checker_contexts() {
        let dependency = standard_library_hook_dependency();

        let request = CompilationRequest::new(
            crate::test_support::package_identity(),
            vec![source_input("module app; func main() {}", 0)],
        )
        .with_dependency_interfaces([dependency])
        .with_profile(crate::CompilationProfileConfiguration::new(
            bray_profile::CompilationProfileMode::Summary,
        ));

        let compilation = Compilation::load(request).expect("hook fixture must load");

        assert!(compilation.state.imported_standard_library_recognition.get().is_none());

        let context = compilation
            .checker_context(&compilation.state.cancellation)
            .expect("checker context must load");

        let function = context
            .symbols()
            .functions()
            .iter()
            .find(|function| {
                context
                    .symbols()
                    .member_name(function.id().into())
                    .is_some_and(|name| name.as_ref() == "main")
            })
            .expect("ordinary source function must exist")
            .id();

        assert!(compilation.state.imported_standard_library_recognition.get().is_none());

        std::thread::scope(|scope| {
            for _ in 0..8 {
                let compilation = &compilation;

                scope.spawn(move || {
                    let context = compilation
                        .checker_context(&compilation.state.cancellation)
                        .expect("parallel checker context must load");

                    assert_eq!(
                        context.recognized_standard_library_implementation_hook(function.into()),
                        Ok(None)
                    );

                    assert_eq!(context.source_standard_library_hooks(), None);
                });
            }
        });

        let inventory = compilation
            .state
            .imported_standard_library_recognition
            .get()
            .expect("imported hooks must publish");

        assert!(
            inventory
                .as_ref()
                .is_some_and(|recognition| !recognition.all.declarations().is_empty())
        );

        let report = compilation.profile_report().expect("fixture profile must exist");

        let query = report
            .queries
            .iter()
            .find(|query| query.id == 1_080)
            .expect("imported hooks must be profiled");

        assert_eq!(query.evaluations, 1);
        assert_eq!(query.requests, 8);
    }

    #[test]
    fn imported_hook_inventory_reuse_tracks_imports_and_target() {
        let target = crate::SelectedTarget::baseline();
        let dependency = standard_library_hook_dependency();

        let request = || {
            CompilationRequest::new(crate::test_support::package_identity(), vec![source_input("module app;", 0)])
                .with_dependency_interfaces([dependency.clone()])
        };

        let previous = Compilation::load(request()).expect("hook fixture must load");

        assert!(
            previous
                .imported_standard_library_recognition(&previous.state.cancellation)
                .expect("imported hooks must resolve")
                .is_some_and(|recognition| !recognition.all.declarations().is_empty())
        );

        let stable = previous.updated(request()).expect("stable snapshot must load");

        assert!(
            previous
                .state
                .imported_standard_library_recognition
                .shares_storage_with(&stable.state.imported_standard_library_recognition)
        );

        let source_changed = previous
            .updated(
                CompilationRequest::new(
                    crate::test_support::package_identity(),
                    vec![source_input("module app; func added() {}", 1)],
                )
                .with_dependency_interfaces([dependency.clone()]),
            )
            .expect("changed source snapshot must load");

        assert!(source_changed.state.imported_standard_library_recognition.get().is_none());

        assert_ne!(
            previous
                .state
                .imported_standard_library_recognition
                .get()
                .expect("previous hooks must remain published")
                .as_ref(),
            source_changed
                .imported_standard_library_recognition(&source_changed.state.cancellation)
                .expect("changed source hooks must resolve"),
        );

        let changed_target =
            crate::SelectedTarget::new(target.profile().clone(), bray_runtime_interface::RuntimeAbiVersion::new(1, 1));

        let changed = previous
            .updated(
                CompilationRequest::with_options(
                    crate::test_support::package_identity(),
                    vec![source_input("module app;", 0)],
                    crate::CompilationOptions::new(
                        crate::WorkerBudget::serial(),
                        bray_symbols::ProductKind::Library,
                        changed_target,
                    ),
                )
                .with_dependency_interfaces([dependency.clone()]),
            )
            .expect("target snapshot must load");

        assert!(changed.state.imported_standard_library_recognition.get().is_none());

        assert!(
            !previous
                .state
                .imported_standard_library_recognition
                .shares_storage_with(&changed.state.imported_standard_library_recognition)
        );

        let no_imports = previous
            .updated(CompilationRequest::new(
                crate::test_support::package_identity(),
                vec![source_input("module app;", 0)],
            ))
            .expect("snapshot without imports must load");

        assert!(no_imports.state.imported_standard_library_recognition.get().is_none());

        assert!(
            no_imports
                .imported_standard_library_recognition(&no_imports.state.cancellation)
                .expect("empty imported hooks must resolve")
                .is_none_or(|recognition| recognition.all.declarations().is_empty())
        );
    }

    fn standard_library_hook_dependency() -> crate::DependencyInterfaceInput {
        let package = PackageIdentity::try_new(bray_standard_library::PUBLIC_STANDARD_LIBRARY_PACKAGE_IDENTITY)
            .expect("standard-library package must be valid");

        let product = bray_package_interface::InterfaceProductIdentity::try_new(
            bray_standard_library::PUBLIC_STANDARD_LIBRARY_PRODUCT_IDENTITY,
        )
        .expect("standard-library product must be valid");

        let identity = bray_package_interface::PackageInterfaceIdentity::try_new(
            package.clone(),
            crate::test_support::package_version(),
            product.clone(),
            bray_package_interface::InterfaceProductKind::Library,
            bray_standard_library::PUBLIC_STANDARD_LIBRARY_SURFACE_IDENTITY,
        )
        .expect("standard-library interface must be valid");

        let revision = bray_package_interface::InterfaceLanguageRevision::new(0);

        let request = CompilationRequest::new(
            package.clone(),
            vec![source_input(
                "module std.numeric; extern const func truncate_to<Target, Source>(pos source: Source) -> Target;",
                0,
            )],
        )
        .with_standard_library_source_authority()
        .with_package_interface_export(crate::request::PackageInterfaceExportRequest::new(identity, revision));

        let compilation = Compilation::load(request).expect("standard-library hook fixture must load");

        assert!(compilation.check_diagnostics().is_empty());

        let bundle = compilation
            .package_interface_export_bundle()
            .expect("standard-library interface must resolve")
            .as_ref()
            .expect("standard-library interface must export");

        let interface =
            bray_package_interface::encode_package_interface(bundle).expect("standard-library interface must encode");

        crate::DependencyInterfaceInput::new(
            package,
            product,
            "std.brayi",
            interface.shared_bytes(),
            bray_package_interface::InterfaceValidationPolicy::new(revision),
        )
    }

    #[test]
    fn source_hooks_are_recognized_once_for_all_checker_contexts() {
        let compilation = standard_library_compilation("std");

        assert!(std::ptr::eq(source_hooks(&compilation), source_hooks(&compilation)));
    }

    #[test]
    fn updated_sources_recognize_their_own_hooks() {
        let previous = standard_library_compilation("std");

        assert!(source_hooks(&previous).is_empty());

        let request = CompilationRequest::new(
            PackageIdentity::try_new("std").expect("standard library identity must be valid"),
            vec![source_input(
                include_str!("../../../../../standard-library/std/src/numeric/policy.bray"),
                0,
            )],
        )
        .with_standard_library_source_authority();

        let updated = previous.updated(request).expect("source snapshot must load");

        assert!(!source_hooks(&updated).is_empty());
    }

    fn source_hooks(compilation: &Compilation) -> &BTreeMap<AnySymbolId, ImplementationHookResolution> {
        compilation
            .checker_context(&compilation.state.cancellation)
            .expect("checker context must load")
            .source_standard_library_hooks()
            .expect("the public standard library must have source hooks")
    }

    fn standard_library_compilation(package: &str) -> Compilation {
        let package =
            PackageIdentity::try_new(package).unwrap_or_else(|| panic!("test package identity must be valid"));

        let request = CompilationRequest::new(package, vec![source_input("module std;", 0)])
            .with_standard_library_source_authority();

        Compilation::load(request).unwrap_or_else(|error| panic!("standard library compilation must load: {error:?}"))
    }
}
