use bray_source::{SourceIdentity, SourceInput, SourceVersion};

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
                "const IS_OPEN: bool = true;",
                "const IS_OPEN: bool = false;",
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

const func add(pos value: usize) -> usize { return value % 100 + 1; }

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
                "const lambda(pos value: usize) -> usize { return value % 100 * 2; }",
                "const lambda(pos value: usize) -> usize requires(value > 9) { return value - 9; }",
                "const lambda(pos value: usize) -> usize { let twice = const lambda(pos inner: usize) -> usize { return inner % 100 * 2; }; return twice(value); }",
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

/// Another part of a module, which comes and goes, moves to other modules and has declarations in other orders.
const PARTS: EditedFile = EditedFile {
    template: r#"<gate>module <module>;

<link>
<functions>

public trait Named
{
    func label() -> i32;
    <member>
}

impl square_named = app.shapes.Square(Named)
{
    <fulfillments>
}

func labels(pos square: &app.shapes.Square) -> i32
{
    return <call>;
}
"#,
    slots: &[
        Slot {
            name: "gate",
            texts: &[
                "",
                "@target(false)\n",
                "@test\n",
                "@target(true)\n",
                "@target(IS_OPEN)\n",
            ],
        },
        Slot {
            name: "module",
            texts: &["app.shapes", "app.shapes.parts", "app.users", "app"],
        },
        Slot {
            name: "link",
            texts: &[
                "",
                "export app.users.first;",
                "using app.choices;",
                "export app.choices.Reply;",
            ],
        },
        Slot {
            name: "functions",
            texts: &[
                "func one() -> i32 { return 1; }\n\nfunc two() -> i32 { return one() + one(); }",
                "func two() -> i32 { return one() + one(); }\n\nfunc one() -> i32 { return 1; }",
                "func one() -> i32 { return 1; }",
                "func two() -> i32 { return one() + one(); }",
                "func one() -> i32 { return 1; }\n\nfunc double(pos value: i32) -> i32 { return value; }",
            ],
        },
        Slot {
            name: "member",
            texts: &["", "func rank() -> i32;", "func label() -> i32;"],
        },
        Slot {
            name: "fulfillments",
            texts: &[
                "func label() -> i32 { return one(); }",
                "func label() -> i32 { return two(); }",
                "func label() -> i32 { return one(); }\n    func rank() -> i32 { return 2; }",
                "",
            ],
        },
        Slot {
            name: "call",
            texts: &[
                "square.label()",
                "square.size()",
                "square.rank()",
                "app.shapes.one()",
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

/// A package of a few files that random edits change, with errors and without.
pub struct EditedProject {
    files: Vec<ProjectFile>,
    random: u64,
}

impl EditedProject {
    /// Creates the package without errors. The same seed gives the same edits.
    pub fn new(seed: u64) -> Self {
        let files = [&SHAPES, &USERS, &CHOICES, &PARTS]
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
    /// collect errors. Returns a description of the edit.
    pub fn edit(&mut self) -> String {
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

    /// Returns the files that are present.
    pub fn sources(&self) -> Vec<SourceInput> {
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
