use super::call_requirements::unproven_calls;

const ROWS: &str = r#"
    module app;

    union Entry
    {
        Empty;
        Product(pos owner: usize);
    }

    struct Row
    {
        mut entry: Entry;
        mut count: usize;
    }

    func need(pos count: usize) requires(count > 0) {}
"#;

/// Checks a body and compares the calls whose requirements it doesn't establish.
fn assert_unproven(body: &str, expected: &[&str]) {
    assert_eq!(unproven_calls(&format!("{ROWS}{body}"), &[]), expected, "{body}");
}

#[test]
fn a_condition_on_an_element_holds_for_the_same_index() {
    for source in [
        r#"
            func owner_at(pos entries: &[Entry], pos index: usize) -> usize
            {
                if let Product(owner) = entries[index]
                {
                    return owner;
                }

                return 0;
            }
        "#,
        r#"
            func use_row(pos rows: &[Row], pos index: usize)
            {
                if rows[index].count > 0
                {
                    need(rows[index].count);
                }
            }
        "#,
        r#"
            func use_copied_index(pos rows: &[Row], pos index: usize)
            {
                let position = index;

                if rows[index].count > 0
                {
                    need(rows[position].count);
                }
            }
        "#,
        r#"
            func use_array(pos counts: [usize; 4], pos index: usize)
            {
                if counts[index] > 0
                {
                    need(counts[index]);
                }
            }
        "#,
        r#"
            func use_nested(pos rows: &[[usize; 4]], pos row: usize, pos column: usize)
            {
                if rows[row][column] > 0
                {
                    need(rows[row][column]);
                }
            }
        "#,
        r#"
            func find(pos rows: &[Row])
            {
                let mut index: usize = 0;

                while index < rows.length()
                {
                    if rows[index].count > 0
                    {
                        need(rows[index].count);
                    }

                    index += 1;
                }
            }
        "#,
    ] {
        assert_unproven(source, &[]);
    }
}

#[test]
fn a_borrowed_element_keeps_the_conditions_on_it() {
    for source in [
        r#"
            func use_borrowed(pos rows: &mut [Row], pos index: usize)
            {
                if rows[index].count > 0
                {
                    let row = &mut rows[index];

                    need(row.count);
                }
            }
        "#,
        r#"
            func change_other_field(pos rows: &mut [Row], pos index: usize)
            {
                let row = &mut rows[index];

                if row.count > 0
                {
                    row.entry = Entry.Empty;

                    need(row.count);
                }
            }
        "#,
    ] {
        assert_unproven(source, &[]);
    }
}

#[test]
fn a_condition_on_an_element_ends_when_the_element_or_the_index_may_change() {
    for (call, source) in [
        (
            "need(rows[other].count)",
            r#"
                func other_index(pos rows: &[Row], pos index: usize, pos other: usize)
                {
                    if rows[index].count > 0
                    {
                        need(rows[other].count);
                    }
                }
            "#,
        ),
        (
            "need(rows[index].count)",
            r#"
                func changed_index(pos rows: &[Row], pos start: usize)
                {
                    let mut index = start;

                    if rows[index].count > 0
                    {
                        index += 1;

                        need(rows[index].count);
                    }
                }
            "#,
        ),
        (
            "need(rows[index].count)",
            r#"
                func changed_element(pos rows: &mut [Row], pos index: usize, pos other: usize)
                {
                    if rows[index].count > 0
                    {
                        rows[other].count = 0;

                        need(rows[index].count);
                    }
                }
            "#,
        ),
        (
            "need(counts[index])",
            r#"
                func changed_array(pos start: [usize; 4], pos index: usize, pos other: usize)
                {
                    let mut counts = start;

                    if counts[index] > 0
                    {
                        counts[other] = 0;

                        need(counts[index]);
                    }
                }
            "#,
        ),
        (
            "need(counts[index])",
            r#"
                func changed_fixed_element(pos start: [usize; 4], pos index: usize)
                {
                    let mut counts = start;

                    if counts[index] > 0
                    {
                        counts[0] = 0;

                        need(counts[index]);
                    }
                }
            "#,
        ),
        (
            "need(rows[index].count)",
            r#"
                func changed_through_borrow(pos rows: &mut [Row], pos index: usize, pos other: usize)
                {
                    if rows[index].count > 0
                    {
                        let row = &mut rows[other];

                        row.count = 0;

                        need(rows[index].count);
                    }
                }
            "#,
        ),
        (
            "need(row.count)",
            r#"
                func changed_borrowed(pos rows: &mut [Row], pos index: usize)
                {
                    let row = &mut rows[index];

                    if row.count > 0
                    {
                        row.count = 0;

                        need(row.count);
                    }
                }
            "#,
        ),
        (
            "need(rows[index].count)",
            r#"
                func find(pos rows: &[Row])
                {
                    let mut index: usize = 0;
                    let mut found = false;

                    while index < rows.length()
                    {
                        if found
                        {
                            need(rows[index].count);
                        }

                        found = rows[index].count > 0;
                        index += 1;
                    }
                }
            "#,
        ),
    ] {
        assert_unproven(source, &[call]);
    }
}

#[test]
fn every_element_of_a_repeated_array_is_its_value() {
    assert_unproven(
        r#"
            func first()
            {
                let counts: [usize; 4] = [5; 4];

                need(counts[0]);
            }

            func any(pos index: usize)
            {
                let counts: [usize; 4] = [5; 4];

                need(counts[index]);
            }

            func given(pos count: usize, pos index: usize)
            {
                if count > 0
                {
                    let counts = [count; 4];

                    need(counts[index]);
                }
            }

            func copied_rows(pos index: usize)
            {
                let rows: [(usize, usize); 3] = [(0, 2); 3];

                need(rows[index].1);
            }

            func kept(pos index: usize)
            {
                let mut counts: [usize; 4] = [5; 4];

                counts[1] = 0;

                need(counts[0]);
            }

            func changed()
            {
                let mut counts: [usize; 4] = [5; 4];

                counts[1] = 0;

                need(counts[1]);
            }

            func changed_somewhere(pos index: usize)
            {
                let mut counts: [usize; 4] = [5; 4];

                counts[1] = 0;

                need(counts[index]);
            }

            func unchecked(pos count: usize, pos index: usize)
            {
                let counts = [count; 4];

                need(counts[index]);
            }
        "#,
        // A changed element is no longer the repeated value, and nothing is known about a value that wasn't checked.
        &[
            "need(counts[1])",
            "need(counts[index])",
            "need(counts[index])",
        ],
    );
}

#[test]
fn a_write_to_one_element_changes_what_an_element_at_an_index_may_be() {
    assert_unproven(
        r#"
            func joined(pos values: &mut [usize], pos index: usize, pos early: bool)
            {
                if early { values[0] = 1; } else { values[0] = 2; }

                if values[index] > 0
                {
                    values[1] = 0;

                    need(values[index]);
                }
            }
        "#,
        // The index may be 1.
        &["need(values[index])"],
    );
}

#[test]
fn a_value_out_of_nested_branches_keeps_what_is_known_about_its_payload() {
    assert_unproven(
        r#"
            func plain(pos x: usize, pos a: bool)
            {
                if x > 0
                {
                    let entry = if a { yield Entry.Product(x); } else { yield Entry.Product(x); };

                    if let Product(owner) = entry { need(owner); }
                }
            }

            func nested(pos x: usize, pos a: bool, pos b: bool)
            {
                if x > 0
                {
                    let entry = if a
                    {
                        yield if b { yield Entry.Product(x); } else { yield Entry.Product(x); };
                    }
                    else
                    {
                        yield Entry.Product(x);
                    };

                    if let Product(owner) = entry { need(owner); }
                }
            }

            func matched(pos x: usize, pos n: u8)
            {
                if x > 0
                {
                    let entry = match n
                    {
                        case 0 { yield Entry.Product(x); }
                        case 1 { yield if x > 3 { yield Entry.Product(x); } else { yield Entry.Product(x); }; }
                        case _ { yield Entry.Empty; }
                    };

                    if let Product(owner) = entry { need(owner); }
                }
            }

            func mixed(pos x: usize, pos a: bool, pos b: bool)
            {
                if x > 0
                {
                    let entry = if a
                    {
                        yield if b { yield Entry.Product(x); } else { yield Entry.Empty; };
                    }
                    else
                    {
                        yield Entry.Product(x);
                    };

                    if let Product(owner) = entry { need(owner); }
                }
            }

            func zero_inside(pos x: usize, pos a: bool, pos b: bool)
            {
                if x > 0
                {
                    let entry = if a
                    {
                        yield if b { yield Entry.Product(0); } else { yield Entry.Empty; };
                    }
                    else
                    {
                        yield Entry.Product(x);
                    };

                    if let Product(owner) = entry { need(owner); }
                }
            }

            func unchecked(pos x: usize, pos a: bool, pos b: bool)
            {
                let entry = if a
                {
                    yield if b { yield Entry.Product(x); } else { yield Entry.Empty; };
                }
                else
                {
                    yield Entry.Product(x);
                };

                if let Product(owner) = entry { need(owner); }
            }
        "#,
        // One path makes a payload of 0, and nothing says that the other value isn't 0.
        &["need(owner)", "need(owner)"],
    );
}
