use std::num::NonZeroU16;

use bray_formatter::FormatterRule;
use bray_formatter::{
    FormatBytesError, FormatTextError, FormattedSource, FormatterConfiguration, format_bytes, format_text,
};
use bray_parser::parse_source_unit;
use bray_source::SourceOrigin;
use bray_testing::test_source_snapshot;

#[test]
fn formats_discard_shorthand_and_preserves_its_comments() {
    let output = formatted("module app;func main(){_=first();_/* reason */=trusted second();let _:i32=third();}");

    assert!(output.text().contains("_ = first();"), "{}", output.text());

    assert!(
        output.text().contains("_ /* reason */ = trusted second();"),
        "{}",
        output.text()
    );

    assert!(output.text().contains("let _: i32 = third();"), "{}", output.text());

    assert_valid_and_idempotent(&output);
}

#[test]
fn a_comment_line_at_the_start_of_a_short_match_arm_has_the_indent_of_the_body() {
    assert_formats_to(
        "module app;func main(){match value{case 1{\n// First.\nrecord(1);}case 2{/* Second. */record(2);}}}",
        r"
module app;

func main()
{
    match value
    {
        case 1
        {
            // First.
            record(1);
        }
        case 2 { /* Second. */ record(2); }
    }
}
",
    );
}

#[test]
fn separates_a_rest_entry_from_the_preceding_comma() {
    let output = formatted("module app;func main(){match value{case Data(header,..){}case .Failed(code=code,..){}}}");

    assert!(output.text().contains("case Data(header, ..) {}"), "{}", output.text());
    assert!(output.text().contains("case .Failed(code = code, ..) {}"), "{}", output.text());
    assert_valid_and_idempotent(&output);
}

#[test]
fn closes_a_one_element_tuple_pattern_after_its_comma() {
    let output = formatted("module app;func main(){let (only,)=singleton;match pair{case (first,){}}}");

    assert!(output.text().contains("let (only,) = singleton;"), "{}", output.text());
    assert!(output.text().contains("case (first,) {}"), "{}", output.text());
    assert_valid_and_idempotent(&output);
}

#[test]
fn keeps_record_patterns_on_their_line() {
    assert_formats_to(
        "module app;func main(){let Point{x,y=vertical}=point;let {id,name,..}:User=user;match value{case Point{x=0.0,y}{record(y);}case ?{id,..}{record(id);}case box(Envelope{header,..}){record(header);}}}",
        r#"
module app;

func main()
{
    let Point { x, y = vertical } = point;
    let { id, name, .. }: User = user;

    match value
    {
        case Point { x = 0.0, y } { record(y); }
        case ?{ id, .. } { record(id); }
        case box(Envelope { header, .. }) { record(header); }
    }
}
"#,
    );
}

#[test]
fn keeps_target_selection_next_to_its_operand() {
    let output = formatted(
        "module app;func main(){slot .* =value;let total=counter.*.count+ get().* ** 2;let content=&tree.root .*;let size=node.*.children[0] .*.size as Int;}",
    );

    assert!(output.text().contains("slot.* = value;"), "{}", output.text());

    assert!(
        output.text().contains("let total = counter.*.count + get().* ** 2;"),
        "{}",
        output.text()
    );

    assert!(output.text().contains("let content = &tree.root.*;"), "{}", output.text());

    assert!(
        output.text().contains("let size = node.*.children[0].*.size as Int;"),
        "{}",
        output.text()
    );

    assert_valid_and_idempotent(&output);
}

#[test]
fn spaces_matrix_multiplication_like_other_binary_operators() {
    let output = formatted("module app;@test func main(){let product=left@right;let chained=sample()@ sample();}");

    assert!(output.text().contains("@test\nfunc main()"), "{}", output.text());
    assert!(output.text().contains("let product = left @ right;"), "{}", output.text());

    assert!(
        output.text().contains("let chained = sample() @ sample();"),
        "{}",
        output.text()
    );

    assert_valid_and_idempotent(&output);
}

#[test]
fn removes_a_blank_line_at_the_start_of_a_body() {
    assert_formats_to(
        "module app;\n\nfunc main()\n{\n\n    let value = 1;\n}\n\nstruct Point\n{\n\n    x: u32;\n}\n",
        r#"
module app;

func main()
{
    let value = 1;
}

struct Point
{
    x: u32;
}
"#,
    );
}

#[test]
fn keeps_one_blank_line_between_member_groups() {
    let source = r#"
module app;

trait Collection<T>
{
    type Item;
    const CAPACITY: usize;


    predicate valid(value: &Self);

    // Members that read the collection.
    func length() -> usize;
}

struct Point
{
    x: u32;
    y: u32;

    z: u32;

}

union Shape
{
    Circle(radius: u32);

    Square(side: u32);
}
"#;

    assert_formats_to(
        source,
        r#"
module app;

trait Collection<T>
{
    type Item;
    const CAPACITY: usize;

    predicate valid(value: &Self);

    // Members that read the collection.
    func length() -> usize;
}

struct Point
{
    x: u32;
    y: u32;

    z: u32;
}

union Shape
{
    Circle(radius: u32);

    Square(side: u32);
}
"#,
    );

    let configuration = FormatterConfiguration::default().with_rule(FormatterRule::MemberParagraphSpacing, false);
    let output = formatted_with_configuration(source.trim_start(), &configuration);

    assert!(
        output.text().contains("    const CAPACITY: usize;\n    predicate"),
        "{}",
        output.text()
    );

    assert!(output.text().contains("    y: u32;\n    z: u32;"), "{}", output.text());
}

#[test]
fn writes_the_thread_local_directive_on_its_own_line() {
    assert_formats_to(
        "module app;@thread_local static TOTAL:usize=0;module state{@thread_local internal static CURRENT:usize=0;}",
        r#"
module app;

@thread_local
static TOTAL: usize = 0;

module state
{
    @thread_local
    internal static CURRENT: usize = 0;
}
"#,
    );
}

#[test]
fn separates_a_type_form_operand_from_its_argument_list() {
    let output = formatted(
        "module app;func main(){let bytes:box[Heap][u8]=box[Heap]([1,2]);let optional:box[Heap](Value?)=wrap();let point:box[Heap]Point=make();}",
    );

    assert!(
        output.text().contains("let bytes: box[Heap] [u8] = box[Heap]([1, 2]);"),
        "{}",
        output.text()
    );

    assert!(
        output.text().contains("let optional: box[Heap] (Value?) = wrap();"),
        "{}",
        output.text()
    );

    assert!(
        output.text().contains("let point: box[Heap] Point = make();"),
        "{}",
        output.text()
    );

    assert_valid_and_idempotent(&output);
}

#[test]
fn separates_a_with_expression_pattern_from_its_keyword() {
    let output = formatted(
        "module app;func main(){with(file,metadata)=open(path){read(file);}}func sorted<T>()with(T:Comparable<T>){}",
    );

    assert!(
        output.text().contains("with (file, metadata) = open(path)"),
        "{}",
        output.text()
    );

    assert!(output.text().contains("with(T: Comparable<T>)"), "{}", output.text());
    assert_valid_and_idempotent(&output);
}

#[test]
fn formats_byte_literals_without_changing_their_spelling() {
    let output = formatted(r#"module app;func main(){let data:bytes=b"é\xFF\0";}"#);

    assert!(output.text().contains(r#"let data: bytes = b"é\xFF\0";"#));
    assert_valid_and_idempotent(&output);
}

#[test]
fn formats_nested_borrow_capabilities_and_logical_conjunction() {
    for (input, expected) in [
        ("& &bool", "&&bool"),
        ("& &mut bool", "&&mut bool"),
        ("&mut &bool", "&mut &bool"),
        ("&mut &mut bool", "&mut &mut bool"),
        ("&&&&bool", "&&&&bool"),
    ] {
        let source = format!(
            "module app; func take(value: {input}) -> {input} {{ return value; }} func both(a: bool, b: bool) -> bool {{ return a&&b; }}"
        );

        let output = formatted(&source);

        assert!(output.text().contains(&format!("value: {expected}")), "{}", output.text());

        assert!(output.text().contains(&format!("-> {expected}")), "{}", output.text());

        assert!(output.text().contains("return a && b;"));
        assert_valid_and_idempotent(&output);
    }
}

#[test]
fn formats_representative_declarations_and_expressions() {
    let source = concat!(
        "module app;using std.io;",
        "@copy public struct Point{x:r64;y:r64;}",
        "union Shape{Circle(center:Point,radius:r64);Empty;}",
        "trait Display{func show(pos value:Point)->r64;}",
        "impl Point(Display){func show(pos value:Point)->r64{",
        "if true{return value.x+1.0;}else{return 0.0;}}}",
        "func main(){let point:Point={x=1.0,y=2.0,};",
        "let values:[i32;3]=[1,2,3];",
        "match point{case _{return;}}}",
    );

    let output = formatted(source);

    assert_eq!(
        output.text(),
        concat!(
            "module app;\n",
            "\n",
            "using std.io;\n",
            "\n",
            "@copy\n",
            "public struct Point\n",
            "{\n",
            "    x: r64;\n",
            "    y: r64;\n",
            "}\n",
            "\n",
            "union Shape\n",
            "{\n",
            "    Circle(center: Point, radius: r64);\n",
            "    Empty;\n",
            "}\n",
            "\n",
            "trait Display\n",
            "{\n",
            "    func show(pos value: Point) -> r64;\n",
            "}\n",
            "\n",
            "impl Point(Display)\n",
            "{\n",
            "    func show(pos value: Point) -> r64\n",
            "    {\n",
            "        if true\n",
            "        {\n",
            "            return value.x + 1.0;\n",
            "        }\n",
            "        else\n",
            "        {\n",
            "            return 0.0;\n",
            "        }\n",
            "    }\n",
            "}\n",
            "\n",
            "func main()\n",
            "{\n",
            "    let point: Point =\n",
            "    {\n",
            "        x = 1.0,\n",
            "        y = 2.0,\n",
            "    };\n",
            "\n",
            "    let values: [i32; 3] = [1, 2, 3];\n",
            "\n",
            "    match point\n",
            "    {\n",
            "        case _ { return; }\n",
            "    }\n",
            "}\n",
        )
    );
}

#[test]
fn formats_block_module_declarations_after_source_unit_items() {
    let source = concat!(
        "module net;",
        "func parse_packet(){}",
        "@test module net.tests{@test func parses_minimal_packet(){}}",
    );

    let output = formatted(source);

    assert_eq!(
        output.text(),
        concat!(
            "module net;\n",
            "\n",
            "func parse_packet() {}\n",
            "\n",
            "@test\n",
            "module net.tests\n",
            "{\n",
            "    @test\n",
            "    func parses_minimal_packet() {}\n",
            "}\n",
        )
    );

    assert!(!formatted(output.text()).changed());
}

#[test]
fn separates_multiline_block_items_from_adjacent_items() {
    let source = concat!(
        "module app;func main(){",
        "let first=compute(first_argument,second_argument,third_argument);",
        "let second=2;",
        "assert(compare(first_argument,second_argument,third_argument));",
        "let third=3;",
        "let fourth=compute(first_argument,second_argument,third_argument);",
        "}",
    );

    let output = formatted_with_width(source, 48);

    assert!(
        output.text().contains(concat!(
            "    let first = compute(\n",
            "        first_argument,\n",
            "        second_argument,\n",
            "        third_argument\n",
            "    );\n",
            "\n",
            "    let second = 2;\n",
        )),
        "{}",
        output.text()
    );

    assert!(
        output.text().contains("    let second = 2;\n\n    assert("),
        "{}",
        output.text()
    );

    assert!(output.text().contains("    );\n\n    let third = 3;"), "{}", output.text());

    assert!(
        output.text().contains("    let third = 3;\n\n    let fourth = compute("),
        "{}",
        output.text()
    );

    let second = formatted_with_width(output.text(), 48);

    assert_eq!(second.text(), output.text());
}

#[test]
fn separates_declaration_paragraphs_from_expression_statements() {
    let source = concat!(
        "module app;func main(){",
        "before=pair;",
        "let(first,second)=pair;",
        "let total=first+second;",
        "after=total;",
        "}",
    );

    let output = formatted(source);

    assert!(
        output.text().contains(concat!(
            "    before = pair;\n",
            "\n",
            "    let (first, second) = pair;\n",
            "    let total = first + second;\n",
            "\n",
            "    after = total;\n",
        )),
        "{}",
        output.text()
    );

    assert_valid_and_idempotent(&output);
}

#[test]
fn separates_return_from_a_preceding_expression_statement() {
    assert_formats_to(
        r#"
module app;

func main() -> i32
{
    work();
    return 1;
}
"#,
        r#"
module app;

func main() -> i32
{
    work();

    return 1;
}
"#,
    );
}

#[test]
fn separates_break_from_a_preceding_expression_statement() {
    assert_formats_to(
        r#"
module app;

func main()
{
    loop
    {
        work();
        break;
    }
}
"#,
        r#"
module app;

func main()
{
    loop
    {
        work();

        break;
    }
}
"#,
    );
}

#[test]
fn separates_continue_from_a_preceding_expression_statement() {
    assert_formats_to(
        r#"
module app;

func main()
{
    loop
    {
        work();
        continue;
    }
}
"#,
        r#"
module app;

func main()
{
    loop
    {
        work();

        continue;
    }
}
"#,
    );
}

#[test]
fn separates_yield_from_a_preceding_expression_statement() {
    assert_formats_to(
        r#"
module app;

func main() -> i32
{
    let value: i32 =
    {
        work();
        yield 1;
    };

    return value;
}
"#,
        r#"
module app;

func main() -> i32
{
    let value: i32 =
    {
        work();

        yield 1;
    };

    return value;
}
"#,
    );
}

#[test]
fn separates_jump_statements_from_preceding_declarations() {
    assert_formats_to(
        r#"
module app;

func main() -> i32
{
    loop
    {
        let first = 1;
        continue;
    }

    loop
    {
        let second = 2;
        break;
    }

    let value: i32 =
    {
        let third = 3;
        yield third;
    };

    let result = value;
    return result;
}
"#,
        r#"
module app;

func main() -> i32
{
    loop
    {
        let first = 1;

        continue;
    }

    loop
    {
        let second = 2;

        break;
    }

    let value: i32 =
    {
        let third = 3;

        yield third;
    };

    let result = value;

    return result;
}
"#,
    );
}

#[test]
fn keeps_a_jump_statement_first_in_its_block_without_a_blank_line() {
    assert_formats_to(
        r#"
module app;

func main() -> i32
{
    return 1;
}
"#,
        r#"
module app;

func main() -> i32
{
    return 1;
}
"#,
    );
}

#[test]
fn separates_jump_statements_in_nested_blocks() {
    assert_formats_to(
        r#"
module app;

func main(ready: bool) -> i32
{
    if ready
    {
        work();
        return 1;
    }

    work();
    return 2;
}
"#,
        r#"
module app;

func main(ready: bool) -> i32
{
    if ready
    {
        work();

        return 1;
    }

    work();

    return 2;
}
"#,
    );
}

#[test]
fn leaves_jump_statements_unseparated_when_block_paragraph_spacing_is_disabled() {
    let source = r#"
module app;

func main() -> i32
{
    work();
    return 1;
}
"#
    .trim_start();

    let configuration = FormatterConfiguration::default().with_rule(FormatterRule::BlockParagraphSpacing, false);

    let output = formatted_with_configuration(source, &configuration);

    assert_eq!(output.text(), source);
}

#[test]
fn separates_a_jump_statement_from_the_previous_statement_before_its_comment() {
    assert_formats_to(
        r#"
module app;

func main() -> i32
{
    work();
    // Leave with the result.
    return 1;
}
"#,
        r#"
module app;

func main() -> i32
{
    work();

    // Leave with the result.
    return 1;
}
"#,
    );
}

#[test]
fn keeps_a_leading_comment_and_its_jump_statement_together_at_the_start_of_a_block() {
    assert_formats_to(
        r#"
module app;

func main() -> i32
{
    // Leave with the result.
    return 1;
}
"#,
        r#"
module app;

func main() -> i32
{
    // Leave with the result.
    return 1;
}
"#,
    );
}

#[test]
fn leaves_match_arm_jump_statements_unseparated_when_block_paragraph_spacing_is_disabled() {
    let source = r#"
module app;

func main(value: i32) -> i32
{
    match value
    {
        case 0
        {
            work();
            return 1;
        }
        case _ { return 2; }
    }
}
"#
    .trim_start();

    let configuration = FormatterConfiguration::default().with_rule(FormatterRule::BlockParagraphSpacing, false);

    let output = formatted_with_configuration(source, &configuration);

    assert_eq!(output.text(), source);
}

#[test]
fn separates_a_jump_statement_in_a_match_arm_body_with_several_statements() {
    assert_formats_to(
        r#"
module app;

func main(value: i32) -> i32
{
    match value
    {
        case 0
        {
            work();
            return 1;
        }
        case _ { return 2; }
    }
}
"#,
        r#"
module app;

func main(value: i32) -> i32
{
    match value
    {
        case 0
        {
            work();

            return 1;
        }
        case _ { return 2; }
    }
}
"#,
    );
}

#[test]
fn spaces_flexible_array_ranges() {
    let source = "module app;@layout(c) struct Packet{length:usize;bytes:[u8;..];}";

    let output = formatted(source);

    assert!(output.text().contains("bytes: [u8; ..];"), "{}", output.text());

    assert_valid_and_idempotent(&output);
}

#[test]
fn spaces_parenthesized_return_expressions() {
    let source = concat!(
        "module app;",
        "func remove(pos value: &i32)->bool{",
        "return (trusted self.take(value)).is_present();",
        "}",
    );

    let output = formatted(source);

    assert!(
        output.text().contains("return (trusted self.take(value)).is_present();"),
        "{}",
        output.text()
    );

    assert_valid_and_idempotent(&output);
}

#[test]
fn separates_an_opening_bracket_from_a_keyword_before_it() {
    let source = concat!(
        "module app;",
        "impl[T](Marker){}",
        "func pair(pos bytes:box[Heap] [u8;2],pos wide:[i32;2])->[u8;2]{",
        "for value in[1,2]{_=value;}",
        "_=self[0];",
        "_=wide as[u8;2];",
        "return[1,2];",
        "}",
    );

    let output = formatted(source);

    for expected in [
        "impl [T](Marker)",
        "box[Heap] [u8; 2]",
        "for value in [1, 2]",
        "self[0]",
        "wide as [u8; 2]",
        "return [1, 2]",
    ] {
        assert!(output.text().contains(expected), "{expected}: {}", output.text());
    }

    assert_valid_and_idempotent(&output);
}

#[test]
fn spaces_parenthesized_yield_and_break_expressions() {
    let source = r#"
module app;

func main() -> (i32, i32)
{
    let value: (i32, i32) =
    {
        yield(2, 0);
    };

    let result: (i32, i32) = loop
    {
        break(value.0, value.1);
    };

    return identity(result);
}
"#;

    let output = formatted(source);

    assert!(output.text().contains("yield (2, 0);"), "{}", output.text());

    assert!(output.text().contains("break (value.0, value.1);"), "{}", output.text());

    assert!(output.text().contains("return identity(result);"), "{}", output.text());

    assert_valid_and_idempotent(&output);
}

#[test]
fn spaces_parenthesized_control_flow_and_effect_operands() {
    let source = r#"
module app;

async func main()
{
    if(true) {}
    while(false) {}

    let matched = match consume(input)
    {
        case(first, second) { yield(first, second); }
    };

    for(first, second) in move(items) {}

    let ordinary = await(task);
    let success = try(result);
    let foreign = trusted(read());
    let caught = catch(task);
}
"#;

    let output = formatted(source);

    assert_valid_and_idempotent(&output);

    for expected in [
        "if (true)",
        "while (false)",
        "match consume (input)",
        "case (first, second)",
        "yield (first, second);",
        "for (first, second) in move (items)",
        "await (task)",
        "try (result)",
        "trusted (read())",
        "catch (task)",
    ] {
        assert!(output.text().contains(expected), "{expected}: {}", output.text());
    }
}

#[test]
fn separates_overloads_from_following_declarations_in_every_valid_scope() {
    let source = concat!(
        "module app;",
        "overload module_choice={module_fast}func module_after(){}",
        "overload (&mut Point)(Shape)={point_shape}struct Point{}",
        "struct Canvas{overload draw={draw_fast}func type_after(){}}",
        "union Shape{overload area={circle_area}func union_after(){}}",
        "impl Canvas{overload paint={paint_basic}func implementation_after(){}}",
    );

    let output = formatted(source);

    assert!(
        output.text().contains("    module_fast\n}\n\nfunc module_after() {}"),
        "{}",
        output.text()
    );

    assert!(
        output.text().contains(concat!(
            "overload (&mut Point)(Shape) =\n",
            "{\n",
            "    point_shape\n",
            "}\n",
            "\n",
            "struct Point",
        )),
        "{}",
        output.text()
    );

    assert!(
        output
            .text()
            .contains(concat!("        draw_fast\n", "    }\n", "\n", "    func type_after() {}",)),
        "{}",
        output.text()
    );

    assert!(
        output
            .text()
            .contains(concat!("        circle_area\n", "    }\n", "\n", "    func union_after() {}",)),
        "{}",
        output.text()
    );

    assert!(
        output.text().contains(concat!(
            "        paint_basic\n",
            "    }\n",
            "\n",
            "    func implementation_after() {}",
        )),
        "{}",
        output.text()
    );

    assert_valid_and_idempotent(&output);

    let block_module = formatted(concat!(
        "module app.nested{",
        "overload nested_choice={nested_fast}",
        "func nested_after(){}",
        "}",
    ));

    assert!(
        block_module
            .text()
            .contains(concat!("        nested_fast\n", "    }\n", "\n", "    func nested_after() {}",)),
        "{}",
        block_module.text()
    );

    assert_valid_and_idempotent(&block_module);
}

#[test]
fn formatting_is_idempotent_across_representative_grammar() {
    let sources = [
        "module app; func add(left:i32,right:i32)->i32{return left+right;}",
        "module app; struct Bucket<T>{value:T;} impl Bucket<T>{func get() -> &T{return &self.value;}}",
        "module app; predicate positive(value:i32)=value>0;",
        "module app; overload parse={parse_int,parse_float,}",
        "module app; func main(){let pair:(i32,r64)=(1,2.0);let a=[1,2,3];}",
        "module app; func main(){while ready{continue;}for item in items{break;}loop{break;}}",
        "module app; func main(pos input:i32?)->i32{return match input{case ?value{yield value;}case none{yield 0;}};}",
    ];

    for source in sources {
        let first = formatted(source);
        let second = formatted(first.text());

        assert!(
            first.changed(),
            "{source}: {:?}",
            parse_source_unit(&test_source_snapshot(source)).diagnostics()
        );

        assert_eq!(second.text(), first.text(), "{source}");
        assert!(!second.changed(), "{source}");
    }
}

#[test]
fn repository_programs_remain_valid_and_idempotent() {
    let sources = [
        ("hello_world", include_str!("../../../examples/hello_world/src/main.bray")),
        (
            "control_flow",
            include_str!("../../../xtask/fixtures/native-execution/control-flow.bray"),
        ),
        (
            "half_open_range",
            include_str!("../../../xtask/fixtures/native-execution/half-open-range.bray"),
        ),
        (
            "memory_layout",
            include_str!("../../../xtask/fixtures/native-execution/memory-layout.bray"),
        ),
    ];

    for (name, source) in sources {
        let output = formatted(source);
        let snapshot = test_source_snapshot(output.text());
        let parsed = parse_source_unit(&snapshot);

        assert!(
            parsed.diagnostics().is_empty(),
            "formatted repository program {name} produced diagnostics: {:#?}",
            parsed.diagnostics()
        );

        assert!(
            !parsed.source_unit().has_syntax_errors(),
            "formatted repository program {name} required recovery"
        );

        assert!(!formatted(output.text()).changed());
    }
}

#[test]
fn preserves_comment_text_and_positions_comments_deterministically() {
    let source = concat!(
        "// file header\n",
        "module   app; /* module note */\n",
        "\n",
        "/// adds values\n",
        "@test // directive note\n",
        "func add(left:i32,/* right value */right:i32)->i32",
        "{return left+right; // sum\n",
        "}\n",
        "// final comment",
    );

    let output = formatted(source);

    for comment in [
        "// file header",
        "/* module note */",
        "/// adds values",
        "// directive note",
        "/* right value */",
        "// sum",
        "// final comment",
    ] {
        assert_eq!(output.text().matches(comment).count(), 1, "{comment}");
    }

    let lines = output.text().lines().map(str::trim).collect::<Vec<_>>();

    assert_eq!(lines.first(), Some(&"// file header"));
    assert!(lines.contains(&"module app; /* module note */"), "{}", output.text());

    assert!(
        lines
            .windows(2)
            .any(|lines| lines == ["/// adds values", "@test // directive note"]),
        "{}",
        output.text()
    );

    assert!(
        lines
            .iter()
            .any(|line| line.contains("/* right value */") && line.contains("right: i32")),
        "{}",
        output.text()
    );

    assert!(lines.contains(&"return left + right; // sum"), "{}", output.text());
    assert_eq!(lines.last(), Some(&"// final comment"));

    let second = formatted(output.text());

    assert_eq!(second.text(), output.text());
}

#[test]
fn preserves_trailing_whitespace_in_exact_line_comments() {
    let source = concat!("module app; // ordinary  \n", "/// documentation\t \n", "func main(){}",);

    let output = formatted(source);

    assert!(output.text().contains("// ordinary  \n"));
    assert!(output.text().contains("/// documentation\t \n"));
    assert!(!formatted(output.text()).changed());
}

#[test]
fn reports_syntax_errors_instead_of_formatting_recovered_source() {
    let source = "module app; func main(){let value=$ badly ???;return value;}";

    let errors = match format_text(source, &FormatterConfiguration::default()) {
        Err(FormatTextError::SyntaxErrors(errors)) => errors,
        result => panic!("recovered source must report syntax errors, got {result:?}"),
    };

    assert_eq!(errors.source().text(), source);
    assert!(errors.diagnostics().has_errors());
}

#[test]
fn parameter_callable_type_clauses_stay_inside_their_parameter() {
    assert_formats_to(
        r#"
module app;

extern trusted func f(pos callback: @abi(c) trusted func(pos value: i32) -> i32 uses(raw_memory), pos value: i32,) -> i32;

func g()
{
    return;
}
"#,
        r#"
module app;

extern trusted func f(
    pos callback: @abi(c) trusted func(pos value: i32) -> i32
        uses(raw_memory),
    pos value: i32,
) -> i32;

func g()
{
    return;
}
"#,
    );
}

#[test]
fn callable_result_types_keep_the_declaration_header_inline() {
    assert_formats_to(
        r#"
module app;

func make() -> func(pos value: i32) -> i32 { return value; }

func restricted() -> func() uses(raw_memory) { return value; }
"#,
        r#"
module app;

func make() -> func(pos value: i32) -> i32
{
    return value;
}

func restricted() -> func()
    uses(raw_memory)
{
    return value;
}
"#,
    );
}

#[test]
fn long_callable_result_types_wrap_the_declaration_parameters() {
    assert_formats_to(
        r#"
module app;

func make(pos alpha_parameter: i32, pos beta_parameter: i32, pos gamma_parameter: i32) -> func(pos gamma_parameter: i32, pos delta: i32) -> i32 { return inner; }
"#,
        r#"
module app;

func make(
    pos alpha_parameter: i32,
    pos beta_parameter: i32,
    pos gamma_parameter: i32
) -> func(pos gamma_parameter: i32, pos delta: i32) -> i32
{
    return inner;
}
"#,
    );
}

#[test]
fn default_value_bodies_do_not_close_the_declaration_header() {
    assert_formats_to(
        r#"
module app;

func apply(pos value: func(pos input: i32) -> i32 = lambda(pos input: i32) -> i32 { return input; }) {}

func observe(expected: bool = any({ each item in 0..3 { yield item > 0; } })) -> bool { return expected; }

func last() {}
"#,
        r#"
module app;

func apply(
    pos value: func(pos input: i32) -> i32 = lambda(pos input: i32) -> i32
    {
        return input;
    }
) {}

func observe(
    expected: bool = any(
        {
            each item in 0..3
            {
                yield item > 0;
            }
        }
    )
) -> bool
{
    return expected;
}

func last() {}
"#,
    );
}

#[test]
fn callable_alias_directives_take_their_own_line() {
    assert_formats_to(
        r#"
module app;

internal callable Cancel = @abi(c) trusted func();

callable Unary<T> = @abi(c) func(pos value: T) -> T;

internal callable CleanupContext = @abi(c) trusted func(pos resource: usize, pos context: usize, pos callback: CleanupBody, pos attachment: u64) -> CleanupResult
    requires(trusted native_host());

callable Plain = func(pos value: i32) -> i32;
"#,
        r#"
module app;

internal callable Cancel =
    @abi(c)
    trusted func();

callable Unary<T> =
    @abi(c)
    func(pos value: T) -> T;

internal callable CleanupContext =
    @abi(c)
    trusted func(
        pos resource: usize,
        pos context: usize,
        pos callback: CleanupBody,
        pos attachment: u64
    ) -> CleanupResult
        requires(trusted native_host());

callable Plain = func(pos value: i32) -> i32;
"#,
    );
}

#[test]
fn lambda_directives_take_their_own_line() {
    assert_formats_to(
        r#"
module app;

func main()
{
    let callback: @abi(c) func(pos value: i32) -> i32 = @abi(c) lambda(pos value: i32) -> i32 { return value; };
    let cancel = @abi(c) trusted lambda() {};
    let restricted = @abi(c) trusted lambda(pos pointer: DataPointer<u8>) -> u8 uses(raw_memory) { return read(pointer); };
}
"#,
        r#"
module app;

func main()
{
    let callback: @abi(c) func(pos value: i32) -> i32 =
        @abi(c)
        lambda(pos value: i32) -> i32
        {
            return value;
        };

    let cancel =
        @abi(c)
        trusted lambda() {};

    let restricted =
        @abi(c)
        trusted lambda(pos pointer: DataPointer<u8>) -> u8
            uses(raw_memory)
        {
            return read(pointer);
        };
}
"#,
    );
}

#[test]
fn lambda_directives_take_their_own_line_in_every_value_position() {
    assert_formats_to(
        r#"
module app;

func make() -> @abi(c) func()
{
    return @abi(c) lambda() {};
}

func main()
{
    accept(@abi(c) trusted lambda(pos address: usize) {});
    register(callback = @abi(c) lambda() {});
    let holder = Holder { callback = @abi(c) lambda() {} };
    let outer = lambda() { let inner = @abi(c) lambda() {}; };
}
"#,
        r#"
module app;

func make() -> @abi(c) func()
{
    return
        @abi(c)
        lambda() {};
}

func main()
{
    accept(
        @abi(c)
        trusted lambda(pos address: usize) {}
    );

    register(
        callback =
            @abi(c)
            lambda() {}
    );

    let holder = Holder
    {
        callback =
            @abi(c)
            lambda() {}
    };

    let outer = lambda()
    {
        let inner =
            @abi(c)
            lambda() {};
    };
}
"#,
    );
}

#[test]
fn trailing_comments_keep_directive_arguments_inline() {
    assert_formats_to(
        r#"
module app;

@abi(c) /* native */
func exported() {}

func main()
{
    let callback = @abi(c) /* native */ lambda() {};
}
"#,
        r#"
module app;

@abi(c) /* native */
func exported() {}

func main()
{
    let callback =
        @abi(c) /* native */
        lambda() {};
}
"#,
    );
}

#[test]
fn value_directives_after_a_line_comment_stay_indented() {
    assert_formats_to(
        r#"
module app;

callable Native = // the native callback
    @abi(c) func(pos value: i32) -> i32;

func main()
{
    let callback = // the native callback
        // with its own ABI
        @abi(c) lambda() {};
    accept( // the native callback
        @abi(c) lambda() {}, other);
}
"#,
        r#"
module app;

callable Native = // the native callback
    @abi(c)
    func(pos value: i32) -> i32;

func main()
{
    let callback = // the native callback
        // with its own ABI
        @abi(c)
        lambda() {};

    accept( // the native callback
        @abi(c)
        lambda() {},
        other
    );
}
"#,
    );
}

#[test]
fn value_directives_take_their_own_line_without_line_wrapping() {
    let configuration = FormatterConfiguration::default().with_rule(FormatterRule::LineWrapping, false);

    let output = formatted_with_configuration(
        r#"
module app;

func main()
{
    accept(@abi(c) lambda() {}, other);
}
"#
        .trim_start(),
        &configuration,
    );

    assert_eq!(
        output.text(),
        r#"
module app;

func main()
{
    accept(
        @abi(c)
        lambda() {}, other);
}
"#
        .trim_start()
    );

    let second = formatted_with_configuration(output.text(), &configuration);

    assert_eq!(second.text(), output.text());
}

#[test]
fn line_comments_after_operators_keep_the_continuation_indent() {
    assert_formats_to(
        r#"
module app;

func main()
{
    let value = // the initial value
    5;
    let documented = // first note
    // second note
    5;
    let callback = // a block-shaped value
    lambda() { return; };
    let block = // a block keeps its brace layout
    {
        yield 1;
    };
    let total = first + // the second term
    second + third;
}
"#,
        r#"
module app;

func main()
{
    let value = // the initial value
        5;

    let documented = // first note
        // second note
        5;

    let callback = // a block-shaped value
        lambda()
        {
            return;
        };

    let block = // a block keeps its brace layout
    {
        yield 1;
    };

    let total = first + // the second term
        second + third;
}
"#,
    );
}

#[test]
fn comments_between_an_operator_and_its_operand_keep_the_continuation_indent() {
    assert_formats_to(
        r#"
module app;

func main()
{
    let value =
    // an own-line comment
    5;
    let other = /* a block comment */
    5;
    call(first, /* kept */);
}
"#,
        r#"
module app;

func main()
{
    let value = // an own-line comment
        5;

    let other = /* a block comment */
        5;

    call(first, /* kept */);
}
"#,
    );
}

#[test]
fn line_comments_after_operators_keep_the_continuation_indent_without_line_wrapping() {
    let configuration = FormatterConfiguration::default().with_rule(FormatterRule::LineWrapping, false);

    let source = r#"
module app;

func main()
{
    let value = // the initial value
    5;
}
"#
    .trim_start();

    let output = formatted_with_configuration(source, &configuration);

    assert_eq!(
        output.text(),
        r#"
module app;

func main()
{
    let value = // the initial value
        5;
}
"#
        .trim_start()
    );

    let second = formatted_with_configuration(output.text(), &configuration);

    assert_eq!(second.text(), output.text());
}

#[test]
fn nested_operator_continuations_share_one_indentation_level() {
    assert_formats_to(
        r#"
module app;

func main()
{
    if first_condition || // reason
    second_value < // detail
    third_value
    {
        return;
    }
}
"#,
        r#"
module app;

func main()
{
    if first_condition || // reason
        second_value < // detail
        third_value
    {
        return;
    }
}
"#,
    );
}

#[test]
fn wrapped_operands_keep_their_lists_inside_the_continuation() {
    let output = formatted_with_width(
        r#"
module app;

func main()
{
    let pointer: DataPointer<Value> = trusted from_exposed_address<Value>(address = context);
}
"#
        .trim_start(),
        60,
    );

    assert_eq!(
        output.text(),
        r#"
module app;

func main()
{
    let pointer: DataPointer<Value> =
        trusted from_exposed_address<Value>(
            address = context
        );
}
"#
        .trim_start()
    );

    assert_eq!(formatted_with_width(output.text(), 60).text(), output.text());
}

#[test]
fn type_annotation_directives_stay_inline() {
    assert_formats_to(
        r#"
module app;

struct Holder
{
    callback: @abi(c) func(pos value: i32) -> i32;
}

func accept(pos callback: @abi(c) trusted func(pos address: usize)) {}

func main()
{
    let callback: @abi(c) func(pos left: i32, pos right: i32) -> i32 = compare;
    let long_callback_name: @abi(c) trusted func(pos resource: usize, pos context: usize, pos attachment: u64) -> CleanupResult = cleanup;
}
"#,
        r#"
module app;

struct Holder
{
    callback: @abi(c) func(pos value: i32) -> i32;
}

func accept(pos callback: @abi(c) trusted func(pos address: usize)) {}

func main()
{
    let callback: @abi(c) func(pos left: i32, pos right: i32) -> i32 = compare;

    let long_callback_name: @abi(c) trusted func(
        pos resource: usize,
        pos context: usize,
        pos attachment: u64
    ) -> CleanupResult = cleanup;
}
"#,
    );
}

#[test]
fn formats_generic_delimiters_prefix_operators_and_inline_collections() {
    let source = concat!(
        "module app;",
        "@test @abi(\"C\") public async func transform<T,const N:i32>",
        "(pos value:i32=1,mut tail:bool,)->unit{}",
        "func negate(value:i32)->i32{return -value;}",
    );

    let output = formatted(source);

    assert_eq!(
        output.text(),
        concat!(
            "module app;\n",
            "\n",
            "@test\n",
            "@abi(\"C\")\n",
            "public async func transform<T, const N: i32>(pos value: i32 = 1, mut tail: bool) -> unit {}\n",
            "\n",
            "func negate(value: i32) -> i32\n",
            "{\n",
            "    return -value;\n",
            "}\n",
        )
    );
}

#[test]
fn separates_binary_operators_from_prefix_operands() {
    let source = concat!(
        "module app;",
        "func main(){",
        "let borrowed=left& &right;",
        "let negated=left+ -right;",
        "}",
    );

    let output = formatted(source);

    assert!(output.text().contains("left & &right"));
    assert!(output.text().contains("left + -right"));

    let snapshot = test_source_snapshot(output.text());
    let parsed = parse_source_unit(&snapshot);

    assert!(parsed.diagnostics().is_empty());
    assert!(!parsed.source_unit().has_syntax_errors());
    assert!(!formatted(output.text()).changed());
}

#[test]
fn formats_half_open_ranges_and_slices_without_spaces() {
    let source = concat!(
        "module app;",
        "func main(){",
        "let range=(0 .. 4);",
        "let descending=2 .. -2;",
        "let values:[i32;4]=[0,1,2,3];",
        "let slice=values[0 .. 4];",
        "}",
    );

    let output = formatted(source);

    assert!(output.text().contains("let range = (0..4);"), "{}", output.text());

    assert!(output.text().contains("let slice = values[0..4];"), "{}", output.text());

    assert!(output.text().contains("let descending = 2.. -2;"), "{}", output.text());

    let snapshot = test_source_snapshot(output.text());
    let parsed = parse_source_unit(&snapshot);

    assert!(parsed.diagnostics().is_empty());
    assert!(!parsed.source_unit().has_syntax_errors());
    assert!(!formatted(output.text()).changed());
}

#[test]
fn separates_mutable_slice_types_from_their_element_list() {
    let source = "module app; func read(pos bytes: &mut[u8]){}";
    let output = formatted(source);

    assert!(output.text().contains("pos bytes: &mut [u8]"));
    assert!(!formatted(output.text()).changed());
}

#[test]
fn removes_trailing_commas_when_lists_flatten() {
    let source = concat!(
        "module app;\n",
        "extern const func layout_of<T>(\n",
        "    count: usize,\n",
        ") -> Result<MemoryLayout, MemoryLayoutError>;\n",
    );

    let output = formatted(source);

    assert!(
        output
            .text()
            .contains("layout_of<T>(count: usize) -> Result<MemoryLayout, MemoryLayoutError>")
    );

    assert!(!formatted(output.text()).changed());
}

#[test]
fn preserves_lf_and_crlf_line_ending_styles() {
    let lf = formatted("module app;\nfunc main(){return;}\n");
    let crlf = formatted("module app;\r\nfunc main(){return;}\r\n");

    assert!(!lf.text().contains("\r\n"));
    assert!(lf.text().contains('\n'));

    assert!(crlf.text().contains("\r\n"));
    assert!(!crlf.text().replace("\r\n", "").contains('\n'));
}

#[test]
fn disabled_rules_preserve_source_policy_while_other_rules_apply() {
    let source = "module app;\r\n\r\nfunc main()\r\n{\r\n    return left+right;\r\n}";

    let configuration = FormatterConfiguration::default()
        .with_rule(FormatterRule::OperatorSpacing, false)
        .with_rule(FormatterRule::LineEndingStyle, false)
        .with_rule(FormatterRule::FinalNewline, false);

    let output = formatted_with_configuration(source, &configuration);

    assert_eq!(output.text(), "module app;\n\nfunc main()\n{\n    return left+right;\n}");

    assert!(!formatted_with_configuration(output.text(), &configuration).changed());
}

#[test]
fn every_catalog_rule_composes_with_the_other_defaults() {
    let source = r#"
module app;

func choose<T>(pos values: &[T], ready: bool, enabled: bool)
{
    // Preserve the selection boundary.
    let selected = values[0..3];

    if ready
    {
        if enabled
        {
            inspect(selected, -1, 2);
        }
    }

    match selected
    {
        case _ { return; }
    }
}

"#;

    for rule in FormatterRule::ALL {
        for enabled in [false, true] {
            let configuration = FormatterConfiguration::default().with_rule(*rule, enabled);
            let output = formatted_with_configuration(source, &configuration);
            let snapshot = test_source_snapshot(output.text());
            let parsed = parse_source_unit(&snapshot);

            assert!(
                parsed.diagnostics().is_empty(),
                "{}={enabled}: {:?}\n{}",
                rule.as_str(),
                parsed.diagnostics(),
                output.text(),
            );

            assert!(output.text().contains("// Preserve the selection boundary."));

            assert_eq!(
                formatted_with_configuration(output.text(), &configuration).text(),
                output.text(),
                "{}={enabled} must be idempotent",
                rule.as_str(),
            );
        }
    }
}

#[test]
fn pattern_boundary_spacing_is_independent_of_wrapping() {
    for (pattern, gap, expected_prefix) in [
        ("?(_, 0)", " ", "?"),
        (".Variant", "", ".Variant"),
        (".Variant(_)", "", ".Variant"),
        ("Variant(_)", " ", "Variant"),
        ("(0, _)", " ", "("),
        ("[_, ..]", " ", "["),
        ("box(_)", " ", "box"),
        ("_", " ", "_"),
    ] {
        let source = format!(
            r#"
module app;

func check()
{{
    assert(value matches{gap}{pattern});
}}
"#,
        );

        for wrapping in [false, true] {
            for operators in [false, true] {
                for words in [false, true] {
                    let configuration = FormatterConfiguration::default()
                        .with_rule(FormatterRule::LineWrapping, wrapping)
                        .with_rule(FormatterRule::OperatorSpacing, operators)
                        .with_rule(FormatterRule::WordSpacing, words);

                    let output = formatted_with_configuration(&source, &configuration);

                    let expected_gap = if gap.is_empty() && !words {
                        ""
                    } else {
                        " "
                    };

                    assert!(
                        output.text().contains(&format!("matches{expected_gap}{expected_prefix}")),
                        "pattern={pattern}, wrapping={wrapping}, operators={operators}, words={words}: {}",
                        output.text(),
                    );

                    assert_eq!(syntax_tokens(&source), syntax_tokens(output.text()));

                    assert_eq!(
                        formatted_with_configuration(output.text(), &configuration).text(),
                        output.text(),
                    );
                }
            }
        }
    }
}

#[test]
fn leading_dot_operands_use_their_enclosing_boundary_spacing() {
    let source = r#"
module app;

func build()
{
    let selected: Value = .Variant;
    inspect(.Variant,.Variant);
    let values = [.Variant,.Variant];

    return.Variant;
}
"#;

    let _ = syntax_tokens(source);

    for wrapping in [false, true] {
        for operators in [false, true] {
            for words in [false, true] {
                for members in [false, true] {
                    let configuration = FormatterConfiguration::default()
                        .with_rule(FormatterRule::LineWrapping, wrapping)
                        .with_rule(FormatterRule::OperatorSpacing, operators)
                        .with_rule(FormatterRule::WordSpacing, words)
                        .with_rule(FormatterRule::MemberAccessSpacing, members);

                    let output = formatted_with_configuration(source, &configuration);

                    let word_gap = if words {
                        " "
                    } else {
                        ""
                    };

                    assert!(output.text().contains("= .Variant"), "{}", output.text());

                    assert!(output.text().contains("inspect(.Variant, .Variant)"), "{}", output.text());

                    assert!(output.text().contains("[.Variant, .Variant]"), "{}", output.text());

                    assert!(
                        output.text().contains(&format!("return{word_gap}.Variant")),
                        "{}",
                        output.text()
                    );

                    assert_eq!(syntax_tokens(source), syntax_tokens(output.text()));

                    assert_eq!(
                        formatted_with_configuration(output.text(), &configuration).text(),
                        output.text()
                    );
                }
            }
        }
    }
}

#[test]
fn opt_in_nested_conditionals_simplify_only_with_syntax_local_proof() {
    let configuration = FormatterConfiguration::default().with_rule(FormatterRule::SimplifyNestedIf, true);

    let source = concat!("module app;", "func main(){if ready{if enabled{if available{return;}}}}",);

    let output = formatted_with_configuration(source, &configuration);

    assert!(output.text().contains("if ready && enabled && available"));
    assert_eq!(output.text().matches("if ").count(), 1);
    assert!(!formatted_with_configuration(output.text(), &configuration).changed());

    let default_output = formatted(source);

    assert!(!default_output.text().contains("&&"));
    assert_eq!(default_output.text().matches("if ").count(), 3);
}

#[test]
fn nested_conditionals_retain_forms_that_need_semantic_or_comment_reasoning() {
    let configuration = FormatterConfiguration::default().with_rule(FormatterRule::SimplifyNestedIf, true);

    let sources = [
        "module app;func main(){if ready(){if enabled{return;}}}",
        "module app;func main(){if ready{if enabled{return;}else{return;}}}",
        "module app;func main(){if ready{// retained\nif enabled{return;}}}",
        "module app;func main(){if ready{observe();if enabled{return;}}}",
    ];

    for source in sources {
        let output = formatted_with_configuration(source, &configuration);

        assert_eq!(output.text().matches("if ").count(), 2, "{source}");
        assert!(!formatted_with_configuration(output.text(), &configuration).changed());
    }
}

#[test]
fn keeps_simple_match_arm_bodies_inline_when_they_fit() {
    let source = concat!(
        "module app;",
        "func choose(value:i32){",
        "match value{",
        "case 0{return;}",
        "case 1{}",
        "case _{observe();return;}",
        "case 2{if value{return;}return;}",
        "case 3{return;}",
        "}",
        "}",
    );

    let output = formatted(source);

    assert!(output.text().contains("case 0 { return; }"), "{}", output.text());

    assert!(output.text().contains("case 1 {}"), "{}", output.text());

    assert!(output.text().contains("case _\n        {"), "{}", output.text());

    assert!(
        output.text().contains("        }\n        case 3 { return; }"),
        "{}",
        output.text()
    );

    assert!(!formatted(output.text()).changed());

    let narrow = formatted_with_width(
        concat!(
            "module app; func choose(value: i32) { match value {",
            "case 123456789 { return; }",
            "case ?present { return; }",
            "} }",
        ),
        33,
    );

    assert!(narrow.text().contains("case 123456789\n        {"), "{}", narrow.text());

    assert!(narrow.text().contains("case ?present"), "{}", narrow.text());

    assert!(!narrow.text().contains("\n        \n"), "{}", narrow.text());

    assert!(!formatted_with_width(narrow.text(), 33).changed());

    let multiline_configuration = FormatterConfiguration::default().with_rule(FormatterRule::MatchArmBodyLayout, false);

    let multiline = formatted_with_configuration(
        "module app; func choose(value: i32) { match value { case 0 { return; } } }",
        &multiline_configuration,
    );

    assert!(multiline.text().contains("case 0\n        {"));
}

#[test]
fn keeps_empty_blocks_inline_only_when_they_fit() {
    let output = formatted("module app; func noop() { } func check(value: bool) { if value { } }");

    assert!(output.text().contains("func noop() {}"), "{}", output.text());

    assert!(output.text().contains("if value {}"), "{}", output.text());
    assert!(!formatted(output.text()).changed());

    let narrow = formatted_with_width("module app; func check() { if extraordinarily_long_condition { } }", 39);

    assert!(
        narrow.text().contains("if extraordinarily_long_condition\n    {\n    }"),
        "{}",
        narrow.text()
    );

    assert!(!formatted_with_width(narrow.text(), 39).changed());

    let commented = formatted("module app; func documented() { // Keep this comment.\n }");

    assert!(
        commented.text().contains("func documented()\n{ // Keep this comment.\n}"),
        "{}",
        commented.text()
    );
}

#[test]
fn writes_empty_function_body_on_the_header_line() {
    assert_formats_to(
        r#"
module app;
func invalid()
{
}
"#,
        r#"
module app;

func invalid() {}
"#,
    );
}

#[test]
fn writes_empty_function_body_after_the_last_declaration_clause() {
    assert_formats_to(
        r#"
module app;
func provider()
    executes(pure, total)
{
}
"#,
        r#"
module app;

func provider()
    executes(pure, total) {}
"#,
    );
}

#[test]
fn writes_empty_lambda_body_on_the_header_line() {
    assert_formats_to(
        r#"
module app;
func build()
{
    let callback = lambda()
    {
    };
}
"#,
        r#"
module app;

func build()
{
    let callback = lambda() {};
}
"#,
    );
}

#[test]
fn writes_empty_conditional_bodies_on_the_header_line() {
    assert_formats_to(
        r#"
module app;
func check(ready: bool)
{
    if ready
    {
    }
    else
    {
    }
}
"#,
        r#"
module app;

func check(ready: bool)
{
    if ready {}
    else {}
}
"#,
    );
}

#[test]
fn writes_empty_while_body_on_the_header_line() {
    assert_formats_to(
        r#"
module app;
func spin(ready: bool)
{
    while ready
    {
    }
}
"#,
        r#"
module app;

func spin(ready: bool)
{
    while ready {}
}
"#,
    );
}

#[test]
fn writes_empty_for_body_on_the_header_line() {
    assert_formats_to(
        r#"
module app;
func skip(items: Items)
{
    for item in items
    {
    }
}
"#,
        r#"
module app;

func skip(items: Items)
{
    for item in items {}
}
"#,
    );
}

#[test]
fn writes_empty_match_case_body_on_the_case_line() {
    assert_formats_to(
        r#"
module app;
func pick(value: i32)
{
    match value
    {
        case 0
        {
        }
    }
}
"#,
        r#"
module app;

func pick(value: i32)
{
    match value
    {
        case 0 {}
    }
}
"#,
    );
}

#[test]
fn writes_empty_struct_body_on_the_header_line() {
    assert_formats_to(
        r#"
module app;
struct Empty
{
}
"#,
        r#"
module app;

struct Empty {}
"#,
    );
}

#[test]
fn writes_empty_union_body_on_the_header_line() {
    assert_formats_to(
        r#"
module app;
union Empty
{
}
"#,
        r#"
module app;

union Empty {}
"#,
    );
}

#[test]
fn writes_empty_trait_body_on_the_header_line() {
    assert_formats_to(
        r#"
module app;
trait Marker
{
}
"#,
        r#"
module app;

trait Marker {}
"#,
    );
}

#[test]
fn writes_empty_implementation_body_on_the_header_line() {
    assert_formats_to(
        r#"
module app;
impl Empty(Marker)
{
}
"#,
        r#"
module app;

impl Empty(Marker) {}
"#,
    );
}

#[test]
fn writes_empty_block_module_body_on_the_header_line() {
    assert_formats_to(
        r#"
module app;
module inner
{
}
"#,
        r#"
module app;

module inner {}
"#,
    );
}

#[test]
fn writes_empty_block_statement_at_the_statement_indentation() {
    assert_formats_to(
        r#"
module app;
func scope()
{
    {
    }
}
"#,
        r#"
module app;

func scope()
{
    {}
}
"#,
    );
}

#[test]
fn keeps_block_layout_for_a_struct_body_that_holds_only_a_comment() {
    assert_formats_to(
        r#"
module app;
struct Documented
{
    // Reserved.
}
"#,
        r#"
module app;

struct Documented
{
    // Reserved.
}
"#,
    );
}

#[test]
fn writes_empty_body_after_a_wrapped_parameter_list() {
    assert_formats_to(
        r#"
module app;
func scalar_types(first: DataPointer<SecurityAttributes>, second: DataPointer<SecurityAttributes>, third: usize, fourth: u32)
{
}
"#,
        r#"
module app;

func scalar_types(
    first: DataPointer<SecurityAttributes>,
    second: DataPointer<SecurityAttributes>,
    third: usize,
    fourth: u32
) {}
"#,
    );
}

#[test]
fn keeps_a_trailing_comment_after_an_empty_body_on_its_line() {
    assert_formats_to(
        r#"
module app;
func first()
{
} // Reserved.
func second() {}
"#,
        r#"
module app;

func first() {} // Reserved.

func second() {}
"#,
    );
}

#[test]
fn writes_empty_struct_construction_on_the_type_line() {
    assert_formats_to(
        r#"
module app;
func build() -> Marker
{
    return Marker
    {
    };
}
"#,
        r#"
module app;

func build() -> Marker
{
    return Marker {};
}
"#,
    );
}

#[test]
fn writes_a_construction_with_generic_arguments_like_any_construction() {
    assert_formats_to(
        r#"
module app;
func build() -> Holder<u32>
{
    return Holder<u32> {
        value = 1 };
}
"#,
        r#"
module app;

func build() -> Holder<u32>
{
    return Holder<u32>
    {
        value = 1
    };
}
"#,
    );
}

#[test]
fn writes_empty_struct_construction_field_inline() {
    assert_formats_to(
        r#"
module app;
func build() -> Pair
{
    return Pair
    {
        marker = Marker
        {
        },
        count = 1,
    };
}
"#,
        r#"
module app;

func build() -> Pair
{
    return Pair
    {
        marker = Marker {},
        count = 1,
    };
}
"#,
    );
}

#[test]
fn keeps_block_layout_for_a_struct_construction_that_holds_only_a_comment() {
    assert_formats_to(
        r#"
module app;
func build() -> Marker
{
    return Marker
    {
        // Reserved.
    };
}
"#,
        r#"
module app;

func build() -> Marker
{
    return Marker
    {
        // Reserved.
    };
}
"#,
    );
}

#[test]
fn wraps_parenthesized_and_bracketed_lists_at_configured_width() {
    let source = concat!(
        "module app;",
        "func collect(first:i32,second:i32,third:i32){",
        "let values=[first,second,third,];",
        "collect(first,second,third);",
        "}",
    );

    let output = formatted_with_width(source, 36);

    assert_eq!(
        output.text(),
        concat!(
            "module app;\n",
            "\n",
            "func collect(\n",
            "    first: i32,\n",
            "    second: i32,\n",
            "    third: i32\n",
            ")\n",
            "{\n",
            "    let values = [\n",
            "        first,\n",
            "        second,\n",
            "        third,\n",
            "    ];\n",
            "\n",
            "    collect(first, second, third);\n",
            "}\n",
        )
    );

    assert_eq!(formatted_with_width(output.text(), 36).text(), output.text());
}

#[test]
fn tuple_types_wrap_without_changing_arity() {
    let source = r#"
        module app;

        using internal bray.runtime.bootstrap;

        extern func pair() -> (bray.runtime.bootstrap.activation.Progress, bray.runtime.bootstrap.ReportRecords);
        extern func one() -> (bray.runtime.bootstrap.activation.Progress,);
        extern func nested() -> ((bray.runtime.bootstrap.activation.Progress,), bray.runtime.bootstrap.ReportRecords);
    "#;

    let output = formatted_with_width(source, 64);

    assert!(output.text().lines().all(|line| line.len() <= 64), "{}", output.text());

    assert!(output.text().contains("activation.Progress,),"), "{}", output.text());

    assert!(
        output.text().contains(
            "activation.Progress,
"
        ),
        "{}",
        output.text()
    );

    assert!(!formatted_with_width(output.text(), 64).changed());
}

#[test]
fn nested_contract_call_reserves_its_enclosing_trailing_comma() {
    let source = r#"
        trusted internal module bray.runtime.bootstrap.activation.execution;

        using internal bray.runtime.bootstrap.activation;
        using core.memory;
        trusted internal func certify(pos entry: &Cursor, pos root: bool)
            when(!root)
            {
                ensures(
                    trusted core.memory.finalization_pending<bray.runtime.activation.Header>(pointer = entry.pointer, count = 1),
                )
            }
            executes(pure, total) {}
    "#;

    let output = formatted_with_width(source, 120);

    assert!(output.text().lines().all(|line| line.len() <= 120), "{}", output.text());

    assert!(!formatted_with_width(output.text(), 120).changed());
}

#[test]
fn wraps_nested_argument_lists_after_long_statement_prefixes() {
    let source = r#"module app;

using std.platform;

func read(){let status:std.platform.PlatformStatus=trusted platform_file_metadata(handle=handle,metadata=output_pointer);}"#;

    let output = formatted_with_width(source, 120);

    assert!(output.text().lines().all(|line| line.len() <= 120), "{}", output.text());

    assert!(output.text().contains("trusted platform_file_metadata(\n"));

    assert!(!formatted_with_width(output.text(), 120).changed());
}

#[test]
fn places_access_path_clauses_on_their_own_lines() {
    let source = concat!(
        "module app;",
        "func pick(pos items: &Items,pos log: &mut Log)-> &Item borrows(items,& log.name,&mut  log.count)writes(log.count,external)",
        "{return first;}",
        "func check()writes(){}",
    );

    let output = formatted_with_width(source, 120);

    assert_eq!(
        output.text(),
        concat!(
            "module app;\n",
            "\n",
            "func pick(pos items: &Items, pos log: &mut Log) -> &Item\n",
            "    borrows(items, &log.name, &mut log.count)\n",
            "    writes(log.count, external)\n",
            "{\n",
            "    return first;\n",
            "}\n",
            "\n",
            "func check()\n",
            "    writes() {}\n",
        )
    );

    assert!(!formatted_with_width(output.text(), 120).changed());
}

#[test]
fn wraps_complete_callable_headers_and_binary_chains() {
    let source = concat!(
        "module app;",
        "extern trusted func transform<Target,Source>",
        "(pos pointer:DataPointer<Source>,count:usize)->DataPointer<Target>",
        "requires(ready)uses(raw_memory);",
        "func combine()->u64{return first+second+third+fourth+fifth+sixth;}"
    );

    let output = formatted_with_width(source, 52);

    assert_eq!(
        output.text(),
        concat!(
            "module app;\n",
            "\n",
            "extern trusted func transform<Target, Source>(\n",
            "    pos pointer: DataPointer<Source>,\n",
            "    count: usize\n",
            ") -> DataPointer<Target>\n",
            "    requires(ready)\n",
            "    uses(raw_memory);\n",
            "\n",
            "func combine() -> u64\n",
            "{\n",
            "    return first + second + third + fourth + fifth +\n",
            "        sixth;\n",
            "}\n",
        )
    );

    assert_eq!(formatted_with_width(output.text(), 52).text(), output.text());
}

#[test]
fn declaration_contract_clauses_use_continuation_lines() {
    let source = concat!(
        "module app;",
        "extern trusted func reinterpret<Target, Source>",
        "(pos pointer: DataPointer<Source>) -> DataPointer<Target> uses(layout_reinterpret);",
        "impl Buffer<T> with(T: Copyable){}",
    );

    let output = formatted(source);

    assert!(output.text().lines().all(|line| line.len() <= 120));

    assert!(
        output
            .text()
            .contains(") -> DataPointer<Target>\n    uses(layout_reinterpret);")
    );

    assert!(output.text().contains("impl Buffer<T>\n    with(T: Copyable) {}"));

    assert!(!formatted(output.text()).changed());
}

#[test]
fn type_requirements_use_continuation_lines() {
    let source = concat!(
        "module app;",
        "struct Range requires(self.start <= self.end){mut start: u32; mut end: u32;}",
        "union Shape requires(self.sides() > 0){Square(pos side: u32); Empty;}",
        "trait Ranged requires(self.low() <= self.high()){const func low() -> u32;}",
    );

    let output = formatted(source);

    assert!(output.text().contains("struct Range\n    requires(self.start <= self.end)\n{"));
    assert!(output.text().contains("union Shape\n    requires(self.sides() > 0)\n{"));

    assert!(
        output
            .text()
            .contains("trait Ranged\n    requires(self.low() <= self.high())\n{")
    );

    assert!(!formatted(output.text()).changed());
}

#[test]
fn empty_and_comment_only_sources_report_syntax_errors() {
    for source in ["", " \t\r\n", "// retained"] {
        let result = format_text(source, &FormatterConfiguration::default());

        assert!(
            matches!(result, Err(FormatTextError::SyntaxErrors(_))),
            "{source:?}: {result:?}"
        );
    }
}

#[test]
fn standard_input_text_returns_formatted_output_without_filesystem_state() {
    let output = formatted("module editor;func main(){return;}");

    assert!(output.changed());

    assert_eq!(
        output.text(),
        concat!("module editor;\n", "\n", "func main()\n", "{\n", "    return;\n", "}\n",)
    );
}

#[test]
fn editor_text_preserves_utf8_byte_order_mark() {
    let output = formatted("\u{feff}module editor;func main(){}");

    assert!(output.changed());
    assert!(output.text().starts_with('\u{feff}'));

    assert_eq!(
        output.text().trim_start_matches('\u{feff}'),
        "module editor;\n\nfunc main() {}\n"
    );
}

#[test]
fn standard_input_bytes_preserve_bom_and_report_invalid_utf8() {
    let configuration = FormatterConfiguration::default();

    let output = match format_bytes(
        b"\xef\xbb\xbfmodule editor;func main(){}",
        SourceOrigin::stdin(),
        &configuration,
    ) {
        Ok(output) => output,
        Err(error) => panic!("BOM input should format: {error:?}"),
    };

    assert!(output.text().as_bytes().starts_with(b"\xef\xbb\xbf"));

    let error = format_bytes(&[b'm', 0xff, b'x'], SourceOrigin::stdin(), &configuration);

    assert!(
        matches!(error, Err(FormatBytesError::InvalidUtf8 { valid_up_to: 1 })),
        "{error:?}"
    );
}

#[test]
fn source_bytes_with_syntax_errors_report_parser_diagnostics_at_their_origin() {
    let source = b"module app; func main(){let value=$;}";

    let errors = match format_bytes(source, SourceOrigin::stdin(), &FormatterConfiguration::default()) {
        Err(FormatBytesError::SyntaxErrors(errors)) => errors,
        result => panic!("recovered source must report syntax errors, got {result:?}"),
    };

    assert_eq!(errors.source().origin(), &SourceOrigin::stdin());
    assert_eq!(errors.source().text().as_bytes(), source);
    assert!(errors.diagnostics().has_errors());
}

#[test]
fn preserves_callable_headers_with_array_semicolons() {
    let source = r#"module app;

func first(pos values: &[bool; 1]) -> &bool
{
    return &values[0];
}

func copy(pos values: [bool; 1] = [true; 1]) -> [bool; 1]
{
    return values;
}

func last() {}
"#;

    let output = formatted(source);

    assert_eq!(output.text(), source);
    assert_valid_and_idempotent(&output);
}

#[test]
fn keeps_boxed_binding_pattern_closers_together() {
    let source = "module app;\n\nfunc boxed(pos pair: box Pair)\n{\n    let box(Pair { left, .. }) = pair;\n}\n";

    for ending in ["\n", "\r\n"] {
        let input = source.replace('\n', ending);
        let output = formatted(&input);

        assert_eq!(output.text(), input);

        assert_eq!(syntax_tokens(&input), syntax_tokens(output.text()));
        assert_valid_and_idempotent(&output);
    }
}

#[test]
fn keeps_boxed_match_pattern_closers_together() {
    let source = "module app;\n\nfunc observe(pos pair: box Pair)\n{\n    match pair\n    {\n        case box(Pair { left, .. }) { return; }\n    }\n}\n";

    for ending in ["\n", "\r\n"] {
        let input = source.replace('\n', ending);
        let output = formatted(&input);

        assert_eq!(output.text(), input);

        assert_eq!(syntax_tokens(&input), syntax_tokens(output.text()));
        assert_valid_and_idempotent(&output);
    }
}

fn syntax_tokens(source: &str) -> Vec<(bray_syntax::SyntaxKind, String)> {
    let snapshot = test_source_snapshot(source);
    let parsed = parse_source_unit(&snapshot);

    assert!(parsed.diagnostics().is_empty(), "{:#?}", parsed.diagnostics());

    parsed
        .source_unit()
        .tokens()
        .filter(|token| token.is_present())
        .map(|token| {
            (
                token.kind(),
                token
                    .text(source)
                    .expect("parsed token must be covered by its source")
                    .to_owned(),
            )
        })
        .collect()
}

fn formatted(source: &str) -> FormattedSource {
    formatted_with_configuration(source, &FormatterConfiguration::default())
}

fn formatted_with_configuration(source: &str, configuration: &FormatterConfiguration) -> FormattedSource {
    match format_text(source, configuration) {
        Ok(formatted) => formatted,
        Err(error) => panic!("test source should format: {error:?}"),
    }
}

fn formatted_with_width(source: &str, width: u16) -> FormattedSource {
    let width = NonZeroU16::new(width).unwrap_or_else(|| unreachable!());
    let configuration = FormatterConfiguration::default().with_maximum_line_width(width);

    match format_text(source, &configuration) {
        Ok(formatted) => formatted,
        Err(error) => panic!("test source should format: {error:?}"),
    }
}

fn assert_formats_to(source: &str, expected: &str) {
    let output = formatted(source.trim_start());

    assert_eq!(output.text(), expected.trim_start());
    assert_valid_and_idempotent(&output);
}

fn assert_valid_and_idempotent(output: &FormattedSource) {
    let snapshot = test_source_snapshot(output.text());
    let parsed = parse_source_unit(&snapshot);

    assert!(parsed.diagnostics().is_empty(), "{:#?}", parsed.diagnostics());

    assert!(!parsed.source_unit().has_syntax_errors());

    let second = formatted(output.text());

    assert_eq!(second.text(), output.text());
    assert!(!second.changed());
}
