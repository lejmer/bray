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
