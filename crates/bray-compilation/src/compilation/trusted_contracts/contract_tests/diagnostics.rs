use crate::test_support::compilation;
use bray_diagnostics::{
    DiagnosticArgValue, DiagnosticCondition, DiagnosticContractObligationKind, DiagnosticKind,
    DiagnosticRelatedLocationKind,
};

#[test]
fn failed_conjunction_names_the_missing_condition_and_keeps_the_full_requirement() {
    let application = compilation(
        r#"
        trusted module app;

        struct Owner
        {
        }

        trusted predicate first(owner: &Owner);
        trusted predicate second(owner: &Owner);

        trusted func supply(pos owner: &Owner)
            ensures(trusted first(owner = owner))
            executes(pure, total)
        {
        }

        func inspect(pos owner: &Owner)
            requires(trusted first(owner = owner) && trusted second(owner = owner))
        {
        }

        func caller(pos owner: &Owner)
        {
            supply(owner);
            trusted inspect(owner);
        }
    "#,
    );

    let diagnostics = application.check_diagnostics();

    bray_testing::assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingTrustedObligationNotProven);

    let obligation = diagnostics
        .iter()
        .flat_map(|diagnostic| diagnostic.args())
        .find_map(|argument| match argument.value() {
            DiagnosticArgValue::ContractObligation(obligation) => Some(obligation),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{diagnostics:#?}"));

    assert!(
        matches!(&obligation.actual, DiagnosticCondition::Application { path, .. }
        if path.last().is_some_and(|name| name == "second")),
        "{obligation:#?}"
    );

    assert!(
        matches!(&obligation.required, DiagnosticCondition::Operation { .. }),
        "{obligation:#?}"
    );
}

#[test]
fn inline_callback_conditions_show_a_snippet_without_the_function_body() {
    let application = compilation(
        r#"
        trusted module app;

        callable Callback = func() -> u32;

        trusted predicate acceptable(value: &Callback);

        func inspect(pos value: Callback)
            requires(trusted acceptable(value = &value))
        {
        }

        func caller()
        {
            trusted inspect(
                lambda() -> u32
                {
                    return 12345;
                }
            );
        }
    "#,
    );

    let diagnostics = application.check_diagnostics();

    bray_testing::assert_goal_state_diagnostic_kind(diagnostics, DiagnosticKind::CheckingTrustedObligationNotProven);

    let failure = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.kind() == DiagnosticKind::CheckingTrustedObligationNotProven)
        .expect("callback requirement fails");

    let rendered = bray_messages::DiagnosticRenderer::english().render(failure);

    assert!(rendered.message().contains("lambda() -> u32..."), "{}", rendered.message());
    assert!(!rendered.message().contains('\n') && !rendered.message().contains("12345"));
}

#[test]
fn conflicting_borrows_retain_callable_signatures() {
    let application = compilation(
        r#"
        module app;

        callable Callback = trusted async func(pos value: &mut usize, enabled: bool) -> u32;

        func inspect(pos callback: &mut Callback)
        {
        }

        func caller(pos mut callback: Callback)
        {
            let child = &mut callback;
            inspect(&mut callback);
            _ = child;
        }
    "#,
    );

    let diagnostics = application.check_diagnostics();

    let signature = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.kind() == DiagnosticKind::CheckingConflictingBorrow)
        .flat_map(|diagnostic| diagnostic.args())
        .find_map(|argument| {
            let DiagnosticArgValue::StorageAccess(access) = argument.value() else {
                return None;
            };

            matches!(access.reached_type(), bray_diagnostics::DiagnosticType::Callable { .. })
                .then_some(access.reached_type())
        })
        .unwrap_or_else(|| panic!("the conflict must retain its callback signature: {diagnostics:#?}"));

    let bray_diagnostics::DiagnosticType::Callable { parameters, result, execution, trust, abi, .. } = signature else {
        unreachable!()
    };

    assert_eq!(*execution, bray_diagnostics::DiagnosticCallableExecution::Asynchronous);
    assert_eq!(*trust, bray_diagnostics::DiagnosticCallableTrust::Trusted);
    assert_eq!(*abi, bray_diagnostics::DiagnosticCallableAbi::Bray);
    assert_eq!(result.as_ref(), &bray_diagnostics::DiagnosticType::U32);
    assert_eq!(parameters.len(), 2);
    assert_eq!(parameters[0].name, bray_testing::diagnostic_name("value"));

    assert_eq!(
        parameters[0].position,
        bray_diagnostics::DiagnosticCallablePosition::PositionalOrNamed
    );

    assert!(matches!(&parameters[0].ty, bray_diagnostics::DiagnosticType::Borrow {
        kind: bray_diagnostics::DiagnosticBorrowKind::Mutable, target,
    } if target.as_ref() == &bray_diagnostics::DiagnosticType::Usize));

    assert_eq!(parameters[1].name, bray_testing::diagnostic_name("enabled"));
    assert_eq!(parameters[1].position, bray_diagnostics::DiagnosticCallablePosition::NamedOnly);
    assert_eq!(parameters[1].ty, bray_diagnostics::DiagnosticType::Boolean);
}

#[test]
fn conflicting_borrows_retain_the_concrete_target_and_capability() {
    let application = compilation(
        r#"
        module app;

        struct Slot
        {
            mut value: usize;
        }

        func inspect(pos owner: &mut Slot)
        {
        }

        func caller(pos owner: &mut Slot)
        {
            let child = &mut owner.value;
            trusted inspect(owner);
            _ = child;
        }
    "#,
    );

    let diagnostics = application.check_diagnostics();

    assert!(
        diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.kind() == DiagnosticKind::CheckingConflictingBorrow)
            .flat_map(|diagnostic| diagnostic.args())
            .any(|argument| {
                let DiagnosticArgValue::StorageAccess(access) = argument.value() else {
                    return false;
                };

                access.purpose() == bray_diagnostics::DiagnosticStorageAccessPurpose::MutableBorrow
                    && matches!(access.reached_type(), bray_diagnostics::DiagnosticType::Named(named)
                if named.path().last().map(bray_diagnostics::DiagnosticName::as_str) == Some("Slot"))
            }),
        "the conflict must name a mutable borrow of Slot: {diagnostics:#?}"
    );
}

#[test]
fn failed_conditions_name_the_complete_producer_call() {
    for producer in ["acquire()", "factory.acquire()", "Owner()"] {
        let source = r#"
            trusted module app;

            struct Owner
            {
                construct() -> Self
                {
                    return
                    {
                    };
                }
            }

            struct Factory
            {
                func acquire() -> Owner
                {
                    return
                    {
                    };
                }
            }

            trusted predicate live(owner: &Owner);

            @link(name = "native")
            @symbol(name = "acquire")
            extern func acquire() -> Owner;

            func inspect(pos owner: Owner)
                requires(trusted live(owner = &owner))
            {
            }

            func caller(pos factory: &Factory)
            {
                trusted inspect(PRODUCER);
            }
        "#
        .replace("PRODUCER", producer);

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        let obligation = diagnostics
            .iter()
            .flat_map(|diagnostic| diagnostic.args())
            .find_map(|argument| match argument.value() {
                DiagnosticArgValue::ContractObligation(obligation) => Some(obligation),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{diagnostics:#?}"));

        let DiagnosticCondition::Application { arguments, .. } = &obligation.actual else {
            panic!("{obligation:#?}");
        };

        assert_eq!(
            arguments[0],
            DiagnosticCondition::Source(bray_testing::diagnostic_snippet(producer)),
            "{obligation:#?}"
        );
    }
}

#[test]
fn failed_conditions_distinguish_staged_owned_arguments() {
    for abi in ["", "@abi(c)"] {
        let source = r#"
        trusted module app;

        using core.memory;

        trusted predicate compatible(left: &DataPointer<u8>, right: &DataPointer<u8>);

        ABI
        trusted func inspect(pos mut left: DataPointer<u8>, pos right: DataPointer<u8>)
            requires(trusted compatible(left = &left, right = &right))
        {
        }

        func caller(pos first: DataPointer<u8>, pos second: DataPointer<u8>)
        {
            trusted inspect(first, second);
        }
    "#
        .replace("ABI", abi);

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        let obligation = diagnostics
            .by_kind(DiagnosticKind::CheckingTrustedObligationNotProven)
            .flat_map(|diagnostic| diagnostic.args())
            .find_map(|argument| match argument.value() {
                DiagnosticArgValue::ContractObligation(obligation)
                    if obligation.kind == DiagnosticContractObligationKind::CallRequirement =>
                {
                    Some(obligation)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("{diagnostics:#?}"));

        let DiagnosticCondition::Application { arguments, .. } = &obligation.actual else {
            panic!("{obligation:#?}");
        };

        assert_eq!(
            arguments,
            &[
                DiagnosticCondition::Source(bray_testing::diagnostic_snippet("first")),
                DiagnosticCondition::Source(bray_testing::diagnostic_snippet("second")),
            ]
        );
    }
}

#[test]
fn trusted_obligation_diagnostics_retain_the_condition_and_its_role() {
    for (role, requirement, body) in [
        (
            DiagnosticContractObligationKind::CallRequirement,
            "",
            r#"
                func caller(pos actual_owner: Owner)
                {
                    trusted inspect_owner(&actual_owner, 42);
                }
            "#,
        ),
        (
            DiagnosticContractObligationKind::Postcondition,
            "",
            r#"
                func caller(pos owner: Owner) -> Owner
                    ensures(trusted live(owner = &result, count = 42))
                {
                    return owner;
                }
            "#,
        ),
        (
            DiagnosticContractObligationKind::TypeRequirement,
            "requires(trusted live(owner = &self, count = 42))",
            r#"
                func caller()
                {
                    let owner: Owner =
                    {
                        value = 42
                    };
                }
            "#,
        ),
    ] {
        let source = format!(
            r#"
            trusted module app;

            struct Owner
                {requirement}
            {{
                value: usize;
            }}

            trusted predicate live(owner: &Owner, count: usize);

            func inspect_owner(pos owner: &Owner, pos count: usize)
                requires(trusted live(owner = owner, count = count))
            {{
            }}

            {body}
        "#
        );

        let application = compilation(&source);
        let diagnostics = application.check_diagnostics();

        let failure = diagnostics
            .iter()
            .find(|diagnostic| diagnostic.kind() == DiagnosticKind::CheckingTrustedObligationNotProven)
            .unwrap_or_else(|| panic!("{role:?}: {diagnostics:#?}"));

        assert!(
            failure.args().iter().any(|argument| matches!(
                argument.value(),
                DiagnosticArgValue::ExecutionProofFailure(bray_diagnostics::DiagnosticExecutionProofFailure::Unproven)
            )),
            "{role:?}: {failure:#?}"
        );

        let obligation = failure
            .args()
            .iter()
            .find(|argument| argument.name().as_str() == "contract_obligation")
            .unwrap_or_else(|| panic!("{role:?} must retain its failed condition: {failure:#?}"));

        let DiagnosticArgValue::ContractObligation(obligation) = obligation.value() else {
            panic!("the proof failure must use its typed condition model");
        };

        assert_eq!(obligation.kind, role);

        let DiagnosticCondition::Application { path, arguments, .. } = &obligation.actual else {
            panic!("the instantiated predicate must survive: {obligation:#?}");
        };

        assert_eq!(path.last().map(bray_diagnostics::DiagnosticName::as_str), Some("live"));
        assert_eq!(arguments.len(), 2);

        let forty_two = bray_testing::diagnostic_snippet("42");

        assert!(
            arguments[1] == DiagnosticCondition::Source(forty_two.clone())
                || arguments[1] == DiagnosticCondition::Literal(forty_two),
            "{role:?}: {obligation:#?}"
        );

        match role {
            DiagnosticContractObligationKind::CallRequirement => {
                assert_eq!(
                    arguments[0],
                    DiagnosticCondition::Source(bray_testing::diagnostic_snippet("actual_owner"))
                );
            }
            DiagnosticContractObligationKind::Postcondition => {
                assert_eq!(arguments[0], DiagnosticCondition::Result);
            }
            DiagnosticContractObligationKind::TypeRequirement => {
                assert!(
                    matches!(&arguments[0], DiagnosticCondition::Named(path)
                    if path.iter().map(bray_diagnostics::DiagnosticName::as_str).eq(["self"])),
                    "{obligation:#?}"
                );

                // The failure points at where the body makes the owner.
                let range = application.text_span(failure.primary_span().expect("the failure has a source"));
                let made = source.find("value = 42").expect("fixture makes the owner");
                let start = usize::try_from(range.start().bytes()).expect("source offset fits host");
                let end = usize::try_from(range.end().bytes()).expect("source offset fits host");

                assert!(start <= made && made < end, "{failure:#?}");
            }
            DiagnosticContractObligationKind::ExecutionRequirement
            | DiagnosticContractObligationKind::CleanupRequirement
            | DiagnosticContractObligationKind::ElementAccess
            | DiagnosticContractObligationKind::OwnRequirement => {
                unreachable!("this fixture checks the contracts of calls and what types require")
            }
        }

        if role != DiagnosticContractObligationKind::Postcondition {
            assert!(
                failure
                    .related_locations()
                    .iter()
                    .any(|location| location.kind() == DiagnosticRelatedLocationKind::RequirementOrigin),
                "the owning callable declaration must survive: {failure:#?}"
            );
        }
    }
}

#[test]
fn invalidated_trusted_conditions_identify_the_argument_change() {
    let source = r#"
        trusted module app;

        struct Owner
        {
            mut value: usize;
        }

        trusted predicate live(owner: &Owner);

        trusted func acquire() -> Owner
            ensures(trusted live(owner = &result))
        {
            return
            {
                value = 42
            };
        }

        @link(name = "native")
        @symbol(name = "opaque")
        extern func opaque(pos owner: &mut Owner);

        func inspect_owner(pos owner: &Owner)
            requires(trusted live(owner = owner))
        {
        }

        func caller()
        {
            let mut owner = acquire();
            opaque(&mut owner);
            trusted inspect_owner(&owner);
        }
    "#;

    let application = compilation(source);
    let diagnostics = application.check_diagnostics();

    let failure = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.kind() == DiagnosticKind::CheckingTrustedObligationNotProven)
        .unwrap_or_else(|| panic!("{diagnostics:#?}"));

    let change = failure
        .related_locations()
        .iter()
        .find(|location| location.kind().as_str() == "trusted_evidence_end")
        .unwrap_or_else(|| panic!("the known argument change must survive: {failure:#?}"));

    let operation = source.find("opaque(&mut owner)").expect("fixture has its modifying call");
    let range = application.text_span(change.span());

    assert!(usize::try_from(range.start().bytes()).expect("source offset fits host") >= operation);

    assert!(
        usize::try_from(range.end().bytes()).expect("source offset fits host")
            <= operation + "opaque(&mut owner)".len()
    );
}

#[test]
fn failed_call_diagnostics_preserve_arguments_before_later_writes() {
    let application = compilation(
        r#"
        trusted module app;

        struct Owner
        {
        }

        trusted predicate live(owner: &Owner, count: usize);

        func inspect_owner(pos owner: &Owner, pos count: usize)
            requires(trusted live(owner = owner, count = count))
        {
        }

        func caller(pos owner: Owner)
        {
            let mut count: usize = 42;
            trusted inspect_owner(&owner, count);
            count = 99;
        }
    "#,
    );

    let diagnostics = application.check_diagnostics();

    let obligation = diagnostics
        .iter()
        .flat_map(|diagnostic| diagnostic.args())
        .find_map(|argument| match argument.value() {
            DiagnosticArgValue::ContractObligation(obligation) => Some(obligation),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{diagnostics:#?}"));

    let DiagnosticCondition::Application { arguments, .. } = &obligation.actual else {
        panic!("{obligation:#?}");
    };

    assert_eq!(
        arguments[1],
        DiagnosticCondition::Source(bray_testing::diagnostic_snippet("count"))
    );

    let application = compilation(
        r#"
        trusted module app;

        struct Owner
        {
        }

        trusted predicate live(owner: &Owner);

        async func identity(pos owner: Owner) -> Owner
        {
            return owner;
        }

        func inspect_owner(pos owner: &Owner)
            requires(trusted live(owner = owner))
        {
        }

        async func caller(pos source: Owner)
        {
            let returned = await identity(source);

            trusted inspect_owner(&returned);
        }
    "#,
    );

    let diagnostics = application.check_diagnostics();

    let obligation = diagnostics
        .iter()
        .flat_map(|diagnostic| diagnostic.args())
        .find_map(|argument| match argument.value() {
            DiagnosticArgValue::ContractObligation(obligation) => Some(obligation),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{diagnostics:#?}"));

    let DiagnosticCondition::Application { arguments, .. } = &obligation.actual else {
        panic!("{obligation:#?}");
    };

    assert_eq!(
        arguments,
        &[DiagnosticCondition::Source(
            bray_testing::diagnostic_snippet("returned")
        )]
    );
}
