//! Checks that the parts of a module that depend on the target declare the same contract on every supported target.
//!
//! A module part depends on the target when a `@target` directive selects it. What such a part declares for other
//! modules has to exist on every target. A declaration that several targets have, internal or not, needs the same
//! signature on each of them, because the shared parts of its module call it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use bray_compilation::{Compilation, CompilationOptions, CompilationRequest, SelectedTarget, WorkerBudget};
use bray_declarations::{DeclarationId, DeclarationKind, DeclarationName, SyntaxAnchor};
use bray_source::{LineIndex, SourceInput};
use bray_symbols::{PackageIdentity, ProductKind};
use bray_syntax::{SyntaxKind, SyntaxToken, SyntaxWalkControl, SyntaxWalkEvent, walk_syntax_node};
use bray_target::NativeTarget;

/// The packages with parts that depend on the target.
const PACKAGES: &[(&str, &str)] = &[
    ("std", "standard-library/std/src"),
    ("bray.runtime.bootstrap", "runtime/bootstrap/src"),
];

/// Declarations that may differ, by their module and name. An empty name stands for the whole module.
const DIFFERENCES: &[(&str, &str)] = &[
    // The bindings of each operating system.
    ("std.os.darwin", ""),
    ("std.os.linux", ""),
    ("std.os.windows", ""),
    // The specification defines C types by the C ABI of the target.
    ("std.ffi.c", ""),
    // The path of the C library has a different length on each target.
    ("std.dynamic", "UNIX_SYSTEM_LIBRARY_NAME"),
    // The C functions that allocate aligned memory take their arguments in opposite order.
    ("std.platform.heap", "aligned_allocate"),
    // Windows alone orders environment entries. The implementation is for an internal type.
    ("std.process", "WindowsEnvironmentOrderedSequence"),
    // The operating system decides the result type of a thread's entry.
    ("bray.runtime.bootstrap.worker", "NativeEntry"),
];

/// A declaration, by its module and the names that lead to it.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct DeclarationPath {
    module: String,
    name: String,
}

struct Contract {
    signature: String,
    is_internal: bool,
    anchor: SyntaxAnchor,
}

/// What a target sees of a package.
struct TargetView {
    compilation: Compilation,
    contracts: BTreeMap<DeclarationPath, Contract>,
}

pub(super) fn audit(root: &Path) -> Result<(), String> {
    let mut failures = Vec::new();
    let mut unused = DIFFERENCES.iter().copied().collect::<BTreeSet<_>>();

    for (package, directory) in PACKAGES {
        let paths = xtask::source_format::bray_sources(&root.join(directory))?;

        let load = || {
            bray_tooling::source_inputs_from_file_arguments(paths.iter().cloned())
                .map_err(|error| format!("could not load the sources of {package}: {error:?}"))
        };

        for (path, failure) in differences(root, &views(package, load)?) {
            let allowed = DIFFERENCES
                .iter()
                .find(|(module, name)| path.module == *module && covers(name, &path.name));

            match allowed {
                Some(difference) => {
                    unused.remove(difference);
                }
                None => failures.push(failure),
            }
        }
    }

    failures.extend(
        unused
            .into_iter()
            .map(|(module, name)| format!("{module} {name} is listed as different between targets but isn't")),
    );

    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

/// Whether a listed name is the declaration itself or one that contains it.
fn covers(listed: &str, name: &str) -> bool {
    listed.is_empty()
        || name
            .strip_prefix(listed)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// Collects the contracts of a package on every supported target.
fn views(
    package: &str,
    sources: impl Fn() -> Result<Vec<SourceInput>, String> + Sync,
) -> Result<BTreeMap<NativeTarget, TargetView>, String> {
    std::thread::scope(|scope| {
        let views = NativeTarget::ALL.map(|target| {
            let sources = &sources;

            (target, scope.spawn(move || view(package, sources()?, target)))
        });

        views
            .into_iter()
            .map(|(target, view)| Ok((target, view.join().expect("a target's contracts are collected")?)))
            .collect()
    })
}

fn view(package: &str, sources: Vec<SourceInput>, target: NativeTarget) -> Result<TargetView, String> {
    let request = CompilationRequest::with_options(
        PackageIdentity::try_new(package).expect("audited packages have valid names"),
        sources,
        CompilationOptions::new(WorkerBudget::serial(), ProductKind::Library, SelectedTarget::for_native(target)),
    )
    .with_standard_library_source_authority();

    let compilation = Compilation::load(request).map_err(|error| format!("could not load {package}: {error:?}"))?;
    let contracts = contracts(&compilation)?;

    Ok(TargetView { compilation, contracts })
}

fn differences(root: &Path, views: &BTreeMap<NativeTarget, TargetView>) -> Vec<(DeclarationPath, String)> {
    let paths = views.values().flat_map(|view| view.contracts.keys()).collect::<BTreeSet<_>>();

    let mut differences = Vec::new();

    for path in paths {
        let DeclarationPath { module, name } = path;

        let declared = views
            .iter()
            .filter_map(|(target, view)| Some((target, view, view.contracts.get(path)?)))
            .collect::<Vec<_>>();

        let (first_target, first_view, first) = declared[0];

        let missing = views
            .iter()
            .filter(|(_, view)| !view.contracts.contains_key(path))
            .map(|(target, _)| target.as_str())
            .collect::<Vec<_>>();

        if !missing.is_empty() && declared.iter().any(|(_, _, contract)| !contract.is_internal) {
            differences.push((
                path.clone(),
                format!(
                    "{}: {module}.{name} doesn't exist on {}",
                    location(root, first_view, first),
                    missing.join(", ")
                ),
            ));
        }

        if let Some((target, other_view, other)) =
            declared.iter().find(|(_, _, contract)| contract.signature != first.signature)
        {
            differences.push((
                path.clone(),
                format!(
                    "{module}.{name} has different signatures:\n  {} at {}: {}\n  {} at {}: {}",
                    first_target.as_str(),
                    location(root, first_view, first),
                    first.signature,
                    target.as_str(),
                    location(root, other_view, other),
                    other.signature,
                ),
            ));
        }
    }

    differences
}

/// Returns what the parts that a target selects declare.
fn contracts(compilation: &Compilation) -> Result<BTreeMap<DeclarationPath, Contract>, String> {
    let table = compilation.declaration_table();
    let mut signatures = signatures(compilation);
    let mut contracts = BTreeMap::new();

    for part in table.module_parts() {
        let depends_on_target = part
            .surface()
            .directives()
            .iter()
            .any(|directive| directive.syntax_kind() == SyntaxKind::TargetDirective);

        if !depends_on_target {
            continue;
        }

        let gate = compilation
            .module_contribution_gate(part.id())
            .map_err(|error| format!("could not evaluate module availability: {error:?}"))?;

        if !gate.value().is_enabled() {
            continue;
        }

        let module = table
            .container(part.module_container())
            .and_then(|container| container.module_path())
            .expect("a module part has a module path")
            .dotted();

        let mut pending = part
            .declarations()
            .iter()
            .map(|id| (*id, None::<String>, part.surface().is_internal()))
            .collect::<Vec<(DeclarationId, _, _)>>();

        while let Some((id, parent, is_internal)) = pending.pop() {
            let declaration = table.declaration(id).expect("a declared ID resolves");

            let anchor = declaration.syntax_anchor();

            let Some(signature) = signatures.remove(&anchor) else {
                continue;
            };

            let is_internal = is_internal || declaration.surface().is_internal();

            let name = declaration
                .name()
                .and_then(DeclarationName::as_identifier)
                .unwrap_or(&signature);

            let name = parent.map_or_else(|| name.to_owned(), |parent| format!("{parent}.{name}"));

            if let Some(members) = declaration.child_container().and_then(|id| table.container(id)) {
                pending.extend(members.declarations().iter().map(|id| (*id, Some(name.clone()), is_internal)));
            }

            contracts.insert(
                DeclarationPath { module: module.clone(), name },
                Contract { signature, is_internal, anchor },
            );
        }
    }

    Ok(contracts)
}

/// Returns the tokens of each declaration without the declarations inside it, its body and its initial value.
fn signatures(compilation: &Compilation) -> BTreeMap<SyntaxAnchor, String> {
    let kinds = compilation
        .declaration_table()
        .declarations()
        .iter()
        .filter(|declaration| has_own_signature(declaration.kind()))
        .map(|declaration| (declaration.syntax_anchor(), declaration.kind()))
        .collect::<BTreeMap<_, _>>();

    let mut signatures = BTreeMap::new();

    for unit in compilation.syntax_tree().source_units() {
        let source = compilation
            .source(SyntaxAnchor::from_node(unit).source_id())
            .expect("a parsed source is loaded");

        let mut open = Vec::<(SyntaxAnchor, Vec<SyntaxToken>)>::new();

        walk_syntax_node(unit, |event| {
            match event {
                SyntaxWalkEvent::EnterNode(node) => {
                    if is_implementation(node.kind()) {
                        return SyntaxWalkControl::SkipChildren;
                    }

                    let anchor = SyntaxAnchor::from_node(&node);

                    if kinds.contains_key(&anchor) {
                        open.push((anchor, Vec::new()));
                    }
                }
                SyntaxWalkEvent::Token(token) => {
                    if let Some((_, tokens)) = open.last_mut() {
                        tokens.push(token.to_token());
                    }
                }
                SyntaxWalkEvent::ExitNode(node) => {
                    let anchor = SyntaxAnchor::from_node(&node);

                    if let Some((_, tokens)) = open.pop_if(|(open, _)| *open == anchor) {
                        signatures.insert(anchor, signature(kinds[&anchor], &tokens, source.text()));
                    }
                }
            }

            SyntaxWalkControl::Continue
        });
    }

    signatures
}

/// Whether a declaration is compared by itself. A parameter belongs to the signature of its callable, where its
/// position counts.
fn has_own_signature(kind: DeclarationKind) -> bool {
    !matches!(
        kind,
        DeclarationKind::Using
            | DeclarationKind::Export
            | DeclarationKind::GenericTypeParameter
            | DeclarationKind::GenericConstParameter
            | DeclarationKind::CallableParameter
            | DeclarationKind::PredicateParameter
            | DeclarationKind::UnionPayloadField
    )
}

/// Whether a part of a declaration only describes how it works.
fn is_implementation(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::CallableBodyBlockExpression
            // What the body of a trusted callable uses. It follows from the body.
            | SyntaxKind::UsesClause
            // Who calls the declaration from outside Bray, and how.
            | SyntaxKind::AbiDirective
            | SyntaxKind::TargetDirective
            | SyntaxKind::LinkDirective
            | SyntaxKind::SymbolDirective
    )
}

fn signature(kind: DeclarationKind, tokens: &[SyntaxToken], source: &str) -> String {
    let has_value = matches!(kind, DeclarationKind::Constant | DeclarationKind::Static);

    let mut words = tokens
        .iter()
        .take_while(|token| !has_value || token.kind() != SyntaxKind::EqualsToken)
        .filter_map(|token| token.text(source))
        .collect::<Vec<_>>();

    // Every operating system names its own types, so only the fact that a type is native counts.
    while let Some(start) = words
        .windows(5)
        .position(|path| matches!(path, ["std", ".", "os", ".", "unix" | "windows"]))
    {
        let end = words.len().min(start + 7);

        words.splice(start..end, ["<native>"]);
    }

    words.join(" ")
}

fn location(root: &Path, view: &TargetView, contract: &Contract) -> String {
    let source = view
        .compilation
        .source(contract.anchor.source_id())
        .expect("a declaring source is loaded");

    let start = LineIndex::new(source.text())
        .expect("a loaded source fits text offsets")
        .line_column(contract.anchor.range().start())
        .expect("a declaration is inside its source");

    let path = source.origin().file_path().map_or_else(String::new, |path| {
        path.strip_prefix(root).unwrap_or(path).to_string_lossy().replace('\\', "/")
    });

    format!("{path}:{}:{}", start.line(), start.column())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use bray_source::{SourceIdentity, SourceInput, SourceVersion};

    use super::{differences, views};

    fn check(source: &str) -> Vec<String> {
        let views = views("fixture", || {
            Ok(vec![SourceInput::virtual_text(
                SourceIdentity::new(0),
                "fixture",
                SourceVersion::new(0),
                source,
            )])
        })
        .expect("the fixture loads");

        differences(Path::new(""), &views)
            .into_iter()
            .map(|(_, failure)| failure)
            .collect()
    }

    /// Declares one part of a module for Windows and one for the other targets.
    fn parts(windows: &str, unix: &str) -> String {
        format!(
            "module app;\n@target(target.identity.SYSTEM == \"windows\")\nmodule app.native\n{{\n{windows}\n}}\n\
             @target(target.identity.SYSTEM != \"windows\")\nmodule app.native\n{{\n{unix}\n}}\n"
        )
    }

    #[test]
    fn parts_may_differ_in_what_only_their_own_target_needs() {
        let failures = check(&parts(
            "const LIMIT: usize = 1;\nfunc read(pos count: usize) -> usize { return count; }\ninternal func only_here() {}",
            "const LIMIT: usize = 2;\nfunc read(pos count: usize) -> usize { return 0; }",
        ));

        assert_eq!(failures, Vec::<String>::new());
    }

    #[test]
    fn a_public_declaration_needs_to_exist_on_every_target() {
        let failures = check(&parts(
            "func read() {}\nstruct Handle { raw: usize; }",
            "func read() {}\nstruct Handle {}",
        ));

        assert_eq!(
            failures,
            [
                ":6:17: app.native.Handle.raw doesn't exist on x86_64-unknown-linux-gnu, aarch64-unknown-linux-gnu, \
              x86_64-apple-darwin, aarch64-apple-darwin"
            ]
        );
    }

    #[test]
    fn a_declaration_needs_the_same_signature_on_every_target() {
        let failures = check(&parts(
            "internal func read(pos b: u16, pos a: u8) {}",
            "internal func read(pos a: u8, pos b: u16) {}",
        ));

        assert_eq!(
            failures,
            [
                "app.native.read has different signatures:\n  x86_64-unknown-linux-gnu at :10:1: internal func read ( pos \
              a : u8 , pos b : u16 )\n  x86_64-pc-windows-msvc at :5:1: internal func read ( pos b : u16 , pos a : u8 )"
            ]
        );
    }
}
