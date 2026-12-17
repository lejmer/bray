use crate::test_support::{compilation, source_callable_body_key};
use bray_compiler_known::RepresentationRole;

#[test]
fn async_analysis_follows_deferred_calls_through_local_future_bindings() {
    let compilation = compilation(concat!(
        "module app;\n",
        "async func main() -> i32\n",
        "{\n",
        "    let retained: i32 = 1;\n",
        "    let pending = child();\n",
        "    let ignored: i32 = await pending;\n",
        "    return retained;\n",
        "}\n",
        "async func child() -> i32\n",
        "{\n",
        "    return 1;\n",
        "}\n",
    ));

    let key = source_callable_body_key(&compilation);

    let analysis = match compilation.async_analysis(key.clone()) {
        Ok(analysis) => analysis,
        Err(error) => panic!("async analysis must publish: {error:?}"),
    };

    let [suspension] = analysis.value().suspensions() else {
        panic!("the direct await must publish one suspension point");
    };

    let [call] = suspension.deferred_calls() else {
        panic!("one selected frame reaches the await: {suspension:#?}");
    };

    let cancellation = crate::CancellationToken::new();
    let binding = compilation.binding_context(&cancellation).expect("fixture declarations bind");
    let callable = call.target().declaration().expect("the deferred body is declared");

    assert_eq!(
        binding
            .member_name(callable.symbol())
            .expect("deferred declaration has a name")
            .map(|name| name.as_str()),
        Some("child")
    );

    assert!(!suspension.is_recovered());
    assert!(!suspension.retained_subjects().is_empty());

    let flow = compilation.storage_flow(key.clone()).expect("await cleanup publishes");

    assert!(
        flow.value()
            .exits()
            .iter()
            .all(|exit| exit.cancellation_broadcast() == exit.lifecycle_resolution())
    );

    // Await consumes the frame. The caller must not schedule it for cleanup again.
    assert!(flow.value().exits().iter().all(|exit| exit.cancellation_broadcast().is_empty()));

    let repeated = match compilation.async_analysis(key) {
        Ok(analysis) => analysis,
        Err(error) => panic!("repeated async analysis must publish: {error:?}"),
    };

    assert_eq!(analysis.snapshot_address(), repeated.snapshot_address());
}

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
fn implicit_async_cleanup_retains_pending_owners_and_dependencies() {
    for execution in ["async ", ""] {
        let application = compilation(&format!(
            r#"
                module app;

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

        let key = crate::test_support::source_function_body_key(&application, "main");

        let storage = application
            .storage_plan(key.clone())
            .expect("fixture callable must have a storage plan");

        let flow = application
            .storage_flow(key.clone())
            .expect("fixture callable must complete storage-flow analysis");

        let analysis = application
            .async_analysis(key)
            .expect("fixture callable must complete async analysis");

        assert!(!analysis.diagnostics().has_errors(), "{:?}", analysis.diagnostics());

        let cleanup = analysis
            .value()
            .suspensions()
            .iter()
            .filter(|point| point.kind() == bray_bound_tree::AsyncSuspensionKind::Cleanup)
            .collect::<Vec<_>>();

        let plan = storage.value();
        let values = application.semantic_value_store().expect("semantic types are available");
        let known = application.available_compiler_known_symbols();
        let symbols = application.symbol_graph().expect("local owner types are declared");

        let (pending, owner, owner_type) = {
            let mut pending = None;
            let mut owner = None;
            let mut owner_type = None;

            for (id, identity) in plan.identity_entries() {
                if !matches!(identity, bray_bound_tree::StorageIdentity::LocalOwned(_)) {
                    continue;
                }

                let ty = plan.identity_type(id).expect("each local has a checked type");

                if known.type_representation(values, ty) == Some(RepresentationRole::Task) {
                    assert!(pending.replace(id).is_none());
                }

                if let bray_symbols::TypeData::Named {
                    definition: bray_symbols::NamedTypeSymbolId::Struct(definition),
                    ..
                } = values.type_data(ty)
                    && symbols
                        .member_name((*definition).into())
                        .is_some_and(|name| name.as_str() == "Owner")
                {
                    assert!(owner.replace(id).is_none());
                    assert!(owner_type.replace(ty).is_none());
                }
            }

            (
                pending.expect("the pending task owns a local slot"),
                owner.expect("the owner owns a local slot"),
                owner_type.expect("the owner has a checked type"),
            )
        };

        let owner_finalizer = application
            .selected_lifecycle_signature(
                owner_type,
                bray_symbols::TypeAssociatedLifecycleSlot::Finalizer,
                &application.state.cancellation,
            )
            .expect("the finalizer resolves");

        let (finalizer, _) = owner_finalizer.value().as_ref().expect("Owner has a finalizer");

        // A failed owner admission also resolves the Task before the owner exists.
        let task_exit = flow
            .value()
            .exits()
            .iter()
            .find(|exit| {
                [pending, owner].into_iter().all(|root| {
                    exit.lifecycle_resolution()
                        .iter()
                        .any(|access| plan.root_identity(*access) == Some(root))
                })
            })
            .expect("the lexical exit resolves the pending Task and the owner");

        let task_point = cleanup
            .iter()
            .find(|point| point.occurrence() == bray_bound_tree::BoundExecutionSite::Cleanup(task_exit.exit()))
            .expect("the task's lifecycle resolution may suspend");

        assert_eq!(
            task_point
                .deferred_calls()
                .iter()
                .filter(|call| call.target().declaration() == Some(finalizer.definition()))
                .count(),
            usize::from(!execution.is_empty()),
        );

        for point in cleanup {
            assert!(matches!(point.occurrence(), bray_bound_tree::BoundExecutionSite::Cleanup(_)));

            assert!(!point.is_recovered());

            let state = flow
                .value()
                .suspension(point.occurrence())
                .expect("fixture `suspension` call must succeed");

            assert!(!state.cleanup_retention().is_empty());

            for dependency in state.cleanup_retention() {
                assert!(point.retained_subjects().contains(dependency));
            }
        }
    }
}
