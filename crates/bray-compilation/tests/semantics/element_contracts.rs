use bray_diagnostics::DiagnosticKind;

use crate::support::fixtures::source_errors;

/// Checks that a source has only errors of one kind, each named by the source at the error.
fn assert_errors(source: &str, kind: DiagnosticKind, expected: &[&str]) {
    let expected = expected.iter().map(|text| (kind, (*text).to_owned())).collect::<Vec<_>>();

    assert_eq!(source_errors(source), expected, "{source}");
}

#[test]
fn a_requirement_can_name_an_element() {
    assert_errors(
        r#"
            module app;

            struct Item { mut value: u32; }

            func positive(pos value: u32) requires(value > 0) {}

            func at(pos xs: &[u32], pos index: usize) requires(index < xs.length(), xs[index] > 0) { positive(xs[index]); }
            func after(pos xs: &[u32], pos index: usize)
                requires(index < 9, index + 1 < xs.length(), xs[index + 1] > 0)
            {
                positive(xs[index + 1]);
                positive(xs[index]);
            }
            func first(pos xs: &[u32]) requires(xs.length() > 0, xs[0] > 0) { positive(xs[0]); }
            func array(pos xs: [u32; 2]) requires(xs[1] > 0) { positive(xs[1]); }
            func field(pos xs: &[Item], pos index: usize) requires(index < xs.length(), xs[index].value > 0) {}
            func row(pos xs: &[[u32; 3]], pos index: usize, pos column: usize)
                requires(index < xs.length(), column < 3, xs[index][column] > 0)
            {
                positive(xs[index][column]);
            }
            func asserted(pos xs: &[u32], pos index: usize) requires(index < xs.length(), assert(xs[index] > 0))
            {
                positive(xs[index]);
            }

            func calls(pos xs: &[u32], items: &[Item], index: usize) requires(index < xs.length(), index < items.length())
            {
                if xs[index] > 0 { at(xs, index); }
                if xs[0] > 0 { first(xs); at(xs, 0); }
                if items[index].value > 0 { field(items, index); }

                at(xs, index);
                asserted(xs, index);
                field(items, index);
            }
        "#,
        DiagnosticKind::CheckingRequirementNotProven,
        &[
            "positive(xs[index])",
            "at(xs, index)",
            "field(items, index)",
        ],
    );
}

#[test]
fn a_requirement_that_may_read_outside_the_sequence_is_an_error() {
    assert_errors(
        "module app; func at(pos xs: &[u32], pos index: usize) requires(xs[index] > 0) {}",
        DiagnosticKind::CheckingExecutionGuaranteeNotProven,
        &["requires(xs[index] > 0)"],
    );
}

#[test]
fn a_caller_relies_on_what_a_function_promises_about_an_element() {
    assert_errors(
        r#"
            module app;

            func positive(pos value: u32) requires(value > 0) {}

            func set(pos xs: &mut [u32], pos index: usize) requires(index < xs.length()) ensures(xs[index] > 0)
            {
                xs[index] = 4;
            }

            func made(pos index: usize) -> [u32; 4] requires(index < 4) ensures(result[index] == 7)
            {
                let mut values: [u32; 4] = [0, 0, 0, 0];

                values[index] = 7;

                return values;
            }

            func calls(pos xs: &mut [u32], index: usize, other: usize)
                requires(index < xs.length(), other < xs.length())
            {
                set(xs, index);
                positive(xs[index]);

                if other == index { positive(xs[other]); }

                positive(xs[other]);

                let values: [u32; 4] = made(2);

                positive(values[2]);
                positive(values[1]);
            }
        "#,
        DiagnosticKind::CheckingRequirementNotProven,
        &["positive(xs[other])", "positive(values[1])"],
    );
}

#[test]
fn a_body_has_to_keep_a_promise_about_an_element() {
    assert_errors(
        r#"
            module app;

            trait Setter
            {
                func set(pos xs: &mut [u32], pos index: usize) requires(index < xs.length()) ensures(xs[index] > 0);
            }

            struct Good {}
            struct Bad {}

            impl Good(Setter)
            {
                func set(pos xs: &mut [u32], pos index: usize) { xs[index] = 1; }
            }

            impl Bad(Setter)
            {
                func set(pos xs: &mut [u32], pos index: usize) requires(index < xs.length()) ensures(xs[index] > 1)
                {
                    xs[index] = 1;
                }
            }

            func zero(pos xs: &mut [u32], pos index: usize) requires(index < xs.length()) ensures(xs[0] == 0)
            {
                xs[index] = 0;
            }

            func apart(pos xs: &mut [u32], pos index: usize)
                requires(index < xs.length(), index > 0, xs[0] > 0) ensures(xs[0] > 0)
            {
                xs[index] = 0;
            }
        "#,
        DiagnosticKind::CheckingPostconditionNotProven,
        &["xs[index] > 1", "xs[0] == 0"],
    );
}

#[test]
fn a_type_can_require_something_of_the_element_that_a_field_selects() {
    assert_errors(
        r#"
            module app;

            struct Table requires(self.at < 4, self.values[self.at] > 0) { mut values: [u32; 4]; mut at: usize; }

            func positive(pos value: u32) requires(value > 0) {}

            func read(pos table: &Table) { positive(table.values[table.at]); }
            func moved(pos table: &mut Table) { table.at = 0; }
            func cleared(pos table: &mut Table) { table.values[table.at] = 0; }
            func other(pos table: &mut Table) { table.values[2] = 0; }
            func positive_anywhere(pos table: &mut Table, index: usize) requires(index < 4) { table.values[index] = 3; }

            func set(pos table: &mut Table, index: usize) requires(index < 4)
            {
                table.values[index] = 3;
                table.at = index;
            }
        "#,
        DiagnosticKind::CheckingRequirementNotProven,
        &[
            "table.at = 0",
            "table.values[table.at] = 0",
            "table.values[2] = 0",
        ],
    );
}

#[test]
fn a_guard_can_name_an_element() {
    assert_errors(
        r#"
            module app;

            func guarded(pos xs: &[u32]) requires(xs.length() > 0) when(xs[0] > 0) { executes(total) }
            {
                if xs[0] == 0 { panic("zero"); }
            }

            func known(pos xs: &[u32]) requires(xs.length() > 0, xs[0] > 0) executes(total) { guarded(xs); }
            func unknown(pos xs: &[u32]) requires(xs.length() > 0) executes(total) { guarded(xs); }
        "#,
        DiagnosticKind::CheckingExecutionGuaranteeNotProven,
        &["total"],
    );
}

#[test]
fn trusted_conditions_can_name_an_element() {
    assert_errors(
        r#"
            trusted module app;

            struct Entry { mut left: u32; mut right: u32; }

            trusted predicate live(owner: &u32);
            trusted predicate both(left: &Entry, right: &Entry);

            trusted func need(pos marker: &u32) requires(trusted live(owner = marker)) {}
            trusted func mark(pos marker: &u32) ensures(trusted live(owner = marker)) {}

            trusted func mark_at(pos xs: &[u32], pos index: usize)
                requires(index < xs.length()) ensures(trusted live(owner = &xs[index])) {}
            trusted func mark_mut(pos xs: &mut [u32], pos index: usize)
                requires(index < xs.length()) ensures(trusted live(owner = &xs[index])) {}
            trusted func need_at(pos xs: &[u32], pos index: usize)
                requires(index < xs.length(), trusted live(owner = &xs[index])) {}
            trusted func need_left(pos xs: &[Entry], pos index: usize)
                requires(index < xs.length(), trusted live(owner = &xs[index].left)) {}
            trusted func mark_both(pos left: &Entry, pos right: &Entry)
                ensures(trusted both(left = left, right = right)) {}
            trusted func need_both(pos xs: &[Entry], pos left: usize, pos right: usize)
                requires(
                    left < xs.length(),
                    right < xs.length(),
                    trusted both(left = &xs[left], right = &xs[right]),
                ) {}

            func marked(pos xs: &[u32], index: usize) requires(index < xs.length())
            {
                mark_at(xs, index);
                trusted need(&xs[index]);
                trusted need_at(xs, index);
            }

            func constant(pos xs: &[u32]) requires(xs.length() > 3)
            {
                mark_at(xs, 3);
                trusted need(&xs[3]);
                mark(&xs[2]);
                trusted need_at(xs, 2);
            }

            func written(pos xs: &mut [u32], index: usize) requires(index < xs.length())
            {
                mark_mut(xs, index);
                trusted need(&xs[index]);
                xs[index] = 3;
                trusted need(&xs[index]);
            }

            func left(pos xs: &[Entry], index: usize) requires(index < xs.length())
            {
                mark(&xs[index].left);
                trusted need_left(xs, index);
            }

            func right(pos xs: &[Entry], index: usize) requires(index < xs.length())
            {
                mark(&xs[index].right);
                trusted need_left(xs, index);
            }

            func pair(pos xs: &[Entry], first: usize, second: usize)
                requires(first < xs.length(), second < xs.length())
            {
                mark_both(&xs[first], &xs[second]);
                trusted need_both(xs, first, second);
                trusted need_both(xs, second, first);
            }

            func next(pos xs: &[u32], index: usize) requires(index < 9, index + 1 < xs.length())
            {
                mark_at(xs, index);
                trusted need_at(xs, index + 1);
            }

            func other(pos xs: &[u32], ys: &[u32], index: usize) requires(index < xs.length(), index < ys.length())
            {
                mark_at(ys, index);
                trusted need_at(xs, index);
            }
        "#,
        DiagnosticKind::CheckingTrustedObligationNotProven,
        &[
            "need(&xs[index])",
            "need_left(xs, index)",
            "need_both(xs, second, first)",
            "need_at(xs, index + 1)",
            "need_at(xs, index)",
        ],
    );
}
