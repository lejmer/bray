use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Serialize;
use syn::visit::Visit;

use super::options::{Options, Packages, Tier};

/// Every workspace package except these belongs to the compiler. The runtime crates link the bootstrap that
/// `runtime-artifact build` publishes. The task runner and tool packages do not depend on the compiler.
const NON_COMPILER_PACKAGES: &[&str] = &[
    "bray-runtime",
    "bray-runtime-adapter",
    "xtask",
    "prose-style",
    "rust-style",
    "bray-llvm-toolchain",
    "bray-worktree-cache",
];

/// The package whose tests dominate the build and execution time. `Packages::Compilation` selects it alone, and
/// `Packages::Others` selects every other compiler package.
const COMPILATION_PACKAGE: &str = "bray-compilation";

#[derive(Serialize)]
pub(super) struct SelectedTest {
    /// The package and test target, such as `brayc/command_routing`.
    pub(super) binary: String,
    pub(super) executable: PathBuf,
    /// The package root, where the test executable runs as it does under `cargo test`.
    #[serde(skip)]
    pub(super) directory: PathBuf,
    pub(super) name: String,
    pub(super) tier: String,
}

/// Builds the tests of the selected compiler packages in one Cargo invocation, so they share one feature set.
pub(super) fn inventory(root: &Path, profile: &str, packages: Packages) -> Result<Vec<SelectedTest>, String> {
    let mut build = std::process::Command::new("cargo");

    build.current_dir(root).args([
        "test",
        "--profile",
        profile,
        "--no-run",
        "--message-format=json",
    ]);

    if packages == Packages::Compilation {
        build.args(["--package", COMPILATION_PACKAGE]);
    } else {
        build.arg("--workspace");

        for package in NON_COMPILER_PACKAGES {
            build.args(["--exclude", package]);
        }

        if packages == Packages::Others {
            build.args(["--exclude", COMPILATION_PACKAGE]);
        }
    }

    let output = crate::command::require_success(build, "compiler test preparation")?;
    let mut package_tags = BTreeMap::new();
    let mut tests = Vec::new();

    for line in output.stdout.split(|byte| *byte == b'\n').filter(|line| !line.is_empty()) {
        let artifact: serde_json::Value =
            serde_json::from_slice(line).map_err(|error| format!("invalid Cargo artifact: {error}"))?;

        if artifact["reason"] != "compiler-artifact" || artifact["profile"]["test"] != true {
            continue;
        }

        let Some(executable) = artifact["executable"].as_str() else {
            continue;
        };

        let directory = Path::new(artifact["manifest_path"].as_str().ok_or("test artifact has no manifest path")?)
            .parent()
            .ok_or("test artifact manifest has no package directory")?
            .to_path_buf();

        let package = package_name(&artifact, &directory)?;
        let target = artifact["target"]["name"].as_str().ok_or("test artifact has no target name")?;
        let binary = format!("{package}/{target}");

        if !package_tags.contains_key(&directory) {
            package_tags.insert(directory.clone(), tier_tags(&directory)?);
        }

        let tags = &package_tags[&directory];
        let all = list(&directory, executable, false)?;
        let ignored = list(&directory, executable, true)?;

        for name in all {
            let tier = if ignored.contains(&name) {
                let short_name = name.rsplit("::").next().expect("test has a name");

                tags.get(short_name)
                    .copied()
                    .ok_or_else(|| format!("ignored compiler test {binary} {name} needs a tier tag"))?
            } else {
                Tier::Fast
            };

            tests.push(SelectedTest {
                binary: binary.clone(),
                executable: executable.into(),
                directory: directory.clone(),
                name,
                tier: tier.name().to_owned(),
            });
        }
    }

    // Every package set holds tests, so an empty inventory means that the cut lost its packages.
    if tests.is_empty() {
        return Err(format!("the {} compiler packages have no tests", packages.name()));
    }

    tests.sort_by(|left, right| (&left.binary, &left.name).cmp(&(&right.binary, &right.name)));

    Ok(tests)
}

/// Cargo writes a path package's identifier as `path+file:///<directory>#<name>@<version>`, and omits the name
/// when it matches the directory name.
fn package_name(artifact: &serde_json::Value, directory: &Path) -> Result<String, String> {
    let identifier = artifact["package_id"]
        .as_str()
        .ok_or("test artifact has no package identifier")?;

    let (_, fragment) = identifier
        .rsplit_once('#')
        .ok_or_else(|| format!("test artifact package identifier has no fragment: {identifier}"))?;

    match fragment.split_once('@') {
        Some((name, _)) => Ok(name.to_owned()),
        None => directory
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_owned)
            .ok_or_else(|| format!("test package directory has no name: {}", directory.display())),
    }
}

fn list(directory: &Path, executable: &str, ignored: bool) -> Result<std::collections::BTreeSet<String>, String> {
    let mut command = std::process::Command::new(executable);

    command.current_dir(directory).args(["--list", "--format", "terse"]);

    if ignored {
        command.arg("--ignored");
    }

    let output = crate::command::require_success(command, "compiler test discovery")?;

    let text = String::from_utf8(output.stdout).map_err(|error| format!("invalid test list: {error}"))?;

    Ok(text
        .lines()
        .filter_map(|line| line.strip_suffix(": test").map(str::to_owned))
        .collect())
}

pub(super) fn select(tests: Vec<SelectedTest>, options: &Options) -> Vec<SelectedTest> {
    tests
        .into_iter()
        .filter(|test| options.filter.as_ref().is_none_or(|filter| test.name.contains(filter)))
        .filter(|test| options.tier.selects(&test.tier))
        .enumerate()
        .filter_map(|(index, test)| (index % options.shards == options.shard - 1).then_some(test))
        .collect()
}

// A bounded argument batch works on Windows as well as Unix. Each batch retains fixture caches.
pub(super) fn batches(tests: &[SelectedTest]) -> Vec<&[SelectedTest]> {
    let mut batches = Vec::new();
    let mut start = 0;
    let mut bytes = 0;

    for (index, test) in tests.iter().enumerate() {
        if index > start
            && (tests[start].executable != test.executable || bytes + test.name.encode_utf16().count() + 3 > 24_000)
        {
            batches.push(&tests[start..index]);
            start = index;
            bytes = 0;
        }

        bytes += test.name.encode_utf16().count() + 3;
    }

    if start < tests.len() {
        batches.push(&tests[start..]);
    }

    batches
}

pub(super) fn tier_tags(directory: &Path) -> Result<BTreeMap<String, Tier>, String> {
    let mut files = Vec::new();

    crate::workspace::collect_rust_files(directory, &mut files)?;

    let mut tags = Tags::default();

    for path in files {
        let source =
            std::fs::read_to_string(&path).map_err(|error| format!("could not read {}: {error}", path.display()))?;

        let parsed =
            syn::parse_file(&source).map_err(|error| format!("could not parse {}: {error}", path.display()))?;

        tags.visit_file(&parsed);
    }

    match tags.error {
        Some(error) => Err(error),
        None => Ok(tags.values),
    }
}

#[derive(Default)]
struct Tags {
    values: BTreeMap<String, Tier>,
    error: Option<String>,
}

impl<'ast> Visit<'ast> for Tags {
    fn visit_item_fn(&mut self, function: &'ast syn::ItemFn) {
        for attribute in &function.attrs {
            if !attribute.path().is_ident("ignore") {
                continue;
            }

            let result = (|| {
                let syn::Meta::NameValue(value) = &attribute.meta else {
                    return Err("compiler ignore needs a tier reason".to_owned());
                };

                let syn::Expr::Lit(value) = &value.value else {
                    return Err("compiler tier must be a literal".to_owned());
                };

                let syn::Lit::Str(value) = &value.lit else {
                    return Err("compiler tier must be a string".to_owned());
                };

                let reason = value.value();

                let name = reason.strip_prefix("tier:").ok_or("compiler ignore needs a tier: prefix")?;

                let tier = Tier::parse(name)?;

                if matches!(tier, Tier::Fast | Tier::All) {
                    return Err("ignored tests must belong to native, proof, or exhaustive".to_owned());
                }

                let name = function.sig.ident.to_string();

                if self.values.insert(name.clone(), tier).is_some() {
                    return Err(format!("ambiguous compiler tier tag: {name}"));
                }

                Ok(())
            })();

            if let Err(error) = result {
                self.error = Some(error);
            }
        }

        syn::visit::visit_item_fn(self, function);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use std::path::PathBuf;

    use super::{Options, SelectedTest, Tier, batches, select};

    fn fixture() -> Vec<SelectedTest> {
        ["a", "b", "c", "d"]
            .map(|name| SelectedTest {
                binary: "compiler".to_owned(),
                executable: "compiler".into(),
                directory: PathBuf::new(),
                name: name.to_owned(),
                tier: if name == "c" {
                    "proof"
                } else {
                    "fast"
                }
                .to_owned(),
            })
            .into_iter()
            .collect()
    }

    #[test]
    fn shards_cover_the_inventory_once_in_stable_order() {
        let filtered = select(
            fixture(),
            &Options {
                tier: Tier::All,
                filter: Some("b".to_owned()),
                ..Options::default()
            },
        );

        assert_eq!(filtered.iter().map(|test| test.name.as_str()).collect::<Vec<_>>(), ["b"]);

        let mut names = BTreeSet::new();

        for shard in 1..=3 {
            for test in select(
                fixture(),
                &Options {
                    tier: Tier::All,
                    shard,
                    shards: 3,
                    ..Options::default()
                },
            ) {
                assert!(names.insert(test.name));
            }
        }

        assert_eq!(names, ["a", "b", "c", "d"].map(str::to_owned).into_iter().collect());

        assert_eq!(
            select(
                fixture(),
                &Options {
                    tier: Tier::Proof,
                    shard: 1,
                    shards: 1,
                    ..Options::default()
                }
            )
            .len(),
            1
        );
    }

    #[test]
    fn argument_batches_keep_every_test_and_separate_binaries() {
        let mut tests = fixture();

        tests[2].executable = "other".into();

        let groups = batches(&tests);

        assert_eq!(groups.iter().map(|group| group.len()).collect::<Vec<_>>(), [2, 1, 1]);

        assert_eq!(groups.iter().map(|group| group.len()).sum::<usize>(), tests.len());

        let many: Vec<_> = (0..200)
            .map(|index| SelectedTest {
                binary: "compiler".to_owned(),
                executable: "compiler".into(),
                directory: PathBuf::new(),
                name: format!("case_{index}"),
                tier: "fast".to_owned(),
            })
            .collect();

        let groups = batches(&many);

        assert_eq!(groups.len(), 1, "short names share a provider process");

        for test in &mut tests {
            test.name = "x".repeat(13_000);
        }

        assert!(batches(&tests).iter().all(|group| group.len() == 1));

        assert_eq!(
            groups.into_iter().flatten().map(|test| &test.name).collect::<Vec<_>>(),
            many.iter().map(|test| &test.name).collect::<Vec<_>>()
        );
    }
}
