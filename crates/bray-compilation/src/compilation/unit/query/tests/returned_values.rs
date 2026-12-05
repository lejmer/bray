use crate::test_support::{compilation, source_function_body_key};
use bray_diagnostics::DiagnosticKind;
use bray_testing::assert_goal_state_diagnostic_kind;

#[test]
fn returned_static_borrows_preserve_their_owner_through_calls() {
    for (directive, exact_thread) in [("", false), ("@thread_local", true)] {
        let source = format!(
            r#"
            module app;
            struct Holder {{
                value: u32;
                func borrow() -> &Self {{ return &self; }}
            }}
            {directive} static STATE: Holder = {{ value = 7 }};
            func projected() -> &u32 {{ return &STATE.borrow().value; }}
            func forwarded() -> &u32 {{ return projected(); }}
            "#,
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        assert!(!diagnostics.has_errors(), "{source}\n{diagnostics:#?}");

        let callable = crate::test_support::source_function(&application, "forwarded");

        let context = application
            .binding_context(&application.state.cancellation)
            .expect("static borrow binding context must build");

        let dependencies = bray_binder::SymbolQueryProvider::resolve_symbol_query(
            &context,
            bray_symbols::SymbolQueryRequest::<bray_symbols::CallableResultDependenciesQuery>::new(
                callable.into(),
            ),
        )
        .expect("static borrow must publish its retained owner");

        let template = application
            .semantic_value_store()
            .expect("semantic values must exist")
            .dependency_contract_template_data(*dependencies.value());

        assert!(
            template.borrows().iter().any(|reference| {
                reference.entry().is_some_and(|entry| matches!(entry.subject_root(),
                        bray_symbols::DependencySubjectRoot::StaticInstance(..)))
                    && reference.kind() == bray_symbols::DependencyReferenceKind::Borrow
                    && reference.exit().subject_root()
                        == bray_symbols::DependencySubjectRoot::Result
                    && reference.is_exact()
            }),
            "static physical origin must remain independent of call inputs: {template:#?}"
        );

        assert!(
            template.requirements().iter().any(|requirement| {
                let bray_symbols::DependencyRequirement::Direct { subject, .. } = requirement
                else {
                    return false;
                };
                subject.subject_root().static_duration()
                    == Some(if exact_thread { bray_symbols::StaticStorageDuration::ExactThread }
                        else { bray_symbols::StaticStorageDuration::Product })
            }),
            "{template:#?}"
        );
    }
}

#[test]
fn exact_returned_borrow_origins_follow_replacements_and_require_path_agreement() {
    for (body, expected) in [
        ("return first;", Some(0)),
        ("if condition { return first; } return first;", Some(0)),
        ("if condition { return first; } return second;", None),
        ("return forward(first);", Some(0)),
        (
            "let result: Holder = { value = first }; return result;",
            Some(0),
        ),
        (
            "let mut result: Holder = { value = first }; result.value = second; return result;",
            Some(1),
        ),
        (
            "let mut result: Holder = { value = first }; replace(&mut result, second); return result;",
            Some(1),
        ),
        (
            "let mut result: Holder = { value = first }; let alias = &mut result; replace(alias, second); return result;",
            Some(1),
        ),
        (
            "let mut result: Holder = { value = first }; if condition { replace(&mut result, second); } return result;",
            None,
        ),
        (
            "let mut result: Holder = { value = first }; result.value = result.value; return result;",
            Some(0),
        ),
    ] {
        let result_type = if body.contains("Holder") {
            "Holder"
        } else {
            "&bool"
        };

        let source = format!(
            r#"
            module app;
            struct Holder {{ mut value: &bool; }}
            func forward(pos value: &bool) -> &bool {{ return value; }}
            func replace(pos target: &mut Holder, pos value: &bool) {{ target.value = value; }}
            func test(pos first: &bool, pos second: &bool, pos condition: bool) -> {result_type} {{ {body} }}
        "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        assert!(!diagnostics.has_errors(), "{source}\n{diagnostics:#?}");

        if body.contains("replace(&mut") {
            let replaced = crate::compilation::result_dependencies::source_function_dependencies(
                &application,
                "replace",
            );

            assert!(
                replaced
                    .borrows()
                    .iter()
                    .any(|relation| relation.is_exact()),
                "replacement must publish its changed field: {replaced:#?}"
            );
        }

        let template = crate::compilation::result_dependencies::source_function_dependencies(
            &application,
            "test",
        );

        let borrows = template
            .borrows();

        let returns = borrows
            .iter()
            .filter(|relation| relation.is_exact())
            .filter(|relation| {
                relation.exit().subject_root() == bray_symbols::DependencySubjectRoot::Result
            })
            .collect::<Vec<_>>();

        assert_eq!(
            !returns.is_empty(),
            expected.is_some(),
            "{source}\n{template:#?}"
        );

        for relation in returns {
            assert_eq!(
                relation.entry().expect("input origin").subject_root(),
                bray_symbols::DependencySubjectRoot::Parameter(bray_symbols::SymbolOrdinal::new(
                    expected.expect("an exact returned reference has an input")
                ))
            );
        }
    }
}

#[test]
fn stored_borrow_preservation_excludes_replacement_and_carrier_escape() {
    for (lifecycle, body, preserved) in [
        ("", "observe(value.reference);", true),
        (
            "destruct() { self.reference = self.other; }",
            "observe(value.reference);",
            false,
        ),
        (
            "",
            "value.reference = other; observe(value.reference);",
            false,
        ),
        (
            "",
            "replace(&mut value, other); observe(value.reference);",
            false,
        ),
        (
            "",
            "let alias = &mut value; replace(alias, other); observe(value.reference);",
            false,
        ),
    ] {
        let source = format!(
            r#"
            module app;
            struct Holder {{ mut reference: &bool; other: &bool; {lifecycle} }}
            func observe(pos value: &bool) {{}}
            func replace(pos value: &mut Holder, pos other: &bool) {{ value.reference = other; }}
            func test(pos mut value: Holder, pos other: &bool) {{ {body} }}
        "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        assert!(!diagnostics.has_errors(), "{source}\n{diagnostics:#?}");

        let template = crate::compilation::result_dependencies::source_function_dependencies(
            &application,
            "test",
        );

        assert_eq!(
            template
                .borrows()
                .iter()
                .any(|relation| relation.entry() == Some(relation.exit())
                    && relation
                        .entry()
                        .expect("input origin")
                        .projections()
                        .first()
                        .is_some_and(|projection| {
                            let bray_symbols::DependencyProjection::ProductField(field) =
                                projection
                            else {
                                return false;
                            };
                            application
                                .symbol_graph()
                                .expect("fixture compilation must build its symbol graph")
                                .member_name((*field).into())
                                .expect("fixture `member_name` call must succeed")
                                .as_str()
                                == "reference"
                        })),
            preserved,
            "{source}\n{template:#?}"
        );
    }
}

#[test]
fn nullable_borrow_origins_preserve_payload_paths() {
    for (result_type, body, expected, nullable_depth) in [
        (
            "(&bool)?",
            "if condition { return none; } return first;",
            true,
            1,
        ),
        (
            "(&bool)?",
            "if condition { return first; } return second;",
            false,
            1,
        ),
        (
            "(&bool)?",
            "let value: (&bool)? = first; return value;",
            true,
            1,
        ),
        ("(&bool)?", "return optional(first, condition);", true, 1),
        ("Holder", "return { value = first };", true, 1),
        (
            "Holder?",
            "if condition { return none; } let value: Holder = { value = first }; return value;",
            true,
            2,
        ),
        (
            "&bool",
            "if condition { return first; } return test(first, second, condition);",
            true,
            0,
        ),
    ] {
        let source = format!(
            r#"
            module app;
            struct Holder {{ value: (&bool)?; }}
            func optional(pos value: &bool, pos flag: bool) -> (&bool)? {{ if flag {{ return none; }} return value; }}
            func test(pos first: &bool, pos second: &bool, pos condition: bool) -> {result_type} {{ {body} }}
        "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        assert!(!diagnostics.has_errors(), "{source}\n{diagnostics:#?}");

        let template = crate::compilation::result_dependencies::source_function_dependencies(
            &application,
            "test",
        );

        let borrows = template
            .borrows();

        let returned = borrows
            .iter()
            .filter(|relation| relation.is_exact())
            .filter(|relation| {
                relation.exit().subject_root() == bray_symbols::DependencySubjectRoot::Result
            })
            .collect::<Vec<_>>();

        assert_eq!(!returned.is_empty(), expected, "{source}\n{template:#?}");

        for relation in returned {
            assert_eq!(
                relation.entry().expect("input origin").subject_root(),
                bray_symbols::DependencySubjectRoot::Parameter(bray_symbols::SymbolOrdinal::new(0))
            );

            assert_eq!(
                relation
                    .exit()
                    .projections()
                    .iter()
                    .filter(|projection| **projection
                        == bray_symbols::DependencyProjection::NullableValue)
                    .count(),
                nullable_depth,
                "{relation:?}"
            );
        }
    }
}

#[test]
fn returned_borrow_storage_uses_exact_relations_instead_of_lifetime_anchors() {
    for (body, exact) in [
        ("return &mut pair.second;", true),
        (
            "if condition { return &mut pair.first; } return &mut pair.second;",
            false,
        ),
    ] {
        let source = format!(
            r#"
            module app;
            struct Cell {{ mut value: bool; }}
            struct Pair {{ mut first: Cell; mut second: Cell; }}
            func select_value(pos pair: &mut Pair, pos condition: bool) -> &mut Cell {{ {body} }}
            func caller(pos pair: &mut Pair, pos condition: bool) {{
                let selected = select_value(pair, condition);
                selected.value = false;
            }}
        "#
        );

        let application = compilation(&source);
        let callable = crate::test_support::source_function(&application, "select_value");

        let context = application
            .binding_context(&application.state.cancellation)
            .expect("fixture compilation must provide a binding context");

        let dependencies = bray_binder::SymbolQueryProvider::resolve_symbol_query(
            &context,
            bray_symbols::SymbolQueryRequest::<bray_symbols::CallableResultDependenciesQuery>::new(
                callable.into(),
            ),
        )
        .expect("fixture symbol query must resolve");

        let template = application
            .semantic_value_store()
            .expect("fixture compilation must provide its semantic value store")
            .dependency_contract_template_data(*dependencies.value());

        assert_eq!(
            template
                .borrows()
                .iter()
                .any(|relation| relation.is_exact()),
            exact,
            "{source}\n{template:#?}"
        );

        let producer = application
            .storage_flow(source_function_body_key(&application, "select_value"))
            .expect("fixture callable must complete storage-flow analysis");

        assert_eq!(
            producer
                .value()
                .dependencies()
                .borrows()
                .iter()
                .any(|relation| relation.is_exact()),
            exact,
            "{source}\nnormal-exit references: {:?}",
            producer.value().dependencies().borrows()
        );

        let key = source_function_body_key(&application, "caller");

        let selections = application
            .semantic_selections(key.clone())
            .expect("fixture callable must have semantic selections");

        let call = selections
            .value()
            .entries()
            .iter()
            .find(|entry| {
                matches!(
                    entry.selection(),
                    bray_bound_tree::SemanticSelection::Call(_)
                )
            })
            .expect("fixture lookup must find its expected value")
            .expression();

        let flow = application
            .storage_flow(key.clone())
            .expect("fixture callable must complete storage-flow analysis");

        let storage = application
            .storage_plan(key)
            .expect("fixture callable must have a storage plan");

        assert!(
            !flow.diagnostics().has_errors(),
            "{source}\n{:?}",
            flow.diagnostics()
        );

        assert!(
            !storage.diagnostics().has_errors(),
            "{source}\n{storage:#?}"
        );

        let storage = storage.value();

        let returned = storage
            .borrow_capability_entries()
            .filter(|(_, capability)| capability.expression() == Some(call))
            .collect::<Vec<_>>();

        assert!(
            returned.is_empty(),
            "storage planning leaves call results symbolic"
        );

        let observed = flow
            .value()
            .operation_invalidations()
            .filter_map(|(_, invalidation)| {
                let bray_bound_tree::StorageInvalidation::Observed { accesses, .. } = invalidation
                else {
                    return None;
                };

                Some(accesses.values().flatten().filter(|path| {
                    matches!(
                        storage.identity(path.root),
                        Some(bray_bound_tree::StorageIdentity::Parameter(_))
                    ) && path.projections.len() == 2
                }))
            })
            .flatten()
            .collect::<Vec<_>>();

        let observed_fields = observed.iter().map(|path| path.projections[0].clone())
            .collect::<std::collections::BTreeSet<_>>();

        assert_eq!(observed_fields.len(), if exact { 1 } else { 2 },
            "{source}\n{:?}", flow.value().operation_invalidations().collect::<Vec<_>>());

        if exact {
            let bray_symbols::DependencyProjection::ProductField(expected) =
                template.borrows()[0].target_projections()[0]
            else {
                panic!("the exact result refers to the selected field");
            };

            assert!(observed.iter().all(|path| path.projections[0]
                == bray_bound_tree::StorageProjection::ProductField(expected)));
        }
    }
}

#[test]
fn returned_field_addresses_differ_from_stored_reference_values() {
    for (name, projected, body) in [
        ("stored", false, "return holder.reference;"),
        ("address", true, "return &holder.reference;"),
        ("forwarded", true, "return address(holder);"),
    ] {
        let result = if projected { "&&bool" } else { "&bool" };

        let helper = if name == "forwarded" {
            "func address(pos holder: &Holder) -> &&bool { return &holder.reference; }"
        } else {
            ""
        };

        let application = compilation(&format!(
            r#"
            module app;
            struct Holder {{ reference: &bool; }}
            {helper}
            func {name}(pos holder: &Holder) -> {result} {{ {body} }}
        "#
        ));

        let dependencies = crate::compilation::result_dependencies::source_function_dependencies(
            &application,
            name,
        );

        let borrows = dependencies
            .borrows();

        let references = borrows
            .iter()
            .filter(|relation| {
                relation.exit().subject_root() == bray_symbols::DependencySubjectRoot::Result
            })
            .collect::<Vec<_>>();

        assert_eq!(references.len(), 1, "{name}: {dependencies:?}");

        assert_eq!(
            references[0]
                .entry()
                .expect("input origin")
                .projections()
                .len(),
            usize::from(!projected),
            "{name}: {references:?}"
        );

        assert_eq!(
            references[0].target_projections().len(),
            usize::from(projected),
            "{name}: {references:?}"
        );
    }
}

#[test]
fn protected_payload_addresses_preserve_their_storage_origin() {
    let application = compilation(
        r#"
        module app;

        using core.memory;

        struct Cell<T> {
            storage: Uninit<T>;
            func pointer() -> DataPointer<T> executes(pure, total) {
                return core.memory.uninit_pointer<T>(&self.storage);
            }
            func forwarded() -> DataPointer<T> executes(pure, total) {
                return self.pointer();
            }
        }

        struct Holder<T> {
            cell: &Cell<T>;
            func storage() -> &Uninit<T> executes(pure, total) {
                return &self.cell.storage;
            }
            func pointer() -> DataPointer<T> executes(pure, total) {
                return direct<T>(self.storage());
            }
        }

        func holder_method<T>(pos holder: &Holder<T>) -> DataPointer<T> {
            return holder.pointer();
        }

        func direct<T>(pos storage: &Uninit<T>) -> DataPointer<T> {
            return core.memory.uninit_pointer<T>(storage);
        }

        func method<T>(pos cell: &Cell<T>) -> DataPointer<T> {
            return cell.forwarded();
        }

        func forwarded<T>(pos storage: &Uninit<T>) -> DataPointer<T> {
            return direct<T>(storage);
        }

        func field<T>(pos holder: &Holder<T>) -> DataPointer<T> {
            return forwarded<T>(&holder.cell.storage);
        }
    "#,
    );

    for (name, entry_length, target_length) in [
        ("direct", 0, 1),
        ("forwarded", 0, 1),
        ("field", 1, 2),
        ("method", 0, 2),
        ("holder_method", 1, 2),
    ] {
        let dependencies = crate::compilation::result_dependencies::source_function_dependencies(
            &application,
            name,
        );

        let borrows = dependencies
            .borrows();

        let relations = borrows
            .iter()
            .filter(|relation| {
                relation.exit().subject_root() == bray_symbols::DependencySubjectRoot::Result
            })
            .collect::<Vec<_>>();

        assert_eq!(relations.len(), 1, "{name}: {dependencies:#?}");

        let relation = relations[0];

        assert_eq!(
            relation.kind(),
            bray_symbols::DependencyReferenceKind::Address
        );

        assert_eq!(
            relation.entry().expect("input origin").projections().len(),
            entry_length,
            "{name}: {relation:#?}"
        );

        assert_eq!(
            relation.target_projections().len(),
            target_length,
            "{name}: {relation:#?}"
        );

        assert_eq!(
            relation.target_projections().last(),
            Some(&bray_symbols::DependencyProjection::UninitPayload)
        );
    }
}

#[test]
fn protected_payload_values_preserve_reference_origins_and_reject_local_escape() {
    let application = compilation(
        r#"
        trusted module app;

        using core.memory;
        trusted func identity(pos value: &bool) -> &bool uses(unchecked_init) {
            let storage = core.memory.uninit_from<(&bool)>(value);
            return trusted core.memory.assume_initialized<(&bool)>(storage);
        }
        trusted func bad() -> &bool uses(unchecked_init) {
            let value = true;
            let storage = core.memory.uninit_from<(&bool)>(&value);
            return trusted core.memory.assume_initialized<(&bool)>(storage);
        }
    "#,
    );

    let checked = application
        .storage_flow(source_function_body_key(&application, "identity"))
        .expect("fixture callable must complete storage-flow analysis");

    assert!(checked.diagnostics().is_empty(), "{checked:#?}");

    let dependencies = crate::compilation::result_dependencies::source_function_dependencies(
        &application,
        "identity",
    );

    assert!(
        dependencies.borrows().iter().any(|relation| {
            relation.entry().expect("input origin").subject_root()
                == bray_symbols::DependencySubjectRoot::Parameter(bray_symbols::SymbolOrdinal::new(
                    0,
                ))
                && relation.exit().subject_root() == bray_symbols::DependencySubjectRoot::Result
                && relation.kind() == bray_symbols::DependencyReferenceKind::Borrow
        }),
        "{dependencies:#?}"
    );

    let flow = application
        .storage_flow(source_function_body_key(&application, "bad"))
        .expect("fixture callable must complete storage-flow analysis");

    assert_goal_state_diagnostic_kind(
        flow.diagnostics(),
        DiagnosticKind::CheckingEscapingStorageDependency,
    );
}

#[test]
fn call_summary_reference_fields_follow_replacement_and_require_path_agreement() {
    for (body, exact) in [
        ("self.value = next;", true),
        ("if change { self.value = next; }", false),
    ] {
        let application = compilation(&format!(
            r#"
            module app;
            struct Slot {{
                mut value: &bool;
                func get() -> &bool executes(pure, total) {{
                    return self.value;
                }}
                mut func replace(pos next: &bool, pos change: bool) executes(total) {{
                    {body}
                }}
            }}
            func caller(pos slot: &mut Slot, pos next: &bool, pos change: bool) -> &bool {{
                slot.replace(next, change);
                return slot.get();
            }}
        "#
        ));

        let flow = application
            .storage_flow(source_function_body_key(&application, "caller"))
            .expect("fixture callable must complete storage-flow analysis");

        assert!(flow.diagnostics().is_empty(), "{body}: {flow:#?}");

        let dependencies = crate::compilation::result_dependencies::source_function_dependencies(
            &application,
            "caller",
        );

        let borrows = dependencies
            .borrows();

        let origins = borrows
            .iter()
            .filter(|relation| relation.is_exact())
            .filter(|relation| {
                relation.exit().subject_root() == bray_symbols::DependencySubjectRoot::Result
            })
            .collect::<Vec<_>>();

        assert_eq!(
            origins.len(),
            usize::from(exact),
            "{body}: {dependencies:#?}"
        );

        if let Some(origin) = origins.first() {
            assert_eq!(
                origin.entry().expect("input origin").subject_root(),
                bray_symbols::DependencySubjectRoot::Parameter(bray_symbols::SymbolOrdinal::new(1))
            );
        }
    }
}

#[test]
fn nested_borrow_results_keep_the_selected_reference_layer() {
    let application = compilation(
        r#"
        module app;
        struct Cell { flag: bool; }
        func flag(pos outer: &&Cell) -> &bool { return &outer.flag; }
        func forward(pos outer: &&Cell) -> &bool { return flag(outer); }
    "#,
    );

    for name in ["flag", "forward"] {
        let dependencies = crate::compilation::result_dependencies::source_function_dependencies(
            &application,
            name,
        );

        let borrows = dependencies
            .borrows();

        let relations = borrows
            .iter()
            .filter(|relation| {
                relation.exit().subject_root() == bray_symbols::DependencySubjectRoot::Result
            })
            .collect::<Vec<_>>();

        assert_eq!(relations.len(), 1, "{name}: {dependencies:#?}");
        assert_eq!(relations[0].dereferences(), 1, "{name}: {dependencies:#?}");

        assert_eq!(
            relations[0].target_projections().len(),
            1,
            "{name}: {dependencies:#?}"
        );
    }
}

#[test]
fn different_reference_layers_do_not_supply_a_common_exact_origin() {
    let application = compilation(
        r#"
        module app;
        struct Cell { flag: bool; }
        func choose(pos outer: &&Cell, pos other: &Cell, pos first: bool) -> &bool {
            if first { return &outer.flag; }
            return &other.flag;
        }
    "#,
    );

    let dependencies = crate::compilation::result_dependencies::source_function_dependencies(
        &application,
        "choose",
    );

    assert!(
        dependencies
            .borrows()
            .iter()
            .all(|relation| !relation.is_exact()),
        "{dependencies:#?}"
    );

    assert!(!dependencies.requirements().is_empty(), "{dependencies:#?}");
}

#[test]
fn scoped_returned_references_retain_the_exact_receiver_field() {
    let application = compilation(
        r#"
        module app;
        struct Resource { value: bool; }
        impl Resource {
            enter() -> &bool { return &self.value; }
            exit(pos lease: &bool) {}
        }
        func caller(pos resource: &Resource) -> &bool {
            return with lease = resource { yield lease; };
        }
    "#,
    );

    let diagnostics = application.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");

    let result = crate::compilation::result_dependencies::source_function_dependencies(
        &application,
        "caller",
    );

    assert!(
        result
            .borrows()
            .iter()
            .any(|relation| relation.exit().subject_root()
                == bray_symbols::DependencySubjectRoot::Result
                && !relation.target_projections().is_empty()),
        "{result:#?}"
    );
}

#[test]
fn scoped_nullable_yields_keep_the_present_reference_origin() {
    let application = compilation(
        r#"
        module app;
        struct Resource { value: bool; }
        impl Resource {
            enter() -> &bool { return &self.value; }
            exit(pos lease: &bool) {}
        }
        func caller(pos resource: &Resource, pos present: bool) -> (&bool)? {
            if !present { return none; }
            let result: (&bool)? = with lease = resource { yield lease; };
            return result;
        }
    "#,
    );

    let diagnostics = application.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");

    let result = crate::compilation::result_dependencies::source_function_dependencies(
        &application,
        "caller",
    );

    assert!(
        result
            .borrows()
            .iter()
            .any(|relation| relation.exit().subject_root()
                == bray_symbols::DependencySubjectRoot::Result
                && relation.exit().projections()
                    == [bray_symbols::DependencyProjection::NullableValue]
                && !relation.target_projections().is_empty()),
        "{result:#?}"
    );
}

#[test]
fn scoped_entry_demands_nested_references_not_otherwise_read_by_the_caller() {
    for (parameter, body) in [
        (
            "resource: &Resource",
            "return with lease = resource { yield lease; };",
        ),
        (
            "incoming: Resource",
            "let moved = incoming; return with lease = moved { yield lease; };",
        ),
    ] {
        let source = r#"
        module app;
        struct Resource { value: &bool; }
        impl Resource {
            enter() -> &bool { return self.value; }
            exit(pos lease: &bool) {}
        }
        func caller(pos PARAMETER) -> &bool { BODY }
    "#
        .replace("PARAMETER", parameter)
        .replace("BODY", body);

        let application = compilation(&source);

        let diagnostics = application.check_diagnostics();

        assert!(!diagnostics.has_errors(), "{diagnostics:#?}");

        let result = crate::compilation::result_dependencies::source_function_dependencies(
            &application,
            "caller",
        );

        assert!(
            result
                .borrows()
                .iter()
                .any(|relation| relation.exit().subject_root()
                    == bray_symbols::DependencySubjectRoot::Result
                    && !relation
                        .entry()
                        .expect("input origin")
                        .projections()
                        .is_empty()),
            "{result:#?}"
        );
    }
}

#[test]
fn anonymous_and_declared_recursive_results_share_the_checked_component() {
    let application = compilation(
        r#"
        module app;

        func select(pos value: &u32, pos stop: bool) -> &u32
        {
            let recur = lambda(pos value: &u32, pos stop: bool) -> &u32
            {
                if stop { return value; }
                return select(value, true);
            };
            return recur(value, stop);
        }

        func caller(pos value: &u32) -> &u32
        {
            return select(value, false);
        }
    "#,
    );

    let diagnostics = application.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");

    let summary = crate::compilation::result_dependencies::source_function_dependencies(
        &application,
        "caller",
    );

    assert!(!summary.requirements().is_empty(), "{summary:#?}");

    let before = application
        .state
        .result_dependency_discoveries
        .load(std::sync::atomic::Ordering::Relaxed);

    application
        .storage_flow(source_function_body_key(&application, "select"))
        .expect("fixture callable must complete storage-flow analysis");

    assert_eq!(
        application
            .state
            .result_dependency_discoveries
            .load(std::sync::atomic::Ordering::Relaxed),
        before
    );
}

#[test]
fn conditional_null_pointer_returns_export_only_a_bounded_origin() {
    let application = compilation(
        r#"
        module app;
        using core.memory;

        func selected(pos value: &u32, pos present: bool) -> DataPointer<u32>
        {
            if present { return core.memory.address_of<u32>(value); }
            return core.memory.null<u32>();
        }
        "#,
    );

    let diagnostics = application.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");

    let summary = crate::compilation::result_dependencies::source_function_dependencies(
        &application,
        "selected",
    );

    let borrows = summary.borrows();

    assert_eq!(borrows.len(), 2, "{summary:#?}");
    assert!(borrows.iter().any(|relation| relation.is_empty_reference()));
    assert!(borrows.iter().any(|relation| relation.entry().is_some() && !relation.is_exact()));
    assert!(summary.captured_values().iter().any(|row| row.references.iter().any(|relation| relation.is_exact())));
}

#[test]
fn independent_return_alternative_preserves_the_complete_input_bound() {
    let application = compilation(
        r#"
        module app;
        using core.memory;
        extern func opaque() -> DataPointer<u32>;

        func selected(pos value: &u32, pos present: bool) -> DataPointer<u32>
        {
            if present { return core.memory.address_of<u32>(value); }
            return opaque();
        }
        "#,
    );

    let diagnostics = application.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");

    let summary = crate::compilation::result_dependencies::source_function_dependencies(
        &application,
        "selected",
    );

    assert_eq!(summary.borrows().len(), 2, "{summary:#?}");

    assert!(
        summary
            .borrows()
            .iter()
            .any(|relation| relation.entry().is_none()),
        "{summary:#?}"
    );

    assert!(
        summary
            .borrows()
            .iter()
            .any(
                |relation| relation.entry().is_some_and(|entry| entry.subject_root()
                    == bray_symbols::DependencySubjectRoot::Parameter(
                        bray_symbols::SymbolOrdinal::new(0)
                    ))
            ),
        "{summary:#?}"
    );

    assert!(
        summary
            .borrows()
            .iter()
            .all(|relation| !relation.is_exact()),
        "{summary:#?}"
    );
}

#[test]
fn abandoned_propagated_errors_retain_only_the_error_dependencies() {
    let declarations = r#"
        module app;

        union Failure { Bad; }

        struct Borrowed
        {
            units: &[u8];
        }

        func borrow(pos units: &[u8]) -> Result<Borrowed, Failure>
        {
            if units.length() == 0 { return Error(Failure.Bad); }

            return Ok({ units = units });
        }

        func reject(pos units: &[u8], rejected: bool) -> Result<u8, Borrowed>
        {
            if rejected { return Error({ units = units }); }

            return Ok(1);
        }
    "#;

    // A later cleanup can abandon the propagated error. Only the error payload
    // leaves the callable, so the borrowed success payload stays local.
    for body in [
        r#"
            let valid: [u8; 2] = [65, 0];
            let borrowed: Borrowed = try borrow(&valid[..]);
            let text: string = "x";
        "#,
        r#"
            let valid: [u8; 2] = [65, 0];

            {
                let text: string = "x";
                let borrowed: Borrowed = try borrow(&valid[..]);
            }
        "#,
    ] {
        let source = format!(
            r#"
            {declarations}

            func caller() -> Result<unit, Failure>
            {{
                {body}

                return Ok(unit);
            }}
            "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        assert!(diagnostics.is_empty(), "{source}\n{diagnostics:#?}");
    }

    let source = format!(
        r#"
        {declarations}

        func caller(rejected: bool) -> Result<unit, Borrowed>
        {{
            let valid: [u8; 2] = [65, 0];
            let first: u8 = try reject(&valid[..], rejected = rejected);
            let text: string = "x";

            return Ok(unit);
        }}
        "#
    );

    let escaping = compilation(&source);

    let flow = escaping
        .storage_flow(source_function_body_key(&escaping, "caller"))
        .expect("an escaping propagated error publishes its diagnostic");

    let diagnostics = flow.diagnostics().iter().collect::<Vec<_>>();

    let [diagnostic] = diagnostics.as_slice() else {
        panic!("one propagated error escape: {:#?}", flow.diagnostics());
    };

    assert_eq!(
        diagnostic.kind(),
        DiagnosticKind::CheckingEscapingStorageDependency
    );

    let span = diagnostic.primary_span().expect("an escape names its exit");
    let range = span.range().start().bytes() as usize..span.range().end().bytes() as usize;

    assert_eq!(&source[range], "try reject(&valid[..], rejected = rejected)", "{diagnostic:#?}");
}

#[test]
fn optional_reference_origins_compose_with_fallible_wrappers_and_moves() {
    let application = compilation(
        r#"
        module app;

        using core.memory;

        struct Holder { pointer: DataPointer<u8>; }
        extern func external() -> DataPointer<u8>;
        func independent() -> Holder
        {
            return { pointer = external() };
        }
        func optional(pos present: bool) -> Holder?
        {
            if !present
            {
                let absent: Holder? = none;
                return absent;
            }
            let mut result: Holder? = none;
            result = independent();
            return result;
        }
        func wrapped(pos present: bool, pos failed: bool) -> Result<Holder?, unit>
        {
            if failed { return Error(unit); }
            if !present
            {
                let absent: Holder? = none;
                return Ok(absent);
            }
            let entry: Holder = independent();
            let mut result: Holder? = none;
            result = entry;
            return Ok(result);
        }
        func input(pos value: &u8, pos present: bool, pos failed: bool) -> Result<Holder?, unit>
        {
            if failed { return Error(unit); }
            let mut result: Holder? = none;
            if present { result = Holder { pointer = core.memory.address_of<u8>(value) }; }
            return Ok(result);
        }
        func moved(pos present: bool, pos failed: bool) -> Result<Holder?, unit>
        {
            let result = wrapped(present, failed);
            return result;
        }
        "#,
    );

    let diagnostics = application.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");

    for name in ["optional", "wrapped", "moved"] {
        let summary = crate::compilation::result_dependencies::source_function_dependencies(
            &application,
            name,
        );

        assert_eq!(summary.borrows().len(), 1, "{name}: {summary:#?}");

        assert!(
            summary.borrows()[0].entry().is_none(),
            "{name}: {summary:#?}"
        );

        assert!(!summary.borrows()[0].is_exact(), "{name}: {summary:#?}");
    }

    let input = crate::compilation::result_dependencies::source_function_dependencies(
        &application,
        "input",
    );

    assert_eq!(input.borrows().len(), 1, "{input:#?}");

    assert_eq!(
        input.borrows()[0]
            .entry()
            .expect("present alternative retains the input")
            .subject_root(),
        bray_symbols::DependencySubjectRoot::Parameter(bray_symbols::SymbolOrdinal::new(0)),
        "{input:#?}"
    );
}

fn returned_contract(compilation: &crate::Compilation, name: &str) -> bray_symbols::DependencyContractTemplateData {
    let callable = crate::test_support::source_function(compilation, name);

    let context = compilation
        .binding_context(&compilation.state.cancellation)
        .expect("fixture compilation must provide a binding context");

    let result = bray_binder::SymbolQueryProvider::resolve_symbol_query(
        &context,
        bray_symbols::SymbolQueryRequest::<bray_symbols::CallableResultDependenciesQuery>::new(callable.into()),
    )
    .expect("fixture callable must have a dependency contract");

    assert!(!result.diagnostics().has_errors(), "{:?}", result.diagnostics());

    compilation
        .semantic_value_store()
        .expect("fixture compilation must provide its semantic value store")
        .dependency_contract_template_data(*result.value())
        .clone()
}

/// No implementation selects the built-in operators of `u32`. The concrete caller must still
/// resolve them instead of passing the equations of the generic callee on to its own callers.
#[test]
fn concrete_callers_resolve_built_in_operations_of_generic_callees() {
    let compilation = compilation(
        r#"
            module app;

            func raise<T>(pos value: T, pos step: T, pos limit: T) -> T
                with(
                    T: Add<T>,
                    T(Add<T>).Output == T,
                    T: Comparable<T>,
                    T: Copyable,
                )
            {
                let mut current: T = value;

                while current < limit
                {
                    current = current + step;
                }

                return current;
            }

            func caller(pos value: u32) -> u32
            {
                return raise<u32>(value, 2, 10);
            }
        "#,
    );

    let pending = |name| {
        let contract = returned_contract(&compilation, name);

        [bray_symbols::DependencyCallOutput::Value, bray_symbols::DependencyCallOutput::AbnormalReport].into_iter()
            .flat_map(|output| contract.output_requirements(output).to_vec())
            .any(|requirement| matches!(
                requirement,
                bray_symbols::DependencyRequirement::ResultCall { requirement: Some(_), .. }
                    | bray_symbols::DependencyRequirement::FixedPoint { .. }
            ))
    };

    assert!(pending("raise"));
    assert!(!pending("caller"));
}

/// A built-in conversion passes its operand through, so the converted value keeps its borrow.
#[test]
fn built_in_conversions_in_generic_callees_keep_operand_borrows() {
    let application = compilation(
        r#"
            module app;

            struct Cell
            {
                mut value: u32;
            }

            func convert<Source, Target>(pos value: Source) -> Target
                with(Source: ConvertTo<Target>)
            {
                return value as Target;
            }

            func read(pos cell: &Cell) -> u32
            {
                return cell.value;
            }

            func caller() -> u32
            {
                let mut cell: Cell = { value = 1 };
                let held = convert<(&Cell, u8), (&Cell, u16)>((&cell, 2));

                cell.value = 2;

                return read(held.0);
            }
        "#,
    );

    let diagnostics = application.check_diagnostics();
    let kinds = diagnostics.iter().map(|diagnostic| diagnostic.kind()).collect::<Vec<_>>();

    assert_eq!(kinds, [DiagnosticKind::CheckingConflictingBorrow], "{diagnostics:#?}");
}

/// A caller that knows the element type knows which branch of a layout check runs. A contract can
/// be used on another target, so it keeps both branches when the layout depends on the target.
#[test]
fn known_layouts_leave_only_possible_outcomes_in_a_callers_contract() {
    let compilation = crate::compilation::trusted_contracts::production_host_compilation(
        r#"
            module app;

            using std.memory;

            func pick<T>(pos first: u32, pos second: u32) -> u32
                executes(pure, total)
            {
                if std.memory.size_of<T>() == 1 && std.memory.align_of<T>() == 1
                {
                    return first;
                }

                return second;
            }

            func bytes(pos first: u32, pos second: u32) -> u32
            {
                return pick<u8>(first, second);
            }

            func wide(pos first: u32, pos second: u32) -> u32
            {
                return pick<u32>(first, second);
            }

            func target_sized(pos first: u32, pos second: u32) -> u32
            {
                return pick<usize>(first, second);
            }

            const POINTER: usize = std.memory.size_of<usize>();

            func constant_sized(pos first: u32, pos second: u32) -> u32
            {
                if POINTER == 1
                {
                    return first;
                }

                return second;
            }

            func small(pos value: u32)
                requires(value < 10)
                executes(pure, total)
            {
            }

            func selected()
                executes(pure, total)
            {
                small(pick<u8>(1, 40));
                small(pick<u32>(40, 1));

                if std.memory.size_of<usize>() == 1 && std.memory.align_of<usize>() == 1
                {
                    small(pick<usize>(1, 40));
                }
            }

            func rejected()
                executes(pure, total)
            {
                small(pick<u8>(40, 1));
            }

            func unknown()
                executes(pure, total)
            {
                small(pick<usize>(40, 1));
            }
        "#,
    );

    let outcomes = |name| returned_contract(&compilation, name).captured_values().len();

    let accepted = |name| !compilation
        .execution_root_diagnostics(&source_function_body_key(&compilation, name), &crate::CancellationToken::new())
        .expect("fixture callable must complete its execution checks")
        .has_errors();

    assert_eq!(["pick", "bytes", "wide", "target_sized", "constant_sized"].map(outcomes), [2, 1, 1, 2, 2]);
    assert_eq!(["selected", "rejected", "unknown"].map(accepted), [true, false, false]);
}
