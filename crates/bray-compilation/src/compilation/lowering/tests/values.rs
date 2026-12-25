use bray_bound_tree::BoundUnitKind;
use bray_ir::{MirOperand, MirOperationKind, MirOutgoingOwner, MirTerminatorKind};
use bray_lowering::LoweredUnit;
use bray_symbols::ConstantValueKind;

use super::support::{declared_unit_key, lowered_mir};
use crate::test_support::{compilation, source_callable_body_key};

const UNIT_ROOT_LOWERING_SOURCE: &str = concat!(
    "module app;\n",
    "\n",
    "const value: i32 = 1;\n",
    "\n",
    "func defaults(value: i32 = 1)\n",
    "{\n",
    "}\n",
    "\n",
    "func main()\n",
    "{\n",
    "    lambda() -> i32\n",
    "    {\n",
    "        return 1;\n",
    "    };\n",
    "}\n",
);

const CONSTANT_REFERENCE_LOWERING_SOURCE: &str = concat!(
    "module app;\n",
    "\n",
    "const value: i32 = 7;\n",
    "\n",
    "func main() -> i32\n",
    "{\n",
    "    return value;\n",
    "}\n",
);

#[test]
fn negative_integer_literals_publish_representable_mir_constants() {
    let compilation = compilation(
        r#"
            module app;

            func minimum() -> i8
            {
                return -128;
            }

            func ordinary() -> i8
            {
                return -42;
            }

            func zero() -> u8
            {
                return -0;
            }
        "#,
    );

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:#?}",
        compilation.check_diagnostics()
    );

    let values = compilation
        .semantic_value_store()
        .expect("fixture compilation must provide its semantic value store");

    for (name, sign, magnitude) in [
        ("minimum", bray_symbols::IntegerSign::Negative, vec![128]),
        ("ordinary", bray_symbols::IntegerSign::Negative, vec![42]),
        ("zero", bray_symbols::IntegerSign::NonNegative, vec![]),
    ] {
        let lowered = crate::test_support::source_function_lowering(&compilation, name);

        let mir = lowered_mir(&lowered);

        let value = mir
            .blocks()
            .iter()
            .find_map(|block| match block.terminator().kind() {
                MirTerminatorKind::Return { value: Some(MirOperand::Constant { value, .. }) } => Some(*value),
                _ => None,
            })
            .expect("negative literal must lower directly to a typed constant");

        assert_eq!(
            values.constant_value_data(value).kind(),
            &ConstantValueKind::Integer(bray_symbols::IntegerConstant::new(sign, magnitude))
        );

        assert!(
            !mir.operations()
                .iter()
                .any(|operation| matches!(operation.kind(), MirOperationKind::Unary { .. }))
        );
    }
}

#[test]
fn a_constant_that_a_term_expresses_is_not_lowered() {
    let compilation = compilation(UNIT_ROOT_LOWERING_SOURCE);
    let key = declared_unit_key(&compilation, BoundUnitKind::ConstantTemplate);

    let result = compilation
        .lowered_unit(key.clone())
        .unwrap_or_else(|error| panic!("compile-time classification must publish: {error:?}"));

    let Some(LoweredUnit::CompileTime(unit)) = result.value() else {
        panic!("constant templates must be classified as compile-time-only");
    };

    assert_eq!(unit.key(), &key);

    // The flow checker would need the storage plan.
    assert_eq!(compilation.state.storage_plans.is_published(&key), Ok(false));
}

#[test]
fn runtime_default_expression_roots_lower_to_mir() {
    let compilation = compilation(UNIT_ROOT_LOWERING_SOURCE);
    let key = declared_unit_key(&compilation, BoundUnitKind::RuntimeDefault);

    let result = compilation
        .lowered_unit(key)
        .unwrap_or_else(|error| panic!("runtime default MIR must publish: {error:?}"));

    assert!(matches!(
        lowered_mir(&result).blocks().last().map(|block| block.terminator().kind()),
        Some(MirTerminatorKind::Return { value: Some(MirOperand::Constant { .. }) })
    ));
}

#[test]
fn constant_references_lower_to_closed_mir_operands() {
    let compilation = compilation(CONSTANT_REFERENCE_LOWERING_SOURCE);
    let key = source_callable_body_key(&compilation);

    let result = compilation
        .lowered_unit(key)
        .unwrap_or_else(|error| panic!("constant reference MIR must publish: {error:?}"));

    assert!(matches!(
        lowered_mir(&result).blocks().last().map(|block| block.terminator().kind()),
        Some(MirTerminatorKind::Return { value: Some(MirOperand::Constant { .. }) })
    ));
}

#[test]
fn anonymous_callable_values_and_nested_bodies_lower_independently() {
    let compilation = compilation(UNIT_ROOT_LOWERING_SOURCE);

    let (outer, nested) = compilation
        .declared_unit_keys()
        .unwrap_or_else(|error| panic!("declared units must be available: {error:?}"))
        .into_iter()
        .filter(|key| key.kind() == BoundUnitKind::CallableBody)
        .find_map(|key| {
            let unit = compilation.bound_unit(key.clone()).ok()?;
            let nested = unit.value().nested_units().first()?.clone();

            Some((key, nested))
        })
        .unwrap_or_else(|| panic!("test source must contain one nested anonymous callable"));

    let outer_result = compilation
        .lowered_unit(outer)
        .unwrap_or_else(|error| panic!("outer callable MIR must publish: {error:?}"));

    assert!(lowered_mir(&outer_result).operations().iter().any(|operation| matches!(
        operation.kind(),
        MirOperationKind::AnonymousCallable(
            bray_ir::MirAnonymousCallableReference::Bound(key)
        ) if key == &nested
    )));

    let nested_result = compilation
        .lowered_unit(nested.clone())
        .unwrap_or_else(|error| panic!("nested callable MIR must publish: {error:?}"));

    assert!(matches!(
        lowered_mir(&nested_result).key(),
        bray_ir::MirUnitKey::Bound(key) if key == &nested
    ));
}

#[test]
fn construction_inputs_lower_nullable_values_before_aggregate_transfer() {
    let application = compilation(
        r#"
        module app;
        struct Holder { value: i32?; }
        union Choice { Some(value: i32?); None; }
        func structure(pos value: i32) -> Holder { return { value = value }; }
        func variant(pos value: i32) -> Choice { return Some(value = value); }
    "#,
    );

    assert!(
        application.check_diagnostics().is_empty(),
        "{:?}",
        application.check_diagnostics()
    );

    for name in ["structure", "variant"] {
        let lowered = crate::test_support::source_function_lowering(&application, name);

        let mir = lowered_mir(&lowered);

        assert_eq!(mir.operations().iter().filter(|operation| matches!(operation.kind(),
            MirOperationKind::Aggregate(aggregate) if aggregate.kind() == bray_ir::MirAggregateKind::NullablePresent
        )).count(), 1, "{name}: {mir:#?}");
    }
}

#[test]
fn returned_temporary_is_borrowable_after_call_completion() {
    let compilation = compilation(
        r#"
        module app;

        struct Value
        {
            data: i32;
        }

        impl Value
        {
            func read() -> i32
            {
                return self.data;
            }
        }

        func make() -> Value
        {
            return
            {
                data = 7
            };
        }

        func main() -> i32
        {
            return make().read();
        }
    "#,
    );

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:?}",
        compilation.check_diagnostics()
    );

    let lowered = crate::test_support::source_function_lowering(&compilation, "main");

    lowered_mir(&lowered);
}

#[test]
fn trust_boundary_preserves_a_completed_call_result() {
    let compilation = compilation(
        r#"
        trusted module app;

        trusted predicate permitted(value: i32);
        trusted predicate readable(value: &i32);

        trusted func identity(pos value: i32) -> i32
            requires(trusted permitted(value))
            ensures(result == value)
        {
            return value;
        }

        trusted func borrow(pos value: &i32) -> &i32
            requires(trusted readable(value))
        {
            return value;
        }

        func forward(pos value: &i32) -> &i32
            requires(trusted readable(value))
        {
            return trusted borrow(value);
        }

        func main() -> i32
            requires(trusted permitted(7))
            ensures(result == 7)
        {
            let first = trusted identity(7);
            return trusted identity(first);
        }
    "#,
    );

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:?}",
        compilation.check_diagnostics()
    );

    for name in ["main", "forward"] {
        let lowered = crate::test_support::source_function_lowering(&compilation, name);

        lowered_mir(&lowered);
    }
}

#[test]
fn returned_borrow_survives_field_and_index_projection() {
    let compilation = compilation(
        r#"
        module app;

        struct Item
        {
            value: i32;
        }

        func field_view(pos value: &Item) -> &Item
        {
            return value;
        }

        func array_view(pos values: &[Item; 2]) -> &[Item; 2]
        {
            return values;
        }

        func borrow_field(pos value: &Item) -> &i32
        {
            return &field_view(value).value;
        }

        func read_index(pos values: &[Item; 2]) -> i32
        {
            return array_view(values)[0].value;
        }
    "#,
    );

    let diagnostics = compilation.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");

    for name in ["borrow_field", "read_index"] {
        let lowered = crate::test_support::source_function_lowering(&compilation, name);

        lowered_mir(&lowered);
    }
}

#[test]
fn values_leave_and_take_their_cleanup_capacity_at_a_foreign_boundary() {
    let compilation = compilation(
        r#"
            trusted module app;

            @layout(c)
            struct Value
            {
                number: i32;

                destruct()
                {
                }
            }

            callable Pass =
                @abi(c)
                func(pos value: Value) -> Value;

            trusted func caller(pos pass: Pass, value: Value) -> Value
                uses(foreign_call)
            {
                return trusted pass(value);
            }

            func direct(pos value: Value) -> Value
            {
                return callee(value);
            }

            @abi(c)
            func callee(pos value: Value) -> Value
            {
                return value;
            }
        "#,
    );

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:?}",
        compilation.check_diagnostics()
    );

    let steps = |function| {
        let lowered = crate::test_support::source_function_lowering(&compilation, function);

        lowered_mir(&lowered)
            .operations()
            .iter()
            .filter_map(|operation| match operation.kind() {
                MirOperationKind::AdmitOutgoing { owner: MirOutgoingOwner::Contents(_), .. } => Some("admit contents"),
                MirOperationKind::DischargeOutgoing { owner, .. } => match owner {
                    MirOutgoingOwner::Contents(_) => Some("discharge contents"),
                    MirOutgoingOwner::Held(_) => Some("discharge held"),
                    MirOutgoingOwner::Unused(_) => Some("discharge unused"),
                    _ => None,
                },
                MirOperationKind::Call(call) if call.target().abi() != bray_symbols::CallableAbi::Bray => Some("call"),
                _ => None,
            })
            .collect::<Vec<_>>()
    };

    // The result is secured before the argument leaves.
    assert_eq!(
        steps("caller"),
        [
            "admit contents",
            "discharge held",
            "call",
            "discharge unused"
        ]
    );

    // A Bray function can fail. Both failing paths then give the capacity for the result back.
    assert_eq!(
        steps("direct"),
        [
            "admit contents",
            "discharge held",
            "call",
            "discharge unused",
            "discharge contents",
            "discharge contents",
        ]
    );

    assert_eq!(steps("callee"), ["admit contents", "discharge unused", "discharge held"]);
}

#[test]
fn an_operand_survives_every_call_that_is_evaluated_after_it() {
    for source in [
        "module app;
        async func work() -> usize { return 1; }
        async func visit(pos count: usize) -> usize
        {
            let pair = (count + 1, work());

            return pair.0;
        }",
        "module app;
        async func work() -> usize { return 1; }
        async func visit(pos count: usize) -> usize
        {
            let future = work();
            let pair = (count + 1, future.start());

            return pair.0;
        }",
        "module app;
        async func work() -> usize { return 1; }
        async func visit(pos count: usize) -> usize
        {
            let task = work().start();
            let pair = (count + 1, task.join());

            return pair.0;
        }",
        "trusted module app;
        using core.memory;
        trusted func visit(pos count: usize) -> usize
            uses(manual_alloc)
        {
            let pair = trusted (count + 1, core.memory.allocate(bytes = 8, align = 8));

            trusted core.memory.deallocate(pair.1, bytes = 8, align = 8);

            return pair.0;
        }",
    ] {
        let compilation = compilation(source);

        assert!(
            compilation.check_diagnostics().is_empty(),
            "{source}\n{:#?}",
            compilation.check_diagnostics()
        );
    }
}
