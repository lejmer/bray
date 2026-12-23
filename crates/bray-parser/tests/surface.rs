use std::collections::BTreeSet;

use bray_parser::parse_source_unit;
use bray_source::{SourceId, SourceIdentity, SourceOrigin, SourceSnapshot, SourceVersion, StableRange};
use bray_syntax::{
    SourceSyntaxNode, SourceUnitSyntax, SyntaxKind, SyntaxWalkControl, SyntaxWalkEvent, walk_source_unit,
};

/// A source with a body in every place that can hold one.
const SOURCE: &str = "module app;

const limit: i32 = 1 + 2;
static mut counter: i32 = 0;
predicate small(value: i32) = value < 10;

// before the function
func scale(factor: i32, by: i32 = 2) -> i32
    requires(factor > 0)
{
    let twice = lambda(value: i32) -> i32 { return value * by; };

    // note
    return twice(factor);
}

struct Point
{
    x: i32 = 1;

    func length(self) -> i32
    {
        return self.x;
    }
}

func last() {} // end
";

#[test]
fn nodes_outside_bodies_keep_their_anchors() {
    let source = parse(SOURCE);
    let surface = nodes(&source.surface());

    assert!(surface.is_subset(&nodes(&source)));
}

#[test]
fn broken_bodies_keep_the_anchors_around_them() {
    let source = parse(&SOURCE.replace("return twice(factor);", "return twice(factor"));
    let surface = nodes(&source.surface());

    assert!(surface.is_subset(&nodes(&source)));
}

#[test]
fn surfaces_hold_nothing_of_a_body() {
    let surface = parse(SOURCE).surface();

    assert!(
        nodes(&surface)
            .iter()
            .all(|(kind, ..)| *kind != SyntaxKind::ReturnExpression)
    );
}

#[test]
fn body_edits_keep_the_content_of_the_surface() {
    assert_same_surface("return self.x;", "let x = self.x;\n        return x + 1;", true);
}

#[test]
fn initializer_edits_keep_the_content_of_the_surface() {
    assert_same_surface("1 + 2", "40", true);
}

#[test]
fn comments_keep_the_content_of_the_surface() {
    assert_same_surface("// before the function", "/* a longer comment */\n", true);
}

#[test]
fn comments_in_a_signature_change_the_content_of_the_surface() {
    assert_same_surface("requires(factor > 0)", "requires(factor /* scale */ > 0)", false);
}

#[test]
fn an_edit_changes_only_its_own_body() {
    let edited = SOURCE.replace("return self.x;", "return self.x + 1;");

    assert_eq!(changed_bodies(&edited), [9]);
}

#[test]
fn a_comment_in_a_body_changes_the_body() {
    let edited = SOURCE.replace("// note", "// another note");

    assert_eq!(changed_bodies(&edited), [7]);
}

#[test]
fn a_comment_between_declarations_changes_no_body() {
    let edited = SOURCE.replace("// before the function", "// a longer comment\n");

    assert_eq!(changed_bodies(&edited), [0; 0]);
}

#[test]
fn renames_change_the_content_of_the_surface() {
    assert_same_surface("func last", "func final", false);
}

#[test]
fn contract_edits_change_the_content_of_the_surface() {
    assert_same_surface("factor > 0", "factor > 1", false);
}

#[test]
fn a_constant_in_a_signature_belongs_to_the_surface() {
    let [before, after] = [3, 4].map(|step| {
        let text = format!("module app; struct Items {{ all: [u8; {{ const STEP: usize = {step}; yield STEP; }}]; }}");

        parse(&text).surface()
    });

    assert!(!before.has_same_content(&after));
}

#[test]
fn a_body_that_breaks_changes_the_content_of_the_surface() {
    assert_same_surface("return self.x;", "return self.;", false);
}

fn assert_same_surface(before: &str, after: &str, expected: bool) {
    let edited = SOURCE.replace(before, after);

    assert_ne!(edited, SOURCE, "the source contains {before}");

    assert_eq!(
        parse(SOURCE).surface().has_same_content(&parse(&edited).surface()),
        expected
    );
}

fn changed_bodies(edited: &str) -> Vec<u32> {
    parse(SOURCE).changed_bodies(&parse(edited)).collect()
}

fn nodes(source: &SourceUnitSyntax) -> BTreeSet<(SyntaxKind, StableRange, StableRange, bool)> {
    let mut nodes = BTreeSet::new();

    walk_source_unit(source, |event| {
        if let SyntaxWalkEvent::EnterNode(node) = event {
            let (full, text) = source
                .source()
                .layout()
                .stable_node_ranges(node.full_range(), node.range());

            nodes.insert((node.kind(), full, text, node.is_recovered()));
        }

        SyntaxWalkControl::Continue
    });

    nodes
}

fn parse(text: &str) -> SourceUnitSyntax {
    let source = SourceSnapshot::new(
        SourceId::new(0),
        SourceIdentity::new(0),
        SourceOrigin::virtual_source("surface-test"),
        SourceVersion::new(0),
        text,
    )
    .expect("a test source is short");

    parse_source_unit(&source).source_unit().clone()
}
