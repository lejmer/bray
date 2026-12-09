use crate::support::fixtures::custom_index_storage_compilation;
use crate::test_support::{compilation, source_callable_body_key};
use bray_bound_tree::{BoundDependencySubject, StorageAccessPurpose};
use bray_diagnostics::{
    DiagnosticArgName, DiagnosticArgValue, DiagnosticKind, DiagnosticRelatedLocationKind, DiagnosticStorageProjection,
    DiagnosticStorageRoot,
};
use bray_testing::assert_goal_state_diagnostic_kind;

#[test]
fn storage_errors_in_both_branches_publish_in_graph_order() {
    let source = r#"
        module app;

        struct Token { value: i32; }

        func caller(pos choose: bool)
        {
            if choose
            {
                let left: Token = Token { value = 1 };
                let moved: Token = left;
                assert(left matches { value = 1 });
            }
            else
            {
                let right: Token = Token { value = 2 };
                let moved: Token = right;
                assert(right matches { value = 2 });
            }
        }
    "#;

    let compilation = compilation(source);
    let key = crate::test_support::source_function_body_key(&compilation, "caller");
    let checked = compilation.storage_flow(key).expect("fixture caller checks storage");

    let rejected = checked
        .diagnostics()
        .errors()
        .enumerate()
        .map(|(index, diagnostic)| {
            assert_eq!(diagnostic.kind(), DiagnosticKind::CheckingUseOfMovedStorage);
            assert_eq!(diagnostic.id(), bray_diagnostics::DiagnosticId::from_index(index));

            let [origin] = diagnostic.related_locations() else {
                panic!("moved use has one origin: {diagnostic:?}");
            };

            assert_eq!(origin.kind(), DiagnosticRelatedLocationKind::MoveOrigin);

            (
                diagnostic
                    .primary_span()
                    .expect("rejected move has a source span")
                    .start()
                    .bytes() as usize,
                origin.span().start().bytes() as usize,
            )
        })
        .collect::<Vec<_>>();

    let expected = ["left", "right"].map(|name| {
        let assertion = format!("assert({name} matches");

        let moved = format!("let moved: Token = {name};");

        (
            source.find(&assertion).expect("fixture observes the moved owner") + "assert(".len(),
            source.find(&moved).expect("fixture moves the owner") + "let moved: Token = ".len(),
        )
    });

    assert_eq!(rejected, expected);
}

#[test]
fn repeated_scoped_exit_operations_capture_the_actual_borrow_separately() {
    let source = r#"
        module app;

        struct Flag { ready: bool; }

        struct Lease
        {
            mut current: &Flag;
            mut expected: bool;
        }

        struct Resource
        {
            initial: &Flag;

            enter() -> Lease executes(total)
            {
                return Lease { current = self.initial, expected = true };
            }

            exit(pos lease: Lease)
                requires(assert(lease.current.ready == lease.expected))
                executes(total)
            {
            }
        }

        func caller(pos first: &Flag, pos second: &Flag, pos stop: bool)
            requires(first.ready, !second.ready)
            executes(total)
        {
            let resource = Resource { initial = first };

            _ = with mut lease = resource
            {
                if stop
                {
                    lease.current = second;
                    lease.expected = $EXPECTED;
                    return;
                }
                yield unit;
            };
        }
    "#;

    for expected in [false, true] {
        let source = source.replace(
            "$EXPECTED",
            if expected {
                "true"
            } else {
                "false"
            },
        );

        let compilation = compilation(&source);
        let key = crate::test_support::source_function_body_key(&compilation, "caller");
        let checked = compilation.storage_flow(key.clone()).expect("fixture caller checks storage");

        assert!(!checked.diagnostics().has_errors(), "{:?}", checked.diagnostics());

        let origins = checked
            .value()
            .input_admissions()
            .flat_map(|(_, _, captures)| captures)
            .flat_map(|capture| {
                capture.value.component_projections().filter_map(move |projection| {
                    capture
                        .value
                        .project(projection)
                        .known_address()
                        .map(|address| address.origin.clone())
                })
            })
            .collect::<std::collections::BTreeSet<_>>();

        let plan = compilation.storage_plan(key.clone()).expect("fixture caller plans its inputs");
        let values = compilation.semantic_value_store().expect("fixture types are checked");

        let endpoints = plan
            .value()
            .identity_entries()
            .filter_map(|(id, identity)| {
                if !matches!(identity, bray_bound_tree::StorageIdentity::Parameter(_)) {
                    return None;
                }

                let ty = plan.value().identity_type(id).expect("parameter has its checked type");

                matches!(values.type_data(ty), bray_symbols::TypeData::Borrow { .. }).then(|| {
                    bray_bound_tree::StorageOrigin::entry(
                        bray_bound_tree::StoragePath::root(id),
                        bray_symbols::DependencyReferenceKind::Borrow,
                    )
                })
            })
            .collect::<std::collections::BTreeSet<_>>();

        assert_eq!(endpoints.len(), 2);
        assert_eq!(origins, endpoints);

        let execution = compilation.execution_properties(key).expect("fixture caller checks totality");

        assert_eq!(
            execution.value().properties.contains(&bray_symbols::ExecutionProperty::Total),
            !expected
        );

        let errors = execution.diagnostics().errors().collect::<Vec<_>>();

        if expected {
            let [error] = errors.as_slice() else {
                panic!("the mismatched exit rejects the caller's totality: {errors:?}");
            };

            assert_eq!(error.kind(), DiagnosticKind::CheckingExecutionGuaranteeNotProven);

            assert_eq!(
                error
                    .primary_span()
                    .expect("totality rejection has a source span")
                    .start()
                    .bytes() as usize,
                source.rfind("executes(total)").expect("caller declares totality") + "executes(".len(),
            );
        } else {
            assert!(errors.is_empty(), "{errors:?}");
        }
    }
}

#[test]
fn a_panicking_call_keeps_its_checked_inputs_without_a_normal_completion() {
    let compilation = compilation(
        r#"
        module app;

        func stop(pos value: &i32)
        {
            _ = value;
            panic("stop");
        }

        func caller(pos input: &i32)
        {
            stop(input);
        }
        "#,
    );

    let key = crate::test_support::source_function_body_key(&compilation, "caller");
    let bound = compilation.bound_unit(key.clone()).expect("fixture caller binds");

    let invocation = bound
        .value()
        .tree()
        .expressions()
        .find_map(|(expression, bound)| {
            matches!(bound, bray_bound_tree::BoundExpression::Call(_)).then_some(expression.into())
        })
        .expect("fixture caller invokes stop");

    let checked = compilation.storage_flow(key).expect("fixture caller checks storage");

    assert!(!checked.diagnostics().has_errors(), "{:?}", checked.diagnostics());

    let flow = checked.value();

    assert!(!flow.invocation_completes(invocation));

    assert!(
        flow.input_admissions().any(|(_, producer, captures)| {
            producer.is_none()
                && matches!(captures, [capture]
            if capture.input == bray_symbols::SymbolOrdinal::new(0)
                && capture.value.known_address().is_some())
        }),
        "the reached call retains its evaluated input"
    );
}

#[test]
fn retained_scoped_exit_errors_keep_borrowed_origins_alive() {
    for (parameter, escapes) in [("Resource", true), ("&Resource", false)] {
        let source = r#"
        module app;
        struct Value
        {
            value: bool;
            func read() -> bool { return self.value; }
        }
        struct Failure
        {
            value: &Value;
            destruct() { assert(self.value.read()); }
        }
        struct Resource
        {
            value: Value;
            enter() -> &Value { return &self.value; }
            exit(pos lease: &Value) -> Result<unit, Failure>
            {
                return Error(Failure { value = lease });
            }
        }
        async func caller(pos resource: ResourceInput) -> Result<unit, Failure>
        {
            _ = with lease = resource
            {
                return Ok(unit);
            };
            return Ok(unit);
        }
        "#
        .replace("ResourceInput", parameter);

        let compilation = compilation(&source);
        let diagnostics = compilation.check_diagnostics();

        assert_eq!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.kind() == DiagnosticKind::CheckingEscapingStorageDependency),
            escapes,
            "{parameter}: {diagnostics:#?}"
        );

        if !escapes {
            assert!(!diagnostics.has_errors(), "{diagnostics:#?}");
        }
    }
}

#[test]
fn operator_reports_preserve_the_same_operand_borrows_as_method_calls() {
    let callers = [
        (
            r#"
            func caller(pos first: Value, pos second: Value) -> Value
            {
                return Invocation;
            }
            "#,
            Some(DiagnosticKind::CheckingEscapingStorageDependency),
        ),
        (
            r#"
            func caller()
            {
                let mut first = Value { value = true };
                let second = Value { value = false };
                {
                    _ = catch
                    {
                        _ = Invocation;
                        first.value = false;
                        panic("");
                        yield unit;
                    };
                }
            }
            "#,
            Some(DiagnosticKind::CheckingConflictingBorrow),
        ),
        (
            r#"
            func caller()
            {
                let mut first = Value { value = true };
                let second = Value { value = false };
                {
                    _ = catch
                    {
                        _ = Invocation;
                        panic("");
                        yield unit;
                    };
                }
                first.value = false;
            }
            "#,
            None,
        ),
    ];

    for invocation in ["first.add(&second)", "first + second"] {
        for (caller, expected) in callers {
            let source = r#"
        module app;
        struct Value
        {
            mut value: bool;
        }
        struct Incident
        {
            value: &bool;
        }
        struct Resource
        {
            value: &bool;
            enter() -> &bool
            {
                return self.value;
            }
            exit(pos lease: &bool) -> Result<unit, Incident>
            {
                return Error(Incident { value = lease });
            }
        }
        impl ValueAdd = Value(Add<Value>)
        {
            type Output = Value;
            func add(pos rhs: &Value) -> Value
            {
                let resource = Resource { value = &self.value };
                _ = with lease = resource
                {
                    return Value { value = rhs.value };
                };
                return Value { value = rhs.value };
            }
        }
        Caller
        "#
            .replace("Caller", caller)
            .replace("Invocation", invocation);

            let application = compilation(&source);
            let diagnostics = application.check_diagnostics();

            assert_eq!(diagnostics.has_errors(), expected.is_some(), "{invocation}: {diagnostics:#?}");

            if let Some(expected) = expected {
                // A future conflicting write can also make the retained output
                // inadmissible at invocation, before storage flow reaches that write.
                if expected == DiagnosticKind::CheckingConflictingBorrow
                    && diagnostics
                        .iter()
                        .any(|diagnostic| diagnostic.kind() == DiagnosticKind::CheckingEscapingStorageDependency)
                {
                    assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingEscapingStorageDependency);
                } else {
                    assert_goal_state_diagnostic_kind(diagnostics, expected);
                }
            }
        }
    }
}

#[test]
fn repeated_scoped_exit_paths_preserve_later_parameter_uses() {
    let compilation = compilation(
        r#"
        module app;
        struct Failure
        {
            pending: Future<unit>;
        }
        struct Capability
        {
            outcome: Result<unit, Failure>;
        }
        async func pending() {}
        async func prepare(pos first: bool, pos second: bool) -> Result<Capability, Failure>
        {
            if first
            {
                return Error(Failure { pending = pending() });
            }

            let outcome: Result<unit, Failure> = if second
            {
                yield Error(Failure { pending = pending() });
            }
            else
            {
                yield Ok(unit);
            };

            return Ok(Capability { outcome = outcome });
        }
        struct Scope
        {
            entry: Result<Capability, Failure>;
            consume enter() -> Result<Capability, Failure>
            {
                return self.entry;
            }
            exit(pos capability: Capability) -> Result<unit, Failure>
            {
                return capability.outcome;
            }
        }
        async func caller(pos first: bool, pos second: bool)
        {
            let scope = Scope { entry = await prepare(first, second) };
            let outcome: Result<i32, Failure> = with capability = scope
            {
                yield 42;
            };

            match consume outcome
            {
                case Ok(value)
                {
                    assert(!first && !second && value == 42);
                }
                case Error(_)
                {
                    assert(first || second);
                }
            }
        }
        "#,
    );

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:?}",
        compilation.check_diagnostics()
    );
}

#[test]
fn declared_scoped_results_type_body_yields_from_the_success_payload() {
    let compilation = compilation(
        r#"
        module app;
        struct Resource {}
        impl Resource
        {
            enter() -> bool { return true; }
            exit(pos lease: bool) -> Result<unit, u32> { return Error(83); }
        }
        func direct(pos resource: Resource) -> Result<u32, u32>
        {
            let result: Result<u32, u32> = with lease = resource
            {
                yield 1;
            };

            return result;
        }
        func nested(pos resource: Resource, pos first: bool) -> Result<u32, u32>
        {
            let result: Result<u32, u32> = with lease = resource
            {
                yield if first { yield 1; } else { yield 2; };
            };

            return result;
        }
        "#,
    );

    let diagnostics = compilation.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:?}");
}

#[test]
fn suspending_scoped_results_publish_descriptor_retirements() {
    let compilation = compilation(
        r#"
        module app;
        struct Failure
        {
            marker: usize;
            pending: Future<unit>;
        }
        struct Capability
        {
            outcome: Result<unit, Failure>;
        }
        async func pending() {}
        struct AsyncScope
        {
            entry: Result<Capability, Failure>;
            async consume enter() -> Result<Capability, Failure>
            {
                await pending();
                return self.entry;
            }
            async exit(pos capability: Capability) -> Result<unit, Failure>
            {
                await pending();
                return capability.outcome;
            }
        }
        async func run(pos entry: Result<Capability, Failure>, pos scoped: bool)
        {
            let result: Result<i32, Failure> = if scoped
            {
                let scope = AsyncScope { entry = entry };

                yield with capability = scope
                {
                    yield 42;
                };
            }
            else
            {
                yield Ok(0);
            };

            match consume result
            {
                case Ok(value) { assert(value == 42 || value == 0); }
                case Error(_) {}
            }
        }
        "#,
    );

    let diagnostics = compilation.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:?}");
}

#[test]
fn storage_flow_rejects_mutation_without_parameter_authority() {
    let compilation = compilation(concat!(
        "module app;\n",
        "func main(value: i32)\n",
        "{\n",
        "    value = 2;\n",
        "}\n",
    ));

    let key = source_callable_body_key(&compilation);

    let analysis = match compilation.storage_flow(key) {
        Ok(analysis) => analysis,
        Err(error) => panic!("storage-flow checking must publish: {error:?}"),
    };

    assert!(
        analysis.value().operations().iter().any(|operation| {
            operation.status() == bray_bound_tree::StorageOperationStatus::MissingMutationAuthority
        })
    );

    assert!(
        analysis
            .diagnostics()
            .by_kind(DiagnosticKind::CheckingMissingMutationAuthority)
            .next()
            .is_some()
    );

    assert_goal_state_diagnostic_kind(analysis.diagnostics(), DiagnosticKind::CheckingMissingMutationAuthority);
}

#[test]
fn storage_flow_rejects_mutable_borrow_without_parameter_authority() {
    let compilation = compilation(concat!(
        "module app;\n",
        "func main(value: i32)\n",
        "{\n",
        "    let borrowed: & mut i32 = & mut value;\n",
        "    borrowed;\n",
        "}\n",
    ));

    let key = source_callable_body_key(&compilation);

    let analysis = match compilation.storage_flow(key) {
        Ok(analysis) => analysis,
        Err(error) => panic!("storage-flow checking must publish: {error:?}"),
    };

    assert!(
        analysis.value().operations().iter().any(|operation| {
            operation.status() == bray_bound_tree::StorageOperationStatus::MissingMutationAuthority
        })
    );

    assert!(
        analysis
            .diagnostics()
            .by_kind(DiagnosticKind::CheckingMissingMutationAuthority)
            .next()
            .is_some()
    );
}

#[test]
fn storage_flow_accepts_mutation_through_mutable_borrow_parameter() {
    let compilation = compilation(concat!(
        "module app;\n",
        "func main(value: & mut i32)\n",
        "{\n",
        "    value = 2;\n",
        "}\n",
    ));

    let key = source_callable_body_key(&compilation);

    let analysis = match compilation.storage_flow(key) {
        Ok(analysis) => analysis,
        Err(error) => panic!("storage-flow checking must publish: {error:?}"),
    };

    assert!(!analysis.diagnostics().has_errors(), "{analysis:?}");

    assert!(
        analysis.value().operations().iter().any(|operation| {
            operation.purpose() == StorageAccessPurpose::Assignment
                && operation.status() == bray_bound_tree::StorageOperationStatus::Valid
        }),
        "{analysis:?}"
    );
}

#[test]
fn storage_flow_rejects_mutation_through_shared_borrow_parameter() {
    let compilation = compilation(concat!(
        "module app;\n",
        "func main(value: &i32)\n",
        "{\n",
        "    value = 2;\n",
        "}\n",
    ));

    let key = source_callable_body_key(&compilation);

    let analysis = match compilation.storage_flow(key) {
        Ok(analysis) => analysis,
        Err(error) => panic!("storage-flow checking must publish: {error:?}"),
    };

    assert!(
        analysis.value().operations().iter().any(|operation| {
            operation.status() == bray_bound_tree::StorageOperationStatus::MissingMutationAuthority
        })
    );
}

#[test]
fn storage_flow_rejects_use_after_move() {
    let compilation = compilation(concat!(
        "module app;\n",
        "struct Resource\n",
        "{\n",
        "    value: i32;\n",
        "}\n",
        "func main(resource: Resource)\n",
        "{\n",
        "    let moved: Resource = resource;\n",
        "    resource;\n",
        "    moved;\n",
        "}\n",
    ));

    let key = source_callable_body_key(&compilation);

    let analysis = match compilation.storage_flow(key) {
        Ok(analysis) => analysis,
        Err(error) => panic!("storage-flow checking must publish: {error:?}"),
    };

    assert!(
        analysis
            .value()
            .operations()
            .iter()
            .any(|operation| operation.status() == bray_bound_tree::StorageOperationStatus::Moved),
        "{analysis:?}"
    );

    let diagnostic = analysis
        .diagnostics()
        .by_kind(DiagnosticKind::CheckingUseOfMovedStorage)
        .next()
        .unwrap_or_else(|| panic!("use after move must produce a diagnostic"));

    bray_testing::assert_goal_state_diagnostic(diagnostic);

    assert_goal_state_diagnostic_kind(analysis.diagnostics(), DiagnosticKind::CheckingUseOfMovedStorage);

    assert!(
        diagnostic
            .related_locations()
            .iter()
            .any(|location| location.kind() == DiagnosticRelatedLocationKind::MoveOrigin)
    );
}

#[test]
fn a_value_moved_out_through_a_loan_stays_moved_after_the_loan_ends() {
    let compilation = compilation(
        r#"
            module app;

            struct Cell
            {
                mut value: u32;
            }

            struct Holder
            {
                mut cell: &mut Cell;
            }

            func store(pos cell: &mut Cell)
            {
                cell.value = 3;
            }

            func main()
            {
                let mut value: Cell = { value = 1 };
                let mut holder: Holder = { cell = &mut value };

                let access = &mut holder;
                let taken = access.cell;

                store(taken);
                store(holder.cell);
            }
        "#,
    );

    let diagnostics = compilation.check_diagnostics();

    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.kind() == DiagnosticKind::CheckingUseOfMovedStorage),
        "{diagnostics:#?}"
    );
}

#[test]
fn storage_flow_rejects_moving_a_value_through_a_shared_borrow() {
    let compilation = custom_index_storage_compilation(
        r#"func exercise(pos values: Values)
{
    let moved: Item = values[0];
    moved;
}
"#,
    );

    let flow = compilation
        .storage_flow(source_callable_body_key(&compilation))
        .unwrap_or_else(|error| panic!("borrowed move storage flow must publish: {error:?}"));

    assert_goal_state_diagnostic_kind(flow.diagnostics(), DiagnosticKind::CheckingMissingStorageOwnership);

    let diagnostic = flow
        .diagnostics()
        .by_kind(DiagnosticKind::CheckingMissingStorageOwnership)
        .next()
        .unwrap_or_else(|| panic!("custom-index move must retain its diagnostic"));

    let access = diagnostic
        .args()
        .iter()
        .find_map(|arg| match (arg.name(), arg.value()) {
            (DiagnosticArgName::StorageAccess, DiagnosticArgValue::StorageAccess(access)) => Some(access),
            _ => None,
        })
        .unwrap_or_else(|| panic!("custom-index move must retain its exact access"));

    assert_eq!(access.root(), DiagnosticStorageRoot::BorrowedStorage);
}

#[test]
fn storage_flow_reports_every_branch_move_origin() {
    let compilation = compilation(concat!(
        "module app;\n",
        "struct Resource\n",
        "{\n",
        "    value: i32;\n",
        "}\n",
        "func main(pos condition: bool, pos resource: Resource)\n",
        "{\n",
        "    if condition\n",
        "    {\n",
        "        let first: Resource = resource;\n",
        "        first;\n",
        "    }\n",
        "    else\n",
        "    {\n",
        "        let second: Resource = resource;\n",
        "        second;\n",
        "    }\n",
        "    resource;\n",
        "}\n",
    ));

    let diagnostic = compilation
        .check_diagnostics()
        .by_kind(DiagnosticKind::CheckingUseOfMovedStorage)
        .next()
        .unwrap_or_else(|| panic!("branch moves must produce a use-after-move diagnostic"));

    assert_eq!(diagnostic.related_locations().len(), 2, "{diagnostic:#?}");
    bray_testing::assert_goal_state_diagnostic(diagnostic);
}

#[test]
fn storage_flow_diagnostics_retain_nested_projection_paths() {
    let compilation = compilation(concat!(
        "module app;\n",
        "struct Resource { value: i32; }\n",
        "struct Container { inner: Resource; }\n",
        "func main(pos container: Container)\n",
        "{\n",
        "    let moved: Resource = container.inner;\n",
        "    container.inner;\n",
        "    moved;\n",
        "}\n",
    ));

    let flow = compilation
        .storage_flow(source_callable_body_key(&compilation))
        .unwrap_or_else(|error| panic!("nested storage flow must publish: {error:?}"));

    let diagnostic = flow
        .diagnostics()
        .by_kind(DiagnosticKind::CheckingUseOfMovedStorage)
        .next()
        .unwrap_or_else(|| panic!("nested use after move must be diagnosed"));

    let access = diagnostic
        .args()
        .iter()
        .find_map(|arg| match (arg.name(), arg.value()) {
            (DiagnosticArgName::StorageAccess, DiagnosticArgValue::StorageAccess(access)) => Some(access),
            _ => None,
        })
        .unwrap_or_else(|| panic!("nested use must retain its exact storage access"));

    assert!(access.projections().iter().any(|projection| {
        matches!(projection, DiagnosticStorageProjection::ProductField(name) if name == "inner")
    }));

    assert_goal_state_diagnostic_kind(flow.diagnostics(), DiagnosticKind::CheckingUseOfMovedStorage);
}

#[test]
fn storage_flow_reports_every_conflicting_borrow_origin() {
    let compilation = compilation(concat!(
        "module app;\n",
        "func main()\n",
        "{\n",
        "    let mut value: i32 = 1;\n",
        "    let first: &i32 = &value;\n",
        "    let second: &i32 = &value;\n",
        "    let exclusive: & mut i32 = & mut value;\n",
        "    first;\n",
        "    second;\n",
        "    exclusive;\n",
        "}\n",
    ));

    let diagnostic = compilation
        .check_diagnostics()
        .by_kind(DiagnosticKind::CheckingConflictingBorrow)
        .next()
        .unwrap_or_else(|| panic!("overlapping borrows must produce a diagnostic"));

    assert_eq!(diagnostic.related_locations().len(), 2, "{diagnostic:#?}");
    bray_testing::assert_goal_state_diagnostic(diagnostic);
}

#[test]
fn storage_flow_allows_assignment_to_reinitialize_moved_storage() {
    let compilation = compilation(concat!(
        "module app;\n",
        "struct Resource\n",
        "{\n",
        "    value: i32;\n",
        "}\n",
        "func main()\n",
        "{\n",
        "    let mut resource: Resource = Resource { value = 1 };\n",
        "    let moved: Resource = resource;\n",
        "    resource = Resource { value = 2 };\n",
        "    let current: i32 = resource.value;\n",
        "    let previous: i32 = moved.value;\n",
        "}\n",
    ));

    let key = source_callable_body_key(&compilation);

    let plan = compilation.storage_plan(key.clone()).expect("resource has checked storage");

    let analysis = match compilation.storage_flow(key) {
        Ok(analysis) => analysis,
        Err(error) => panic!("storage-flow checking must publish: {error:?}"),
    };

    assert!(!analysis.diagnostics().has_errors(), "{analysis:?}");

    let operations = analysis.value().operations();

    let assignment = operations
        .iter()
        .find(|operation| {
            operation.purpose() == StorageAccessPurpose::Assignment
                && operation.status() == bray_bound_tree::StorageOperationStatus::Valid
        })
        .expect("assignment reinitializes the moved owner");

    let root = plan
        .value()
        .root_identity(assignment.access())
        .expect("assignment targets local storage");

    for purpose in [StorageAccessPurpose::Move, StorageAccessPurpose::Copy] {
        assert!(
            operations.iter().any(|operation| {
                operation.purpose() == purpose
                    && operation.status() == bray_bound_tree::StorageOperationStatus::Valid
                    && plan.value().root_identity(operation.access()) == Some(root)
            }),
            "{purpose:?}: {analysis:?}"
        );
    }
}

#[test]
fn storage_flow_copies_copyable_value_transfers() {
    let compilation = compilation(concat!(
        "module app;\n",
        "func main(value: i32) -> i32\n",
        "{\n",
        "    let copied: i32 = value;\n",
        "    value;\n",
        "    return copied;\n",
        "}\n",
    ));

    let key = source_callable_body_key(&compilation);

    let analysis = match compilation.storage_flow(key) {
        Ok(analysis) => analysis,
        Err(error) => panic!("storage-flow checking must publish: {error:?}"),
    };

    assert!(
        analysis
            .value()
            .operations()
            .iter()
            .any(|operation| operation.purpose() == StorageAccessPurpose::Copy),
        "{analysis:?}"
    );

    assert!(
        analysis
            .value()
            .operations()
            .iter()
            .all(|operation| operation.status() != bray_bound_tree::StorageOperationStatus::Moved),
        "{analysis:?}"
    );
}

#[test]
fn liveness_converges_conservatively_across_branches_and_loops() {
    let compilation = compilation(concat!(
        "module app;\n",
        "func main(pos condition: bool, pos value: i32) -> i32\n",
        "{\n",
        "    let selected: i32 = if condition\n",
        "    {\n",
        "        yield value;\n",
        "    }\n",
        "    else\n",
        "    {\n",
        "        yield value;\n",
        "    };\n",
        "    loop\n",
        "    {\n",
        "        if condition\n",
        "        {\n",
        "            break;\n",
        "        }\n",
        "        value;\n",
        "    }\n",
        "    return selected;\n",
        "}\n",
    ));

    let key = source_callable_body_key(&compilation);

    let analysis = match compilation.liveness(key) {
        Ok(analysis) => analysis,
        Err(error) => panic!("cyclic liveness analysis must converge: {error:?}"),
    };

    assert!(!analysis.value().last_uses().is_empty(), "{analysis:#?}");
}

#[test]
fn liveness_retains_storage_required_beyond_nested_scope_exits() {
    let compilation = compilation(concat!(
        "module app;\n",
        "func main(value: i32) -> i32\n",
        "{\n",
        "    {\n",
        "        value;\n",
        "    }\n",
        "    return value;\n",
        "}\n",
    ));

    let key = source_callable_body_key(&compilation);

    let analysis = match compilation.liveness(key) {
        Ok(analysis) => analysis,
        Err(error) => panic!("scope liveness analysis must publish: {error:?}"),
    };

    assert!(
        analysis
            .value()
            .live_across_scopes()
            .iter()
            .any(|entry| { matches!(entry.subject(), BoundDependencySubject::Storage(_)) })
    );
}

#[test]
fn native_callbacks_consume_only_their_implicit_report_outputs() {
    for native in [false, true] {
        let source = r#"
            NativeTrust module app;

            NativeTrust func invoke(pos callback: NativeAbi func(pos value: u32) -> u32, pos value: u32) -> u32 NativeCapability
            {
                return callback(value);
            }
        "#.replace("NativeTrust ", if native { "trusted " } else { "" })
            .replace("NativeAbi", if native { "@abi(c)" } else { "" })
            .replace("NativeCapability", if native { "uses(foreign_call)" } else { "" });

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        assert!(!diagnostics.has_errors(), "native={native}: {diagnostics:#?}");

        let contracts = application
            .dependency_contracts(crate::test_support::source_function_body_key(&application, "invoke"))
            .expect("fixture `dependency_contracts` call must succeed");

        let calls = contracts
            .value()
            .calls()
            .iter()
            .filter_map(|(occurrence, call)| {
                matches!(
                    occurrence,
                    bray_bound_tree::BoundExecutionSite::Node(bray_bound_tree::AnyBoundNodeId::Expression(_))
                )
                .then_some(call)
            })
            .collect::<Vec<_>>();

        let [call] = calls.as_slice() else {
            panic!("callback body retains its explicit invocation contract");
        };

        assert_eq!(call.reports().completed().next().is_none(), native);
        assert_eq!(call.reports().abnormal().next().is_none(), native);

        assert!(
            !call.result().requirements().is_empty(),
            "explicit result dependencies remain visible: {call:#?}"
        );
    }
}

#[test]
fn non_cancelling_calls_keep_panicking_reports_inside_the_catch_owner() {
    let application = compilation(
        r#"
        module app;
        struct Value
        {
            mut value: bool;
        }
        struct Incident
        {
            value: &bool;
        }
        struct Resource
        {
            value: &bool;
            enter() -> &bool
            {
                return self.value;
            }
            exit(pos lease: &bool) -> Result<unit, Incident>
            {
                return Error(Incident { value = lease });
            }
        }
        func collect(pos value: &Value, pos fail: bool)
        {
            let resource = Resource { value = &value.value };
            _ = with lease = resource
            {
                if fail
                {
                    panic("");
                }
                return;
            };
        }
        func caller()
        {
            let mut value = Value { value = true };
            {
                _ = catch
                {
                    collect(&value, true);
                    panic("");
                    yield unit;
                };
            }
            value.value = false;
        }
        "#,
    );

    let diagnostics = application.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");
}

#[test]
fn operation_cleanup_native_fixture_lowers_its_checked_inputs() {
    let options = bray_compilation::CompilationOptions::default().with_native_link_inputs([
        bray_symbols::NativeLinkRequirement::new(
            bray_base::NonEmptySharedStr::try_new("bray_allocation_probe")
                .expect("allocation probe has a nonempty library name"),
            bray_symbols::NativeLinkKind::Static,
        ),
    ]);

    let application = crate::test_support::compilation_with_options(
        repository_text!("xtask/fixtures/native-execution/operation-cleanup.bray"),
        options,
    );

    let diagnostics = application.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");

    let key = crate::test_support::source_function_body_key(&application, "main");

    let lowered = application.lowered_unit(key).expect("fixture callable must lower successfully");

    let mir = crate::test_support::lowered_mir(&lowered);

    assert_eq!(
        mir.validate(),
        Ok(()),
        "operation cleanup fixture must publish valid MIR: {:?}",
        mir.key()
    );

    let mut defaults = 0;

    for block in mir.blocks() {
        if block.operations().iter().any(|operation| {
            matches!(
                mir.operation(*operation).expect("fixture `iter` call must succeed").kind(),
                bray_ir::MirOperationKind::Call(call)
                    if matches!(call.target(), bray_ir::MirCallTarget::DefaultValue { .. })
            )
        }) {
            defaults += 1;

            assert!(
                matches!(
                    block.terminator().kind(),
                    bray_ir::MirTerminatorKind::CheckCallOutcome { completed_report: Some(_), .. }
                ),
                "each report-producing default retains its own checked input outcome"
            );
        }
    }

    assert_eq!(defaults, 3, "callable, struct and union defaults are covered");
}

#[test]
fn explicit_conversions_consume_noncopyable_source_storage() {
    for (value, target) in [
        ("Source {}", "Target"),
        ("(Source {}, Source {})", "(Target, Target)"),
        ("[Source {}]", "[Target; 1]"),
        ("present()", "Target?"),
        ("Source {}", "Source"),
    ] {
        let source = r#"
        module app;
        struct Source
        {
            destruct() {}
        }
        struct Target {}
        impl Conversion = Source(ConvertTo<Target>)
        {
            consume func convert() -> Target
            {
                return Target {};
            }
        }
        func present() -> Source?
        {
            return Source {};
        }
        func caller()
        {
            let value = Input;
            let converted = value as Output;
            let moved_again = value;
        }
        "#
        .replace("Input", value)
        .replace("Output", target);

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.kind() == DiagnosticKind::CheckingUseOfMovedStorage),
            "conversion must consume its owned source: {source} {diagnostics:#?}"
        );
    }
}

#[test]
fn assignment_publication_distinguishes_owned_slots_from_borrowed_input_referents() {
    let compilation = compilation(
        r#"
            module app;

            struct Counter
            {
                mut count: u8;
            }

            func borrowed(pos value: &mut Counter)
            {
                value.count = 1;
            }

            func owned(pos mut value: Counter)
            {
                value.count = 1;
            }
        "#,
    );

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:#?}",
        compilation.check_diagnostics()
    );

    for (name, borrowed) in [("borrowed", true), ("owned", false)] {
        let key = crate::test_support::source_function_body_key(&compilation, name);

        let bound = compilation
            .bound_unit(key.clone())
            .expect("fixture callable must bind successfully");

        let flow = compilation
            .storage_flow(key)
            .expect("fixture callable must complete storage-flow analysis");

        let assignment = bound
            .value()
            .tree()
            .expressions()
            .find_map(|(id, expression)| {
                matches!(expression, bray_bound_tree::BoundExpression::Assignment(_)).then_some(id)
            })
            .expect("fixture selection must find its expected value");

        let target = flow
            .value()
            .assignment_target(assignment)
            .expect("a settled assignment must retain its established origin");

        assert_eq!(
            matches!(target.origin, bray_bound_tree::StorageOrigin::Entry { layer: 1, .. }),
            borrowed
        );

        assert_eq!(target.storage_path().is_none(), borrowed);
        assert!(!target.previous);
    }
}

#[test]
fn iteration_source_recovery_preserves_syntax_diagnostics() {
    let producer = "{ each item in 0..3 { yield true; } }";
    let mut cases = Vec::new();

    for consumer in [
        "for value in SOURCE {}",
        "for value in move SOURCE {}",
        "let values = { each value in SOURCE { yield value; } }; _ = all(values);",
        "let values = { each value in move SOURCE { yield value; } }; _ = any(values);",
    ] {
        cases.push((
            consumer.replace("SOURCE", producer),
            consumer.replace("SOURCE", &format!("({producer})")),
        ));
    }

    for fold in ["all", "any"] {
        cases.push((format!("_ = {fold}({producer};"), format!("_ = {fold}({producer});")));
    }

    for (malformed, valid) in cases {
        for (statement, recovered) in [(malformed, true), (valid, false)] {
            let source = format!("module app; func main() {{ {statement} }}");
            let compilation = compilation(&source);
            let diagnostics = compilation.check_diagnostics();

            if recovered {
                assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::SyntaxExpectedToken);
                continue;
            }

            assert!(diagnostics.is_empty(), "{source}: {diagnostics:?}");

            let lowered = compilation
                .lowered_unit(source_callable_body_key(&compilation))
                .expect("grouped iteration source lowers");

            let mir = lowered
                .value()
                .as_ref()
                .and_then(bray_lowering::LoweredUnit::mir)
                .expect("valid iteration source retains executable MIR");

            assert_eq!(mir.validate(), Ok(()), "{source}: {mir:?}");
        }
    }
}

#[test]
fn recovered_scoped_bodies_report_only_their_body_diagnostic() {
    for (enter, exit, result) in [
        ("enter() -> bool { return true; }", "exit(pos lease: bool) {}", "i32"),
        (
            "enter() -> bool { return true; }",
            "exit(pos lease: bool) -> Result<unit, u32> { return Ok(unit); }",
            "Result<i32, u32>",
        ),
        (
            "enter() -> Result<bool, u32> { return Ok(true); }",
            "exit(pos lease: bool) -> Result<unit, u32> { return Ok(unit); }",
            "Result<i32, u32>",
        ),
    ] {
        let scoped_uses = [
            String::from("_ = with lease = resource { _ = api.read(); };"),
            format!("let value: {result} = with lease = resource {{ yield api.read(); }};"),
        ];

        for scoped_use in &scoped_uses {
            for (using, expected) in [
                ("using api;", Vec::new()),
                ("", vec![DiagnosticKind::BindingUndeclaredDependency]),
            ] {
                let source = format!(
                    r#"
                module api {{ func read() -> i32 {{ return 1; }} }}

                module app
                {{
                    {using}

                    struct Resource {{}}

                    impl Resource {{ {enter} {exit} }}

                    func run()
                    {{
                        let resource = Resource {{}};

                        {scoped_use}
                    }}
                }}
                "#
                );

                let compilation = compilation(&source);

                let kinds = compilation
                    .check_diagnostics()
                    .iter()
                    .map(bray_diagnostics::Diagnostic::kind)
                    .collect::<Vec<_>>();

                assert_eq!(kinds, expected, "{source}");
            }
        }
    }
}
