use std::collections::BTreeSet;
use std::path::Path;

use bray_declarations::{DeclarationKind, DiscoveredDeclaration, discover_source_unit_declarations};
use bray_parser::parse_source_unit;
use bray_source::{SourceId, SourceIdentity, SourceOrigin, SourceSnapshot, SourceVersion, TextSize};
use bray_syntax::{IrrefutablePatternSyntax, SyntaxWalkControl, SyntaxWalkEvent, walk_syntax_node};

use super::exemption;
use super::name::{self, Case};
use super::violation::{Rule, Violation};
use crate::workspace;

const LINE_LIMIT: usize = 800;

/// One source file, with what other files need to know about it.
struct SourceFile {
    path: String,
    text: String,
    /// The modules that the file contributes to.
    modules: BTreeSet<String>,
    has_declarations: bool,
    violations: Vec<Violation>,
}

/// Checks every maintained Bray source file.
pub(crate) fn check_workspace(root: &Path) -> Result<(), String> {
    let mut files = Vec::new();

    for path in crate::source_format::maintained_sources(root)? {
        let text = std::fs::read_to_string(&path).map_err(|error| workspace::io_error("read", &path, error))?;

        let relative = path
            .strip_prefix(root)
            .expect("a maintained source is inside the workspace")
            .components()
            .map(|component| component.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");

        files.push(inspect(relative, text)?);
    }

    let failures = failures(files);

    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

fn failures(mut files: Vec<SourceFile>) -> Vec<String> {
    let roots = files
        .iter()
        .map(|file| file.has_declarations && is_split(file, &files))
        .collect::<Vec<_>>();

    for (file, is_filled_root) in files.iter_mut().zip(roots) {
        if is_filled_root {
            file.violations.push(Violation {
                rule: Rule::ModuleRoot,
                offset: None,
                message: "the root file of a split module holds no declarations, only the module itself".to_owned(),
            });
        }
    }

    files
        .into_iter()
        .flat_map(|file| exemption::apply(&file.path, &file.text, file.violations))
        .collect()
}

/// Whether files in the directory beside a file contribute to the same module.
fn is_split(root: &SourceFile, files: &[SourceFile]) -> bool {
    let directory = format!("{}/", root.path.strip_suffix(".bray").expect("a Bray source has its extension"));

    files
        .iter()
        .filter(|file| file.path.strip_prefix(&directory).is_some_and(|name| !name.contains('/')))
        .any(|file| !file.modules.is_disjoint(&root.modules))
}

fn inspect(path: String, text: String) -> Result<SourceFile, String> {
    let snapshot = SourceSnapshot::new(
        SourceId::new(0),
        SourceIdentity::new(0),
        SourceOrigin::virtual_source(path.as_str()),
        SourceVersion::new(1),
        text.as_str(),
    )
    .map_err(|error| format!("could not load {path}: {error:?}"))?;

    let parsed = parse_source_unit(&snapshot);
    let discovered = discover_source_unit_declarations(parsed.source_unit());
    let mut violations = file_violations(&path, &text);
    let mut modules = BTreeSet::new();
    let mut has_declarations = false;

    for part in discovered.chunk().module_parts() {
        modules.insert(part.path().dotted());

        for segment in part.path().segments() {
            check_name(
                segment,
                Case::Snake,
                "module",
                part.span().resolve(&snapshot).start(),
                &mut violations,
            );
        }

        let mut has_item = false;

        for declaration in part.declarations() {
            if matches!(declaration.kind(), DeclarationKind::Using | DeclarationKind::Export) {
                if has_item {
                    violations.push(Violation {
                        rule: Rule::ImportOrder,
                        offset: Some(declaration.span().resolve(&snapshot).start()),
                        message: "`using` and `export` declarations come before the other declarations of a module"
                            .to_owned(),
                    });
                }
            } else {
                has_item = true;

                check_declaration(&snapshot, declaration, &mut violations);
            }
        }

        has_declarations |= !part.declarations().is_empty();
    }

    walk_syntax_node(parsed.source_unit(), |event| {
        if let SyntaxWalkEvent::EnterNode(node) = event
            && let Some(pattern) = node.cast::<IrrefutablePatternSyntax>()
            // A path before a brace names the type that the pattern takes apart.
            && pattern.open_brace_token().is_none()
            && let Some(name) = pattern
                .identifier_token()
                .map(|name| name.range())
                .or_else(|| pattern.paths().next().map(|name| name.range()))
        {
            let [start, end] = [name.start(), name.end()]
                .map(|offset| usize::try_from(offset.bytes()).expect("a source offset fits in usize"));

            check_name(&text[start..end], Case::Snake, "binding", name.start(), &mut violations);
        }

        SyntaxWalkControl::Continue
    });

    Ok(SourceFile { path, text, modules, has_declarations, violations })
}

fn check_declaration(source: &SourceSnapshot, declaration: &DiscoveredDeclaration, violations: &mut Vec<Violation>) {
    let offset = declaration.span().resolve(source).start();

    if let Some(name) = declaration.name().and_then(|name| name.as_identifier()) {
        let kind = declaration.kind();

        if let Some(case) = declared_case(kind) {
            check_name(name, case, &kind.as_str().replace('_', " "), offset, violations);
        }

        if kind == DeclarationKind::TypeConstructorMember && name.starts_with("try_") {
            violations.push(Violation {
                rule: Rule::DeclarationName,
                offset: Some(offset),
                message: format!(
                    "constructor `{name}` needs no `try_`, because its result type shows that it can fail"
                ),
            });
        }

        // A field or parameter can hold something external. Any other declaration would only state its role.
        if let Some(prefix) = name::role_prefix(name)
            && !matches!(
                kind,
                DeclarationKind::StructField
                    | DeclarationKind::UnionPayloadField
                    | DeclarationKind::CallableParameter
                    | DeclarationKind::PredicateParameter
            )
        {
            violations.push(Violation {
                rule: Rule::DeclarationName,
                offset: Some(offset),
                message: format!("name `{name}` for what it does, without the prefix `{prefix}`"),
            });
        }
    }

    for child in declaration.children() {
        check_declaration(source, child, violations);
    }
}

/// Returns the case that the names of a declaration kind use.
const fn declared_case(kind: DeclarationKind) -> Option<Case> {
    match kind {
        DeclarationKind::Struct
        | DeclarationKind::Union
        | DeclarationKind::Trait
        | DeclarationKind::CallableContract
        | DeclarationKind::NamedTraitImplementation
        | DeclarationKind::UnionVariant
        | DeclarationKind::GenericTypeParameter => Some(Case::Pascal),
        DeclarationKind::Function
        | DeclarationKind::Predicate
        | DeclarationKind::CallableOverload
        | DeclarationKind::ImplementationOverload
        | DeclarationKind::StructField
        | DeclarationKind::TraitPredicateMember
        | DeclarationKind::TraitCallableMember
        | DeclarationKind::TypeConstructorMember
        | DeclarationKind::TypeCallableMember
        | DeclarationKind::CallableParameter
        | DeclarationKind::PredicateParameter
        | DeclarationKind::UnionPayloadField => Some(Case::Snake),
        DeclarationKind::Constant | DeclarationKind::TraitConstantMember | DeclarationKind::GenericConstParameter => {
            Some(Case::Screaming)
        }
        _ => None,
    }
}

fn check_name(name: &str, case: Case, kind: &str, offset: TextSize, violations: &mut Vec<Violation>) {
    if !case.accepts(name) {
        violations.push(Violation {
            rule: Rule::DeclarationName,
            offset: Some(offset),
            message: format!("{kind} `{name}` must use {}", case.description()),
        });
    }
}

fn file_violations(path: &str, text: &str) -> Vec<Violation> {
    let mut violations = Vec::new();

    // `check_fixture_source_names` checks the names of compiled fixtures, which describe scenarios.
    if path.starts_with("xtask/fixtures/") {
        return violations;
    }

    let stem = path
        .rsplit('/')
        .next()
        .and_then(|name| name.strip_suffix(".bray"))
        .expect("a Bray source has its extension");

    if let Some(message) = name::file_name_problem(stem) {
        violations.push(Violation { rule: Rule::FileName, offset: None, message });
    }

    let lines = text.lines().count();

    if lines > LINE_LIMIT && !path.contains("/tests/") && !text.starts_with("// Generated by ") {
        violations.push(Violation {
            rule: Rule::FileTooLarge,
            offset: None,
            message: format!("the file has {lines} lines, but {LINE_LIMIT} is the limit: split it by concept"),
        });
    }

    violations
}

#[cfg(test)]
mod tests {
    use super::{failures, inspect};

    fn check(files: &[(&str, &str)]) -> Vec<String> {
        failures(
            files
                .iter()
                .map(|(path, text)| inspect((*path).to_owned(), (*text).to_owned()).expect("a test source loads"))
                .collect(),
        )
    }

    #[test]
    fn conventional_sources_pass() {
        assert_eq!(
            check(&[(
                "standard-library/std/src/text.bray",
                r"module std.text;

using std.memory;

const LIMIT_8: usize = 4;

callable Visit = func(pos value: u8);

union Choice<T, const N: usize>
{
    First(value: T);
    Second;
}

struct IoError
{
    raw_code: i32;
}

func read(pos source: &[u8], _count: usize) -> usize
{
    let (first, _) = split(source);

    return first;
}
"
            )]),
            Vec::<String>::new()
        );
    }

    #[test]
    fn names_in_the_wrong_case_are_reported_at_their_declaration() {
        assert_eq!(
            check(&[(
                "runtime/bootstrap/src/names.bray",
                r"module names;

const limit: usize = 4;

struct IOError
{
    rawCode: i32;
}

func helper_read()
{
    let Total = 1;
}
"
            )]),
            [
                "runtime/bootstrap/src/names.bray:3:1: constant `limit` must use SCREAMING_SNAKE_CASE (declaration-name)",
                "runtime/bootstrap/src/names.bray:5:1: struct `IOError` must use PascalCase, with initialisms written as \
                 words (declaration-name)",
                "runtime/bootstrap/src/names.bray:7:5: struct field `rawCode` must use snake_case (declaration-name)",
                "runtime/bootstrap/src/names.bray:10:1: name `helper_read` for what it does, without the prefix \
                 `helper_` (declaration-name)",
                "runtime/bootstrap/src/names.bray:12:9: binding `Total` must use snake_case (declaration-name)",
            ]
        );
    }

    #[test]
    fn imports_come_first_in_each_module_part() {
        assert_eq!(
            check(&[(
                "examples/order.bray",
                "module order;\n\nfunc run() {}\n\nusing std.memory;\n\nmodule tests\n{\n    using std.memory;\n}\n"
            )]),
            [
                "examples/order.bray:5:1: `using` and `export` declarations come before the other declarations of a module \
              (import-order)"
            ]
        );
    }

    #[test]
    fn a_split_module_has_a_thin_root() {
        let part = (
            "standard-library/std/src/bytes/buffer.bray",
            "module std.bytes;\n\nfunc grow() {}\n",
        );

        let nested = (
            "standard-library/std/src/bytes/buffer.bray",
            "module std.bytes.buffer;\n\nfunc grow() {}\n",
        );

        let root = "standard-library/std/src/bytes.bray";

        assert_eq!(check(&[(root, "module std.bytes;\n"), part]), Vec::<String>::new());

        assert_eq!(
            check(&[(root, "module std.bytes;\n\nfunc clear() {}\n"), nested]),
            Vec::<String>::new()
        );

        assert_eq!(
            check(&[(root, "module std.bytes;\n\nfunc clear() {}\n"), part]),
            [
                "standard-library/std/src/bytes.bray: the root file of a split module holds no declarations, only the module \
                 itself (module-root)"
            ]
        );
    }

    #[test]
    fn exemptions_need_a_reason_and_a_use() {
        let long = format!("module table;\n{}", "\n".repeat(800));
        let path = "standard-library/std/src/table.bray";
        let allowed = format!("// bray-style: allow(file-too-large, reason = \"one flat table\")\n{long}");

        assert_eq!(check(&[(path, &allowed)]), Vec::<String>::new());

        assert_eq!(
            check(&[(path, &format!("// Generated by a tool.\n{long}"))]),
            Vec::<String>::new()
        );

        assert_eq!(
            check(&[(path, &long)]),
            [
                "standard-library/std/src/table.bray: the file has 801 lines, but 800 is the limit: split it by concept \
              (file-too-large)"
            ]
        );

        for (comment, problem) in [
            (
                "allow(file-too-large, reason = \"\")",
                "write the exemption as `// bray-style: allow(<rule>, reason = \"<why>\")`",
            ),
            (
                "allow(import-order, reason = \"historic\")",
                "the exemption from import-order has no effect",
            ),
        ] {
            assert_eq!(
                check(&[(path, &format!("// bray-style: {comment}\nmodule table;\n"))]),
                [format!("{path}:1: {problem}")]
            );
        }
    }
}
