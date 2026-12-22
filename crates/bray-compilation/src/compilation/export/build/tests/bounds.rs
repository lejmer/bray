use super::fixtures::compilation;
use bray_ir::{MirOperationKind, MirPanicCause, MirUnit, MirUnitKey};

/// Returns how many checks that can fail, and how many reads of a slice length, reach code generation.
fn generated(body: &str) -> (usize, usize) {
    let source = format!("module app;\n{body}");
    let compilation = compilation(&source);

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{source}: {:#?}",
        compilation.check_diagnostics()
    );

    let graph = compilation
        .codegen_graph_for_test()
        .expect("the program must reach code generation");

    let count = |matches: fn(&MirOperationKind) -> bool| {
        graph
            .instances()
            .iter()
            .filter(|instance| !matches!(instance.key().template(), MirUnitKey::Predicate(_)))
            .flat_map(|instance| MirUnit::operations(instance.mir()))
            .filter(|operation| matches(operation.kind()))
            .count()
    };

    let checks = count(|kind| matches!(kind, MirOperationKind::PanicReport(MirPanicCause::Assertion(_))));
    let lengths = count(|kind| matches!(kind, MirOperationKind::SliceLength(_)));

    (checks, lengths)
}

#[test]
fn an_unproven_index_is_checked_for_each_kind_of_access() {
    for access in [
        "func use_it(pos items: &[i64], pos at: usize) -> i64 { return items[at]; }",
        "func use_it(pos items: &[i64], pos at: usize) -> &i64 { return &items[at]; }",
        "func use_it(pos items: &[i64], pos at: usize) -> i64 { return items[1]; }",
    ] {
        let program =
            format!("{access}\nfunc main() {{ let items: [i64; 3] = [1, 2, 3]; _ = use_it(&items[..], 1); }}");

        assert_eq!(generated(&program), (1, 1), "{access}");
    }

    for access in [
        "func use_it(pos items: &mut [i64], pos at: usize) { items[at] = 4; }",
        "func use_it(pos items: &mut [i64], pos at: usize) -> &mut i64 { return &mut items[at]; }",
    ] {
        let program =
            format!("{access}\nfunc main() {{ let mut items: [i64; 3] = [1, 2, 3]; use_it(&mut items[..], 1); }}");

        assert_eq!(generated(&program), (1, 1), "{access}");
    }

    let array = r#"
        func pick(pos items: &[i64; 3], pos at: usize) -> i64 { return items[at]; }
        func main() { let items: [i64; 3] = [1, 2, 3]; _ = pick(&items, 1); }
    "#;

    assert_eq!(generated(array), (1, 0));

    // The length is known only where the function is used.
    let sized = r#"
        func pick<const N: usize>(pos items: &[i64; N], pos at: usize) -> i64 { return items[at]; }
        func main() { let items: [i64; 3] = [1, 2, 3]; _ = pick(&items, 1); }
    "#;

    assert_eq!(generated(sized), (1, 0));
}

#[test]
fn a_range_checks_only_the_limits_that_it_states() {
    for (range, checks) in [
        ("items[start..end]", 2),
        ("items[start..]", 1),
        ("items[..end]", 1),
        ("items[..]", 0),
    ] {
        let program = format!(
            r#"
            func part(pos items: &[i64], pos start: usize, pos end: usize) -> &[i64] {{ return &{range}; }}
            func main() {{ let items: [i64; 3] = [1, 2, 3]; _ = part(&items[..], 1, 2); }}
        "#
        );

        assert_eq!(generated(&program), (checks, checks.min(1)), "{range}");
    }
}

#[test]
fn a_proven_index_has_no_check() {
    for body in [
        // The loop's limits prove the index.
        r#"
            func add_up(pos items: &[i64]) -> i64
            {
                let mut sum: i64 = 0;
                for at in 0..items.length() { sum = items[at]; }
                return sum;
            }
        "#,
        r#"
            func add_up(pos items: &[i64]) -> i64
            {
                let mut last: i64 = 0;
                let mut at: usize = 0;
                while at < items.length() { last = items[at]; at += 1; }
                return last;
            }
        "#,
        // What a loop keeps proves it when the limits of the loop don't.
        r#"
            func add_up(pos items: &[i64]) -> usize
            {
                let mut low: usize = 0;
                let mut high: usize = items.length();

                while high - low > 1
                {
                    let middle = low + (high - low) / 2;

                    if items[middle] <= 2 { low = middle; } else { high = middle; }
                }

                return low;
            }
        "#,
        // So does a requirement.
        r#"
            func add_up(pos items: &[i64]) -> i64 requires(items.length() > 2) { return items[2]; }
        "#,
        // The length of an array is known.
        r#"
            func add_up(pos items: &[i64; 3]) -> i64 { return items[0] | items[2]; }
        "#,
        r#"
            func add_up(pos items: &[i64; 3]) -> i64
            {
                let mut last: i64 = 0;
                for at in 0..items.length() { last = items[at]; }
                return last;
            }
        "#,
    ] {
        let argument = if body.contains("&[i64]") {
            "&items[..]"
        } else {
            "&items"
        };

        let program = format!("{body}\nfunc main() {{ let items: [i64; 3] = [1, 2, 3]; _ = add_up({argument}); }}");

        assert_eq!(generated(&program), (0, 0), "{body}");
    }
}

#[test]
fn a_successful_access_proves_the_next_one() {
    let program = r#"
        func twice(pos items: &[i64], pos at: usize) -> i64 { return items[at] | items[at]; }
        func main() { let items: [i64; 3] = [1, 2, 3]; _ = twice(&items[..], 1); }
    "#;

    assert_eq!(generated(program), (1, 1));
}

#[test]
fn an_element_next_to_a_mutable_borrow_can_be_accessed() {
    let program = r#"
        func both(pos items: &mut [i64]) -> i64
        {
            let first: &mut i64 = &mut items[0];
            let second: i64 = items[1];
            first.* = second;
            return second;
        }
        func main() { let mut items: [i64; 3] = [1, 2, 3]; _ = both(&mut items[..]); }
    "#;

    assert_eq!(generated(program), (2, 2));
}

#[test]
fn a_constant_index_outside_an_array_always_panics() {
    let program = r#"
        func outside(pos items: &[i64; 3]) -> i64 { return items[3]; }
        func main() { let items: [i64; 3] = [1, 2, 3]; _ = outside(&items); }
    "#;

    assert_eq!(generated(program), (1, 0));
}
