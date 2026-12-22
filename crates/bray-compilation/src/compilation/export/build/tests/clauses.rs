use super::fixtures::assert_execution_consumer_checks;

#[test]
fn a_clause_of_another_package_can_name_a_slice() {
    assert_execution_consumer_checks(
        r#"
            module api;

            func need_second(pos values: &[u32])
                requires(values.length() >= 2 && values[1..2][0] == 7)
            {
            }
        "#,
        r#"
            module app;

            using example.package.api;

            func slice(pos values: &[u32])
                requires(values.length() >= 2 && values[1] == 7)
            {
                example.package.api.need_second(values);
            }
        "#,
    );
}

#[test]
fn a_clause_of_another_package_can_omit_an_argument() {
    assert_execution_consumer_checks(
        r#"
            module api;

            const func is_below(pos value: u32, limit: u32 = 10) -> bool
                executes(pure, total)
            {
                return value < limit;
            }

            func need_below(pos value: u32)
                requires(is_below(value))
            {
            }
        "#,
        r#"
            module app;

            using example.package.api;

            func compare(pos value: u32)
            {
                if value < 10
                {
                    example.package.api.need_below(value);
                }
            }

            func own_clause(pos value: u32)
                requires(example.package.api.is_below(value))
                ensures(value < 10)
            {
                example.package.api.need_below(value);
            }
        "#,
    );
}
