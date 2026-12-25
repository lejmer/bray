//! Compares revised snapshots with fresh ones over sequences of edits.

use bray_compilation::Compilation;
use bray_diagnostics::DiagnosticBag;
use bray_source::{SourceIdentity, SourceInput, SourceVersion};

use crate::test_support::package_identity;

/// A place in a source, with the texts that an edit can put there.
struct Slot {
    name: &'static str,
    texts: &'static [&'static str],
}

struct EditedFile {
    template: &'static str,
    slots: &'static [Slot],
}

const SHAPES: EditedFile = EditedFile {
    template: r#"module app.shapes;
<between>
public trait Measure
{
    func size() -> <size>;
}

public struct Square
{
    side: <side>;<field>
}

impl square_measure = Square(Measure)
{
    func size() -> <size>
    {
        <implementation>
    }
}

public const LIMIT: i32 = <limit>;
<constant>
public func <name>(pos value: i32<parameter>) -> i32 <clauses>
{
    <body>
}
"#,
    slots: &[
        Slot {
            name: "between",
            texts: &[
                "",
                "\n// A note.\n",
                "\n\n\n",
                "\nconst HIDDEN: i32 = 7;\n",
                "\nfunc spare() {}\n",
            ],
        },
        Slot { name: "size", texts: &["i32", "i32", "bool"] },
        Slot {
            name: "side",
            texts: &["i32", "i32", "Missing", "bool"],
        },
        Slot {
            name: "field",
            texts: &[
                "",
                " extra: bool;",
                " side: i32;",
                " items: [u8; { const STEP: usize = LIMIT as usize; yield STEP; }];",
            ],
        },
        Slot {
            name: "implementation",
            texts: &[
                "return self.side;",
                "// Ä note.\n        return 1;",
                "return LIMIT;",
                "return absent;",
                "return",
            ],
        },
        Slot {
            name: "limit",
            texts: &["3", "1 + 2", "true", "OTHER", "LIMIT", "1 +", ""],
        },
        Slot {
            name: "constant",
            texts: &[
                "",
                "public const OTHER: i32 = 4;",
                "public const OTHER: i32 = LIMIT;",
            ],
        },
        Slot {
            name: "name",
            texts: &["double", "double", "twice"],
        },
        Slot {
            name: "parameter",
            texts: &["", "", ", flag: bool", ", flag: bool = true"],
        },
        Slot {
            name: "clauses",
            texts: &[
                "",
                "requires(value > 0)",
                "requires(value > 0) // A note.",
                "ensures(result > absent)",
                "executes(pure)",
            ],
        },
        Slot {
            name: "body",
            texts: &[
                "return value * 2;",
                "return value * 2; // Twice.",
                "let unused: bool = 1;\n    return value;",
                "return true;",
                "return value *",
                "let apply = lambda(inner: i32) -> i32 { return inner + value; };\n    return apply(value);",
                "let apply = lambda(inner: i32) -> i32 requires(inner > 0) { return inner; };\n    return apply(0);",
                "}",
                "{",
            ],
        },
    ],
};

const USERS: EditedFile = EditedFile {
    template: r#"module app.users;

<using>
<between>
func first() -> i32
{
    <first>
}

func second(square: app.shapes.Square) -> i32
{
    <second>
}
<tail>"#,
    slots: &[
        Slot {
            name: "using",
            texts: &[
                "using app.shapes;",
                "using app.shapes; // A note.",
                "",
                "using app.missing;",
            ],
        },
        Slot {
            name: "between",
            texts: &["", "/* A note. */", "\n\n", "const COUNT: usize = 2;"],
        },
        Slot {
            name: "first",
            texts: &[
                "return app.shapes.double(4);",
                "return app.shapes.double(0);",
                "return app.shapes.twice(4);",
                "return app.shapes.double(4, flag = false);",
                "return app.shapes.LIMIT + app.shapes.double(app.shapes.LIMIT);",
                "let list: [i32; 2] = [1, 2, 3];\n    return list[5];",
                "assert(app.shapes.LIMIT == 3);\n    return 0;",
                "return first();",
                "return app.shapes.double(;",
            ],
        },
        Slot {
            name: "second",
            texts: &[
                "return square.side;",
                "return square.size();",
                "return square.extra;",
                "let moved = square;\n    return square.side;",
                "",
            ],
        },
        Slot {
            name: "tail",
            texts: &[
                "",
                "func third() { let _ = first(); }\n",
                "func first() {}\n",
                "impl app.shapes.Square { func area() -> i32 { return self.side * self.side; } }\n",
            ],
        },
    ],
};

const CHOICES: EditedFile = EditedFile {
    template: r#"module app.choices;

using app.shapes;

public union Reply
{
    Amount(pos value: i32);
    Empty;<variant>
}

public struct Holder<T><constraint>
{
    held: T;
}

func pick<T>(pos holder: &Holder<T>) -> <picked>
{
    <pick>
}

func amount(pos reply: Reply) -> i32
{
    match reply
    {
        case Amount(value) { <amount> }
        <case>
    }
}

func total(pos square: &app.shapes.Square) -> i32
{
    let mut sum: i32 = 0;

    for step in 0..<end>
    {
        <loop>
    }

    return sum;
}

const func add(pos value: usize) -> usize { return value + 1; }

const STEP: const func(pos value: usize) -> usize = <step>;
const STEPPED: usize = <stepped>;

func small<T, const N: usize>(pos value: &T) -> usize
    when(<guard>) { ensures(result < 3) }
{
    return <small>;
}

func limited(pos value: &i32) -> usize ensures(result < 3)
{
    return small<i32, 4>(value);
}

async func later(pos value: i32) -> i32
{
    return value;
}

async func all() -> i32
{
    <await>
}
"#,
    slots: &[
        Slot { name: "variant", texts: &["", " Full;", " Empty;"] },
        Slot {
            name: "constraint",
            texts: &["", " with(T: app.shapes.Measure)", " with(T: Copyable)"],
        },
        Slot { name: "picked", texts: &["&T", "&T", "T"] },
        Slot {
            name: "pick",
            texts: &[
                "return &holder.held;",
                "return holder.held;",
                "return pick<T>(holder);",
            ],
        },
        Slot {
            name: "amount",
            texts: &[
                "return value;",
                "return app.shapes.LIMIT;",
                "return app.shapes.double(value);",
                "return Empty;",
            ],
        },
        Slot {
            name: "case",
            texts: &[
                "case Empty { return 0; }",
                "case Empty { return true; }",
                "case _ { return 0; }",
                "",
            ],
        },
        Slot {
            name: "end",
            texts: &["3", "app.shapes.LIMIT", "app.shapes.OTHER", "square"],
        },
        Slot {
            name: "loop",
            texts: &[
                "sum = step;",
                "break;",
                "sum = square.side;",
                "let step = later;",
                "continue; // A note.",
                "sum = ;",
            ],
        },
        Slot {
            name: "step",
            texts: &[
                "add",
                "const lambda(pos value: usize) -> usize { return value * 2; }",
                "const lambda(pos value: usize) -> usize requires(value > 9) { return value - 9; }",
                "const lambda(pos value: usize) -> usize { let twice = const lambda(pos inner: usize) -> usize { return inner * 2; }; return twice(value); }",
                "absent",
            ],
        },
        Slot {
            name: "stepped",
            texts: &[
                "STEP(5)",
                "STEP(5) // A note.",
                "add(STEP(1))",
                "STEP(true)",
            ],
        },
        Slot {
            name: "guard",
            texts: &[
                "T: Copyable",
                "N > 3",
                "N > 4",
                "T == u32",
                "T: app.shapes.Measure",
            ],
        },
        Slot {
            name: "small",
            texts: &["2", "2 // A note.", "7", "N"],
        },
        Slot {
            name: "await",
            texts: &[
                "return await later(1);",
                "return later(1);",
                "return await missing(1);",
                "let running = later(2);\n    return await running;",
            ],
        },
    ],
};

struct ProjectFile {
    source: &'static EditedFile,
    /// The text that each slot holds.
    selected: Vec<usize>,
    version: u64,
    is_present: bool,
}

impl ProjectFile {
    fn text(&self) -> String {
        let slots = self.source.slots.iter().zip(&self.selected);

        slots.fold(self.source.template.to_owned(), |text, (slot, selected)| {
            text.replace(&format!("<{}>", slot.name), slot.texts[*selected])
        })
    }
}

struct Project {
    files: Vec<ProjectFile>,
    random: u64,
}

impl Project {
    fn new(seed: u64) -> Self {
        let files = [&SHAPES, &USERS, &CHOICES]
            .into_iter()
            .map(|source| ProjectFile {
                source,
                selected: vec![0; source.slots.len()],
                version: 0,
                is_present: true,
            })
            .collect();

        Self { files, random: seed }
    }

    fn below(&mut self, end: usize) -> usize {
        // A small linear generator repeats the same edits in every run.
        self.random = self
            .random
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);

        ((self.random >> 33) as usize) % end
    }

    /// Changes one slot, or adds or removes a file. A slot often returns to its first text, so the project does not
    /// collect errors.
    fn edit(&mut self) -> String {
        let index = self.below(self.files.len());

        if !self.files[index].is_present || self.below(16) == 0 {
            let file = &mut self.files[index];

            file.is_present = !file.is_present;

            return format!("file {index} is present = {}", file.is_present);
        }

        let slot = self.below(self.files[index].selected.len());

        let text = if self.files[index].selected[slot] == 0 {
            self.below(self.files[index].source.slots[slot].texts.len())
        } else {
            0
        };

        let file = &mut self.files[index];

        file.selected[slot] = text;
        file.version += 1;

        format!("{} = {:?}", file.source.slots[slot].name, file.source.slots[slot].texts[text])
    }

    fn sources(&self) -> Vec<SourceInput> {
        (0_u32..)
            .zip(&self.files)
            .filter(|(_, file)| file.is_present)
            .map(|(index, file)| {
                SourceInput::virtual_text(
                    SourceIdentity::new(index),
                    format!("file-{index}"),
                    SourceVersion::new(file.version),
                    file.text(),
                )
            })
            .collect()
    }
}

fn assert_updates_match_fresh_snapshots(seed: u64, count: usize) {
    let mut project = Project::new(seed);
    let mut snapshot = Compilation::load_sources(package_identity(), project.sources());
    let mut edits = Vec::new();

    assert!(!snapshot.check_diagnostics().has_errors(), "{:?}", snapshot.check_diagnostics());

    for _ in 0..count {
        edits.push(project.edit());

        snapshot = snapshot.updated_sources(project.sources());

        let fresh = Compilation::load_sources(package_identity(), project.sources());

        assert_same_diagnostics(snapshot.check_diagnostics(), fresh.check_diagnostics(), &project, &edits);
    }
}

fn assert_same_diagnostics(updated: &DiagnosticBag, fresh: &DiagnosticBag, project: &Project, edits: &[String]) {
    if updated == fresh {
        return;
    }

    let only = |left: &DiagnosticBag, right: &DiagnosticBag| {
        left.iter()
            .filter(|diagnostic| !right.iter().any(|other| other == *diagnostic))
            .map(|diagnostic| format!("\n  {diagnostic:?}"))
            .collect::<String>()
    };

    let sources = project
        .sources()
        .iter()
        .map(|source| format!("\n{}", source.text().unwrap_or_default()))
        .collect::<String>();

    panic!(
        "an update reports other diagnostics than a fresh load after {edits:#?}\nonly updated:{}\nonly fresh:{}\n{sources}",
        only(updated, fresh),
        only(fresh, updated),
    );
}

#[test]
fn updates_report_the_diagnostics_of_a_fresh_load() {
    for seed in 1..=4 {
        assert_updates_match_fresh_snapshots(seed, 40);
    }
}
