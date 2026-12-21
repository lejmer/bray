//! The layout rules of `docs/contributing/bray-style-guide.md` that no test in `formatting.rs` covers.

use bray_formatter::{FormatterConfiguration, format_text};

#[test]
fn groups_the_module_imports_and_declarations_at_the_top_of_a_file() {
    assert_formats_to(
        "module app;\nusing std.io;\n\nusing std.fs;\nexport std.io;\nfunc main() {}",
        "module app;\n\nusing std.io;\nusing std.fs;\nexport std.io;\n\nfunc main() {}\n",
    );
}

#[test]
fn keeps_the_order_of_declarations() {
    assert_formats_to(
        "module app;func second() {}struct Middle {}func first() {}const A:i32=1;",
        "module app;\n\nfunc second() {}\n\nstruct Middle {}\n\nfunc first() {}\n\nconst A: i32 = 1;\n",
    );
}

#[test]
fn indents_with_four_spaces_for_each_level() {
    assert_formats_to(
        "module app;\n\nfunc main()\n{\n\tif ready\n\t{\n\t\t  run();\n\t}\n}\n",
        "module app;\n\nfunc main()\n{\n    if ready\n    {\n        run();\n    }\n}\n",
    );
}

#[test]
fn keeps_an_indivisible_token_that_exceeds_the_line_width() {
    let text = "x".repeat(140);

    assert_formats_to(
        &format!("module app;func main(){{print(\"{text}\");}}"),
        &format!("module app;\n\nfunc main()\n{{\n    print(\n        \"{text}\"\n    );\n}}\n"),
    );
}

#[test]
fn removes_trailing_whitespace() {
    assert_formats_to(
        "module app;  \n\nfunc main()  \n{\t\n    run();   \n}  \n",
        "module app;\n\nfunc main()\n{\n    run();\n}\n",
    );
}

#[test]
fn places_the_braces_of_every_body_on_their_own_lines() {
    assert_formats_to(
        "module app;struct Point{x:i32;}func main(){if ready{run();}else if later{wait();}else{stop();}while ready{run();}for item in items{run();}loop{run();}{run();}}",
        "\
module app;

struct Point
{
    x: i32;
}

func main()
{
    if ready
    {
        run();
    }
    else if later
    {
        wait();
    }
    else
    {
        stop();
    }

    while ready
    {
        run();
    }

    for item in items
    {
        run();
    }

    loop
    {
        run();
    }

    {
        run();
    }
}
",
    );
}

#[test]
fn removes_blank_lines_inside_braces_and_between_uniform_entries() {
    assert_formats_to(
        "\
module app;



/// A point.

@copy

struct Point
{

    x: i32;
    y: i32;

}

union Shape
{
    Circle;
    Square;
}

func main()
{

    match shape
    {

        case Circle { run(); }

        case Square { run(); }

    }

}
",
        "\
module app;

/// A point.
@copy
struct Point
{
    x: i32;
    y: i32;
}

union Shape
{
    Circle;
    Square;
}

func main()
{
    match shape
    {
        case Circle { run(); }
        case Square { run(); }
    }
}
",
    );
}

#[test]
fn keeps_at_most_one_blank_line_between_statements() {
    assert_formats_to(
        "module app;\nfunc main()\n{\n    first();\n    second();\n\n\n\n    third();\n}",
        "module app;\n\nfunc main()\n{\n    first();\n    second();\n\n    third();\n}\n",
    );
}

#[test]
fn separates_a_comment_from_the_statement_before_it() {
    assert_formats_to(
        "module app;\nfunc main()\n{\n    // At the start.\n    first();\n    // In the middle.\n    second();\n}",
        "module app;\n\nfunc main()\n{\n    // At the start.\n    first();\n\n    // In the middle.\n    second();\n}\n",
    );
}

#[test]
fn separates_members_with_bodies() {
    assert_formats_to(
        "module app;impl Point{func x()->i32{return 1;}func y()->i32{return 2;}}",
        "\
module app;

impl Point
{
    func x() -> i32
    {
        return 1;
    }

    func y() -> i32
    {
        return 2;
    }
}
",
    );
}

#[test]
fn writes_each_directive_on_its_own_line_above_its_declaration() {
    assert_formats_to(
        "module app;\n/// Opens.\n@link(name=\"c\") @symbol(name=\"open\")\n\n@abi(c)\n\nextern func open();",
        "module app;\n\n/// Opens.\n@link(name = \"c\")\n@symbol(name = \"open\")\n@abi(c)\nextern func open();\n",
    );
}

#[test]
fn moves_a_match_arm_with_several_statements_into_a_block() {
    assert_formats_to(
        "module app;func main(){match value{case 0{run();}case _{run();stop();}}}",
        "\
module app;

func main()
{
    match value
    {
        case 0 { run(); }
        case _
        {
            run();
            stop();
        }
    }
}
",
    );
}

#[test]
fn writes_construction_fields_and_overload_arms_on_their_own_lines() {
    assert_formats_to(
        "module app;overload show={show_int,show_text,}func main(){let options=Options{radix=2,width=0,};}",
        "\
module app;

overload show =
{
    show_int,
    show_text,
}

func main()
{
    let options = Options
    {
        radix = 2,
        width = 0,
    };
}
",
    );
}

#[test]
fn spaces_operators_and_punctuation() {
    assert_formats_to(
        "module app;func main( pos a :i32 , b:& mut Map< Key,Value > )->Buffer<u8,4>{let c :i32=a+b . size*- 2;let d=&  mut values[ 0 ];let e=values[ 1 .. 3 ];run( a ,b=c ) ;}",
        "\
module app;

func main(pos a: i32, b: &mut Map<Key, Value>) -> Buffer<u8, 4>
{
    let c: i32 = a + b.size * -2;
    let d = &mut values[0];
    let e = values[1..3];

    run(a, b = c);
}
",
    );
}

#[test]
fn writes_one_statement_per_line() {
    assert_formats_to(
        "module app;func main(){let a=1;let b=2;run(a);run(b);}",
        "module app;\n\nfunc main()\n{\n    let a = 1;\n    let b = 2;\n\n    run(a);\n    run(b);\n}\n",
    );
}

#[test]
fn spaces_pattern_conditions() {
    assert_formats_to(
        "module app;func main(){assert(result  matches Ok(_)|Pending);if let Ok(value)=result{run(value);}}",
        "\
module app;

func main()
{
    assert(result matches Ok(_) | Pending);

    if let Ok(value) = result
    {
        run(value);
    }
}
",
    );
}

#[test]
fn ends_a_file_with_one_line_ending() {
    for source in ["module app;", "module app;\n", "module app;\n\n\n"] {
        assert_formats_to(source, "module app;\n");
    }
}

/// Checks that a source formats to the expected text, and that the expected text is stable.
#[track_caller]
fn assert_formats_to(source: &str, expected: &str) {
    for source in [source, expected] {
        match format_text(source, &FormatterConfiguration::default()) {
            Ok(formatted) => assert_eq!(formatted.text(), expected),
            Err(error) => panic!("the source formats: {error:?}"),
        }
    }
}
