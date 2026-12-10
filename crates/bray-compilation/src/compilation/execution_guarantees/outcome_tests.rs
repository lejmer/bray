use crate::test_support::compilation;
use bray_testing::assert_error_free;

#[test]
fn joined_outcomes_keep_the_facts_of_each_path() {
    // Each case joins outcomes whose facts differ, then needs the facts of one of them.
    for (name, body) in [
        // The outputs of one call: the result of each output and the guard that selects it.
        (
            "call outputs",
            "let found = pick(code); if code == 3 { return found; } return 0;",
        ),
        // The same outputs after a caught panic.
        (
            "outputs across a caught panic",
            "let found = pick(code); _ = catch { if other == 0 { panic(\"failed\"); } }; if code == 3 { return found; } return 0;",
        ),
        // The tag and payload of a caught result.
        (
            "caught result",
            "let caught = catch code % 10; match consume caught { case Ok(digit) { return digit; } case Error(_) { return 0; } }",
        ),
        // A value copied from a parameter that is only tested after the join.
        (
            "parameter tested after the join",
            "let mut picked: u32 = 0; if code == 3 { picked = other; } if other < 10 { return picked; } return 0;",
        ),
    ] {
        let source = format!(
            r#"
            module app;

            func pick(pos code: u32) -> u32
            {{
                if code == 3 {{ return 1; }}

                return 40;
            }}

            func first(pos code: u32, pos other: u32) -> u32
                ensures(result < 10)
            {{
                {body}
            }}
            "#
        );

        assert_error_free(compilation(&source).check_diagnostics(), true, name);
    }
}

#[test]
fn caught_failures_keep_the_effects_of_every_failure_outcome() {
    // A callee with many panics writes its input before one of them. The caller catches the
    // panic, so its promise must account for that write whatever the number of panics.
    for panics in [4, 12, 30] {
        let failures = (0..panics)
            .map(|index| {
                let write = if index == 2 {
                    "cell.value = 0; "
                } else {
                    ""
                };

                format!("if flag == {index} {{ {write}panic(\"failed\"); }}\n")
            })
            .collect::<String>();

        for (writes, valid) in [(true, false), (false, true)] {
            let failures = if writes {
                failures.clone()
            } else {
                failures.replace("cell.value = 0; ", "")
            };

            let source = format!(
                r#"
                trusted module app;

                struct Cell {{ mut value: u32; }}

                trusted predicate owned(cell: &Cell);

                func change(pos cell: &mut Cell, pos flag: u32)
                {{
                    {failures}
                }}

                func inspect(pos cell: &Cell, pos flag: u32)
                {{
                    {}
                }}

                func caller(pos flag: u32) -> u32
                    ensures(result == 5)
                {{
                    let mut cell: Cell = Cell {{ value = 5 }};

                    _ = catch change(&mut cell, flag);

                    return cell.value;
                }}

                func keep(pos cell: &Cell, pos flag: u32)
                    requires(trusted owned(cell = cell))
                    ensures(trusted owned(cell = cell))
                {{
                    _ = catch inspect(cell, flag);
                }}
                "#,
                failures.replace("cell.value = 0; ", ""),
            );

            assert_error_free(compilation(&source).check_diagnostics(), valid, &source);
        }
    }
}
