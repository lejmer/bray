use crate::test_support::compilation;

#[test]
fn cleanup_types_say_whether_an_end_suspends() {
    for (lifecycle, suspends) in [
        ("destruct() {}", false),
        ("finalize() {}", false),
        ("async finalize() {}", true),
    ] {
        let application = compilation(&format!(
            r#"
                module app;

                struct Owner {{ value: u32; {lifecycle} }}

                async func main() {{ let owner: Owner = {{ value = 1 }}; }}
            "#
        ));

        let key = crate::test_support::source_function_body_key(&application, "main");
        let storage = application.storage_plan(key.clone()).expect("the body has a storage plan");
        let cleanup = application.storage_cleanup(key).expect("the owner's cleanup publishes");

        assert!(!cleanup.diagnostics().has_errors(), "{lifecycle}: {:?}", cleanup.diagnostics());

        let any_suspends = storage
            .value()
            .identity_entries()
            .filter_map(|(identity, _)| storage.value().storage_type(identity))
            .filter_map(|ty| cleanup.value().cleanup_type(ty))
            .any(bray_bound_tree::StorageCleanupType::suspends);

        assert_eq!(any_suspends, suspends, "{lifecycle}");
    }
}

#[test]
fn pending_tasks_and_finalized_owners_end_without_errors() {
    for execution in ["async ", ""] {
        let application = compilation(&format!(
            r#"
                module app;

                @link(name = "native")
                @symbol(name = "work")
                extern async func work(pos value: &u32);

                async func main()
                {{
                    let value: u32 = 1;
                    let pending = work(&value).start();
                    let owner: Owner = {{ value = 1 }};
                }}

                struct Owner
                {{
                    value: u32;

                    {execution}finalize()
                    {{
                    }}
                }}
            "#
        ));

        let diagnostics = crate::test_support::source_function_diagnostics(&application, "main");

        assert!(!diagnostics.has_errors(), "{execution}: {diagnostics:?}");
    }
}
