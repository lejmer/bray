use std::collections::{BTreeMap, BTreeSet, HashSet};

use bray_bound_tree::BoundUnitKind;
use bray_ir::{MirOperationKind, MirTerminatorKind, MirUnit};

use super::support::{destructor_body_key, lowered_mir};
use crate::test_support::{compilation, source_function_body_key, source_type_callable_member_body_key};

#[test]
fn empty_construction_skips_admission_but_preserves_implicit_calls() {
    for (declaration, initializer, admission, outcome_check) in [
        ("struct Value { payload: u64; }", "Value { payload = 1 }", false, false),
        ("struct Value { payload: u64 = risky(); }", "Value {}", false, true),
        (
            "struct Value { construct() -> Self { risky(); return Value {}; } }",
            "Value()",
            false,
            true,
        ),
        ("struct Value { destruct() { risky(); } }", "Value {}", true, true),
    ] {
        let source = format!(
            r#"
            module app;
            {declaration}
            extern func risky() -> u64;
            func caller() -> Value {{ return {initializer}; }}
        "#
        );

        let compilation = compilation(&source);

        let lowered = crate::test_support::source_function_lowering(&compilation, "caller");

        assert!(!lowered.diagnostics().has_errors(), "{source}: {lowered:#?}");

        let mir = lowered_mir(&lowered);

        assert_eq!(
            mir.operations()
                .iter()
                .any(|operation| matches!(operation.kind(), MirOperationKind::AdmitOutgoing { .. })),
            admission,
            "{source}"
        );

        assert_eq!(
            mir.blocks()
                .iter()
                .any(|block| matches!(block.terminator().kind(), MirTerminatorKind::CheckCallOutcome { .. })),
            outcome_check,
            "{source}"
        );
    }
}

/// Reports whether each block ending in a matching operation keeps a panic route.
fn panic_routes(mir: &bray_ir::MirUnit, matches: impl Fn(&MirOperationKind) -> bool) -> Vec<bool> {
    mir.blocks()
        .iter()
        .filter(|block| {
            block
                .operations()
                .last()
                .is_some_and(|id| matches(mir.operation(*id).expect("fixture MIR operation must exist").kind()))
        })
        .map(|block| match block.terminator().kind() {
            MirTerminatorKind::CheckCallOutcome { panicked, .. } => !matches!(
                mir.block(panicked.target())
                    .expect("fixture failure target must exist")
                    .terminator()
                    .kind(),
                MirTerminatorKind::Unreachable
            ),
            _ => false,
        })
        .collect()
}

#[test]
fn owner_admission_failure_propagates_only_when_its_cleanup_can_unwind() {
    for (destructor, unwinds) in [
        ("destruct() { if self.status == 0 { fail(); } }", true),
        ("destruct() executes(total) {}", false),
    ] {
        let source = format!(
            r#"
            module app;
            func fail() {{ panic("cleanup"); }}
            struct Owner {{ status: u32; {destructor} }}
            func root() -> u32
            {{
                let inactive = lambda() -> Owner {{ return {{ status = 4 }}; }};
                let owner = inactive();
                return owner.status;
            }}
        "#
        );

        let compilation = compilation(&source);
        let root = source_function_body_key(&compilation, "root");

        let inactive = compilation
            .bound_unit(root)
            .expect("fixture root must bind")
            .value()
            .nested_units()
            .first()
            .expect("fixture root must contain its lambda")
            .clone();

        let lambda = compilation
            .lowered_unit(inactive)
            .expect("fixture lambda must lower successfully");

        assert!(!lambda.diagnostics().has_errors(), "{source}: {lambda:#?}");

        assert_eq!(
            panic_routes(lowered_mir(&lambda), |kind| matches!(
                kind,
                MirOperationKind::AdmitOutgoing { .. }
            )),
            if unwinds {
                vec![true]
            } else {
                Vec::new()
            },
            "{source}"
        );
    }
}

#[test]
fn scoped_exit_admission_fails_only_when_its_exit_can_unwind() {
    for (exit, unwinds) in [
        ("exit(pos owner: Self) { if owner.status == 0 { fail(); } }", true),
        ("exit(pos owner: Self) executes(total) {}", false),
    ] {
        let source = format!(
            r#"
            module app;
            func fail() {{ panic("cleanup"); }}
            struct Guard
            {{
                status: u32;

                consume enter() -> Self executes(pure, total) {{ return self; }}

                {exit}
            }}
            func root() -> u32
            {{
                return with guard = Guard {{ status = 4 }} {{ yield guard.status; }};
            }}
        "#
        );

        let compilation = compilation(&source);

        let root = crate::test_support::source_function_lowering(&compilation, "root");

        assert!(!root.diagnostics().has_errors(), "{source}: {root:#?}");

        assert_eq!(
            panic_routes(lowered_mir(&root), |kind| matches!(
                kind,
                MirOperationKind::AdmitOutgoing {
                    owner: bray_ir::MirOutgoingOwner::Invocation { .. },
                    ..
                }
            )),
            if unwinds {
                vec![true]
            } else {
                Vec::new()
            },
            "{source}"
        );
    }
}

#[test]
fn empty_adapted_constructions_keep_checker_and_lowering_exit_plans_aligned() {
    for (result, body) in [
        ("Value?", "let value: Value = { payload = 1 }; return value;"),
        ("Result<Value, u32>", "return Ok(Value { payload = 1 });"),
        ("Result<Value, u32>", "return Error(1);"),
        ("Value", "let other = Value { payload = 1 }; return other;"),
    ] {
        let compilation = compilation(&format!(
            "module app; struct Value {{ payload: u64; }} func caller() -> {result} {{ {body} }}"
        ));

        let lowered = crate::test_support::source_function_lowering(&compilation, "caller");

        assert!(!lowered.diagnostics().has_errors(), "{result} {body}: {lowered:#?}");
    }
}

#[test]
fn unit_valued_replacement_retains_old_owner_cleanup_exits() {
    let compilation = compilation(
        r#"
        module app;

        struct Resource
        {
            panic_on_cleanup: bool;

            destruct()
            {
                if self.panic_on_cleanup { panic("old owner cleanup"); }
            }
        }

        struct Container
        {
            mut value: Resource?;
        }

        func replace(pos owner: &mut Container, pos value: Resource)
        {
            owner.value = value;
        }
    "#,
    );

    let lowered = crate::test_support::source_function_lowering(&compilation, "replace");

    assert!(!lowered.diagnostics().has_errors(), "{lowered:#?}");

    let mir = lowered_mir(&lowered);

    let collection = mir
        .operations()
        .iter()
        .find_map(|operation| {
            matches!(
                operation.kind(),
                MirOperationKind::Cleanup {
                    phase: bray_ir::MirCleanupPhase::LifecycleResolution,
                    ..
                }
            )
            .then(|| operation.kind().cleanup_collection())
            .flatten()
        })
        .expect("replacement cleanup borrows its enclosing failure collection");

    let cases = mir
        .blocks()
        .iter()
        .find_map(|block| match block.terminator().kind() {
            MirTerminatorKind::Switch {
                discriminant: bray_ir::MirOperand::Copy(place),
                cases,
                ..
            } if place == collection.state() => Some(cases),
            _ => None,
        })
        .expect("replacement dispatches its enclosing failure collection");

    let failures = cases.iter().map(|case| case.edge().target()).filter(|id| {
        !matches!(
            mir.block(*id).expect("fixture MIR block must exist").terminator().kind(),
            MirTerminatorKind::Unreachable
        )
    });

    // A failure may first join the incidents of earlier calls to its report.
    assert!(
        failures.clone().any(|id| {
            bray_ir::reachable_blocks(mir, [id], &BTreeMap::new()).iter().any(|block| {
                matches!(
                    mir.block(*block).expect("reachable block exists").terminator().kind(),
                    MirTerminatorKind::Panic { .. }
                )
            })
        }),
        "the old owner's possible panic has a failure continuation"
    );

    for failure in failures {
        let failure = mir.block(failure).expect("fixture MIR block must exist");
        let mut transfers = 0;

        let mut count_transfer = |operand: &bray_ir::MirOperand| {
            if matches!(operand, bray_ir::MirOperand::Move(place) if place == collection.report()) {
                transfers += 1;
            }
        };

        for id in failure.operations() {
            mir.operation(*id)
                .expect("fixture MIR operation must exist")
                .kind()
                .for_each_operand(&mut count_transfer);
        }

        let terminator = failure.terminator().kind();

        terminator.for_each_input(&mut count_transfer);

        if let MirTerminatorKind::CancelCurrentRun { cleanup } = terminator {
            for argument in cleanup.edge().arguments() {
                count_transfer(argument);
            }
        }

        assert_eq!(transfers, 1, "the failure exit transfers the report exactly once: {failure:#?}");
    }
}

#[test]
fn scoped_invocations_retain_distinct_inputs_and_clear_activity_before_exit() {
    for body in ["yield lease;", "return lease;", "panic(\"body failed\");"] {
        let compilation = compilation(&format!(
            r#"
            module app;
            struct Resource {{}}
            impl Resource
            {{
                enter() -> bool {{ return true; }}
                exit(pos lease: bool) {{}}
            }}
            func caller(pos resource: Resource) -> bool
            {{
                return with lease = resource {{ {body} }};
            }}
        "#
        ));

        assert!(
            compilation.check_diagnostics().is_empty(),
            "{:?}",
            compilation.check_diagnostics()
        );

        let key = source_function_body_key(&compilation, "caller");

        let selections = compilation
            .semantic_selections(key.clone())
            .expect("fixture callable must have semantic selections");

        let scoped = selections
            .value()
            .entries()
            .iter()
            .find_map(|entry| match entry.selection() {
                bray_bound_tree::SemanticSelection::ScopedUse(scoped) => Some(scoped),
                _ => None,
            })
            .expect("fixture selection must find its expected value");

        let result = compilation.lowered_unit(key).expect("fixture callable must lower successfully");

        let mir = lowered_mir(&result);
        let mut entered = false;
        let mut exited = false;

        for block in mir.blocks() {
            for (position, id) in block.operations().iter().enumerate() {
                let MirOperationKind::Call(call) = mir.operation(*id).expect("fixture MIR operation must exist").kind()
                else {
                    continue;
                };

                let bray_ir::MirCallTarget::Direct(callable) = call.target() else {
                    continue;
                };

                if callable.instance() == scoped.enter().0 {
                    entered = true;

                    assert!(matches!(block.terminator().kind(), MirTerminatorKind::CheckCallOutcome { .. }));
                }

                if callable.instance() == scoped.exit().0 {
                    exited = true;

                    assert!(call.is_cleanup());

                    assert!(
                        block.operations()[..position].iter().any(|id| matches!(
                            mir.operation(*id).expect("fixture MIR operation must exist").kind(),
                            MirOperationKind::Store {
                                value: bray_ir::MirOperand::Immediate {
                                    value: bray_ir::MirImmediateValue::Boolean(false),
                                    ..
                                },
                                ..
                            }
                        )),
                        "exit clears its active guard before invoking user code"
                    );
                }
            }
        }

        assert!(entered && exited, "scoped use invokes both selected declarations");
    }
}

#[test]
fn borrowed_scoped_capability_retains_its_receiver_storage_through_exit() {
    let compilation = compilation(
        r#"
        module app;
        struct Resource { ready: bool; }
        impl Resource
        {
            enter() -> &Self { return &self; }
            exit(pos lease: &Self) {}
        }
        func caller(pos resource: Resource) -> bool
        {
            return with lease = resource { yield lease.ready; };
        }
    "#,
    );

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:?}",
        compilation.check_diagnostics()
    );

    let key = source_function_body_key(&compilation, "caller");

    let storage = compilation
        .storage_plan(key.clone())
        .expect("fixture callable must have a storage plan");

    let dependencies = compilation
        .dependency_contracts(key.clone())
        .expect("fixture `dependency_contracts` call must succeed");

    let (entry, _) = dependencies
        .value()
        .calls()
        .iter()
        .find(|(site, _)| matches!(site, bray_bound_tree::BoundExecutionSite::ScopedEnter(_)))
        .expect("fixture lookup must find its expected value");

    let expression = entry
        .expression()
        .expect("fixture expression must retain its checked type or storage");

    let (_, capability) = storage
        .value()
        .borrow_capability_entries()
        .find(|(_, loan)| loan.expression() == Some(expression))
        .expect("entry creates its receiver loan");

    let receiver = storage
        .value()
        .root_identity(capability.access())
        .expect("fixture `root_identity` call must succeed");

    assert!(matches!(
        storage.value().identity(receiver),
        Some(bray_bound_tree::StorageIdentity::Parameter(_))
    ));

    let liveness = compilation.liveness(key.clone()).expect("fixture `liveness` call must succeed");

    assert!(
        liveness.value().is_last_use(
            bray_bound_tree::BoundExecutionSite::ScopedExit(expression),
            bray_bound_tree::BoundDependencySubject::Storage(receiver)
        ),
        "{:#?}",
        liveness.value()
    );

    let result = compilation.lowered_unit(key).expect("fixture callable must lower successfully");

    lowered_mir(&result);
}

#[test]
fn asynchronous_scoped_phases_drive_selected_frames_and_shield_exit() {
    for (enter, exit) in [("async ", ""), ("", "async "), ("async ", "async ")] {
        let compilation = compilation(&format!(
            r#"
            module app;
            struct Resource {{}}
            impl Resource
            {{
                {enter}enter() -> bool {{ return true; }}
                {exit}exit(pos lease: bool) {{}}
            }}
            async func caller(pos resource: Resource) -> bool
            {{
                return with lease = resource {{ yield lease; }};
            }}
        "#,
        ));

        assert!(
            compilation.check_diagnostics().is_empty(),
            "{:?}",
            compilation.check_diagnostics()
        );

        let key = source_function_body_key(&compilation, "caller");

        let checked = compilation
            .async_analysis(key.clone())
            .expect("fixture callable must complete async analysis");

        let phases = checked
            .value()
            .suspensions()
            .iter()
            .filter(|suspension| suspension.kind() == bray_bound_tree::AsyncSuspensionKind::ScopedCall)
            .map(|suspension| suspension.occurrence())
            .collect::<BTreeSet<_>>();

        assert_eq!(phases.len(), usize::from(!enter.is_empty()) + usize::from(!exit.is_empty()));

        let result = compilation.lowered_unit(key).expect("fixture callable must lower successfully");

        let mir = lowered_mir(&result);

        assert_eq!(
            mir.validate(),
            Ok(()),
            "scoped cleanup must forward its values through MIR edges"
        );

        assert!(
            mir.blocks()
                .iter()
                .any(|block| matches!(block.terminator().kind(), MirTerminatorKind::Suspend { .. }))
        );

        if !exit.is_empty() {
            assert!(mir.operations().iter().any(|operation| matches!(operation.kind(),
                MirOperationKind::Call(call) if matches!(call.target(), bray_ir::MirCallTarget::Runtime(runtime)
                    if runtime.role() == bray_runtime_interface::RuntimeAbiRole::CleanupShieldEnter))));
        }
    }
}

#[test]
fn fallible_scoped_phases_separate_the_capability_and_body_result_types() {
    for (enter, exit) in [
        ("enter() -> Result<bool, i32> { return Ok(true); }", "exit(pos lease: bool) {}"),
        (
            "enter() -> bool { return true; }",
            "exit(pos lease: bool) -> Result<unit, i32> { return Ok(unit); }",
        ),
        (
            "enter() -> Result<bool, i32> { return Error(7); }",
            "exit(pos lease: bool) -> Result<unit, i32> { return Error(8); }",
        ),
        (
            "enter() -> Result<bool, i32> { return Ok(true); }",
            "exit(pos lease: bool) -> Result<unit, i32> { return Error(8); }",
        ),
    ] {
        let compilation = compilation(&format!(
            r#"
            module app;
            struct Resource {{}}
            impl Resource {{ {enter} {exit} }}
            func caller(pos resource: Resource) -> Result<u32, i32>
            {{
                return with lease: bool = resource {{
                    let body_value: u32 = if lease {{ yield 17; }} else {{ yield 23; }};

                    yield body_value;
                }};
            }}
        "#
        ));

        assert!(
            compilation.check_diagnostics().is_empty(),
            "{:?}",
            compilation.check_diagnostics()
        );

        let key = source_function_body_key(&compilation, "caller");

        let selections = compilation
            .semantic_selections(key.clone())
            .expect("fixture callable must have semantic selections");

        let scoped = selections
            .value()
            .entries()
            .iter()
            .find_map(|entry| match entry.selection() {
                bray_bound_tree::SemanticSelection::ScopedUse(scoped) => Some(scoped),
                _ => None,
            })
            .expect("fixture selection must find its expected value");

        let types = compilation
            .expression_types(key.clone())
            .expect("fixture callable must complete expression typing");

        assert!(scoped.failure_type().is_some());

        assert_eq!(
            types
                .value()
                .expression(scoped.expression())
                .expect("fixture expression must retain its checked type or storage")
                .ty(),
            types.value().callable_result_type().expect("caller declares Result<u32, i32>")
        );

        let result = compilation.lowered_unit(key).expect("fixture callable must lower successfully");

        assert_eq!(
            lowered_mir(&result).validate(),
            Ok(()),
            "fallible scoped cleanup retains valid value ownership"
        );
    }
}

#[test]
fn fallible_scoped_exit_preserves_pending_control_outcomes() {
    for body in ["return Ok(lease);", "panic(\"pending panic\");"] {
        let compilation = compilation(&format!(
            r#"
            module app;
            struct Resource {{}}
            impl Resource
            {{
                enter() -> Result<bool, i32> {{ return Ok(true); }}
                exit(pos lease: bool) -> Result<unit, i32> {{ return Error(9); }}
            }}
            func caller(pos resource: Resource) -> Result<bool, i32>
            {{
                return with lease = resource {{ {body} }};
            }}
            "#
        ));

        assert!(
            compilation.check_diagnostics().is_empty(),
            "{:?}",
            compilation.check_diagnostics()
        );

        let key = source_function_body_key(&compilation, "caller");

        let result = compilation.lowered_unit(key).expect("fixture callable must lower successfully");

        let mir = lowered_mir(&result);

        assert_eq!(
            mir.validate(),
            Ok(()),
            "scoped cleanup must forward its values through MIR edges"
        );

        assert!(mir.blocks().iter().flat_map(|block| block.operations()).any(|id| matches!(
            mir.operation(*id).expect("fixture MIR operation must exist").kind(),
            MirOperationKind::Async(bray_ir::MirAsyncOperation::ReportCleanupIncident { .. })
        )));
    }
}

#[test]
fn scoped_exit_errors_replace_the_body_result() {
    for (exit, capability, outcome) in [
        ("", "bool", "Error(Failure { pending = inactive() })"),
        ("async ", "bool", "Error(Failure { pending = inactive() })"),
        ("", "Capability", "lease.outcome"),
        ("async ", "Capability", "lease.outcome"),
    ] {
        let pause = if exit.is_empty() {
            ""
        } else {
            "await pause();"
        };

        let lease = if capability == "bool" {
            "true"
        } else {
            "Capability { outcome = Error(Failure { pending = inactive() }) }"
        };

        let source = format!(
            r#"
            module app;
            extern func observe();
            async func pause() {{ observe(); }}
            async func inactive() {{}}
            struct Failure {{ pending: Future<unit>; }}
            struct Capability {{ outcome: Result<unit, Failure>; }}
            struct Resource {{}}
            impl Resource
            {{
                async enter() -> {capability} borrows() {{ return {lease}; }}
                {exit}exit(pos lease: {capability}) -> Result<unit, Failure> {{ {pause} return {outcome}; }}
            }}
            async func caller(pos resource: Resource) -> Result<i32, Failure>
            {{
                let result: Result<i32, Failure> = with lease = resource {{ yield 42; }};

                return result;
            }}
            "#
        );

        let compilation = compilation(&source);

        assert!(
            compilation.check_diagnostics().is_empty(),
            "{source}: {:?}",
            compilation.check_diagnostics()
        );

        let key = source_function_body_key(&compilation, "caller");

        let flow = compilation
            .storage_flow(key.clone())
            .expect("fixture callable must complete storage flow");

        assert!(
            flow.value()
                .exits()
                .iter()
                .any(|exit| matches!(exit.scope(), bray_bound_tree::StorageScope::ScopedResultReplacement(_))),
            "{source}: the exit error must replace the pending body result"
        );

        let result = compilation.lowered_unit(key).expect("fixture callable must lower successfully");

        assert_eq!(lowered_mir(&result).validate(), Ok(()), "{source}");
    }
}

#[test]
fn destructor_receiver_move_admits_before_transfer() {
    let compilation = compilation(
        r#"
            module app;
            struct Value {
                mut again: bool;
                destruct() {
                    if self.again {
                        self.again = false;
                        take(self);
                        self = Value { again = false };
                        take(self);
                    }
                }
            }
            func take(pos value: Value) {}
        "#,
    );

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:?}",
        compilation.check_diagnostics()
    );

    let key = destructor_body_key(&compilation);

    let result = compilation.lowered_unit(key).expect("fixture callable must lower successfully");

    let mir = lowered_mir(&result);

    let admission = mir
        .blocks()
        .iter()
        .find(|block| {
            block.operations().iter().any(|id| {
                matches!(
                    mir.operation(*id).expect("fixture `iter` call must succeed").kind(),
                    MirOperationKind::AdmitOutgoing { .. }
                )
            })
        })
        .expect("whole receiver transfer must be admitted");

    assert!(matches!(
        admission.terminator().kind(),
        MirTerminatorKind::CheckCallOutcome { .. }
    ));

    assert_eq!(
        mir.operations()
            .iter()
            .filter(|operation| matches!(operation.kind(), MirOperationKind::AdmitOutgoing { .. }))
            .count(),
        3
    );

    assert_eq!(
        mir.operations()
            .iter()
            .filter(|operation| matches!(operation.kind(), MirOperationKind::DischargeOutgoing { .. }))
            .count(),
        1
    );
}

#[test]
fn default_failure_keeps_initialized_inputs_in_cleanup() {
    for consumer in [
        r#"
                struct Value { guard: Guard; number: i32 = rejected_default(); }
                func main() { let value = Value { guard = Guard {} }; }
            "#,
        r#"
                func accept_guard(pos guard: Guard, number: i32 = rejected_default()) {}
                func main() { accept_guard(Guard {}); }
            "#,
        r#"
                async func accept_guard(pos guard: Guard, number: i32 = rejected_default()) {}
                func main() {
                    let result = catch { let pending = accept_guard(Guard {}); yield unit; };
                }
            "#,
    ] {
        let source = format!(
            r#"
                module app;
                struct Guard {{ destruct() {{}} }}
                func rejected_default() -> i32 {{ panic("default failed"); }}
                {consumer}
            "#
        );

        let compilation = compilation(&source);

        assert!(
            compilation.check_diagnostics().is_empty(),
            "{:?}",
            compilation.check_diagnostics()
        );

        let key = source_function_body_key(&compilation, "main");

        let result = compilation
            .lowered_unit(key)
            .expect("construction failure must have an executable cleanup path");

        let mir = lowered_mir(&result);

        let (block, edge) = mir.blocks().iter().find_map(|block| {
        let operation = block.operations().last().and_then(|id| mir.operation(*id))?;

        if !matches!(operation.kind(), MirOperationKind::Call(call) if matches!(call.target(), bray_ir::MirCallTarget::DefaultValue { .. })) { return None; }

        let MirTerminatorKind::CheckCallOutcome { panicked, .. } = block.terminator().kind() else { return None; };

        Some((block, panicked.clone()))
    }).expect("default must retain a failure edge before construction");

        assert!(!block.operations().iter().any(|id| matches!(mir.operation(*id).expect("fixture MIR operation must exist").kind(), MirOperationKind::Construct(construction) if construction.inputs().len() == 2)));

        let mut pending = vec![edge.target()];
        let mut seen = BTreeSet::new();
        let mut cleans_input = false;

        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }

            let block = mir.block(id).expect("fixture MIR block must exist");

            cleans_input |= block.operations().iter().any(|id| {
                matches!(
                    mir.operation(*id).expect("fixture `iter` call must succeed").kind(),
                    MirOperationKind::Cleanup {
                        phase: bray_ir::MirCleanupPhase::LifecycleResolution,
                        ..
                    }
                )
            });

            block.terminator().kind().for_each_successor(|target| pending.push(target));
        }

        assert!(
            cleans_input,
            "default failure must reach lifecycle cleanup for the initialized guard"
        );
    }
}

#[test]
fn generic_union_returns_preserve_the_callable_result_through_cleanup() {
    let compilation = compilation(
        r#"module app;

union Choice<T>
{
    Value(pos value: T);
    Empty;
}

struct Guard
{
    destruct() {}
}

struct Receiver<T>
{
    async func receive(pos value: T) -> Choice<T>
    {
        let guard: Guard = Guard {};

        return Choice.Empty;
    }
}
"#,
    );

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:#?}",
        compilation.check_diagnostics()
    );

    let lowered = compilation
        .lowered_unit(source_type_callable_member_body_key(&compilation, "receive"))
        .unwrap_or_else(|error| panic!("generic union return must lower: {error:?}"));

    assert!(lowered.value().is_some(), "{lowered:#?}");
}

#[test]
fn cleanup_materializes_every_verified_lifecycle_storage() {
    let compilation = compilation(
        r#"
        module app;

        struct Resource
        {
            destruct() {}
        }

        union OpenError
        {
            Failed;
        }

        func open() -> Result<Resource, OpenError>
        {
            return Ok(
                Resource
                {
                }
            );
        }

        func label() -> string
        {
            return "borrowed";
        }

        func read(pos text: &string) -> bool
        {
            return true;
        }

        func main() -> Result<unit, OpenError>
        {
            let resource: Resource = try open();
            let observed: bool = read(&label());

            return Ok(unit);
        }
    "#,
    );

    let key = source_function_body_key(&compilation, "main");

    let storage = compilation
        .storage_plan(key.clone())
        .expect("fixture callable must have a storage plan");

    let flow = compilation
        .storage_flow(key.clone())
        .expect("fixture callable must publish reached cleanup");

    let required = flow
        .value()
        .exits()
        .iter()
        .flat_map(|exit| exit.cancellation_broadcast().iter().chain(exit.lifecycle_resolution()))
        .filter_map(|access| storage.value().root_identity(*access))
        .collect::<BTreeSet<_>>();

    let owned_locals = required
        .iter()
        .copied()
        .filter(|identity| {
            matches!(
                storage.value().identity(*identity),
                Some(bray_bound_tree::StorageIdentity::LocalOwned(_))
            )
        })
        .collect::<Vec<_>>();

    let [resource] = owned_locals.as_slice() else {
        panic!("the Resource must be the sole local owner selected for cleanup: {owned_locals:?}");
    };

    let resource_access = storage
        .value()
        .root_access(*resource)
        .and_then(|access| storage.value().access(access))
        .expect("the selected resource retains its checked root access");

    let lowered = compilation
        .lowered_unit(key)
        .unwrap_or_else(|error| panic!("resource cleanup must lower: {error:?}"));

    assert!(lowered.diagnostics().is_empty(), "{:#?}", lowered.diagnostics());

    let cleanup_places = lowered_mir(&lowered)
        .operations()
        .iter()
        .filter_map(|operation| match operation.kind() {
            MirOperationKind::Cleanup { place, .. } => Some((place.storage(), place.ty())),
            _ => None,
        })
        .collect::<Vec<_>>();

    let cleanup_storages = cleanup_places
        .iter()
        .filter(|(storage, _)| {
            lowered_mir(&lowered)
                .storage(*storage)
                .expect("fixture `storage` call must succeed")
                .kind()
                != &bray_ir::MirStorageKind::Return
        })
        .map(|(storage, _)| *storage)
        .collect::<BTreeSet<_>>();

    assert_eq!(cleanup_storages.len(), required.len(), "{cleanup_places:?}");

    assert!(
        cleanup_storages.iter().any(|&storage| {
            let owner = lowered_mir(&lowered).storage(storage).expect("cleanup names its MIR storage");

            owner.kind() == &bray_ir::MirStorageKind::Local
                && owner.ty() == resource_access.reached_type()
                && matches!(owner.source(), bray_ir::MirSourceAnchor::Source(origin)
                if origin.source_anchor() == resource_access.source())
        }),
        "MIR cleans up the Resource at its checked declaration source"
    );
}

#[test]
fn frame_admission_failure_retains_initialized_capture_cleanup() {
    for creation in [
        "async func consume_guard(pos guard: Guard) {} func create(pos guard: Guard) { let outcome = catch { let pending = consume_guard(guard); yield unit; }; }",
        "callable Worker = async func(pos guard: Guard); func create(pos guard: Guard, pos worker: Worker) { let outcome = catch { let pending = worker(guard); yield unit; }; }",
    ] {
        assert_frame_admission_retains_capture(&format!("module app; struct Guard {{ destruct() {{}} }} {creation}"));
    }
}

fn assert_frame_admission_retains_capture(source: &str) {
    let compilation = compilation(source);
    let key = source_function_body_key(&compilation, "create");
    let selections = compilation.semantic_selections(key.clone()).expect("factory selection");

    let invocation = selections
        .value()
        .entries()
        .iter()
        .find_map(|entry| match entry.selection() {
            bray_bound_tree::SemanticSelection::Call(call)
                if matches!(call.resolution().result(), bray_bound_tree::BoundCallResult::LazyFuture(_)) =>
            {
                Some(entry.expression())
            }
            _ => None,
        })
        .expect("fixture has a selected lazy factory");

    let flow = compilation.storage_flow(key.clone()).expect("factory has checked storage flow");
    let storage = compilation.storage_plan(key.clone()).expect("factory has a checked input slot");

    let (input, _) = storage
        .value()
        .identity_entries()
        .find(|(_, identity)| {
            matches!(identity,
                bray_bound_tree::StorageIdentity::InvocationInput { expression, ordinal }
                    if *expression == invocation && ordinal.raw() == 0
            )
        })
        .expect("factory keeps its staged guard before admission");

    assert!(
        !flow
            .value()
            .invocation_can_fail(invocation.into(), bray_symbols::DependencyFailureKind::Panic)
    );

    assert!(
        flow.value().exits().iter().any(|exit| {
            exit.exit() == invocation.into()
                && exit
                    .lifecycle_resolution()
                    .iter()
                    .any(|access| storage.value().root_identity(*access) == Some(input))
        }),
        "reservation failure leaves the staged input with caller cleanup"
    );

    let lowered = compilation.lowered_unit(key).expect("fixture callable must lower successfully");

    let mir = lowered_mir(&lowered);

    let admission = mir
        .blocks()
        .iter()
        .find(|block| {
            block.operations().last().is_some_and(|id| {
                matches!(
                    mir.operation(*id).expect("fixture sequence must contain its last item").kind(),
                    MirOperationKind::AdmitOutgoing {
                        owner: bray_ir::MirOutgoingOwner::Invocation { .. }
                            | bray_ir::MirOutgoingOwner::FrameFactory(_),
                        ..
                    }
                )
            })
        })
        .expect("frame backing is secured before capture transfer");

    if let MirOperationKind::AdmitOutgoing {
        owner: bray_ir::MirOutgoingOwner::FrameFactory(callee),
        ..
    } = mir
        .operation(
            *admission
                .operations()
                .last()
                .expect("fixture sequence must contain its last item"),
        )
        .expect("fixture MIR operation must exist")
        .kind()
    {
        let bray_ir::MirOperand::Move(factory) = callee else {
            panic!("indirect admission retains the evaluated factory");
        };

        assert!(matches!(
            mir.storage(factory.storage())
                .expect("fixture `storage` call must succeed")
                .kind(),
            bray_ir::MirStorageKind::Temporary
        ));

        assert!(mir.operations().iter().any(|operation| matches!(operation.kind(),
            MirOperationKind::Store { destination, value: bray_ir::MirOperand::Copy(source), .. }
                if destination == factory && matches!(mir.storage(source.storage()).expect("fixture `storage` call must succeed").kind(), bray_ir::MirStorageKind::Parameter(_))
        )), "factory selection is captured before admission can reenter");
    }

    let MirTerminatorKind::CheckCallOutcome { completed, panicked, .. } = admission.terminator().kind() else {
        panic!("admission requires a cleanup edge");
    };

    let capture = mir
        .block(completed.target())
        .expect("fixture MIR block must exist")
        .operations()
        .iter()
        .find_map(|id| {
            let MirOperationKind::Async(bray_ir::MirAsyncOperation::CreateFrame {
                initializer: bray_ir::MirFrameInitializer::Callable(call),
                ..
            }) = mir.operation(*id).expect("fixture MIR operation must exist").kind()
            else {
                return None;
            };

            let bray_ir::MirOperand::Move(place) = call.arguments()[0].value() else {
                panic!("constructor moves the guarded input");
            };

            Some(place)
        })
        .expect("only admitted construction transfers captures");

    let reached = bray_ir::reachable_blocks(mir, [panicked.target()], &Default::default());

    let operations = reached
        .iter()
        .filter_map(|id| mir.block(*id))
        .flat_map(|block| block.operations())
        .filter_map(|id| mir.operation(*id));

    assert!(
        !operations.clone().any(|operation| matches!(
            operation.kind(),
            MirOperationKind::Async(bray_ir::MirAsyncOperation::CreateFrame { .. })
        )),
        "failed admission never constructs a frame"
    );

    assert!(
        operations.clone().any(|operation| matches!(operation.kind(),
            MirOperationKind::Cleanup {
                phase: bray_ir::MirCleanupPhase::LifecycleResolution, place, ..
            } if place == capture
        )),
        "failed admission resolves the exact retained input"
    );
}

#[test]
fn finalizer_cleanup_keeps_the_cancellation_its_body_can_enter() {
    // The finalizer signature carries no checked body behavior. Its body forwards a
    // cancelled run, so both replacement and scope-exit cleanup retain that route.
    let compilation = compilation(
        r#"
        module app;
        struct Guard
        {
            cancel: bool = false;

            finalize()
            {
                if self.cancel
                {
                    let outcome: RunResult<unit> = Cancelled;

                    try outcome;
                }
            }
        }
        func replace()
        {
            let mut value: Guard = Guard { cancel = true };

            value = Guard {};
        }
        "#,
    );

    let diagnostics = compilation.check_diagnostics();

    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    let lowered = crate::test_support::source_function_lowering(&compilation, "replace");

    let mir = lowered_mir(&lowered);

    // The finalizer runs in the lifecycle helpers of the replaced value, of the scope's exit, and of the exits that a
    // failed replacement and a failed default of the new value take. Each keeps a reachable route that propagates the cancellation.
    let resolutions = mir
        .blocks_with_ids()
        .filter(|(_, block)| {
            block.operations().iter().filter_map(|id| mir.operation(*id)).any(|operation| {
                matches!(
                    operation.kind(),
                    MirOperationKind::Cleanup {
                        phase: bray_ir::MirCleanupPhase::LifecycleResolution,
                        ..
                    }
                )
            })
        })
        .map(|(id, _)| id)
        .collect::<Vec<_>>();

    assert_eq!(resolutions.len(), 4, "{mir:?}");

    for resolution in resolutions {
        assert!(
            bray_ir::reachable_blocks(mir, [resolution], &BTreeMap::new())
                .iter()
                .any(|block| matches!(
                    mir.block(*block).expect("reachable block exists").terminator().kind(),
                    MirTerminatorKind::PropagateCancellation { .. }
                )),
            "{mir:?}"
        );
    }
}

#[test]
fn caught_replacement_lowers_cancellation_only_when_the_old_value_may_cancel() {
    for (finalizer, cancels) in [
        ("finalize() { let outcome: RunResult<unit> = Cancelled; try outcome; }", true),
        ("finalize() executes(total) {}", false),
    ] {
        let compilation = compilation(&format!(
            r#"
            module app;
            struct Guard {{ value: u32; {finalizer} }}
            struct Slot {{ mut value: Guard; }}
            func replace()
            {{
                let mut slot: Slot = Slot {{ value = Guard {{ value = 1 }} }};

                let caught: Result<unit, PanicReport> = catch
                {{
                    slot.value = Guard {{ value = 2 }};

                    yield unit;
                }};
            }}
            "#
        ));

        let diagnostics = compilation.check_diagnostics();

        assert!(diagnostics.is_empty(), "{finalizer}: {diagnostics:?}");

        let lowered = crate::test_support::source_function_lowering(&compilation, "replace");

        let propagates = lowered_mir(&lowered)
            .blocks()
            .iter()
            .any(|block| matches!(block.terminator().kind(), MirTerminatorKind::PropagateCancellation { .. }));

        assert_eq!(propagates, cancels, "{finalizer}");
    }
}

#[test]
fn caught_construction_lowers_only_its_checked_failure_routes() {
    // The constructor's contract reports only panics. Its panic stops at the catch, so the
    // checker plans no cleanup for the function body on this exit.
    let compilation = compilation(
        r#"
        module app;
        union Failure { Invalid; }
        struct Resource
        {
            internal mut owned: bool;

            construct(pos succeed: bool) -> Result<Self, Failure>
            {
                if !succeed { return Error(Failure.Invalid); }

                return Ok({ owned = true });
            }

            predicate complete(value: &Resource) = !value.owned;

            finalize() -> Result<unit, Failure>
                ensures(result matches Error(_) || Resource.complete(value = &self))
                when(Resource.complete(value = &self)) { executes(pure, total) ensures(result matches Ok(_)) }
            {
                return release(&mut self);
            }

            mut func close() -> Result<unit, Failure>
                ensures(result matches Error(_) || Resource.complete(value = &self))
            {
                return release(&mut self);
            }
        }
        func release(pos resource: &mut Resource) -> Result<unit, Failure>
            ensures(result matches Error(_) || Resource.complete(value = &resource.*))
            when(Resource.complete(value = &resource.*)) { executes(pure, total) ensures(result matches Ok(_)) }
        {
            if !resource.owned { return Ok(unit); }

            resource.owned = false;

            return Ok(unit);
        }
        func accept<T>(pos result: Result<T, Failure>) -> T
            when(result matches Error(_)) { ensures(false) }
        {
            match consume result
            {
                case Ok(value) { return value; }
                case Error(_) { panic("expected Ok"); }
            }
        }
        func create()
        {
            let caught: Result<i32, PanicReport> = catch
            {
                let mut owner: Resource = accept<Resource>(Resource(succeed = true));
                accept<unit>(owner.close());

                yield 1;
            };
        }
        "#,
    );

    let diagnostics = compilation.check_diagnostics();

    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    let key = source_function_body_key(&compilation, "create");
    let selections = compilation.semantic_selections(key.clone()).expect("creation selection");

    let construction = selections
        .value()
        .entries()
        .iter()
        .find_map(|entry| match entry.selection() {
            bray_bound_tree::SemanticSelection::Call(call)
                if matches!(call.target(),
            bray_bound_tree::BoundCallableTarget::Declaration(instance)
                if matches!(instance.definition().callable_symbol(), bray_symbols::CallableSymbolId::Constructor(_))) =>
            {
                Some(entry.expression())
            }
            _ => None,
        })
        .expect("fixture has a selected construction");

    let flow = compilation
        .storage_flow(key.clone())
        .expect("creation has checked storage flow");

    assert!(
        flow.value()
            .invocation_can_fail(construction.into(), bray_symbols::DependencyFailureKind::Panic)
    );

    assert!(
        !flow
            .value()
            .invocation_can_fail(construction.into(), bray_symbols::DependencyFailureKind::Cancellation)
    );

    compilation
        .lowered_unit(key)
        .expect("the construction lowers its caught panic without a cancellation route");
}

#[test]
fn inactive_frame_cancellation_cleans_captures_without_entering_body() {
    let compilation = compilation(
        r#"
        module app;
        struct Guard { destruct() {} }
        func entered() {}
        async func consume_guard(pos guard: Guard) { entered(); }
    "#,
    );

    let lowered = crate::test_support::source_function_lowering(&compilation, "consume_guard");

    let mir = lowered_mir(&lowered);

    let entry = mir
        .block(
            mir.frame_descriptor()
                .expect("fixture `frame_descriptor` call must succeed")
                .states()[0]
                .entry(),
        )
        .expect("fixture MIR block must exist");

    let MirTerminatorKind::Branch { condition, then_edge, else_edge } = entry.terminator().kind() else {
        panic!("initial frame state selects cancellation before source execution");
    };

    assert!(entry.operations().iter().any(|id| {
        let operation = mir.operation(*id).expect("fixture MIR operation must exist");
        matches!(
            operation.kind(),
            MirOperationKind::Async(bray_ir::MirAsyncOperation::ObserveFrameCancellation)
        ) && operation.result().map(bray_ir::MirOperand::Value).as_ref() == Some(condition)
    }));

    let mut pending = vec![then_edge.target()];
    let mut seen = BTreeSet::new();
    let mut cleans_capture = false;

    while let Some(id) = pending.pop() {
        if !seen.insert(id) {
            continue;
        }

        assert_ne!(id, else_edge.target(), "cancellation never enters the source body");

        let block = mir.block(id).expect("fixture MIR block must exist");

        for id in block.operations() {
            let kind = mir.operation(*id).expect("fixture MIR operation must exist").kind();

            if let MirOperationKind::Cleanup {
                phase: bray_ir::MirCleanupPhase::LifecycleResolution,
                place,
                ..
            } = kind
            {
                cleans_capture |= matches!(
                    mir.storage(place.storage())
                        .expect("fixture `storage` call must succeed")
                        .kind(),
                    bray_ir::MirStorageKind::Parameter(_)
                );
            }
        }

        block.terminator().kind().for_each_successor(|target| pending.push(target));
    }

    assert!(cleans_capture, "inactive cancellation resolves initialized captures");
}

#[test]
fn scope_broadcast_visits_a_task_capability_consumed_by_scoped_exit() {
    let compilation = compilation(
        r#"
        module app;

        async func work() {}

        struct Lease { task: Task<unit>; }

        struct Resource
        {
            async enter() -> Lease
            {
                return Lease { task = work().start() };
            }

            async exit(pos lease: Lease) {}
        }

        async func caller(pos resource: Resource)
        {
            with _ = resource {};
        }
        "#,
    );

    let key = source_function_body_key(&compilation, "caller");
    let storage = compilation.storage_plan(key.clone()).expect("fixture storage plan");
    let storage = storage.value();

    let (capability, expression) = storage
        .identity_entries()
        .find_map(|(identity, record)| match record {
            bray_bound_tree::StorageIdentity::ScopedCapability { expression, .. } => Some((identity, expression)),
            _ => None,
        })
        .expect("with binds the owned lease capability");

    let access = storage.root_access(capability).expect("lease capability has a root access");
    let ty = storage.storage_type(capability).expect("lease capability has a type");

    let checked = compilation.storage_flow(key.clone()).expect("fixture reached cleanup");

    assert!(!checked.diagnostics().has_errors(), "{:?}", checked.diagnostics());

    let plans = checked
        .value()
        .exits()
        .iter()
        .filter(|plan| plan.scoped_exit() == Some(expression))
        .collect::<Vec<_>>();

    assert!(!plans.is_empty());

    let committed = plans
        .iter()
        .find(|plan| plan.exit() == expression.into())
        .expect("cancellation after entry completion owns the acquired capability");

    assert_eq!(committed.cancellation_broadcast(), &[access]);

    for plan in plans {
        assert_eq!(plan.cancellation_broadcast(), &[access]);
        assert!(!plan.lifecycle_resolution().contains(&access), "exit consumes the capability");
    }

    let lowered = compilation
        .lowered_unit(key)
        .expect("fixture lowers with its selected lifecycle");

    assert!(!lowered.diagnostics().has_errors(), "{:?}", lowered.diagnostics());

    let mir = lowered_mir(&lowered);

    assert!(mir.operations().iter().any(|operation| matches!(operation.kind(),
        MirOperationKind::Cleanup { phase: bray_ir::MirCleanupPhase::TaskCancellation, place, .. }
            if mir.storage(place.storage()).is_some_and(|storage| storage.ty() == ty)
    )));
}

#[test]
fn scoped_exit_panic_broadcasts_only_for_newly_exited_owners() {
    use bray_ir::{MirAsyncOperation, MirBlockKind, MirCallTarget, MirCleanupPhase, MirOutgoingOwner, MirStorageKind};

    for (outer, extra_broadcasts) in [("", 0), ("let outer = child().start();", 1)] {
        let compilation = compilation(&format!(
            r#"
            module app;
            struct Resource {{
                enter() -> bool {{ return true; }}
                exit(pos acquired: bool) -> Result<unit, bool> {{
                    if acquired {{ panic("exit"); }}
                    return Ok(unit);
                }}
            }}
            async func child() -> u8 {{ return 7; }}
            async func caller() {{
                {outer}
                let resource = Resource {{}};
                _ = with _ = resource {{
                    let task = child().start();
                    yield unit;
                }};
            }}
        "#
        ));

        let key = source_function_body_key(&compilation, "caller");
        let lowered = compilation.lowered_unit(key).expect("fixture lowers checked cleanup");

        assert!(!lowered.diagnostics().has_errors(), "{:?}", lowered.diagnostics());

        let mir = lowered_mir(&lowered);

        let operations = |id| {
            mir.block(id)
                .into_iter()
                .flat_map(bray_ir::MirBlock::operations)
                .filter_map(|operation| mir.operation(*operation))
        };

        let started = mir
            .blocks()
            .iter()
            .rev()
            .find(|block| {
                block.operations().iter().filter_map(|id| mir.operation(*id)).any(|operation| {
                    matches!(operation.kind(), MirOperationKind::Async(MirAsyncOperation::StartTask { .. }))
                })
            })
            .expect("fixture starts a child inside the scope");

        let MirTerminatorKind::CheckCallOutcome { completed, .. } = started.terminator().kind() else {
            panic!("the task is owned only after start succeeds");
        };

        let broadcasts = |id| {
            operations(id).filter_map(|operation| match operation.kind() {
                MirOperationKind::Cleanup {
                    phase: MirCleanupPhase::TaskCancellation, place, ..
                } if mir
                    .storage(place.storage())
                    .is_some_and(|storage| storage.kind() == &MirStorageKind::Local) =>
                {
                    Some(place.storage())
                }
                _ => None,
            })
        };

        let invokes_exit = |id| {
            operations(id).any(|operation| matches!(
            operation.kind(),
            MirOperationKind::Call(call) if matches!(call.target(), MirCallTarget::Direct(target)
                if target.instance().definition().callable_symbol().kind() == bray_symbols::SymbolKind::ScopeExit)
        ))
        };

        let mut pending = std::collections::VecDeque::from([completed.target()]);
        let mut visited = BTreeSet::new();
        let mut issued = BTreeSet::new();
        let mut lifecycle = Vec::new();

        while let Some(id) = pending.pop_front() {
            if !visited.insert(id) {
                continue;
            }

            let block = mir.block(id).expect("cleanup successor belongs to its fixture");

            if block.kind() == MirBlockKind::LifecycleResolution {
                lifecycle.push(id);
                continue;
            }

            issued.extend(broadcasts(id));
            block.terminator().kind().for_each_successor(|target| pending.push_back(target));
        }

        assert_eq!(issued.len(), 1, "ordinary exit broadcasts to the inner child");
        assert_eq!(lifecycle.len(), 1, "broadcast completes before the first lifecycle action");

        pending.extend(lifecycle);
        visited.clear();

        let panicked = loop {
            let id = pending.pop_front().expect("ordinary cleanup reaches its scoped exit");

            if !visited.insert(id) {
                continue;
            }

            let block = mir.block(id).expect("cleanup successor belongs to its fixture");

            if invokes_exit(id) {
                let MirTerminatorKind::CheckCallOutcome { panicked: edge, .. } = block.terminator().kind() else {
                    panic!("the scoped exit publishes a panic edge");
                };

                break edge.target();
            }

            block.terminator().kind().for_each_successor(|target| pending.push_back(target));
        };

        pending.clear();
        pending.push_back(panicked);
        visited.clear();

        // A retained broadcast entry belongs to a separate frame command.
        while let Some(id) = pending.pop_front() {
            if visited.insert(id) {
                mir.block(id)
                    .expect("panic continuation stays in its unit")
                    .terminator()
                    .kind()
                    .for_each_successor(|target| pending.push_back(target));
            }
        }

        assert!(
            !visited.iter().copied().any(invokes_exit),
            "the panic cannot invoke the scoped exit again"
        );

        let discharges = visited.iter().copied().flat_map(operations).filter(|operation| matches!(
            operation.kind(), MirOperationKind::DischargeOutgoing { owner: MirOutgoingOwner::Invocation { selection, .. }, .. }
                if selection.reference().instance().definition().callable_symbol().kind() == bray_symbols::SymbolKind::ScopeExit
        )).count();

        assert_eq!(discharges, 1, "the failed exit releases its admitted backing");

        let remaining = visited.into_iter().flat_map(broadcasts).collect::<BTreeSet<_>>();

        assert!(
            issued.is_disjoint(&remaining),
            "the panic cannot repeat an issued request: {issued:?} vs {remaining:?}"
        );

        assert_eq!(
            remaining.len(),
            extra_broadcasts,
            "the panic broadcasts to the newly exited outer child: {remaining:?}"
        );
    }
}

#[test]
fn scoped_backing_rejection_reaches_the_catch_before_entering_the_scope() {
    for exit in [
        "async exit(pos lease: bool) {}",
        "exit(pos lease: bool) -> Result<unit, i32> { return Ok(unit); }",
    ] {
        let source = format!(
            r#"
        module app;

        struct Resource {{}}
        impl Resource {{
            enter() -> bool {{ return true; }}
            {exit}
        }}

        async func caller(pos resource: Resource) -> Result<i32, PanicReport> {{
            return catch {{
                let outcome = with _ = resource {{ yield 7; }};
                yield 9;
            }};
        }}
    "#
        );

        let compilation = compilation(&source);

        let key = source_function_body_key(&compilation, "caller");

        let selections = compilation
            .semantic_selections(key.clone())
            .expect("scoped use selects its entry");

        let scoped = selections
            .value()
            .entries()
            .iter()
            .find_map(|entry| match entry.selection() {
                bray_bound_tree::SemanticSelection::ScopedUse(scoped) => Some(scoped),
                _ => None,
            })
            .expect("fixture has one scoped use");

        let expression = scoped.expression();

        let storage = compilation
            .storage_flow(key.clone())
            .expect("scope publishes its reached exits");

        assert!(!storage.value().invocation_can_fail(
            bray_bound_tree::BoundExecutionSite::ScopedEnter(expression),
            bray_symbols::DependencyFailureKind::Panic
        ));

        assert!(storage.value().exits().iter().any(|exit| exit.exit() == expression.into()));

        let lowered = compilation.lowered_unit(key).expect("backing rejection has checked cleanup");
        let mir = lowered_mir(&lowered);

        let reservation = mir
            .blocks()
            .iter()
            .find(|block| {
                block.operations().iter().filter_map(|id| mir.operation(*id)).any(|operation| matches!(operation.kind(),
                MirOperationKind::AdmitOutgoing { owner: bray_ir::MirOutgoingOwner::Invocation {
                    selection, result,
                }, .. } if selection.reference().instance() == scoped.exit().0 && *result == scoped.exit_result()
            ))
            })
            .expect("the exit factory reserves backing before entry");

        let MirTerminatorKind::CheckCallOutcome { panicked, .. } = reservation.terminator().kind() else {
            panic!("reservation must route an allocation panic");
        };

        let result = compilation
            .available_compiler_known_symbols()
            .result_representation()
            .expect("fixture has the Result representation");

        let reached = bray_ir::reachable_blocks(mir, [panicked.target()], &Default::default());

        let operations = reached
            .iter()
            .filter_map(|id| mir.block(*id))
            .flat_map(|block| block.operations())
            .filter_map(|id| mir.operation(*id));

        assert!(operations.clone().any(|operation| matches!(operation.kind(),
            MirOperationKind::Construct(construction)
                if construction.target() == bray_bound_tree::ConstructionTarget::UnionVariant(result.error_variant())
        )), "the enclosing catch owns the reservation panic");

        assert!(!operations.clone().any(|operation| matches!(operation.kind(),
            MirOperationKind::Call(call) if matches!(call.target(), bray_ir::MirCallTarget::Direct(target)
                if matches!(target.instance().definition().callable_symbol(), bray_symbols::CallableSymbolId::ScopeEnter(_)))
        )), "reservation rejection precedes invocation of the entry");
    }
}

#[test]
fn cancelled_scoped_entry_cleans_the_committed_error_without_running_exit() {
    let compilation = compilation(
        r#"
        module app;
        async func work() {}
        struct Failure { child: Task<unit>; }
        struct Resource {}

        impl Resource {
            async enter() -> Result<bool, Failure> borrows() {
                return Error(Failure { child = work().start() });
            }

            async exit(pos lease: bool) {}
        }

        async func caller(pos resource: Resource) -> Result<i32, Failure> {
            return with lease = resource { yield 7; };
        }
    "#,
    );

    let key = source_function_body_key(&compilation, "caller");

    let selected = compilation
        .semantic_selections(key.clone())
        .expect("scope has a selected entry");

    let expression = selected
        .value()
        .entries()
        .iter()
        .find_map(|entry| match entry.selection() {
            bray_bound_tree::SemanticSelection::ScopedUse(scoped) => Some(scoped.expression()),
            _ => None,
        })
        .expect("fixture has one scoped use");

    let storage = compilation
        .storage_plan(key.clone())
        .expect("scoped error has a planned result");

    let region = storage.value().value_slot(expression).expect("scoped error has a slot");
    let result = storage.value().storage_type(region).expect("scoped result has a type");
    let lowered = compilation.lowered_unit(key).expect("committed scoped error lowers");
    let mir = lowered_mir(&lowered);

    let (owner, cancelled) = mir
        .blocks()
        .iter()
        .find_map(|block| {
            let MirTerminatorKind::Branch { then_edge, .. } = block.terminator().kind() else {
                return None;
            };

            let mut operations = block.operations().iter().filter_map(|id| mir.operation(*id));

            let owner = operations.find_map(|operation| match operation.kind() {
                MirOperationKind::Store { destination, .. } if destination.ty() == result => Some(destination),
                _ => None,
            })?;

            operations
                .any(|operation| {
                    matches!(
                        operation.kind(),
                        MirOperationKind::Async(bray_ir::MirAsyncOperation::ObserveFrameCancellation)
                    )
                })
                .then_some((owner, then_edge.target()))
        })
        .expect("the Error value takes ownership before the cancellation poll");

    let cancelled = mir.block(cancelled).expect("the cancellation poll has a rejection block");

    let MirTerminatorKind::CancelCurrentRun { cleanup } = cancelled.terminator().kind() else {
        panic!("cancellation after acquiring Error must leave the current run");
    };

    let reached = bray_ir::reachable_blocks(mir, [cleanup.edge().target()], &Default::default());

    let operations = reached
        .iter()
        .filter_map(|id| mir.block(*id))
        .flat_map(|block| block.operations())
        .filter_map(|id| mir.operation(*id));

    for expected in [
        bray_ir::MirCleanupPhase::TaskCancellation,
        bray_ir::MirCleanupPhase::LifecycleResolution,
    ] {
        assert!(operations.clone().any(|operation| matches!(operation.kind(),
            MirOperationKind::Cleanup { phase, place, .. } if *phase == expected && place.storage() == owner.storage()
        )), "committed Error must own cleanup in {expected:?}");
    }

    assert!(!operations.clone().any(|operation| matches!(operation.kind(),
        MirOperationKind::Call(call)
        | MirOperationKind::Async(bray_ir::MirAsyncOperation::CreateFrame {
            initializer: bray_ir::MirFrameInitializer::Callable(call), ..
        }) if matches!(call.target(), bray_ir::MirCallTarget::Direct(target)
            if matches!(target.instance().definition().callable_symbol(), bray_symbols::CallableSymbolId::ScopeExit(_)))
    )), "an Error from entry cannot acquire a scope exit invocation");
}

#[test]
fn frame_broadcast_visits_captures_during_shielded_scoped_exit() {
    let compilation = compilation(
        r#"
        module app;
        struct Resource {}
        impl Resource {
            enter() -> bool { return true; }
            async exit(pos lease: bool) {}
        }
        async func caller(pos task: Task<unit>, pos resource: Resource) -> bool {
            return with lease = resource { yield lease; };
        }
    "#,
    );

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:?}",
        compilation.check_diagnostics()
    );

    let key = source_function_body_key(&compilation, "caller");

    let lowered = compilation.lowered_unit(key).expect("fixture callable must lower successfully");

    let mir = lowered_mir(&lowered);

    assert_eq!(mir.validate(), Ok(()), "broadcast callbacks must satisfy MIR contracts");

    let frame = mir.frame_descriptor().expect("fixture `frame_descriptor` call must succeed");

    assert!(frame.states().len() > 1);

    let mut shielded = false;

    for block in mir.blocks() {
        let MirTerminatorKind::Suspend { resume_state, cancellation, .. } = block.terminator().kind() else {
            continue;
        };

        if matches!(
            mir.block(cancellation.edge().target())
                .expect("fixture MIR block must exist")
                .terminator()
                .kind(),
            MirTerminatorKind::Unreachable
        ) {
            shielded = true;

            let state = &frame.states()
                [usize::try_from(resume_state.raw()).expect("fixture value must fit the requested representation")];

            let cancels_task = bray_ir::reachable_blocks(mir, [state.retention().broadcast()], &Default::default())
                .into_iter()
                .flat_map(|block| mir.block(block).expect("fixture MIR block must exist").operations())
                .any(|operation| {
                    matches!(
                        mir.operation(*operation).expect("fixture MIR operation must exist").kind(),
                        MirOperationKind::Cleanup { phase: bray_ir::MirCleanupPhase::TaskCancellation, place, .. }
                            if matches!(
                                mir.storage(place.storage()).expect("fixture MIR storage must exist").kind(),
                                bray_ir::MirStorageKind::Parameter(0)
                            )
                    )
                });

            assert!(
                cancels_task,
                "cancelling the suspended exit reaches the task the caller still owns"
            );

            let entry = mir.block(state.entry()).expect("fixture MIR block must exist");

            assert!(
                !entry.operations().iter().any(|operation| matches!(
                    mir.operation(*operation).expect("fixture MIR operation must exist").kind(),
                    MirOperationKind::Async(bray_ir::MirAsyncOperation::ObserveFrameCancellation)
                )),
                "a shielded exit resumes its pending continuation even if cancellation started cleanup"
            );
        }
    }

    assert!(shielded);

    for state in frame.states() {
        let mut pending = vec![state.retention().broadcast()];
        let mut seen = BTreeSet::new();
        let mut broadcasts_task = false;

        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }

            assert_ne!(id, state.entry(), "broadcast does not resume the frame");

            let block = mir.block(id).expect("fixture MIR block must exist");

            assert!(!matches!(
                block.terminator().kind(),
                MirTerminatorKind::Suspend { .. } | MirTerminatorKind::Unreachable
            ));

            for id in block.operations() {
                if let MirOperationKind::Cleanup { phase, place, .. } =
                    mir.operation(*id).expect("fixture MIR operation must exist").kind()
                {
                    assert_eq!(*phase, bray_ir::MirCleanupPhase::TaskCancellation);

                    broadcasts_task |= matches!(
                        mir.storage(place.storage())
                            .expect("fixture `storage` call must succeed")
                            .kind(),
                        bray_ir::MirStorageKind::Parameter(0)
                    );
                }

                if let MirOperationKind::Store { destination, .. } =
                    mir.operation(*id).expect("fixture MIR operation must exist").kind()
                {
                    assert!(
                        matches!(
                            mir.storage(destination.storage())
                                .expect("fixture `storage` call must succeed")
                                .kind(),
                            bray_ir::MirStorageKind::BroadcastLocal
                        ),
                        "broadcast preserves the suspended frame's pending state"
                    );
                }
            }

            block.terminator().kind().for_each_successor(|next| pending.push(next));
        }

        assert!(
            broadcasts_task,
            "state {} must broadcast its retained task",
            state.state().raw()
        );
    }
}

#[test]
fn frames_without_cancellation_obligations_have_empty_broadcasts() {
    let compilation = compilation("module app; async func caller() -> bool { return true; }");

    assert!(!compilation.check_diagnostics().has_errors());

    let lowered = crate::test_support::source_function_lowering(&compilation, "caller");

    let mir = lowered_mir(&lowered);

    assert_eq!(mir.validate(), Ok(()));

    for state in mir
        .frame_descriptor()
        .expect("fixture `frame_descriptor` call must succeed")
        .states()
    {
        let block = mir.block(state.retention().broadcast()).expect("fixture MIR block must exist");

        assert!(block.operations().is_empty());

        assert!(matches!(block.terminator().kind(), MirTerminatorKind::Return { value: None }));
    }

    assert!(
        !mir.storages()
            .iter()
            .any(|storage| matches!(storage.kind(), bray_ir::MirStorageKind::BroadcastLocal))
    );
}

#[test]
fn ordinary_finalizers_keep_selected_execution_in_the_enclosing_cleanup() {
    for (execution, awaiting) in [("", ""), ("async ", "await ")] {
        let source = format!(
            r#"
            module app;

            extern {execution}func pause();

            {execution}func caller(pos owner: Owner, pos fail: bool)
            {{
                if fail
                {{
                    panic("body");
                }}
            }}

            struct Owner
            {{
                mut touched: bool;

                {execution}finalize()
                {{
                    {awaiting}pause();
                    self.touched = true;
                }}
            }}
            "#
        );

        let compilation = compilation(&source);

        assert!(
            !compilation.check_diagnostics().has_errors(),
            "{source}: {:?}",
            compilation.check_diagnostics()
        );

        let key = source_function_body_key(&compilation, "caller");
        let lowered = compilation.lowered_unit(key).expect("fixture callable must lower successfully");
        let mir = lowered_mir(&lowered);

        assert_eq!(mir.validate(), Ok(()), "{source}");

        let owner = mir
            .storages_with_ids()
            .find(|(_, storage)| matches!(storage.kind(), bray_ir::MirStorageKind::Parameter(0)))
            .map(|(id, _)| id)
            .expect("`owner` has its parameter storage");

        // The normal and the panicking exit both resolve the owner, whose lifecycle helper runs the finalizer. An
        // async finalizer suspends inside the enclosing frame, so its cleanup retains that frame.
        let retained = lifecycle_resolutions(mir, owner);

        assert!(retained.len() >= 2, "{source}: {mir:?}");

        assert!(
            retained.iter().all(|retained| *retained == !execution.is_empty()),
            "{source}: {mir:?}"
        );
    }
}

/// Returns, for each lifecycle resolution of the whole `owner` in `mir`, whether its collection retains the enclosing
/// frame.
fn lifecycle_resolutions(mir: &bray_ir::MirUnit, owner: bray_ir::MirStorageId) -> Vec<bool> {
    mir.operations()
        .iter()
        .filter_map(|operation| match operation.kind() {
            MirOperationKind::Cleanup {
                phase: bray_ir::MirCleanupPhase::LifecycleResolution,
                place,
                collection,
            } if place.storage() == owner && place.projections().is_empty() => {
                Some(collection.as_ref().is_some_and(|collection| collection.retention().is_some()))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn ordinary_async_finalizers_suspend_with_live_owner_guards() {
    let compilation = compilation(
        r#"
        module app;

        extern async func pause();

        async func caller(pos owner: Owner) -> u32
        {
            return 7;
        }

        struct Owner
        {
            mut pending: Task<unit>;

            async finalize()
            {
                self.pending = pause().start();
                await pause();
            }
        }
    "#,
    );

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:?}",
        compilation.check_diagnostics()
    );

    let key = source_function_body_key(&compilation, "caller");

    let checked = compilation
        .async_analysis(key.clone())
        .expect("fixture callable must complete async analysis");

    assert!(
        checked
            .value()
            .suspensions()
            .iter()
            .any(|point| point.kind() == bray_bound_tree::AsyncSuspensionKind::Cleanup)
    );

    let lowered = compilation.lowered_unit(key).expect("fixture callable must lower successfully");

    let mir = lowered_mir(&lowered);

    assert_eq!(
        mir.validate(),
        Ok(()),
        "ordinary async cleanup must obey MIR ownership and suspension contracts"
    );

    let retained = mir
        .operations()
        .iter()
        .filter_map(|operation| {
            if !matches!(operation.kind(), MirOperationKind::Quiesce { .. }) {
                return None;
            }

            operation
                .kind()
                .cleanup_collection()
                .and_then(|collection| collection.retention())
        })
        .collect::<Vec<_>>();

    assert!(
        !retained.is_empty(),
        "failed finalizer quiescence preserves its checked continuation"
    );

    for retention in retained {
        assert!(
            mir.frame_descriptor()
                .expect("fixture `frame_descriptor` call must succeed")
                .states()
                .iter()
                .any(|state| state.retention() == retention.as_ref()),
            "generated quiescence reuses the selected source continuation without reproof"
        );
    }

    let (reconstructed, _) =
        bray_ir::reconstruct_reachable(bray_mir_construction::MirConstructionCapability::obtain(), mir)
            .expect("fixture `bray_ir::reconstruct_reachable` call must succeed");

    assert_eq!(reconstructed.validate(), Ok(()));

    let owner = mir
        .storages_with_ids()
        .find(|(_, storage)| matches!(storage.kind(), bray_ir::MirStorageKind::Parameter(0)))
        .map(|(id, _)| id)
        .expect("`owner` has its parameter storage");

    // The owner's lifecycle helper drives the async finalizer in the enclosing frame, so its cleanup retains it.
    let resolutions = lifecycle_resolutions(mir, owner);

    assert!(
        !resolutions.is_empty() && resolutions.iter().all(|retained| *retained),
        "{mir:?}"
    );
}

#[test]
fn async_finalization_composes_with_local_owner_transitions() {
    for body in [
        "let owner = Owner { value = 1 }; return 7;",
        "Owner { value = 1 }; return 7;",
        "let owner = Owner { value = 1 }; if choice { return 7; } return 8;",
        "let first = Owner { value = 1 }; let second = first; return 7;",
        "let mut owner = Owner { value = 1 }; owner = Owner { value = 2 }; return 7;",
    ] {
        let compilation = compilation(&format!(
            r#"
            module app;
            extern async func pause();
            async func caller(pos choice: bool) -> u32
            {{
                {body}
            }}
            struct Owner
            {{
                value: u32;
                async finalize()
                {{
                    await pause();
                }}
            }}
        "#
        ));

        assert!(
            !compilation.check_diagnostics().has_errors(),
            "{body}: {:?}",
            compilation.check_diagnostics()
        );

        let lowered = crate::test_support::source_function_lowering(&compilation, "caller");

        let mir = lowered_mir(&lowered);

        assert_eq!(mir.validate(), Ok(()), "{body}: cleanup composition must retain valid MIR");

        // Each owner that ends resolves through its lifecycle helper, which runs the async finalizer in the
        // enclosing frame.
        assert!(
            mir.operations().iter().any(|operation| matches!(
                operation.kind(),
                MirOperationKind::Cleanup {
                    phase: bray_ir::MirCleanupPhase::LifecycleResolution,
                    collection: Some(collection),
                    ..
                } if collection.retention().is_some()
            )),
            "{body}: an ending owner's async finalizer runs in the enclosing frame"
        );
    }
}

#[test]
fn failed_later_inputs_await_initialized_temporary_finalizers() {
    for invocation in [
        "await accept(Owner { value = 1 });",
        "await accept(Owner { value = 1 }, number = rejected());",
        "await accept(Owner { value = 1 }, number = { let input = rejected(); yield input; });",
    ] {
        let source = r#"
        module app;
        extern async func pause();
        func rejected() -> u32 { panic("later input"); }
        struct Owner
        {
            value: u32;
            async finalize() { await pause(); }
        }
        async func accept(pos owner: Owner, number: u32 = rejected()) {}
        async func caller()
        {
            INVOCATION
        }
    "#
        .replace("INVOCATION", invocation);

        let application = compilation(&source);

        assert!(
            !application.check_diagnostics().has_errors(),
            "{:?}",
            application.check_diagnostics()
        );

        let lowered = crate::test_support::source_function_lowering(&application, "caller");

        let mir = lowered_mir(&lowered);

        assert_eq!(mir.validate(), Ok(()));

        let failed = mir
            .blocks()
            .iter()
            .find_map(|block| {
                let operation = block.operations().last().and_then(|id| mir.operation(*id))?;

                if !matches!(operation.kind(), MirOperationKind::Call(call)
            if matches!(call.result(), bray_bound_tree::BoundCallResult::Immediate(_)))
                {
                    return None;
                }

                match block.terminator().kind() {
                    MirTerminatorKind::CheckCallOutcome { panicked, .. } => Some(panicked.target()),
                    _ => None,
                }
            })
            .expect("evaluated later input retains its panic edge");

        let mut pending = vec![failed];
        let mut seen = BTreeSet::new();
        let mut finalized = false;

        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }

            let block = mir.block(id).expect("fixture MIR block must exist");

            finalized |= block.operations().iter().any(|id| {
                let operation = mir.operation(*id).expect("fixture `iter` call must succeed").kind();

                matches!(
                    operation,
                    MirOperationKind::Cleanup {
                        phase: bray_ir::MirCleanupPhase::LifecycleResolution,
                        ..
                    }
                ) && operation
                    .cleanup_collection()
                    .is_some_and(|collection| collection.retention().is_some())
            });

            block.terminator().kind().for_each_successor(|target| pending.push(target));
        }

        assert!(
            finalized,
            "failed later input must end the initialized input by a cleanup that can await its finalizer"
        );
    }
}

#[test]
fn unconsumed_frame_results_await_their_finalizers() {
    let application = compilation(
        r#"
        module app;
        extern async func pause();
        struct Owner
        {
            pending: Task<unit>;
            async finalize() { await pause(); }
        }
        async func caller(pos pending: Task<unit>) -> Owner
        {
            return Owner { pending = pending };
        }
    "#,
    );

    assert!(
        !application.check_diagnostics().has_errors(),
        "{:?}",
        application.check_diagnostics()
    );

    let lowered = crate::test_support::source_function_lowering(&application, "caller");

    let mir = lowered_mir(&lowered);

    assert_eq!(mir.validate(), Ok(()));

    let suspended = mir
        .blocks()
        .iter()
        .filter_map(|block| match block.terminator().kind() {
            MirTerminatorKind::Suspend { resume_state, .. } => Some(*resume_state),
            _ => None,
        })
        .collect::<Vec<_>>();

    assert!(
        !suspended.is_empty(),
        "unconsumed completion cleanup must drive the result's finalizer"
    );

    for resume in suspended {
        let state = mir
            .frame_descriptor()
            .expect("fixture `frame_descriptor` call must succeed")
            .states()
            .iter()
            .find(|state| state.state() == resume)
            .expect("fixture lookup must find its expected value");

        assert!(state.retention().is_completion_cleanup());

        let broadcast = mir.block(state.retention().broadcast()).expect("fixture MIR block must exist");

        assert!(
            broadcast.operations().iter().any(|id| matches!(
                mir.operation(*id).expect("fixture MIR operation must exist").kind(),
                MirOperationKind::Cleanup {
                    phase: bray_ir::MirCleanupPhase::TaskCancellation,
                    ..
                }
            )),
            "suspended completion cleanup must still broadcast to its owned tasks"
        );
    }
}

#[test]
fn temporary_and_unconsumed_results_reuse_unconditional_completion() {
    for (finalizer, input_completed, result_completed) in [
        ("async finalize() executes(pure, total) {}", true, true),
        (
            "async finalize() when(self.ready) { executes(pure, total) } { if !self.ready { panic(\"unfinished\"); } }",
            // The body check knows that the owner is ready. Lowering ends the result without it.
            true,
            false,
        ),
        ("async finalize() executes(total) { self.ready = false; }", false, false),
        (
            "async finalize() -> Result<unit, bool> executes(pure, total) { return Error(true); }",
            false,
            false,
        ),
    ] {
        let source = format!(
            r#"
            module app;
            struct Owner
            {{
                mut ready: bool;
                {finalizer}
            }}
            func rejected() -> u32 {{ panic("rejected"); }}
            async func accept(pos owner: Owner, pos number: u32 = rejected()) {{ panic("abnormal exit"); }}
            async func input() {{ await accept(Owner {{ ready = true }}); }}
            async func result() -> Owner {{ return Owner {{ ready = true }}; }}
        "#
        );

        let application = compilation(&source);

        assert!(
            !application.check_diagnostics().has_errors(),
            "{source}: {:?}",
            application.check_diagnostics()
        );

        for (name, completed) in [("input", input_completed), ("result", result_completed)] {
            let lowered = crate::test_support::source_function_lowering(&application, name);

            let mir = lowered_mir(&lowered);

            assert_eq!(mir.validate(), Ok(()));

            // The body check ends the input. Lowering ends the result itself.
            let runs_finalizer = mir.operations().iter().any(|operation| {
                if matches!(
                    operation.kind(),
                    MirOperationKind::Cleanup {
                        phase: bray_ir::MirCleanupPhase::LifecycleResolution,
                        ..
                    }
                ) {
                    return true;
                }

                let MirOperationKind::Async(bray_ir::MirAsyncOperation::CreateFrame {
                    initializer: bray_ir::MirFrameInitializer::Callable(call),
                    ..
                }) = operation.kind()
                else {
                    return false;
                };

                matches!(call.target(), bray_ir::MirCallTarget::Direct(callable)
                    if matches!(callable.instance().definition().symbol(), bray_symbols::AnySymbolId::Finalizer(_)))
            });

            assert_eq!(runs_finalizer, !completed, "{name}: {source}");
        }
    }
}

#[test]
fn a_destructor_ends_its_locals_itself_and_leaves_its_receiver_to_the_tail() {
    let source = r#"
        module app;

        struct Child
        {
            finalize() {}
            destruct() {}
        }

        struct Owner
        {
            child: Child;

            destruct()
            {
                let local = Child {};
            }
        }
    "#;

    let compilation = compilation(source);

    // Select the destructor containing the local owner. The empty Child destructor has no such storage.
    let units = compilation
        .declared_unit_keys_for_test()
        .expect("fixture declarations must resolve their units")
        .into_iter()
        .filter(|key| {
            key.kind() == BoundUnitKind::CallableBody
                && key.declared_owner().kind() == bray_symbols::SymbolKind::Destructor
        })
        .map(|key| compilation.lowered_unit(key).expect("fixture callable must lower successfully"))
        .collect::<Vec<_>>();

    let mir = units
        .iter()
        .map(|unit| lowered_mir(unit))
        .find(|mir| mir.cleanup_continuation().is_some())
        .expect("a destructor leaves the parts of its receiver to its owner");

    let continuation = mir.cleanup_continuation().expect("the selected body has a tail");

    let body = mir
        .synchronous_body(bray_mir_construction::MirConstructionCapability::obtain())
        .expect("fixture `synchronous_body` call must succeed");

    assert_eq!(mir.validate(), Ok(()));
    assert_eq!(body.validate(), Ok(()));
    assert!(body.cleanup_continuation().is_none());

    let ends = |unit: &MirUnit, blocks: &BTreeSet<bray_ir::MirBlockId>| {
        blocks
            .iter()
            .flat_map(|block| unit.block(*block).expect("fixture MIR block must exist").operations())
            .filter_map(|operation| {
                match unit.operation(*operation).expect("fixture MIR operation must exist").kind() {
                    MirOperationKind::Destroy { place, .. } | MirOperationKind::Cleanup { place, .. } => {
                        Some(matches!(
                            unit.storage(place.storage()).expect("fixture MIR storage must exist").kind(),
                            bray_ir::MirStorageKind::BorrowedParameter(0)
                        ))
                    }
                    _ => None,
                }
            })
            .collect::<Vec<_>>()
    };

    let source = bray_ir::reachable_blocks(&body, [body.entry()], &BTreeMap::new());

    let receiver = bray_ir::reachable_blocks(mir, [continuation.tail()], &BTreeMap::new());

    let source = ends(&body, &source);
    let receiver = ends(mir, &receiver);

    assert!(!source.is_empty() && source.iter().all(|receiver| !receiver), "{source:?}");

    assert!(
        !receiver.is_empty() && receiver.iter().all(|receiver| *receiver),
        "{receiver:?}"
    );
}

#[test]
fn a_destructor_tells_the_owner_which_parts_of_its_receiver_it_moved_out() {
    let application = compilation(
        r#"
        module app;
        struct Child { finalize() {} }
        struct Owner
        {
            first: Child;
            last: Child;
            mut flag: bool;

            destruct()
            {
                if self.flag
                {
                    let local = self.first;
                }
            }
        }
    "#,
    );

    assert!(
        !application.check_diagnostics().has_errors(),
        "{:?}",
        application.check_diagnostics()
    );

    let lowered = application
        .lowered_unit(destructor_body_key(&application))
        .expect("fixture destructor must lower successfully");

    let mir = lowered_mir(&lowered);

    let continuation = mir
        .cleanup_continuation()
        .expect("the destructor leaves its receiver to its owner");

    let record = continuation.record().expect("the body shares a drop flag with its owner");

    assert_eq!(mir.validate(), Ok(()));

    let body = bray_ir::reachable_blocks(mir, [mir.entry()], &BTreeMap::new());

    let receiver = bray_ir::reachable_blocks(mir, [continuation.tail()], &BTreeMap::new());

    let flags = receiver
        .iter()
        .filter_map(
            |block| match mir.block(*block).expect("fixture MIR block must exist").terminator().kind() {
                MirTerminatorKind::Branch { condition: bray_ir::MirOperand::Copy(flag), .. } => Some(flag),
                _ => None,
            },
        )
        .collect::<Vec<_>>();

    let [flag] = flags[..] else {
        panic!("only the part that may be gone is tested: {flags:?}");
    };

    assert_eq!(flag.storage(), record);

    let clears = |blocks: &BTreeSet<bray_ir::MirBlockId>| {
        blocks
            .iter()
            .flat_map(|block| mir.block(*block).expect("fixture MIR block must exist").operations())
            .filter(|operation| {
                matches!(
                    mir.operation(**operation).expect("fixture MIR operation must exist").kind(),
                    MirOperationKind::Store {
                        destination,
                        value: bray_ir::MirOperand::Immediate { value: bray_ir::MirImmediateValue::Boolean(false), .. },
                        ..
                    } if destination == flag
                )
            })
            .count()
    };

    assert_eq!(clears(&body), 1, "the body clears the flag where it moves the part out");
}

/// Returns the places below a body's first parameter whose values the body may end.
fn ended_parameter_places(mir: &MirUnit) -> HashSet<Vec<bray_ir::MirProjectionKind>> {
    bray_ir::reachable_blocks(mir, [mir.entry()], &BTreeMap::new())
        .iter()
        .flat_map(|block| mir.block(*block).expect("fixture MIR block must exist").operations())
        .filter_map(
            |operation| match mir.operation(*operation).expect("fixture MIR operation must exist").kind() {
                MirOperationKind::Destroy { place, .. }
                | MirOperationKind::Cleanup {
                    phase: bray_ir::MirCleanupPhase::LifecycleResolution,
                    place,
                    ..
                } if *mir.storage(place.storage()).expect("fixture MIR storage must exist").kind()
                    == bray_ir::MirStorageKind::Parameter(0) =>
                {
                    Some(place.projections().iter().map(|projection| projection.kind().clone()).collect())
                }
                _ => None,
            },
        )
        .collect()
}

#[test]
fn a_value_that_leaves_its_owner_ends_only_at_its_new_one() {
    let application = compilation(
        r#"
        trusted module app;
        using core.memory;
        struct Child { destruct() {} }
        struct Owner
        {
            mut first: Child;
            last: Child;
            count: u64;
        }

        func keep(pos owner: Owner) {}

        func widen(pos owner: Owner)
        {
            let optional: Owner? = owner;
        }

        func visit(pos owner: Child)
        {
            let owners =
            {
                each number in 0..2
                {
                    yield Child {};
                }
            };

            for taken in move owners {}
        }

        func read_count(pos owner: Owner) -> u64
        {
            let count: u64 = owner.count;

            return count;
        }

        func discard(pos owner: Owner)
        {
            _ = owner;
        }

        trusted func read_first(pos owner: Owner) -> Child
            uses(raw_memory)
        {
            let pointer = core.memory.address_of<Child>(&owner.first);

            return trusted core.memory.read<Child>(pointer);
        }

        trusted func replace_first(pos mut owner: Owner, pos child: Child) -> Child
            uses(raw_memory, unchecked_init)
        {
            let pointer = core.memory.address_of_mut<Child>(&mut owner.first);
            let first = trusted core.memory.read<Child>(pointer);

            trusted core.memory.write<Child>(pointer, child);

            return first;
        }
    "#,
    );

    let ended = |name: &str| {
        let lowered = crate::test_support::source_function_lowering(&application, name);

        assert!(!lowered.diagnostics().has_errors(), "{name}: {lowered:#?}");

        ended_parameter_places(lowered_mir(&lowered))
    };

    let whole = ended("keep");
    let rest = ended("read_first");

    assert_eq!(whole, HashSet::from([Vec::new()]), "an owner that nothing leaves ends whole");
    assert_eq!(ended("read_count"), whole, "a copy leaves the owner whole");
    assert_eq!(ended("widen"), HashSet::new(), "the nullable value ends the value it took");
    assert_eq!(ended("visit"), whole, "only the cursor ends the collection that the loop took");
    assert_eq!(ended("discard"), HashSet::new(), "the discard ends the value it took");
    assert_eq!(rest.len(), 1, "only the part that stayed ends: {rest:?}");
    assert!(rest.iter().all(|place| place.len() == 1), "{rest:?}");
    assert_eq!(ended("replace_first"), whole, "a raw write gives the part a value again");
}

#[test]
fn an_interrupted_array_ends_its_finished_elements_once() {
    let application = compilation(
        r#"
        module app;
        struct Child { destruct() {} }

        func build()
        {
            let children: [Child; 3] = [
                each item in 0..3
                {
                    if item == 2
                    {
                        panic("stop");
                    }

                    yield Child {};
                }
            ];
        }
    "#,
    );

    let lowered = crate::test_support::source_function_lowering(&application, "build");

    assert!(!lowered.diagnostics().has_errors(), "{lowered:#?}");

    let mir = lowered_mir(&lowered);

    let ends = mir
        .blocks_with_ids()
        .filter(|(_, block)| {
            block.operations().iter().any(|operation| {
                let operation = mir.operation(*operation).expect("fixture MIR operation must exist");

                matches!(
                    operation.kind(),
                    MirOperationKind::Cleanup {
                        phase: bray_ir::MirCleanupPhase::LifecycleResolution,
                        place,
                        ..
                    } if !place.projections().is_empty()
                )
            })
        })
        .map(|(block, _)| block)
        .collect::<HashSet<_>>();

    assert!(!ends.is_empty(), "the panic ends the finished elements: {mir:#?}");

    for end in &ends {
        let later = bray_ir::reachable_blocks(mir, [*end], &BTreeMap::new());

        assert!(
            later.iter().all(|block| block == end || !ends.contains(block)),
            "a second loop ends the elements again: {mir:#?}"
        );
    }
}

#[test]
fn inactive_future_cleanup_composes_without_result_storage() {
    for body in [
        "let pending = child();",
        "child();",
        "let mut pending = child(); pending = child();",
        "let pending = child(); if choice { return; }",
    ] {
        let compilation = compilation(&format!(
            r#"
            module app;
            struct Large
            {{
                values: [u64; 1024];
            }}

            extern async func child() -> Large;

            async func caller(pos choice: bool)
            {{
                {body}
            }}
        "#
        ));

        assert!(
            !compilation.check_diagnostics().has_errors(),
            "{:?}",
            compilation.check_diagnostics()
        );

        let key = source_function_body_key(&compilation, "caller");

        let checked = compilation
            .async_analysis(key.clone())
            .expect("fixture callable must complete async analysis");

        assert!(
            checked
                .value()
                .suspensions()
                .iter()
                .any(|point| point.kind() == bray_bound_tree::AsyncSuspensionKind::Cleanup),
            "inactive ownership end: {body}"
        );

        let lowered = compilation.lowered_unit(key).expect("fixture callable must lower successfully");

        let mir = lowered_mir(&lowered);

        assert_eq!(mir.validate(), Ok(()), "inactive ownership end: {body}");

        let mut composed = 0;
        let mut committed = 0;
        let mut resolved = 0;

        for operation in mir.operations() {
            match operation.kind() {
                MirOperationKind::Async(bray_ir::MirAsyncOperation::ComposeAwaitedFrame { composition, .. }) => {
                    assert!(
                        *composition == bray_ir::MirFrameComposition::Abandon,
                        "discarded future has no result destination"
                    );

                    composed += 1;
                }
                MirOperationKind::Async(bray_ir::MirAsyncOperation::CommitAwaitedCompletion { completion, .. }) => {
                    assert!(completion.is_none());
                    assert!(operation.result().is_none());
                    committed += 1;
                }
                // An owner's lifecycle helper abandons its inactive frame in the enclosing frame.
                MirOperationKind::Cleanup {
                    phase: bray_ir::MirCleanupPhase::LifecycleResolution,
                    collection: Some(collection),
                    ..
                } if collection.retention().is_some() => resolved += 1,
                _ => {}
            }
        }

        assert!(composed + resolved > 0, "inactive ownership end: {body}");
        assert_eq!(composed, committed);
    }
}

#[test]
fn destructor_nested_callable_does_not_inherit_receiver_abandonment() {
    let compilation = compilation(
        r#"
        module app;

        struct Child
        {
            finalize() {}
        }

        struct Owner
        {
            child: Child;

            destruct()
            {
                let identity = lambda(pos value: bool) -> bool
                {
                    return value;
                };
                let value = identity(true);
            }
        }
        "#,
    );

    let key = destructor_body_key(&compilation);

    let bound = compilation
        .bound_unit(key.clone())
        .expect("fixture callable must bind successfully");

    let nested = bound
        .value()
        .nested_units()
        .first()
        .expect("fixture sequence must contain its first item")
        .clone();

    for (key, receiver_cleanup) in [(key, true), (nested, false)] {
        let lowered = compilation.lowered_unit(key).expect("fixture callable must lower successfully");

        let mir = lowered_mir(&lowered);

        assert_eq!(
            mir.cleanup_continuation().is_some(),
            receiver_cleanup,
            "only the destructor leaves its receiver to an owner"
        );
    }
}

#[test]
fn returned_error_owns_a_future_extracted_from_a_nullable_binding() {
    let application = compilation(
        r#"
        module app;

        extern async func pause();
        extern func take(pos source: &mut (Future<unit>?)) -> Future<unit>?;

        struct Failure
        {
            value: u64;
            pending: Future<unit>;

            finalize()
            {
                panic("retained error abandons finalization");
            }

            destruct()
            {
            }
        }

        struct Owner
        {
            mut pending: Future<unit>?;

            async finalize() -> Result<unit, Failure>
            {
                await pause();

                let stored: Future<unit>? = take(&mut self.pending);

                match consume stored
                {
                    case ?pending
                    {
                        return Error(
                            Failure
                            {
                                value = 17,
                                pending = pending
                            }
                        );
                    }
                    case none
                    {
                        panic("missing capture");
                    }
                }
            }

            destruct()
            {
            }
        }
        "#,
    );

    assert!(
        !application.check_diagnostics().has_errors(),
        "{:?}",
        application.check_diagnostics()
    );

    let keys = application
        .declared_unit_keys_for_test()
        .expect("fixture declarations must resolve their units");

    let finalizers = keys
        .into_iter()
        .filter(|key| {
            key.kind() == BoundUnitKind::CallableBody
                && key.declared_owner().kind() == bray_symbols::SymbolKind::Finalizer
        })
        .collect::<Vec<_>>();

    assert_eq!(finalizers.len(), 2);

    for key in finalizers {
        let lowered = application.lowered_unit(key).expect("fixture callable must lower successfully");

        assert_eq!(lowered_mir(&lowered).validate(), Ok(()));
    }
}

#[test]
fn destructor_receiver_cleanup_uses_the_consuming_context() {
    for (execution, completed, valid) in [
        ("async ", false, true),
        ("", false, false),
        ("", true, true),
    ] {
        let finalizer = if completed {
            "async finalize() executes(pure, total) {}"
        } else {
            "async finalize() { await pause(); }"
        };

        let application = compilation(&format!(
            r#"
            module app;
            extern async func pause();
            struct Child
            {{
                {finalizer}
            }}
            struct Owner
            {{
                child: Child;
                destruct()
                {{
                }}
            }}
            {execution}func root(pos owner: Owner)
            {{
            }}
        "#
        ));

        if valid {
            assert!(
                !application.check_diagnostics().has_errors(),
                "{:?}",
                application.check_diagnostics()
            );

            let lowered = crate::test_support::source_function_lowering(&application, "root");

            assert_eq!(lowered_mir(&lowered).validate(), Ok(()));
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                application.check_diagnostics(),
                bray_diagnostics::DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable,
            );
        }
    }
}

/// A destructor whose holder owns an inactive `Future` field, consumed by an async root.
const INACTIVE_FUTURE_DESTRUCTOR_TAIL: &str = r#"
module app;

async func body() {}

struct Holder
{
    pending: Future<unit>;

    destruct() {}
}

async func root(pos holder: Holder) {}
"#;

#[test]
fn a_destructor_tail_leaves_how_an_inactive_future_ends_to_the_owner() {
    let application = compilation(INACTIVE_FUTURE_DESTRUCTOR_TAIL);

    assert!(
        !application.check_diagnostics().has_errors(),
        "{:?}",
        application.check_diagnostics()
    );

    let key = destructor_body_key(&application);

    let lowered = application
        .lowered_unit(key)
        .expect("fixture destructor must lower successfully");

    let mir = lowered_mir(&lowered);

    let receiver = mir
        .cleanup_continuation()
        .expect("the destructor leaves its receiver to its owner")
        .receiver();

    // The owner resolves the future in its own way, so the tail only names its end.
    assert!(mir.operations().iter().any(|operation| matches!(
        operation.kind(),
        MirOperationKind::Cleanup {
            phase: bray_ir::MirCleanupPhase::LifecycleResolution,
            place,
            ..
        } if place.storage() == receiver
    )));

    assert!(!mir.operations().iter().any(|operation| matches!(
        operation.kind(),
        MirOperationKind::Destroy { abandoned: Some(_), .. }
            | MirOperationKind::Async(bray_ir::MirAsyncOperation::ResolveInactiveFrame { .. })
    )));
}

#[test]
fn destructor_receiver_inactive_futures_resolve_at_synchronous_ownership_ends() {
    // A generic destructor body cannot collect incidents for a future that
    // its substitution supplies, so only the concrete receiver tail is admitted.
    for (owner, valid) in [("Holder", true), ("Generic<Future<unit>>", false)] {
        let application = compilation(&format!(
            r#"
            module app;
            async func body() {{}}
            struct Holder
            {{
                pending: Future<unit>;
                destruct()
                {{
                }}
            }}
            struct Generic<T>
            {{
                pending: T;
                destruct()
                {{
                }}
            }}
            func main()
            {{
                let owner: {owner} = {{ pending = body() }};
            }}
        "#
        ));

        if valid {
            assert!(
                !application.check_diagnostics().has_errors(),
                "{owner}: {:?}",
                application.check_diagnostics()
            );

            let lowered = crate::test_support::source_function_lowering(&application, "main");

            assert_eq!(lowered_mir(&lowered).validate(), Ok(()));
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                application.check_diagnostics(),
                bray_diagnostics::DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable,
            );
        }
    }
}

#[test]
fn synchronous_bodies_end_only_futures_whose_captured_values_end_without_waiting() {
    for (body, valid) in [
        ("let pending = hold(Plain {});", true),
        ("let pending = hold_waiting(Waiting {});", false),
        ("let pending = forward();", false),
    ] {
        let source = format!(
            r#"
            module app;
            struct Plain {{}}
            struct Waiting {{ async finalize() {{}} }}
            async func hold(pos plain: Plain) {{}}
            async func hold_waiting(pos value: Waiting) {{}}
            func forward() -> Future<unit> {{ return hold(Plain {{}}); }}
            func root()
            {{
                {body}
            }}
        "#
        );

        let compilation = compilation(&source);
        let key = source_function_body_key(&compilation, "root");

        let lowered = compilation.lowered_unit(key).expect("fixture callable must lower successfully");

        if valid {
            assert!(lowered.diagnostics().is_empty(), "{body}: {lowered:#?}");
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                lowered.diagnostics(),
                bray_diagnostics::DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable,
            );
        }
    }
}

#[test]
fn destructor_receiver_cleanup_excludes_consumed_parts_and_preserves_local_context() {
    for (finalizer, valid) in [
        ("async finalize() executes(pure, total) {}", true),
        ("async finalize() { await pause(); }", false),
    ] {
        let application = compilation(&format!(
            r#"
            module app;
            extern async func pause();
            struct Child
            {{
                {finalizer}
            }}
            struct Owner
            {{
                child: Child;
                destruct()
                {{
                    let local = self.child;
                }}
            }}
            func root(pos owner: Owner)
            {{
            }}
        "#
        ));

        if valid {
            assert!(
                !application.check_diagnostics().has_errors(),
                "{:?}",
                application.check_diagnostics()
            );

            let key = destructor_body_key(&application);

            let body = application
                .body_semantics_with_cancellation(key, &crate::CancellationToken::new())
                .expect("fixture `body_semantics_with_cancellation` call must succeed");

            assert!(
                body.result().value().storage_flow().receiver_cleanup().is_empty(),
                "consumed fields have no implicit receiver tail"
            );
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                application.check_diagnostics(),
                bray_diagnostics::DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable,
            );
        }
    }
}

#[test]
fn retained_capture_cleanup_publishes_frame_outcomes() {
    let application = compilation(
        r#"
        module app;
        struct Capture
        {
            destruct()
            {
            }
        }
        async func pending(pos capture: Capture)
        {
            panic("inactive body");
        }
    "#,
    );

    assert!(
        !application.check_diagnostics().has_errors(),
        "{:?}",
        application.check_diagnostics()
    );

    let lowered = crate::test_support::source_function_lowering(&application, "pending");

    let mir = lowered_mir(&lowered);

    assert!(
        mir.frame_descriptor()
            .expect("fixture `frame_descriptor` call must succeed")
            .capture_cleanup()
            .is_some()
    );

    let mut cancellation_entries = 0;

    for block in mir.blocks() {
        if let MirTerminatorKind::CancelCurrentRun { cleanup } = block.terminator().kind() {
            let entry = mir.block(cleanup.edge().target()).expect("fixture MIR block must exist");

            assert!(
                entry.operations().iter().any(|operation| {
                    matches!(mir.operation(*operation).expect("fixture MIR operation must exist").kind(),
                    MirOperationKind::Call(call)
                        if matches!(call.target(), bray_ir::MirCallTarget::Runtime(runtime)
                            if runtime.role() == bray_runtime_interface::RuntimeAbiRole::CleanupShieldEnter))
                }),
                "cancellation enters the shield before forwarding pending failure reports: {entry:#?}"
            );

            cancellation_entries += 1;
        }

        if block.kind() != bray_ir::MirBlockKind::CleanupBroadcast {
            assert!(
                !matches!(
                    block.terminator().kind(),
                    MirTerminatorKind::PropagatePanic { .. } | MirTerminatorKind::PropagateCancellation { .. }
                ),
                "resumable capture cleanup returns through frame terminal publication: {:?}",
                block.terminator()
            );
        }
    }

    assert!(cancellation_entries > 0);
}

#[test]
fn destructor_receiver_tail_retains_normal_completion() {
    for (fields, body) in [
        ("", "assert(true);"),
        ("action: func() -> unit;", "self.action();"),
        ("action: func() -> unit executes(total);", "self.action();"),
    ] {
        // The child keeps a receiver tail whose own cleanup reports nothing.
        let source = r#"
        module app;
        struct Child
        {
            finalize() {}
        }
        struct Owner
        {
            child: Child;
            ExtraFields
            destruct()
            {
                Body
            }
        }
    "#
        .replace("ExtraFields", fields)
        .replace("Body", body);

        let application = compilation(&source);

        assert!(
            !application.check_diagnostics().has_errors(),
            "{:?}",
            application.check_diagnostics()
        );

        let key = destructor_body_key(&application);

        let lowered = application.lowered_unit(key).expect("fixture callable must lower successfully");

        let mir = lowered_mir(&lowered);

        let continuation = mir
            .cleanup_continuation()
            .expect("fixture `cleanup_continuation` call must succeed");

        assert_eq!(mir.validate(), Ok(()), "{source}");

        let handoffs = mir.receiver_handoffs();

        // The owner ends the child after the body and collects what that end reports.
        assert!(continuation.record().is_none());
        assert!(!handoffs.contains_key(&continuation.tail()));
    }
}

#[test]
fn scoped_exit_replacement_keeps_a_caught_success_reachable() {
    // The conditional body splits outcome lanes. Their join at the catch must not
    // mix the displaced Ok facts with the replacing Error facts of the same region.
    for body in [
        "yield if choose { yield work().start(); } else { yield work().start(); };",
        "yield { yield work().start(); };",
    ] {
        let source = format!(
            r#"
            module app;
            struct Resource {{}}
            impl Resource
            {{
                enter() -> bool {{ return true; }}
                exit(pos lease: bool) -> Result<unit, i32> {{ return Error(8); }}
            }}
            async func work() {{}}
            async func caller(pos choose: bool) -> bool
            {{
                let observed = catch
                {{
                    let outcome: Result<Task<unit>, i32> = with lease = Resource {{}} {{ {body} }};

                    let replaced = match consume outcome
                    {{
                        case Error(marker) {{ yield marker == 8; }}
                        case Ok(task) {{ _ = await task.cancel(); yield false; }}
                    }};

                    yield replaced;
                }};

                match consume observed
                {{
                    case Ok(replaced) {{ return replaced; }}
                    case Error(_) {{ return false; }}
                }}
            }}
            "#
        );

        let compilation = compilation(&source);
        let diagnostics = compilation.check_diagnostics();

        assert!(diagnostics.is_empty(), "{body}: {diagnostics:?}");

        let key = source_function_body_key(&compilation, "caller");
        let bound = compilation.bound_unit(key.clone()).expect("caller binds");
        let flow = compilation.storage_flow(key).expect("caller completes storage flow");

        let caught = bound
            .value()
            .tree()
            .expressions()
            .filter_map(|(_, expression)| match expression {
                bray_bound_tree::BoundExpression::Match(matched) => Some(matched),
                _ => None,
            })
            .last()
            .expect("caller matches the caught result");

        for arm in caught.arms() {
            assert!(
                flow.value().is_block_reachable(arm.body()),
                "{body}: every caught outcome remains reachable"
            );
        }
    }
}

#[test]
fn scoped_exit_error_cancels_displaced_task_before_waiting() {
    let compilation = compilation(
        r#"
        module app;
        struct Resource {}
        impl Resource
        {
            enter() -> bool { return true; }
            exit(pos lease: bool) -> Result<unit, i32> { return Error(8); }
        }
        async func caller(pos resource: Resource, pos task: Task<unit>) -> Result<Task<unit>, i32>
        {
            return with lease = resource { yield task; };
        }
        "#,
    );

    let diagnostics = compilation.check_diagnostics();

    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    let lowered = crate::test_support::source_function_lowering(&compilation, "caller");

    let mir = lowered_mir(&lowered);

    let error_variant = compilation
        .available_compiler_known_symbols()
        .result_representation()
        .expect("fixture has the Result representation")
        .error_variant();

    let (entry, displaced) = mir
        .blocks()
        .iter()
        .find_map(|block| {
            let MirTerminatorKind::BeginCleanup(entry) = block.terminator().kind() else {
                return None;
            };

            let mut operations = block.operations().iter().filter_map(|id| mir.operation(*id));

            let (pending, displaced) = operations.find_map(|operation| match operation.kind() {
                MirOperationKind::Store {
                    destination,
                    value: bray_ir::MirOperand::Move(pending),
                    ..
                } if destination.ty() == pending.ty() => Some((pending, destination)),
                _ => None,
            })?;

            let error = operations.find_map(|operation| match operation.kind() {
                MirOperationKind::Construct(construction)
                    if construction.target() == bray_bound_tree::ConstructionTarget::UnionVariant(error_variant) =>
                {
                    operation.result()
                }
                _ => None,
            })?;

            operations
                .any(|operation| {
                    matches!(operation.kind(),
                        MirOperationKind::Store { destination, value: bray_ir::MirOperand::Value(value), .. }
                            if destination == pending && *value == error
                    )
                })
                .then_some((entry, displaced))
        })
        .expect("the Error arm replaces the pending owner and begins its cleanup");

    assert_eq!(entry.phase(), bray_ir::MirCleanupPhase::TaskCancellation);

    // The cleanup entered from the Error arm cancels the displaced task, then resolves the same owner with the same
    // report collection. Its resolution waits inside the enclosing frame.
    let reachable = bray_ir::reachable_blocks(mir, [entry.edge().target()], &BTreeMap::new());

    let collection_for = |expected| {
        reachable
            .iter()
            .flat_map(|block| mir.block(*block).expect("reachable block exists").operations())
            .filter_map(|id| mir.operation(*id))
            .find_map(|operation| match operation.kind() {
                MirOperationKind::Cleanup { phase, place, collection: Some(collection) }
                    if *phase == expected && place == displaced =>
                {
                    Some(collection)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("{expected:?} retains the displaced owner and its report collection: {mir:?}"))
    };

    let cancellation = collection_for(bray_ir::MirCleanupPhase::TaskCancellation);
    let resolution = collection_for(bray_ir::MirCleanupPhase::LifecycleResolution);

    assert_eq!(cancellation.places(), resolution.places());
    assert!(resolution.retention().is_some());
}

#[test]
fn fallible_scoped_exit_retains_its_error_quiescence_continuation() {
    for execution in ["", "async "] {
        for body in ["return Ok(unit);", r#"panic("");"#] {
            let compilation = compilation(&format!(
                r#"
                module app;
                async func pending() {{}}
                struct Failure {{ child: Future<unit>; }}
                struct Resource {{}}
                impl Resource
                {{
                    enter() -> bool {{ return true; }}
                    {execution}exit(pos lease: bool) -> Result<unit, Failure>
                    {{
                        return Error(Failure {{ child = pending() }});
                    }}
                }}
                async func caller(pos resource: Resource) -> Result<unit, Failure>
                {{
                    _ = with lease = resource {{ {body} }};

                    return Ok(unit);
                }}
                "#,
            ));

            let diagnostics = compilation.check_diagnostics();

            assert!(diagnostics.is_empty(), "{execution}, {body}: {diagnostics:?}");

            let key = source_function_body_key(&compilation, "caller");

            let lowered = compilation.lowered_unit(key).expect("fixture callable must lower successfully");

            let mir = lowered_mir(&lowered);
            let mut quiescence = 0;

            for operation in mir.operations() {
                if let MirOperationKind::Quiesce { collection, .. } = operation.kind() {
                    quiescence += 1;

                    assert!(
                        collection
                            .as_ref()
                            .expect("fixture optional value must be present")
                            .retention()
                            .is_some(),
                        "{execution}, {body}: scoped error quiescence retains its caller continuation"
                    );
                }
            }

            assert!(quiescence > 0, "fallible exit retains owned error quiescence");
        }
    }
}

#[test]
fn scoped_error_quiescence_requires_an_async_caller_even_for_sync_exit() {
    let compilation = compilation(
        r#"
        module app;
        async func pending() {}
        struct Failure { child: Future<unit>; }
        struct Resource {}
        impl Resource
        {
            enter() -> bool { return true; }
            exit(pos lease: bool) -> Result<unit, Failure>
            {
                return Error(Failure { child = pending() });
            }
        }
        func caller(pos resource: Resource) -> Result<unit, Failure>
        {
            _ = with lease = resource { return Ok(unit); };

            return Ok(unit);
        }
        "#,
    );

    bray_testing::assert_goal_state_diagnostic_kind(
        compilation.check_diagnostics(),
        bray_diagnostics::DiagnosticKind::CheckingAwaitOutsideAsyncCallable,
    );
}

#[test]
fn scoped_result_completion_reaches_the_following_return() {
    for execution in ["", "async "] {
        for fallible in [false, true] {
            let result = if fallible {
                "Result<bool, unit>"
            } else {
                "bool"
            };

            let entered = if fallible {
                "Ok(true)"
            } else {
                "true"
            };

            let source = format!(
                r#"
                module app;

                struct Resource
                {{
                    {execution}enter() -> {result}
                    {{
                        return {entered};
                    }}

                    {execution}exit(pos capability: bool) {{}}
                }}

                {execution}func caller() -> usize
                {{
                    _ = with capability = Resource {{}}
                    {{
                        yield unit;
                    }};

                    return 619;
                }}
                "#,
            );

            let compilation = compilation(&source);

            let lowered = crate::test_support::source_function_lowering(&compilation, "caller");

            let mir = lowered_mir(&lowered);

            assert!(
                !compilation.check_diagnostics().has_errors(),
                "{source}: {:?}",
                compilation.check_diagnostics()
            );

            assert_eq!(mir.validate(), Ok(()));

            let returns = if execution.is_empty() {
                mir.blocks()
                    .iter()
                    .any(|block| matches!(block.terminator().kind(), MirTerminatorKind::Return { value: Some(_), .. }))
            } else {
                mir.operations().iter().any(|operation| {
                    matches!(
                        operation.kind(),
                        MirOperationKind::Async(bray_ir::MirAsyncOperation::PublishTerminalState {
                            state: bray_ir::MirTaskTerminalState::Completed(_),
                            ..
                        })
                    )
                })
            };

            assert!(
                returns,
                "the checked with result must continue to its following return: {source}"
            );
        }
    }
}

#[test]
fn discard_spellings_preserve_owned_storage_and_lifecycle_requirements() {
    for prefix in ["let _", "_"] {
        for (declaration, expected) in [
            ("struct Value { destruct() {} }", None),
            (
                "struct Value { finalize() -> Result<unit, bool> executes(total) { return Error(true); } }",
                Some(bray_diagnostics::DiagnosticKind::CheckingUnresolvedFinalization),
            ),
            (
                "struct Value { async finalize() executes(total) {} }",
                Some(bray_diagnostics::DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable),
            ),
        ] {
            let source = format!(
                r#"
                module app;
                {declaration}
                func root(pos value: Value)
                {{
                    {prefix} = value;
                }}
            "#
            );

            let compilation = compilation(&source);
            let key = source_function_body_key(&compilation, "root");

            let lowered = compilation
                .lowered_unit(key.clone())
                .expect("fixture callable must lower successfully");

            match expected {
                Some(kind) => {
                    bray_testing::assert_goal_state_diagnostic_kind(lowered.diagnostics(), kind);
                    assert!(lowered.value().is_none());
                }
                None => {
                    assert!(lowered.diagnostics().is_empty(), "{source}: {lowered:#?}");
                    assert!(lowered.value().is_some());

                    let storage = compilation
                        .storage_plan(key)
                        .expect("fixture callable must have a storage plan");

                    assert!(
                        storage.value().bindings().iter().any(|(target, _)| matches!(
                            target,
                            bray_bound_tree::StorageBindingTarget::PatternDiscard(_)
                        ))
                    );
                }
            }
        }
    }
}

#[test]
fn discard_spellings_preserve_copy_borrow_and_trusted_expression_rules() {
    for prefix in ["let _", "_"] {
        let source = format!(
            r#"
            trusted module app;

            trusted predicate admitted(value: i32);

            trusted func number(pos value: i32) -> i32
                requires(trusted admitted(value))
            {{
                return value;
            }}

            func root(pos value: i32)
                requires(trusted admitted(value))
            {{
                {prefix} = value;
                {prefix} = &value;
                {prefix} = trusted number(value);
                let copy = value;
            }}
        "#
        );

        let compilation = compilation(&source);

        let lowered = crate::test_support::source_function_lowering(&compilation, "root");

        assert!(lowered.diagnostics().is_empty(), "{source}: {lowered:#?}");

        let number = crate::test_support::source_function(&compilation, "number").into();
        let mir = lowered_mir(&lowered);

        assert!(
            mir.operations().iter().any(|operation| matches!(operation.kind(),
                MirOperationKind::Call(call) if matches!(call.target(), bray_ir::MirCallTarget::Direct(reference)
                    if reference.instance().definition().callable_symbol() == number)
            )),
            "{source}: {mir:?}"
        );
    }
}

#[test]
fn a_consumed_box_releases_only_its_storage() {
    let compilation = compilation(
        r#"
        module app;
        struct Guard { finalize() {} }
        func sink(pos value: Guard) {}
        func open(pos owner: box Guard)
        {
            match owner { case box(inner) { sink(inner); } }
        }
        "#,
    );

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:?}",
        compilation.check_diagnostics()
    );

    let lowered = crate::test_support::source_function_lowering(&compilation, "open");
    let mir = lowered_mir(&lowered);

    assert_eq!(mir.validate(), Ok(()));

    let owner = mir
        .storages_with_ids()
        .find(|(_, storage)| matches!(storage.kind(), bray_ir::MirStorageKind::Parameter(0)))
        .map(|(id, _)| id)
        .expect("`owner` has its parameter storage");

    // The pattern moves the guard out of the box, so every exit releases the box's storage without cleaning its target
    // again.
    let ends = mir
        .operations()
        .iter()
        .filter_map(|operation| match operation.kind() {
            MirOperationKind::ReleaseOwnedStorage { place, .. } if place.storage() == owner => Some(true),
            MirOperationKind::Cleanup { place, .. } | MirOperationKind::Destroy { place, .. }
                if place.storage() == owner =>
            {
                Some(false)
            }
            _ => None,
        })
        .collect::<Vec<_>>();

    assert!(!ends.is_empty() && ends.iter().all(|released| *released), "{mir:?}");
}

#[test]
fn the_remaining_fields_of_a_partly_moved_value_end_in_reverse_declaration_order() {
    let compilation = compilation(
        r#"
        module app;
        struct Guard { finalize() {} }
        struct Owner { first: Guard; moved: Guard; last: Guard; }
        func sink(pos value: Guard) {}
        func open(pos owner: Owner) { sink(owner.moved); }
        "#,
    );

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:?}",
        compilation.check_diagnostics()
    );

    let lowered = crate::test_support::source_function_lowering(&compilation, "open");
    let mir = lowered_mir(&lowered);

    let mut ended = Vec::new();
    let mut reached = BTreeSet::new();
    let mut next = Some(mir.entry());

    // Both remaining fields end on the path where nothing fails.
    while let Some(block) = next.filter(|block| reached.insert(*block)) {
        let data = mir.block(block).expect("a successor belongs to the body");

        for operation in data.operations() {
            if let MirOperationKind::Cleanup {
                phase: bray_ir::MirCleanupPhase::LifecycleResolution,
                place,
                ..
            } = mir.operation(*operation).expect("a listed operation exists").kind()
                && let [field] = place.projections()
            {
                ended.push(field.kind().clone());
            }
        }

        // The first successor of every terminator is the path without a failure.
        next = None;

        data.terminator().kind().for_each_successor(|successor| {
            next.get_or_insert(successor);
        });
    }

    let fields = ended
        .iter()
        .map(|kind| match kind {
            bray_ir::MirProjectionKind::Field(bray_ir::MirFieldReference::Struct(field)) => *field,
            kind => panic!("a field of `Owner` ends, found {kind:?}"),
        })
        .collect::<Vec<_>>();

    assert!(
        matches!(fields.as_slice(), [last, first] if last > first),
        "`last` ends before `first`: {fields:?}"
    );
}

#[test]
fn a_partly_moved_union_ends_its_payload_only_where_the_variant_is_active() {
    assert_parts_end_only_where_they_exist(
        r#"
        module app;
        struct Guard { finalize() {} }
        union Pair
        {
            Both(pos first: Guard, pos second: Guard);
            Neither;
        }
        func sink(pos value: Guard) {}
        func open(pos owner: Pair)
        {
            match consume owner { case Pair.Both(first, _) { sink(first); } case Pair.Neither {} }
        }
        "#,
    );
}

#[test]
fn a_partly_moved_nullable_ends_its_value_only_where_it_is_present() {
    assert_parts_end_only_where_they_exist(
        r#"
        module app;
        struct Guard { finalize() {} }
        func sink(pos value: Guard) {}
        func open(pos owner: Guard?)
        {
            match consume owner { case ?value { sink(value); } case none {} }
        }
        "#,
    );
}

/// Checks that `open` ends parts of its first parameter, and that every path to such an end passes the matched edge of
/// a test of the pattern that the part needs, such as the active variant of a union payload member.
fn assert_parts_end_only_where_they_exist(source: &str) {
    let compilation = compilation(source);

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:?}",
        compilation.check_diagnostics()
    );

    let lowered = crate::test_support::source_function_lowering(&compilation, "open");
    let mir = lowered_mir(&lowered);

    assert_eq!(mir.validate(), Ok(()));

    let owner = mir
        .storages_with_ids()
        .find(|(_, storage)| matches!(storage.kind(), bray_ir::MirStorageKind::Parameter(0)))
        .map(|(id, _)| id)
        .expect("`owner` has its parameter storage");

    let part_ends = mir
        .blocks_with_ids()
        .flat_map(|(block, data)| data.operations().iter().map(move |operation| (block, *operation)))
        .filter_map(
            |(block, operation)| match mir.operation(operation).expect("a listed operation exists").kind() {
                MirOperationKind::Cleanup { place, .. } | MirOperationKind::Destroy { place, .. }
                    if place.storage() == owner =>
                {
                    let first = place.projections().first()?;

                    Some((block, first.kind().required_pattern()?))
                }
                _ => None,
            },
        )
        .collect::<Vec<_>>();

    assert!(!part_ends.is_empty(), "`open` ends parts of `owner`: {mir:?}");

    for (block, pattern) in part_ends {
        let mut reached = BTreeSet::new();
        let mut pending = vec![mir.entry()];

        while let Some(next) = pending.pop() {
            if !reached.insert(next) {
                continue;
            }

            let data = mir.block(next).expect("a successor belongs to the body");

            for operation in data.operations() {
                mir.operation(*operation)
                    .expect("a listed operation exists")
                    .kind()
                    .for_each_retained_block(|retained| pending.push(retained));
            }

            match data.terminator().kind() {
                MirTerminatorKind::PatternBranch {
                    subject: bray_ir::MirOperand::Copy(subject),
                    predicate,
                    unmatched,
                    ..
                } if subject.storage() == owner && subject.projections().is_empty() && *predicate == pattern => {
                    pending.push(unmatched.target());
                }
                terminator => terminator.for_each_successor(|successor| pending.push(successor)),
            }
        }

        assert!(
            !reached.contains(&block),
            "a part of `owner` that needs {pattern:?} ends in {block:?}, which a path reaches without that test: {mir:?}"
        );
    }
}

#[test]
fn a_part_whose_finalizer_completes_ends_with_its_owner_on_a_successful_exit() {
    for (body, accepted) in [
        ("self.staging.length = 0; return Ok(self.sink);", true),
        ("return Ok(self.sink);", false),
    ] {
        let source = format!(
            r#"
            module app;

            struct Staged
            {{
                mut length: usize;

                predicate empty(staged: &Staged) = staged.length == 0;

                finalize() -> Result<unit, bool>
                    when(Staged.empty(staged = &self))
                    {{
                        executes(pure, total)
                        ensures(result matches Ok(_))
                    }}
                {{
                    if self.length > 0
                    {{
                        return Error(true);
                    }}

                    return Ok(unit);
                }}
            }}

            struct Writer
            {{
                sink: i32;
                mut staging: Staged;
            }}

            impl Writer
            {{
                consume mut func into_sink() -> Result<i32, bool> {{ {body} }}
            }}
            "#
        );

        let compilation = compilation(&source);

        bray_testing::assert_goal_state_diagnostic_outcome(
            compilation.check_diagnostics(),
            (!accepted).then_some(bray_diagnostics::DiagnosticKind::CheckingUnresolvedFinalization),
            &source,
        );
    }
}
