use std::sync::Arc;

use bray_package_interface::{
    InterfaceLanguageRevision, InterfacePredicateDefinition, InterfaceProductIdentity, InterfaceValidationPolicy,
    PackageInterfaceExportBundle, ValidatedPackageInterface, encode_package_interface,
};
use bray_symbols::{PackageIdentity, PredicateDefinitionState, ProductKind};
use bray_testing::test_source_inputs;

use crate::test_support::{FIELD_ORIGIN_ADDRESS_DECLARATIONS, MUTATED_ADDRESS_SOURCE_DECLARATIONS, package_version};
use crate::{Compilation, CompilationRequest, DependencyInterfaceInput, PackageInterfaceExportRequest, WorkerBudget};

use super::fixtures::{
    assert_execution_consumer_checks, compilation, compilation_from_sources,
    compilation_from_sources_for_product_with_platform_services_and_worker_budget, execution_consumer,
    execution_dependency, export, with_execution,
};

#[test]
fn exclusive_entry_tags_require_bounded_effects_or_private_storage() {
    let api = r#"
        trusted module api;

        struct Owner
        {
            mut registration: usize?;
            sibling: usize;
        }

        extern trusted func observe(pos sibling: &usize);
        extern trusted func opaque(pos owner: &mut Owner);
        extern trusted func publish_tag(pos pointer: DataPointer<(usize?)>);
        extern trusted func publish_owner(pos pointer: DataPointer<Owner>);

        func checked_observe(pos sibling: &usize)
        {
        }

        func clear(pos owner: &mut Owner)
        {
            owner.registration = none;
        }
    "#;

    let provider = compilation(api);

    assert!(
        !provider.check_diagnostics().has_errors(),
        "{:#?}",
        provider.check_diagnostics()
    );

    for (operation, capabilities, valid) in [
        ("API.checked_observe(&owner.sibling);", "", true),
        ("API.observe(&owner.sibling);", "", true),
        ("API.opaque(owner);", "", false),
        (
            "API.publish_tag(core.memory.address_of_mut<(usize?)>(&mut owner.registration));",
            "",
            false,
        ),
        ("API.publish_owner(core.memory.address_of_mut<API.Owner>(owner));", "", false),
        ("API.clear(owner);", "", false),
        (
            r#"let pointer = core.memory.address_of_mut<(usize?)>(&mut owner.registration);
                    trusted core.memory.write<(usize?)>(pointer, none);"#,
            "uses(raw_memory, unchecked_init)",
            false,
        ),
    ] {
        for imported in [false, true] {
            let prefix = if imported {
                "example.package.api"
            } else {
                "api"
            };

            let memory_import = if operation.contains("core.memory.") {
                "using core.memory;"
            } else {
                ""
            };

            let caller = format!(
                r#"
                trusted module app;

                {memory_import}
                using API;

                trusted func caller(pos owner: &mut API.Owner)
                    ensures(owner.registration matches ?_)
                    {capabilities}
                {{
                    owner.registration = 1;

                    {operation}
                }}
            "#
            )
            .replace("API", prefix);

            let application = if imported {
                execution_consumer(&provider, &caller)
            } else {
                compilation_from_sources([api, &caller])
            };

            let diagnostics = application.check_diagnostics();

            bray_testing::assert_goal_state_diagnostic_outcome(
                diagnostics,
                (!valid).then_some(bray_diagnostics::DiagnosticKind::CheckingPostconditionNotProven),
                &caller,
            );

            assert!(
                diagnostics
                    .errors()
                    .all(|diagnostic| diagnostic.kind()
                        == bray_diagnostics::DiagnosticKind::CheckingPostconditionNotProven),
                "{diagnostics:#?}"
            );
        }
    }
}

#[test]
fn renewed_loan_guarantees_survive_loop_joins_in_source_and_imported_calls() {
    let provider = r#"
        trusted module api;

        using core.memory;

        struct Marker {}

        struct Owner
        {
            acquisition: Marker;
            pointer: DataPointer<u64>;
        }

        trusted predicate held(owner: &Marker);

        trusted func authorize(pos pointer: DataPointer<Owner>)
            ensures(trusted core.memory.valid_write<Owner>(pointer = pointer, count = 1))
        {
        }

        trusted func obtain(pos owner: &mut Owner) -> &mut Owner
            ensures(trusted held(owner = &result.acquisition))
        {
            return owner;
        }

        trusted func renew(pos owner: &mut Owner)
            requires(trusted held(owner = &owner.acquisition))
            ensures(trusted held(owner = &owner.acquisition))
            uses(raw_memory, unchecked_init)
        {
            let replacement: Owner =
            {
                acquisition = Marker {},
                pointer = owner.pointer
            };

            let pointer = core.memory.address_of_mut<Owner>(owner);
            authorize(pointer);
            trusted core.memory.write<Owner>(pointer, replacement);
        }

        func observe(pos marker: &Marker)
            requires(trusted held(owner = marker))
        {
        }
    "#;

    let mut failures = Vec::new();

    for renewed in [false, true] {
        let provider_source = if renewed {
            provider.to_owned()
        } else {
            provider.replace("ensures(trusted held(owner = &owner.acquisition))", "")
        };

        let provider = compilation(&provider_source);

        assert!(
            !provider.check_diagnostics().has_errors(),
            "{}",
            super::fixtures::diagnostic_messages(provider.check_diagnostics())
        );

        for imported in [false, true] {
            for (origin, entry) in [
                ("borrowed", false),
                ("borrowed", true),
                ("owned", false),
                ("owned", true),
                ("fresh", false),
            ] {
                let api = if imported {
                    "example.package.api"
                } else {
                    "api"
                };

                let borrowed = origin == "borrowed";

                let source_type = if borrowed {
                    "&mut "
                } else {
                    ""
                };

                let source_borrow = if borrowed {
                    ""
                } else {
                    "&mut "
                };

                let parameter = if origin == "fresh" {
                    String::new()
                } else {
                    let binding = if borrowed {
                        "source"
                    } else {
                        "mut source"
                    };

                    format!("pos {binding}: {source_type}{api}.Owner, ")
                };

                let initial = if origin == "fresh" {
                    format!(
                        r#"
                        let mut source: {api}.Owner =
                        {{
                            acquisition = {api}.Marker {{}},
                            pointer = core.memory.null<u64>()
                        }};
                    "#
                    )
                } else {
                    String::new()
                };

                let requirement = if entry {
                    format!("requires(trusted {api}.held(owner = &source.acquisition))")
                } else {
                    String::new()
                };

                let loan = if entry {
                    format!("{source_borrow}source")
                } else {
                    format!("{api}.obtain({source_borrow}source)")
                };

                let source = format!(
                    r#"
                    module app;

                    using {api};
                    using core.memory;

                    func caller({parameter}pos again: bool)
                        {requirement}
                    {{
                        {initial}
                        let owner = {loan};

                        while again
                        {{
                            trusted {api}.observe(&owner.acquisition);
                            trusted {api}.renew(owner);
                        }}

                        trusted {api}.observe(&owner.acquisition);
                    }}
                "#
                );

                let consumer = if imported {
                    execution_consumer(&provider, &source)
                } else {
                    super::fixtures::compilation_from_sources([provider_source.as_str(), &source])
                };

                let diagnostics = consumer.check_diagnostics();

                if diagnostics.has_errors() == renewed {
                    failures.push(format!(
                        "renewed={renewed}, imported={imported}, origin={origin}, entry={entry}: {}",
                        super::fixtures::diagnostic_messages(diagnostics)
                    ));
                }

                if !renewed
                    && !diagnostics.iter().any(|diagnostic| {
                        diagnostic.kind() == bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven
                    })
                {
                    failures.push(format!(
                        "unexpected rejection cause: imported={imported}, origin={origin}, entry={entry}: {}",
                        super::fixtures::diagnostic_messages(diagnostics)
                    ));
                }
            }
        }
    }

    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn bodyless_execution_promises_require_a_trusted_declaration() {
    for (boundary, trust) in [
        ("", ""),
        ("@link(name = \"c\", kind = system)\n        @symbol(name = \"asserted\")", ""),
        ("", "trusted "),
        (
            "@link(name = \"c\", kind = system)\n        @symbol(name = \"asserted\")",
            "trusted ",
        ),
    ] {
        let source = format!(
            r#"
            trusted module api;

            {boundary}
            extern {trust}func asserted()
                executes(pure, total);
        "#
        );

        let provider = compilation_from_sources_for_product_with_platform_services_and_worker_budget(
            [&source],
            ProductKind::Library,
            [],
            WorkerBudget::default(),
            None,
            [bray_symbols::NativeLinkRequirement::new(
                bray_base::NonEmptySharedStr::try_new("c").expect("fixture native library name"),
                bray_symbols::NativeLinkKind::System,
            )],
        );

        let diagnostics = provider.check_diagnostics();

        // A trusted declaration asserts what it promises, because nothing that calls could prove it.
        if !trust.is_empty() {
            bray_testing::assert_error_free(diagnostics, true, &source);

            continue;
        }

        bray_testing::assert_goal_state_diagnostic_kind(
            diagnostics,
            bray_diagnostics::DiagnosticKind::CheckingExecutionGuaranteeNotProven,
        );

        let failures = diagnostics
            .iter()
            .filter(|diagnostic| {
                diagnostic.kind() == bray_diagnostics::DiagnosticKind::CheckingExecutionGuaranteeNotProven
            })
            .collect::<Vec<_>>();

        assert_eq!(failures.len(), 2, "{boundary}: {diagnostics:?}");

        assert!(
            failures
                .iter()
                .all(|diagnostic| diagnostic.args().iter().any(|argument| matches!(
                    argument.value(),
                    bray_diagnostics::DiagnosticArgValue::ExecutionProofFailure(
                        bray_diagnostics::DiagnosticExecutionProofFailure::MissingEvidence
                    )
                )))
        );

        assert!(
            provider
                .package_interface_export_bundle()
                .expect("provider requests export")
                .is_err()
        );
    }
}

#[test]
fn disjoint_raw_slot_moves_still_invalidate_opaque_reachable_observations() {
    let source = r"
        trusted module api;
        using core.memory;
        struct Header { value: usize; }
        trusted predicate observed(pointer: DataPointer<Header>);
        trusted func inspect(pos pointer: DataPointer<Header>)
            requires(trusted observed(pointer = pointer)) {}
        trusted func read_both(pos primary: DataPointer<Header>, pos incident: DataPointer<Header>) -> usize
            requires(
                trusted observed(pointer = incident),
                trusted core.memory.valid_read<Header>(pointer = primary, count = 1),
                trusted core.memory.aligned_for<Header>(pointer = primary),
                trusted core.memory.initialized_as<Header>(pointer = primary),
                trusted core.memory.valid_read<Header>(pointer = incident, count = 1),
                trusted core.memory.aligned_for<Header>(pointer = incident),
                trusted core.memory.initialized_as<Header>(pointer = incident),
                trusted core.memory.non_overlapping<Header>(left = primary, left_count = 1, right = incident, right_count = 1),
            )
            uses(raw_memory)
        {
            let first = trusted core.memory.read<Header>(primary);
            trusted inspect(incident);
            let second = trusted core.memory.read<Header>(incident);
            return first.value + second.value;
        }
    ";

    let provider = compilation(source);
    let diagnostics = provider.check_diagnostics();

    bray_testing::assert_goal_state_diagnostic_kind(
        diagnostics,
        bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven,
    );

    assert!(
        diagnostics
            .by_kind(bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven)
            .any(|diagnostic| {
                diagnostic.primary_span().is_some_and(|span| {
                    crate::test_support::diagnostic_at_call(
                        &provider,
                        diagnostic,
                        span.source_id(),
                        source,
                        "inspect(incident)",
                    )
                })
            }),
        "{diagnostics:?}"
    );
}

#[test]
fn raw_slot_moves_preserve_only_live_disjoint_initialization() {
    for (non_overlapping, second, valid) in [
        (
            "trusted core.memory.non_overlapping<Header>(left = primary, left_count = 1, right = incident, right_count = 1),",
            "incident",
            true,
        ),
        (
            "trusted core.memory.non_overlapping<Header>(left = incident, left_count = 1, right = primary, right_count = 1),",
            "incident",
            true,
        ),
        ("", "incident", false),
        (
            "trusted core.memory.non_overlapping<Header>(left = primary, left_count = 0, right = incident, right_count = 1),",
            "incident",
            false,
        ),
        (
            "trusted core.memory.non_overlapping<Header>(left = primary, left_count = 1, right = incident, right_count = 1),",
            "primary",
            false,
        ),
    ] {
        let provider = compilation(&format!(
            r"
            trusted module api;
            using core.memory;
            struct Header {{ value: usize; }}
            trusted func read_both(pos primary: DataPointer<Header>, pos incident: DataPointer<Header>) -> usize
                requires(
                    trusted core.memory.valid_read<Header>(pointer = primary, count = 1),
                    trusted core.memory.aligned_for<Header>(pointer = primary),
                    trusted core.memory.initialized_as<Header>(pointer = primary),
                    trusted core.memory.valid_read<Header>(pointer = incident, count = 1),
                    trusted core.memory.aligned_for<Header>(pointer = incident),
                    trusted core.memory.initialized_as<Header>(pointer = incident),
                    {non_overlapping}
                )
                ensures(
                    !trusted core.memory.initialized_as<Header>(pointer = primary),
                    !trusted core.memory.initialized_as<Header>(pointer = incident),
                )
                uses(raw_memory)
            {{
                let first = trusted core.memory.read<Header>(primary);
                let second = trusted core.memory.read<Header>({second});
                return first.value + second.value;
            }}
        "
        ));

        let diagnostics = provider.check_diagnostics();

        bray_testing::assert_error_free(diagnostics, valid, format_args!("{non_overlapping} {second}"));

        if valid {
            let consumer_source = r"
                trusted module app;
                using core.memory;
                using example.package.api;
                trusted func forward(pos primary: DataPointer<example.package.api.Header>, pos incident: DataPointer<example.package.api.Header>) -> usize
                    requires(
                        trusted core.memory.valid_read<example.package.api.Header>(pointer = primary, count = 1),
                        trusted core.memory.aligned_for<example.package.api.Header>(pointer = primary),
                        trusted core.memory.initialized_as<example.package.api.Header>(pointer = primary),
                        trusted core.memory.valid_read<example.package.api.Header>(pointer = incident, count = 1),
                        trusted core.memory.aligned_for<example.package.api.Header>(pointer = incident),
                        trusted core.memory.initialized_as<example.package.api.Header>(pointer = incident),
                        CONTRACT
                    )
                    ensures(
                        !trusted core.memory.initialized_as<example.package.api.Header>(pointer = primary),
                        !trusted core.memory.initialized_as<example.package.api.Header>(pointer = incident),
                    )
                { return trusted example.package.api.read_both(primary, incident); }
            "
            .replace(
                "CONTRACT",
                &non_overlapping.replace("<Header>", "<example.package.api.Header>"),
            );

            let consumer = execution_consumer(&provider, &consumer_source);

            assert!(
                !consumer.check_diagnostics().has_errors(),
                "{non_overlapping}: {:?}",
                consumer.check_diagnostics()
            );
        }
    }
}

#[test]
fn spare_capacity_proofs_keep_contract_only_scalar_input_types() {
    assert_execution_consumer_checks(
        r"
        module api;
        func accepted(pos initialized: usize, pos count: usize, pos capacity: usize) -> usize
            requires(initialized <= capacity, count <= capacity - initialized)
            ensures(result <= capacity)
            executes(pure, total)
        { return initialized + count; }
    ",
        r"
        module app;
        using example.package.api;
        func forward(pos initialized: usize, pos count: usize, pos capacity: usize) -> usize
            requires(initialized <= capacity, count <= capacity - initialized)
            ensures(result <= capacity)
            executes(pure, total)
        { return example.package.api.accepted(initialized, count, capacity); }
    ",
    );
}

#[test]
fn relational_slice_bounds_use_live_count_facts_in_source_and_imports() {
    for (requirement, mutation, valid) in [
        ("count > 0, count <= values.length()", "", true),
        ("count >= 0, count <= values.length()", "", false),
        ("count > 0, count <= values.length()", "values = &empty[..];", false),
    ] {
        let provider = compilation(&format!(
            r"
            module api;
            func first(pos mut values: &[u8], pos count: usize) -> u8
                requires({requirement})
                executes(pure, total)
            {{
                let empty: [u8; 0] = [0; 0];
                {mutation}
                return values[0];
            }}
        "
        ));

        let diagnostics = provider.check_diagnostics();

        bray_testing::assert_error_free(diagnostics, valid, mutation);

        if valid {
            let consumer = execution_consumer(
                &provider,
                r"
                module app;
                using example.package.api;
                func forward(pos values: &[u8], pos count: usize) -> u8
                    requires(count > 0, count <= values.length())
                    executes(pure, total)
                { return example.package.api.first(values, count); }
            ",
            );

            assert!(!consumer.check_diagnostics().has_errors(), "{:?}", consumer.check_diagnostics());
        }
    }
}

/// Consumer that forwards the `narrow` result of the `api` provider and relies on its `result > 1` bound.
const FORWARD_NARROWED_BOUND_CONSUMER: &str = r"
module app;

using example.package.api;

func forward(pos value: usize) -> usize
    requires(value > 0)
    ensures(result > 1)
    executes(pure, total)
{
    return example.package.api.narrow(value);
}
";

#[test]
fn integer_precondition_proofs_use_current_entry_values() {
    for (mutation, valid) in [("", true), ("selection.address = 0;", false)] {
        let provider = compilation(&format!(
            r"
            module api;
            struct Selection {{ mut address: usize; }}
            func selected(pos value: usize) -> Selection
                requires(value > 0)
                ensures(result.address > 0)
                executes(pure, total)
            {{ return {{ address = value }}; }}
            func read(pos selection: &Selection) -> usize
                requires(selection.address > 1)
                ensures(result == selection.address)
                executes(pure, total)
            {{ return selection.address; }}
            func narrow(pos value: usize) -> usize
                requires(value > 0)
                ensures(result > 1)
                executes(pure, total)
            {{
                let mut selection = selected(value);
                if selection.address == 1 {{ return 2; }}
                {mutation}
                return read(&selection);
            }}
        "
        ));

        let diagnostics = provider.check_diagnostics();

        bray_testing::assert_error_free(diagnostics, valid, mutation);

        if valid {
            let consumer = execution_consumer(&provider, FORWARD_NARROWED_BOUND_CONSUMER);

            assert!(!consumer.check_diagnostics().has_errors(), "{:?}", consumer.check_diagnostics());
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                diagnostics,
                bray_diagnostics::DiagnosticKind::CheckingRequirementNotProven,
            );
        }
    }
}

#[test]
fn positive_scalar_and_field_bounds_survive_excluded_endpoints() {
    for projection in ["value", "selection.address"] {
        let provider = compilation(&format!(
            r"
            module api;
            struct Selection {{ address: usize; }}
            func selected(pos value: usize) -> Selection
                requires(value > 0)
                ensures(result.address > 0)
                executes(pure, total)
            {{ return {{ address = value }}; }}
            func narrow(pos value: usize) -> usize
                requires(value > 0)
                ensures(result > 1)
                executes(pure, total)
            {{
                let selection = selected(value);
                if {projection} == 1 {{ return 2; }}
                return {projection};
            }}
        "
        ));

        assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

        let consumer = execution_consumer(&provider, FORWARD_NARROWED_BOUND_CONSUMER);

        assert!(!consumer.check_diagnostics().has_errors(), "{:?}", consumer.check_diagnostics());
    }
}

#[test]
fn strong_compare_exchange_preserves_its_observed_value_relationship() {
    for (operation, scalar, initial, mutation, valid) in [
        ("compare_exchange", "usize", 0, "", true),
        ("compare_exchange", "usize", 0, "expected = 1;", true),
        ("compare_exchange", "usize", 0, "core.atomic.store<usize, 0>(binding, 0);", true),
        ("compare_exchange", "usize", 1, "expected = 0;", false),
        ("compare_exchange_weak", "usize", 0, "", false),
        ("compare_exchange", "isize", 0, "", false),
    ] {
        let source = format!(
            r"
            module api;
            using core.atomic;
            func select(pos binding: &core.atomic.Atomic<{scalar}>) -> {scalar}
                ensures(result > 0)
                executes(total)
            {{
                let mut expected: {scalar} = {initial};
                let (previous, acquired) = core.atomic.{operation}<{scalar}, 3, 1>(binding, expected = expected, desired = 1);
                {mutation}
                if acquired {{ return 1; }}
                return previous;
            }}
        "
        );

        let provider = compilation(&source);
        let diagnostics = provider.check_diagnostics();

        bray_testing::assert_error_free(diagnostics, valid, &source);

        if valid {
            let consumer = execution_consumer(
                &provider,
                r"
                module app;
                using core.atomic;
                using example.package.api;
                func forward(pos binding: &core.atomic.Atomic<usize>) -> usize
                    ensures(result > 0)
                    executes(total)
                { return example.package.api.select(binding); }
            ",
            );

            assert!(!consumer.check_diagnostics().has_errors(), "{:?}", consumer.check_diagnostics());
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                diagnostics,
                bray_diagnostics::DiagnosticKind::CheckingPostconditionNotProven,
            );

            assert!(
                !diagnostics.iter().any(|diagnostic| diagnostic.kind()
                    == bray_diagnostics::DiagnosticKind::CheckingExecutionGuaranteeNotProven),
                "the atomic operation remains total: {diagnostics:#?}"
            );
        }
    }
}

#[test]
fn imported_ordinary_predicate_meaning_tracks_completion_and_mutation() {
    let provider = compilation(
        r#"
        module api;

        struct Resource {
            mut open: bool;
            predicate complete(value: &Resource) = !value.open;
        }

        predicate finished(value: &Resource) = Resource.complete(value = value);
    "#,
    );

    for (body, valid) in [
        ("value.open = false;", true),
        ("value.open = true;", false),
        ("value.open = false; value.open = true;", false),
    ] {
        let source = format!(
            r#"
            module app;
            using example.package.api;

            func root(pos value: &mut example.package.api.Resource)
                executes(total)
                ensures(example.package.api.finished(value = &value.*))
            {{
                {body}
            }}
        "#
        );

        let consumer = execution_consumer(&provider, &source);
        let diagnostics = consumer.check_diagnostics();

        bray_testing::assert_error_free(diagnostics, valid, &source);
    }
}

#[test]
fn imported_predicate_meanings_reject_a_callable_result_as_a_parameter() {
    let provider = compilation(
        r#"
        module api;
        predicate ready(value: bool) = value;

        func answer(pos value: bool) -> bool
            ensures(result)
        {
            return true;
        }
    "#,
    );

    let original = export(&provider);
    let source = original.semantics();

    let result = source
        .constant_terms()
        .iter()
        .position(|term| {
            matches!(term, bray_package_interface::InterfaceConstantTerm::CallableArgument(ordinal)
            if ordinal.raw() == 1)
        })
        .expect("fixture sequence must contain the selected entry");

    let result = bray_package_interface::InterfaceConstantTermId::new(
        u32::try_from(result).expect("fixture value must fit the requested representation"),
    );

    for corrupt in [false, true] {
        let predicates = source.predicate_definitions().iter().map(|predicate| match predicate.state() {
            PredicateDefinitionState::Defined(summary) if corrupt => InterfacePredicateDefinition::new(
                predicate.signature().clone(),
                PredicateDefinitionState::Defined(summary.with_condition(Some(result), summary.domain())),
            ),
            _ => predicate.clone(),
        });

        let semantics = source.clone().with_declarations(
            source.callable_signatures().iter().cloned(),
            source.generic_declarations().iter().cloned(),
            source.callable_parameter_defaults().iter().cloned(),
            predicates,
        );

        let exported = PackageInterfaceExportBundle::try_new(
            original.surface().clone(),
            semantics,
            original.language_revision(),
            original.implementation_configuration().clone(),
        );

        assert_eq!(exported.is_ok(), !corrupt, "corrupt {corrupt}: {exported:?}");
    }
}

#[test]
fn generic_predicate_meanings_export_const_parameters() {
    let provider = compilation(
        r#"
        module api;
        predicate enough<const minimum: usize>(value: usize) = value >= minimum;
    "#,
    );

    let original = export(&provider);

    assert!(original.semantics().predicate_definitions().iter().any(|predicate| matches!(
        predicate.state(),
        PredicateDefinitionState::Defined(summary) if summary.condition().is_some()
    )));
}

#[test]
fn conditional_finalizer_completion_exports_with_declared_postconditions() {
    let source = r#"
        module api;

        struct Resource
        {
            mut open: bool;
            predicate complete(value: &Resource) = !value.open;

            finalize() -> Result<unit, unit>
                ensures(result matches Error(_) || Resource.complete(value = &self))
                when(Resource.complete(value = &self))
                {
                    executes(pure, total)
                    ensures(result matches Ok(_))
                }
            {
                if self.open
                {
                    return Error(unit);
                }

                return Ok(unit);
            }
        }
    "#;

    let provider = compilation(source);

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics(),);

    let bundle = export(&provider);

    let artifact = encode_package_interface(bundle).expect("fixture package interface must encode");

    let validated = ValidatedPackageInterface::try_new(
        artifact.bytes(),
        InterfaceValidationPolicy::new(InterfaceLanguageRevision::new(0)),
    )
    .expect("fixture validated package interface must be valid");

    let decoded = validated
        .decode_semantics(bundle.surface())
        .expect("fixture interface semantics must decode");

    assert_eq!(decoded.callable_contracts(), bundle.semantics().callable_contracts());

    let consumer = execution_consumer(
        &provider,
        r#"
        module app;
        using example.package.api;

        func root(pos value: example.package.api.Resource)
            requires(example.package.api.Resource.complete(value = &value))
        {
        }
    "#,
    );

    assert!(!consumer.check_diagnostics().has_errors(), "{:?}", consumer.check_diagnostics(),);
}

#[test]
fn imported_execution_domains_require_live_authority_and_ordinary_conditions() {
    let provider = compilation(
        r#"
        trusted module api;
        struct Owner { mut value: u64; }
        trusted predicate live(owner: &Owner);
        trusted func produce(pos value: u64) -> Owner
            ensures(result.value == value, trusted live(owner = &result)) executes(total)
        { return { value = value }; }
        trusted func observe(pos owner: &Owner) -> u64
            requires(trusted live(owner = owner), owner.value == 1) executes(total)
        { return owner.value; }
        func change(pos owner: &mut Owner) executes(total) { owner.value = 2; }
        "#,
    );

    for (body, valid) in [
        ("let owner = produce(1); return trusted observe(&owner);", true),
        ("let owner = produce(2); return trusted observe(&owner);", false),
        ("let owner: Owner = { value = 1 }; return trusted observe(&owner);", false),
        (
            "let mut owner = produce(1); change(&mut owner); return trusted observe(&owner);",
            false,
        ),
    ] {
        let source = format!(
            "module app; using example.package.api; func root() -> u64 executes(total) {{ {} }}",
            body.replace("Owner", "example.package.api.Owner")
                .replace("produce(", "example.package.api.produce(")
                .replace("observe(", "example.package.api.observe(")
                .replace("change(", "example.package.api.change(")
        );

        let consumer = execution_consumer(&provider, &source);

        bray_testing::assert_error_free(consumer.check_diagnostics(), valid, body);
    }
}

#[test]
fn execution_guarantees_reject_malformed_interface_contracts() {
    use bray_symbols::{CallableContractSet, CallablePhaseBehavior, SymbolOrdinal};

    let provider = compilation(
        r#"
            module api;

            func helper()
                executes(pure, total)
            {
            }

            func root()
                executes(pure, total)
            {
                helper();
            }
        "#,
    );

    let original = export(&provider);

    for corruption in 0..3 {
        let contracts = original
            .semantics()
            .callable_contracts()
            .iter()
            .filter(|_| corruption != 2)
            .map(|contract| {
                if corruption == 1 {
                    let phases = contract.contract().phase_behaviors();
                    let strip = |behavior: &CallablePhaseBehavior<_>| behavior.clone().with_execution_properties([]);

                    return bray_package_interface::InterfaceCallableContract::new(
                        contract.owner().clone(),
                        CallableContractSet::new(
                            [],
                            strip(phases.invocation()),
                            phases.deferred_execution().map(strip),
                        ),
                    );
                }

                let mut execution = contract.contract().execution_contract().clone();

                if corruption == 0 && !execution.domains.is_empty() {
                    Arc::make_mut(&mut execution.domains)[0].ordinal = SymbolOrdinal::new(99);
                }

                with_execution(contract, execution)
            })
            .collect::<Vec<_>>();

        let semantics = original
            .semantics()
            .clone()
            .with_contracts(original.semantics().constraints().iter().cloned(), contracts);

        let malformed = PackageInterfaceExportBundle::try_new(
            original.surface().clone(),
            semantics,
            original.language_revision(),
            original.implementation_configuration().clone(),
        );

        assert!(malformed.is_err(), "corruption {corruption} must be rejected");
    }
}

#[test]
fn execution_guarantees_export_only_certified_evidence() {
    for (clause, valid) in [
        ("executes(pure, total)", true),
        (
            r#"
                when(true)
                    {
                        ensures(false)
                    }
            "#,
            false,
        ),
    ] {
        let source = format!(
            r#"
                module app;

                func checked()
                    {clause}
                {{
                }}
            "#
        );

        let compilation = compilation(&source);

        let result = compilation
            .package_interface_export_bundle()
            .expect("fixture `package_interface_export_bundle` call must succeed");

        assert_eq!(result.is_ok(), valid, "{source}: {result:?}");
    }
}

#[test]
fn execution_guarantees_survive_provider_consumer_compilation() {
    let provider = compilation(
        r#"
            module api;

            func helper<T>() -> bool
                executes(total)
            {
                return true;
            }

            func guarded(pos flag: bool) -> bool
                when(flag)
                {
                    executes(pure, total)
                    ensures(result)
                }
            {
                if flag
                {
                    return true;
                }

                loop
                {
                }
            }

            func root() -> bool
                executes(total)
            {
                return helper<bool>();
            }
        "#,
    );

    let bundle = export(&provider);
    let artifact = encode_package_interface(bundle).expect("fixture package interface must encode");

    for (argument, valid) in [("true", true), ("false", false)] {
        let source = format!(
            r#"
                module app;

                using example.package.api.guarded;

                func caller() -> bool
                    executes(pure, total)
                    when(true)
                    {{
                        ensures(result)
                    }}
                {{
                    return example.package.api.guarded({argument});
                }}
            "#
        );

        let consumer = crate::test_support::compilation_with_dependencies(
            &source,
            [DependencyInterfaceInput::new(
                PackageIdentity::try_new("example.package").expect("fixture package identity must be valid"),
                InterfaceProductIdentity::try_new("library").expect("fixture interface product identity must be valid"),
                "provider.brayi",
                artifact.shared_bytes(),
                InterfaceValidationPolicy::new(InterfaceLanguageRevision::new(0)),
            )],
        );

        bray_testing::assert_diagnostic_free(consumer.check_diagnostics(), valid, &source);
    }
}

#[test]
fn execution_guarantees_preserve_imported_trait_requirements() {
    let provider = compilation(
        r#"
            module api;

            trait Readable
            {
                func read(pos flag: bool) -> bool
                    when(flag)
                    {
                        executes(total)
                        ensures(result)
                    };
            }
        "#,
    );

    for (property, valid) in [("executes(total)", true), ("", false)] {
        let source = format!(
            r#"
                module app;

                using example.package.api.Readable;

                struct Value
                {{
                }}

                impl Value(example.package.api.Readable)
                {{
                    func read(pos flag: bool) -> bool
                        when(flag)
                        {{
                            {property}
                            ensures(result)
                        }}
                    {{
                        return true;
                    }}
                }}
            "#
        );

        let consumer = execution_consumer(&provider, &source);

        bray_testing::assert_diagnostic_free(consumer.check_diagnostics(), valid, &source);
    }
}

#[test]
fn execution_guarantees_preserve_selected_predicate_guards() {
    let provider = compilation(
        r#"
            module api;

            predicate ready(flag: bool) = flag;

            func guarded(pos flag: bool)
                executes(total)
                requires(ready(flag))
            {
            }
        "#,
    );

    for (negation, valid) in [("", true), ("!", false)] {
        let source = format!(
            r#"
                module app;

                using example.package.api;

                func caller(pos flag: bool)
                    requires({negation}example.package.api.ready(flag))
                    executes(total)
                {{
                    example.package.api.guarded(flag);
                }}
            "#
        );

        let consumer = execution_consumer(&provider, &source);

        bray_testing::assert_diagnostic_free(consumer.check_diagnostics(), valid, &source);
    }
}

#[test]
fn total_scope_cleanup_certifies_the_reached_owners() {
    let owners = r#"
        extern func observe();
        struct Payload { destruct() { observe(); } }
        struct Remaining { destruct() executes(total) {} }
        struct Pair { boxed: box Payload; remaining: Remaining; }
        struct Finalized
        {
            child: (box Payload)?;
            finalize() executes(total) {}
        }
    "#;

    let provider = compilation(&format!("module api; {owners}"));
    let dependency = execution_dependency(&provider);

    for (guard, valid) in [("keep", true), ("!keep", false)] {
        for imported in [false, true] {
            let (prefix, module) = if imported {
                ("using example.package.api;", "example.package.api.")
            } else {
                (owners, "")
            };

            let source = format!(
                r#"
                module app;
                {prefix}
                func relay(pos value: box {module}Payload, pos keep: bool, pos remaining: {module}Remaining)
                    -> (box {module}Payload)?
                    when({guard}) {{ executes(total) }}
                {{
                    let result: (box {module}Payload)? = if keep {{ yield value; }} else {{ yield none; }};
                    return result;
                }}

                func relay_field(pos value: {module}Pair, pos keep: bool)
                    -> (box {module}Payload)?
                    when({guard}) {{ executes(total) }}
                {{
                    let result: (box {module}Payload)? = if keep {{ yield value.boxed; }} else {{ yield none; }};
                    return result;
                }}

                func finalize_without_child(pos value: {module}Finalized)
                    when(value.child matches none) {{ executes(total) }}
                {{}}
            "#
            );

            let compilation = if imported {
                crate::test_support::compilation_with_dependencies(&source, [dependency.clone()])
            } else {
                compilation(&source)
            };

            let diagnostics = compilation.check_diagnostics();

            if valid {
                assert!(
                    diagnostics.is_empty(),
                    "{source}: {}",
                    super::fixtures::diagnostic_messages(diagnostics)
                );
            } else {
                bray_testing::assert_goal_state_diagnostic_kind(
                    diagnostics,
                    bray_diagnostics::DiagnosticKind::CheckingExecutionGuaranteeNotProven,
                );
            }
        }
    }
}

#[test]
fn successful_admission_keeps_guarded_completion_evidence() {
    let definition = r#"
        func observe(pos flag: bool)
            requires(assert(flag))
            when(flag) { executes(pure, total) }
        {}
    "#;

    let provider = compilation(&format!("module api; {definition}"));
    let dependency = execution_dependency(&provider);

    for (property, requires, valid) in [
        ("pure", "", true),
        ("total", "requires(flag)", true),
        ("total", "", false),
    ] {
        for imported in [false, true] {
            let (prefix, observe) = if imported {
                ("using example.package.api;".to_owned(), "example.package.api.observe")
            } else {
                (definition.to_owned(), "observe")
            };

            let source = format!(
                r#"
                module app;
                {prefix}
                func root(pos flag: bool) {requires} executes({property})
                {{
                    let choice: i32 = if flag {{ yield 1; }} else {{ yield 2; }};
                    {observe}(flag);
                }}
            "#
            );

            let checked = if imported {
                crate::test_support::compilation_with_dependencies(&source, [dependency.clone()])
            } else {
                compilation(&source)
            };

            let diagnostics = checked.check_diagnostics();

            if valid {
                assert!(
                    !diagnostics.has_errors(),
                    "{source}: {}",
                    super::fixtures::diagnostic_messages(diagnostics)
                );
            } else {
                bray_testing::assert_goal_state_diagnostic_kind(
                    diagnostics,
                    bray_diagnostics::DiagnosticKind::CheckingExecutionGuaranteeNotProven,
                );
            }
        }
    }
}

#[test]
fn execution_guarantees_round_trip_and_reject_result_as_an_entry_guard() {
    let provider = compilation(
        r#"
            module api;

            func checked(pos flag: bool) -> bool
                when(flag)
                {
                    executes(pure, total)
                    ensures(result, flag)
                }
            {
                return true;
            }

            func required(pos flag: bool) -> bool
                requires(flag)
                executes(pure, total)
            {
                return flag;
            }

            func caller() -> bool
            {
                return required(true);
            }

            func required_components(pos flags: (bool, [bool; 2])) -> (bool, [bool; 2])
                requires(flags.0, flags.1[0])
                executes(pure, total)
                ensures(result.0, result.1[0])
            {
                return flags;
            }
        "#,
    );

    let original = export(&provider);

    let artifact = encode_package_interface(original).expect("fixture package interface must encode");

    let validated = ValidatedPackageInterface::try_new(
        artifact.bytes(),
        InterfaceValidationPolicy::new(InterfaceLanguageRevision::new(0)),
    )
    .expect("fixture validated package interface must be valid");

    let decoded = validated
        .decode_semantics(original.surface())
        .expect("fixture interface semantics must decode");

    assert_eq!(decoded.callable_contracts(), original.semantics().callable_contracts());

    use bray_package_interface::{
        InterfaceConstantTerm, InterfaceMalformedCause, InterfaceSemanticRecordKind, InterfaceValidationContext,
        InterfaceValidationError, PackageInterfaceExportBuildError,
    };

    let checked = original
        .surface()
        .exports()
        .iter()
        .find(|edge| edge.name().as_str() == "checked")
        .expect("fixture function is exported")
        .target();

    let mut contracts = decoded.callable_contracts().to_vec();

    let index = contracts
        .iter()
        .position(|contract| contract.owner() == checked)
        .expect("fixture function has a decoded contract");

    let mut execution = contracts[index].contract().execution_contract().clone();

    let domain = Arc::make_mut(&mut execution.domains)
        .iter_mut()
        .find(|domain| !domain.entry.is_empty())
        .expect("fixture function has a guarded domain");

    // The result follows the selected function's one input in execution terms.
    let result_term = InterfaceConstantTerm::CallableArgument(bray_symbols::SymbolOrdinal::new(1));

    let result_index = decoded
        .constant_terms()
        .iter()
        .position(|term| *term == result_term)
        .expect("fixture exports a one-argument callable result term");

    let result = bray_package_interface::InterfaceConstantTermId::new(
        u32::try_from(result_index).expect("fixture result term index"),
    );

    domain.entry = Arc::from([result]);
    contracts[index] = with_execution(&contracts[index], execution);

    let semantics = decoded.clone().with_contracts(decoded.constraints().iter().cloned(), contracts);

    let error = PackageInterfaceExportBundle::try_new(
        original.surface().clone(),
        semantics,
        original.language_revision(),
        original.implementation_configuration().clone(),
    )
    .expect_err("an entry guard cannot read the callable result");

    assert_eq!(
        error,
        PackageInterfaceExportBuildError::Validation(InterfaceValidationError::Malformed {
            context: InterfaceValidationContext::SemanticRecord {
                kind: InterfaceSemanticRecordKind::CallableContracts,
                index: u64::try_from(index).expect("fixture contract index"),
            },
            cause: InterfaceMalformedCause::SemanticRule {
                rule: bray_diagnostics::DiagnosticInterfaceSemanticRule::TermArgumentOutOfRange,
                subject: Some(bray_diagnostics::DiagnosticInterfaceSemanticSubject::Parameter(1)),
            },
        }),
    );
}

#[test]
fn execution_guarantees_retain_foreign_trust_and_caller_obligations() {
    let provider = compilation_from_sources_for_product_with_platform_services_and_worker_budget(
        [r#"
            trusted module api;

            @link(name = "c")
            @abi(c)
            @symbol(name = "foreign_truth")
            extern trusted func asserted() -> bool
                executes(total)
                uses(foreign_call);

            @link(name = "c")
            @symbol(name = "foreign_value")
            extern trusted static VALUE: i32;
        "#],
        ProductKind::Library,
        [],
        WorkerBudget::default(),
        None,
        [bray_symbols::NativeLinkRequirement::new(
            bray_base::NonEmptySharedStr::try_new("c").expect("fixture non empty shared str must be valid"),
            bray_symbols::NativeLinkKind::Dynamic,
        )],
    );

    assert!(provider.check_diagnostics().is_empty(), "{:?}", provider.check_diagnostics());

    let bundle = export(&provider);

    assert_eq!(bundle.native_boundaries().len(), 2);

    for boundary in bundle.native_boundaries() {
        assert_eq!(boundary.links().len(), 1);
        assert_eq!(boundary.links()[0].name(), "c");

        assert_eq!(boundary.links()[0].kind(), bray_symbols::NativeLinkKind::Dynamic);
    }

    for (trust, valid) in [("trusted ", true), ("", false)] {
        let source = format!(
            r#"
                {trust}module app;

                using example.package.api.asserted;

                {trust}func caller() -> bool
                    uses(foreign_call)
                    executes(total)
                {{
                    return trusted example.package.api.asserted();
                }}
            "#
        );

        let consumer = execution_consumer(&provider, &source);

        bray_testing::assert_diagnostic_free(consumer.check_diagnostics(), valid, &source);
    }
}

#[test]
fn execution_guarantees_follow_transitive_provider_dependencies() {
    let provider = compilation(
        r#"
            module api;

            func checked()
                executes(pure, total)
            {
            }
        "#,
    );

    let package = PackageIdentity::try_new("example.wrapper").expect("fixture package identity must be valid");

    let identity = bray_package_interface::PackageInterfaceIdentity::try_new(
        package.clone(),
        package_version(),
        InterfaceProductIdentity::try_new("library").expect("fixture interface product identity must be valid"),
        bray_package_interface::InterfaceProductKind::Library,
        "public",
    )
    .expect("fixture package interface identity must be valid");

    let source = r#"
        module api;

        using example.package.api;

        func wrapped()
            executes(pure, total)
        {
            example.package.api.checked();
        }
    "#;

    let request = CompilationRequest::new(package, test_source_inputs("wrapper", [source]))
        .with_dependency_interfaces([execution_dependency(&provider)])
        .with_package_interface_export(PackageInterfaceExportRequest::new(identity, InterfaceLanguageRevision::new(0)));

    let wrapper = Compilation::load(request);

    assert!(wrapper.check_diagnostics().is_empty(), "{:?}", wrapper.check_diagnostics());

    for include_provider in [true, false] {
        let mut dependencies = vec![execution_dependency(&wrapper)];

        if include_provider {
            dependencies.push(execution_dependency(&provider));
        }

        let consumer = crate::test_support::compilation_with_dependencies(
            r#"
                module app;

                using example.wrapper.api;

                func caller()
                    executes(pure, total)
                {
                    example.wrapper.api.wrapped();
                }
            "#,
            dependencies,
        );

        bray_testing::assert_diagnostic_free(consumer.check_diagnostics(), include_provider, "");
    }
}

#[test]
fn imported_trusted_contracts_preserve_requirements_and_live_witnesses() {
    let provider = compilation(
        r#"
        trusted module api;
        struct Owner { mut epoch: u64; }
        @copy struct NegativeOwner { epoch: u64; }
        trusted predicate dangerous(owner: &NegativeOwner);
        trusted func negative_owner() -> NegativeOwner
            ensures(!trusted dangerous(&result)) { return { epoch = 1 }; }
        trusted predicate live(owner: &Owner);
        trusted func owner() -> Owner
            ensures(trusted live(&result)) { return { epoch = 1 }; }
        trusted func conditional_owner(pos ready: bool) -> Owner
            when(ready) { ensures(trusted live(&result)) } { return { epoch = 1 }; }
        trusted func observe(pos value: &Owner)
            requires(trusted live(value)) {}
        callable Observer = func(pos value: &Owner)
            requires(trusted live(value));
    "#,
    );

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    let bundle = export(&provider);
    let artifact = encode_package_interface(bundle).expect("fixture package interface must encode");

    let validated = ValidatedPackageInterface::try_new(
        artifact.bytes(),
        InterfaceValidationPolicy::new(InterfaceLanguageRevision::new(0)),
    )
    .expect("fixture validated package interface must be valid");

    let decoded = validated
        .decode_semantics(bundle.surface())
        .expect("fixture interface semantics must decode");

    assert_eq!(&decoded, bundle.semantics());

    for (body, valid) in [
        ("let value = example.package.api.negative_owner(); let copied = value;", false),
        (
            "let value = example.package.api.owner(); trusted example.package.api.observe(&value);",
            true,
        ),
        (
            "let value = example.package.api.conditional_owner(true); trusted example.package.api.observe(&value);",
            true,
        ),
        (
            "let value = example.package.api.conditional_owner(false); trusted example.package.api.observe(&value);",
            false,
        ),
        (
            "let value = example.package.api.owner(); let moved = value; trusted example.package.api.observe(&moved);",
            true,
        ),
        (
            "let value: example.package.api.Owner = { epoch = 1 }; trusted example.package.api.observe(&value);",
            false,
        ),
        (
            "let mut value = example.package.api.owner(); value.epoch = 2; trusted example.package.api.observe(&value);",
            false,
        ),
        (
            "let erased: func(pos value: &example.package.api.Owner) = example.package.api.observe;",
            false,
        ),
    ] {
        let consumer = execution_consumer(
            &provider,
            &format!(
                r#"
            module app;
            using example.package.api;
            func caller() {{ {body} }}
        "#
            ),
        );

        bray_testing::assert_error_free(consumer.check_diagnostics(), valid, body);
    }
}

#[test]
fn imported_mixed_predicate_conditions_preserve_trusted_occurrences() {
    let provider = compilation(
        r#"
        trusted module api;
        trusted predicate live(value: u64);
        trusted predicate ready(value: u64);
        trusted predicate live_bool(value: &bool);
        trusted predicate live_byte(value: &u8);
        func observe_array(pos value: &[u8; 1]) requires(trusted live_byte(&value[0])) {}
        func observe_component(pos value: &(bool, bool)) requires(trusted live_bool(&value.0)) {}
        func observe(pos value: u64, pos flag: bool)
            requires((trusted live(value)) || flag) {}
        func observe_guarded(pos value: u64)
            requires(trusted ready(value) || trusted live(value)) {}
        trusted func make(pos value: u64) -> u64
            when(trusted ready(value)) { ensures(trusted live(result)) } { return value; }
        trusted predicate borrow_ready(value: &u8);
        trusted func make_borrowed(pos value: &u8) -> u64
            when(trusted borrow_ready(value)) { ensures(trusted live(result)) } { return 0; }
        trusted func make_borrowed_pure(pos value: &u8) -> u64 executes(pure, total)
            when(trusted borrow_ready(value)) { ensures(trusted live(result)) } { return 0; }
        func observe_live(pos value: u64) requires(trusted live(value)) {}
    "#,
    );

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    let bundle = export(&provider);
    let artifact = encode_package_interface(bundle).expect("fixture package interface must encode");

    let validated = ValidatedPackageInterface::try_new(
        artifact.bytes(),
        InterfaceValidationPolicy::new(InterfaceLanguageRevision::new(0)),
    )
    .expect("fixture validated package interface must be valid");

    assert_eq!(
        &validated
            .decode_semantics(bundle.surface())
            .expect("fixture exported semantics must decode"),
        bundle.semantics()
    );

    for (precondition, body, valid) in [
        ("", "trusted observe(value, flag);", false),
        ("requires(trusted live(value))", "trusted observe(value, flag);", true),
        ("requires(flag)", "trusted observe(value, flag);", true),
        ("requires(trusted ready(value))", "trusted observe_guarded(value);", true),
        ("", "trusted observe_guarded(value);", false),
        ("requires(trusted ready(value))", "trusted observe_live(make(value));", true),
        ("", "trusted observe_live(make(value));", false),
    ] {
        let precondition = precondition
            .replace("live(", "example.package.api.live(")
            .replace("ready(", "example.package.api.ready(");

        let body = body
            .replace("observe(", "example.package.api.observe(")
            .replace("observe_guarded(", "example.package.api.observe_guarded(")
            .replace("observe_live(", "example.package.api.observe_live(")
            .replace("make(", "example.package.api.make(");

        let source = format!(
            r#"
            module app;
            using example.package.api;
            func caller(pos value: u64, pos flag: bool) {precondition} {{ {body} }}
        "#
        );

        let consumer = execution_consumer(&provider, &source);

        if valid {
            assert!(
                !consumer.check_diagnostics().has_errors(),
                "{source}: {:?}",
                consumer.check_diagnostics()
            );
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                consumer.check_diagnostics(),
                bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven,
            );
        }
    }

    for (body, valid) in [
        (
            "trusted example.package.api.observe_live(example.package.api.make_borrowed(&value));",
            true,
        ),
        (
            "trusted example.package.api.observe_live(example.package.api.make_borrowed_pure(&value));",
            true,
        ),
        (
            "value = 1; trusted example.package.api.observe_live(example.package.api.make_borrowed_pure(&value));",
            false,
        ),
        (
            "value = 1; trusted example.package.api.observe_live(example.package.api.make_borrowed(&value));",
            false,
        ),
    ] {
        let source = format!(
            r#"
            module app;
            using example.package.api;
            func caller(pos mut value: u8) requires(trusted example.package.api.borrow_ready(&value)) {{ {body} }}
        "#
        );

        let consumer = execution_consumer(&provider, &source);

        if valid {
            assert!(
                !consumer.check_diagnostics().has_errors(),
                "{source}: {:?}",
                consumer.check_diagnostics()
            );
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                consumer.check_diagnostics(),
                bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven,
            );
        }
    }

    for (precondition, valid) in [
        ("requires(trusted example.package.api.live_bool(&value.0))", true),
        ("", false),
    ] {
        let source = format!(
            r#"
            module app;
            using example.package.api;
            func caller(pos value: &(bool, bool)) {precondition} {{ trusted example.package.api.observe_component(value); }}
        "#
        );

        let consumer = execution_consumer(&provider, &source);

        if valid {
            assert!(
                !consumer.check_diagnostics().has_errors(),
                "{source}: {:?}",
                consumer.check_diagnostics()
            );
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                consumer.check_diagnostics(),
                bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven,
            );
        }
    }

    for (precondition, valid) in [
        ("requires(trusted example.package.api.live_byte(&value[0]))", true),
        ("", false),
    ] {
        let source = format!(
            r#"
            module app;
            using example.package.api;
            func caller(pos value: &[u8; 1]) {precondition} {{ trusted example.package.api.observe_array(value); }}
        "#
        );

        let consumer = execution_consumer(&provider, &source);

        if valid {
            assert!(
                !consumer.check_diagnostics().has_errors(),
                "{source}: {:?}",
                consumer.check_diagnostics()
            );
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                consumer.check_diagnostics(),
                bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven,
            );
        }
    }
}

#[test]
fn nullable_pattern_contracts_survive_interface_transport() {
    for (parameter, argument) in [("u32?", "value"), ("&(u32?)", "&value")] {
        for pattern in ["none", "?_"] {
            let provider = compilation(&format!(
                r#"
        module api;
        func selected(pos value: {parameter}) requires(value matches {pattern}) executes(total) {{}}
    "#,
            ));

            assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

            for (value, valid) in [("none", pattern == "none"), ("1", pattern == "?_")] {
                let source = format!(
                    "module app; using example.package.api; func root() executes(total) {{ let value: u32? = {value}; example.package.api.selected({argument}); }}"
                );

                let consumer = execution_consumer(&provider, &source);

                bray_testing::assert_error_free(consumer.check_diagnostics(), valid, &source);
            }
        }
    }
}

#[test]
fn imported_cleanup_guarantees_reach_following_calls() {
    let provider = compilation(
        r#"
        trusted module api;
        trusted predicate ready();
        struct Producer {
            tag: u8;
            trusted destruct() ensures(trusted ready()) executes(total) {}
        }
        func observe() requires(trusted ready()) executes(pure, total) {}
    "#,
    );

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    for (interference, valid) in [
        ("", true),
        ("{ let other: Interference = { tag = 0 }; }", true),
    ] {
        let source = format!(
            r#"
            module app;
            using example.package.api;
            struct Interference {{ tag: u8; destruct() executes(total) {{}} }}
            func caller() {{
                {{ let value: example.package.api.Producer = {{ tag = 0 }}; }}
                {interference}
                trusted example.package.api.observe();
            }}
        "#
        );

        let consumer = execution_consumer(&provider, &source);
        let diagnostics = consumer.check_diagnostics();

        bray_testing::assert_goal_state_diagnostic_outcome(
            diagnostics,
            (!valid).then_some(bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven),
            &source,
        );
    }
}

#[test]
fn imported_cleanup_postconditions_follow_the_updated_borrowed_storage() {
    let provider = compilation(
        r#"
        trusted module api;
        struct Owner { mut epoch: u64; }
        trusted predicate live(value: &Owner);
        struct Writer {
            slot: &mut Owner;
            trusted destruct() ensures(trusted live(&self.slot.*)) { self.slot.epoch = 1; }
        }
        func observe(pos owner: &Owner) requires(trusted live(owner)) {}
    "#,
    );

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    for (mutation, observed, valid) in [
        ("", "first", true),
        ("", "second", false),
        ("first.epoch = 2;", "first", false),
    ] {
        let source = format!(
            r#"
            module app;
            using example.package.api;
            func caller() {{
                let mut first: example.package.api.Owner = {{ epoch = 0 }};
                let second: example.package.api.Owner = {{ epoch = 0 }};
                {{ let writer: example.package.api.Writer = {{ slot = &mut first }}; }}
                {mutation}
                trusted example.package.api.observe(&{observed});
            }}
        "#
        );

        let consumer = execution_consumer(&provider, &source);
        let diagnostics = consumer.check_diagnostics();

        bray_testing::assert_goal_state_diagnostic_outcome(
            diagnostics,
            (!valid).then_some(bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven),
            &source,
        );
    }
}

#[test]
fn imported_union_variant_contracts_preserve_checked_tags() {
    let provider = compilation(
        r#"
        module api;
        func create() -> Result<u32, u32> ensures(result matches Ok(_)) executes(total) { return Ok(7); }
        const func observe(pos value: &Result<u32, u32>) -> u32
            requires(value matches Ok(_)) executes(pure, total)
        {
            match value {
                case Ok(_) { return 7; }
                case Error(_) { panic("unreachable"); }
            }
        }
    "#,
    );

    for (body, valid) in [
        (
            "let value = example.package.api.create(); _ = example.package.api.observe(&value);",
            true,
        ),
        ("let value = relay(); _ = example.package.api.observe(&value);", true),
        (
            "let value: Result<u32, u32> = Error(7); _ = example.package.api.observe(&value);",
            false,
        ),
    ] {
        let source = format!(
            "module app; using example.package.api;
             func relay() -> Result<u32, u32> ensures(result matches Ok(_)) executes(total) {{ return example.package.api.create(); }}
             func root() executes(total) {{ {body} }}"
        );

        let consumer = execution_consumer(&provider, &source);

        bray_testing::assert_error_free(consumer.check_diagnostics(), valid, body);
    }
}

#[test]
fn imported_forwarded_carrier_preserves_its_original_boundary() {
    let provider = compilation(
        r#"
        trusted module api;
        struct Marker {}
        struct Guard { marker: Marker; }
        struct Wrapper { guard: Guard; }
        trusted predicate held(marker: &Marker);
        trusted func acquire() -> Guard
            ensures(trusted held(&result.marker)) executes(pure, total)
        { return { marker = Marker {} }; }
        func wrap() -> Wrapper
            ensures(trusted held(&result.guard.marker)) executes(pure, total)
        { return { guard = acquire() }; }
        func observe(pos guard: &Guard)
            requires(trusted held(&guard.marker)) executes(pure, total) {}
    "#,
    );

    for (body, valid) in [
        (
            "let wrapper = example.package.api.wrap(); let guard = wrapper.guard; trusted example.package.api.observe(&guard);",
            true,
        ),
        ("let marker = example.package.api.wrap().guard.marker;", false),
    ] {
        let source = format!(
            r#"
            module app;
            using example.package.api;
            func root() {{ {body} }}
        "#
        );

        let application = execution_consumer(&provider, &source);
        let diagnostics = application.check_diagnostics();

        bray_testing::assert_error_free(diagnostics, valid, &source);
    }
}

#[test]
fn imported_static_owner_retains_initializer_authority() {
    let provider = compilation(
        r#"
        trusted module api;
        struct Marker {}
        struct Owner { marker: Marker; }
        trusted predicate held(marker: &Marker);
        trusted const func create() -> Owner
            ensures(trusted held(&result.marker)) executes(pure, total)
        { return { marker = Marker {} }; }
        static OWNER: Owner = create();
        extern func opaque();
        func observe(pos owner: &Owner) requires(trusted held(&owner.marker)) {}
    "#,
    );

    for (body, valid) in [
        (
            "trusted example.package.api.observe(&example.package.api.OWNER); example.package.api.opaque(); trusted example.package.api.observe(&example.package.api.OWNER);",
            true,
        ),
        (
            "let owner = example.package.api.Owner { marker = example.package.api.Marker {} }; trusted example.package.api.observe(&owner);",
            false,
        ),
    ] {
        let source = format!("module app; using example.package.api; func root() {{ {body} }}");
        let consumer = execution_consumer(&provider, &source);

        bray_testing::assert_error_free(consumer.check_diagnostics(), valid, body);
    }
}

#[test]
fn rejects_forging_an_imported_owner_with_a_trusted_destructor() {
    for (guarantee, body) in [
        ("executes(total)", ""),
        (
            "when(self.ready) { executes(total) }",
            "if !self.ready { panic(\"not ready\"); }",
        ),
    ] {
        let declarations = format!(
            r#"
            trusted module api;
            trusted predicate live<T>(owner: &Owner<T>);
            struct Owner<T> requires(trusted live<T>(owner = &self)) {{
                value: bool;
                ready: bool;
                trusted destruct() requires(trusted live<T>(owner = &self)) {guarantee} {{ {body} }}
            }}
            func dispose(pos owner: Owner<bool>) requires(trusted live<bool>(owner = &owner)) {{}}
        "#
        );

        let provider = compilation(&declarations);

        assert!(
            !provider.check_diagnostics().has_errors(),
            "{declarations}: {:#?}",
            provider.check_diagnostics()
        );

        let consumer = execution_consumer(
            &provider,
            r#"
            module app;
            using example.package.api;
            func dispose(pos owner: example.package.api.Owner<bool>)
                requires(trusted example.package.api.live<bool>(owner = &owner)) {}
            func forged() { let owner: example.package.api.Owner<bool> = { value = false, ready = true }; }
        "#,
        );

        for application in [&provider, &consumer] {
            let key = crate::test_support::source_function_body_key(application, "dispose");

            let bound = application.bound_unit(key).expect("fixture callable must bind successfully");

            assert!(!bound.diagnostics().has_errors(), "{bound:#?}");
        }

        bray_testing::assert_goal_state_diagnostic_kind(
            consumer.check_diagnostics(),
            bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven,
        );
    }
}

#[test]
fn imported_predicate_iteration_reuses_checked_producer_bodies_and_finite_evidence() {
    let provider = compilation(&crate::test_support::finite_iterator_source(
        "self.remaining -= 1; return true;",
    ));

    assert!(
        !provider.check_diagnostics().has_errors(),
        "{:#?}",
        provider.check_diagnostics()
    );

    let bundle = export(&provider);

    assert!(!bundle.constant_callable_bodies().is_empty());

    let consumer = crate::test_support::compilation_with_dependencies(
        r#"
        module app;
        using example.package.api;

        func caller(pos value: example.package.api.Items)
            requires(example.package.api.every(value = value))
        {
        }
        "#,
        [super::fixtures::implementation_dependency(bundle)],
    );

    assert!(
        !consumer.check_diagnostics().has_errors(),
        "{:#?}",
        consumer.check_diagnostics()
    );
}

#[test]
fn imported_const_trait_calls_retain_their_declared_generic_premises() {
    assert_execution_consumer_checks(
        r#"
        module api;

        trait Readable
        {
            const func read() -> bool executes(pure, total);
        }

        const func forward<T>(pos value: &T) -> bool with(T: Readable)
        {
            return value.read();
        }
    "#,
        r#"
        module app;

        using example.package.api;

        struct Flag
        {
        }

        impl Flag(example.package.api.Readable)
        {
            const func read() -> bool executes(pure, total)
            {
                return true;
            }
        }

        func main(pos value: Flag)
            requires(example.package.api.forward<Flag>(&value))
        {
        }
    "#,
    );
}

#[test]
fn imported_checked_edges_retain_the_producers_selected_entry_domain() {
    let provider = compilation(
        r"
        trusted module api;

        struct Token
        {
        }

        trusted predicate admitted(value: &Token);

        trusted func leaf(pos value: &Token)
            requires(trusted admitted(value))
            executes(total)
        {
        }

        trusted func wrapper(pos value: &Token)
            requires(trusted admitted(value))
            executes(total)
        {
            trusted leaf(value);
        }
    ",
    );

    assert!(
        !provider.check_diagnostics().has_errors(),
        "{:#?}",
        provider.check_diagnostics()
    );

    for (entry, valid) in [
        ("requires(trusted example.package.api.admitted(value))", true),
        ("", false),
    ] {
        let source = format!(
            r"
            trusted module app;

            using example.package.api;

            trusted func caller(pos value: &example.package.api.Token)
                {entry}
                executes(total)
            {{
                trusted example.package.api.wrapper(value);
            }}
        "
        );

        let consumer = execution_consumer(&provider, &source);

        bray_testing::assert_goal_state_diagnostic_outcome(
            consumer.check_diagnostics(),
            (!valid).then_some(bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven),
            &source,
        );
    }
}

#[test]
fn imported_checked_edges_preserve_the_selected_conditional_property() {
    let provider = compilation(
        r"
        module api;

        func leaf(pos ready: bool)
            when(ready)
            {
                executes(total)
            }
        {
            if !ready
            {
                assert(false);
            }
        }

        func wrapper(pos ready: bool)
            when(ready)
            {
                executes(total)
            }
        {
            leaf(ready);
        }
    ",
    );

    assert!(
        !provider.check_diagnostics().has_errors(),
        "{:#?}",
        provider.check_diagnostics()
    );

    for (value, valid) in [("true", true), ("false", false)] {
        let source = format!(
            r"
            module app;

            using example.package.api;

            func caller()
                executes(total)
            {{
                example.package.api.wrapper({value});
            }}
        "
        );

        let consumer = execution_consumer(&provider, &source);

        bray_testing::assert_goal_state_diagnostic_outcome(
            consumer.check_diagnostics(),
            (!valid).then_some(bray_diagnostics::DiagnosticKind::CheckingExecutionGuaranteeNotProven),
            &source,
        );
    }
}

#[test]
fn checked_total_calls_support_imported_static_termination() {
    let declarations = [
        r"
        trusted module api;

        using core.memory;

        struct Marker
        {
        }

        struct Owner
        {
            marker: Marker;
            value: u32;
        }

        const func prepared() -> (Marker, u32)
        {
            return (
                Marker
                {
                },
                7,
            );
        }
    ",
        crate::test_support::CLEANUP_TAKEOVER_SOURCE,
    ]
    .concat();

    let provider = compilation(&declarations);

    assert!(
        !provider.check_diagnostics().has_errors(),
        "{:#?}",
        provider.check_diagnostics()
    );

    let source = compilation(&format!(
        r"
        {declarations}

        static STORAGE: Uninit<Owner> =
        {{
            let value = prepared();

            yield kept<Owner>(
                {{
                    marker = value.0,
                    value = value.1,
                }}
            );
        }};
    "
    ));

    assert!(!source.check_diagnostics().has_errors(), "{:#?}", source.check_diagnostics());

    let consumer = crate::test_support::compilation_with_dependencies(
        r"
        module app;

        using core.memory;
        using example.package.api;

        static STORAGE: Uninit<example.package.api.Owner> =
        {
            let value = example.package.api.prepared();

            yield example.package.api.kept<example.package.api.Owner>(
                {
                    marker = value.0,
                    value = value.1,
                }
            );
        };
    ",
        [super::fixtures::implementation_dependency(export(
            &provider,
        ))],
    );

    assert!(
        !consumer.check_diagnostics().has_errors(),
        "{:#?}",
        consumer.check_diagnostics()
    );
}

#[test]
fn guarded_callable_types_preserve_generic_inputs_across_interfaces() {
    let provider = compilation(
        r#"
        module api;
        callable Action<T> = func(pos flag: bool, pos value: T) -> T
            when(flag) { executes(pure) };
        func supplied<T>(pos flag: bool, pos value: T) -> T
            when(flag) { executes(pure) }
        { return value; }
    "#,
    );

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    let original = export(&provider);
    let artifact = encode_package_interface(original).expect("guarded callable interface encodes");

    let validated = ValidatedPackageInterface::try_new(
        artifact.bytes(),
        InterfaceValidationPolicy::new(InterfaceLanguageRevision::new(0)),
    )
    .expect("guarded callable interface validates");

    let decoded = validated
        .decode_semantics(original.surface())
        .expect("guarded callable semantics decode");

    assert_eq!(decoded.types(), original.semantics().types());

    for (argument, valid) in [("true", true), ("false", false), ("flag", false)] {
        let source = format!(
            r#"
            module app;
            using example.package.api;
            func root(pos flag: bool, pos action: example.package.api.Action<bool>) -> bool
                executes(pure)
            {{ return action({argument}, true); }}
        "#
        );

        let consumer = execution_consumer(&provider, &source);

        bray_testing::assert_error_free(consumer.check_diagnostics(), valid, &source);
    }

    for (argument, valid) in [("true", true), ("false", false), ("flag", false)] {
        let source = format!(
            r#"
            module app;
            using example.package.api;
            func root(pos flag: bool) -> bool executes(pure) {{
                let action: example.package.api.Action<bool> = example.package.api.supplied<bool>;
                return action({argument}, true);
            }}
        "#
        );

        let consumer = execution_consumer(&provider, &source);

        bray_testing::assert_error_free(consumer.check_diagnostics(), valid, &source);
    }
}

#[test]
fn imported_guarded_callables_cannot_gain_execution_evidence_from_raw_addresses() {
    let provider = compilation(
        r#"
        module api;
        callable Callback = @abi(c) func(pos flag: bool) -> bool
            when(true) { executes(pure, total) };
    "#,
    );

    let consumer = execution_consumer(
        &provider,
        r#"
        trusted module app;
        using core.memory;
        using example.package.api;
        trusted func reconstruct(pos pointer: FunctionPointer<example.package.api.Callback>)
            -> example.package.api.Callback
            uses(layout_reinterpret)
            requires(trusted core.memory.callable_address_valid<example.package.api.Callback>(pointer = pointer))
        { return trusted core.memory.callable_from_pointer<example.package.api.Callback>(pointer); }
    "#,
    );

    bray_testing::assert_goal_state_diagnostic_kind(
        consumer.check_diagnostics(),
        bray_diagnostics::DiagnosticKind::CheckingExecutionGuaranteeNotProven,
    );
}

#[test]
fn imported_callable_postconditions_can_weaken_but_cannot_strengthen() {
    let provider = compilation(
        r#"
        module api;
        callable Unconditional = func(pos flag: bool) -> bool
            executes(pure) ensures(result);
        callable Guarded = func(pos flag: bool) -> bool
            when(flag) { executes(pure) ensures(result) };
    "#,
    );

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    for (source_type, target_type, valid) in [
        ("Unconditional", "Guarded", true),
        ("Guarded", "Unconditional", false),
    ] {
        let source = format!(
            r#"
            module app;
            using example.package.api;
            func convert(pos action: example.package.api.{source_type})
                -> example.package.api.{target_type}
            {{ return action as example.package.api.{target_type}; }}
        "#,
        );

        let consumer = execution_consumer(&provider, &source);

        bray_testing::assert_error_free(consumer.check_diagnostics(), valid, &source);
    }
}

#[test]
fn imported_callable_conversion_keeps_entry_guards_separate_from_exit_facts() {
    // A body can't promise a fact about an owned input that it changes, so only the borrowed
    // input has an implementation that changes the observed value.
    for (parameter, observation, implementation) in [
        ("mut flag: bool", "flag", ""),
        (
            "flag: &mut Flag",
            "flag.value",
            "func change(pos flag: &mut Flag) -> bool ensures(!flag.value) { flag.value = false; return false; }",
        ),
    ] {
        let provider = compilation(&format!(
            r#"
            module api;
            struct Flag
            {{
                mut value: bool;
            }}
            callable Source = func(pos {parameter}) -> bool ensures(!{observation});
            callable Target = func(pos {parameter}) -> bool
                when({observation}) {{ ensures(result) }};
            {implementation}
        "#
        ));

        assert!(
            !provider.check_diagnostics().has_errors(),
            "{parameter}: {:?}",
            provider.check_diagnostics()
        );

        let consumer = execution_consumer(
            &provider,
            r#"
            module app;
            using example.package.api;
            func convert(pos action: example.package.api.Source)
                -> example.package.api.Target
            {
                return action as example.package.api.Target;
            }
        "#,
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            consumer.check_diagnostics(),
            bray_diagnostics::DiagnosticKind::CheckingNoApplicableCandidate,
        );
    }
}

#[test]
fn guarded_foreign_assertions_and_postconditions_match_imported_behavior() {
    let provider = compilation_from_sources_for_product_with_platform_services_and_worker_budget(
        [r#"
            trusted module api;
            @link(name = "c") @abi(c) @symbol(name = "foreign_truth")
            extern trusted func asserted(pos flag: bool) -> bool
                uses(foreign_call)
                when(flag) { executes(total) ensures(result) };
        "#],
        ProductKind::Library,
        [],
        WorkerBudget::default(),
        None,
        [bray_symbols::NativeLinkRequirement::new(
            bray_base::NonEmptySharedStr::try_new("c").expect("native link name"),
            bray_symbols::NativeLinkKind::Dynamic,
        )],
    );

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    for (argument, requirement, valid) in [
        ("true", "", true),
        ("false", "", false),
        ("flag", "", false),
        ("flag", "requires(flag)", true),
    ] {
        let source = format!(
            r#"
            trusted module app;
            using example.package.api;
            trusted func root(pos flag: bool) -> bool
                uses(foreign_call) {requirement} executes(total) ensures(result)
            {{ return trusted example.package.api.asserted({argument}); }}
        "#
        );

        let consumer = execution_consumer(&provider, &source);

        bray_testing::assert_error_free(consumer.check_diagnostics(), valid, &source);
    }
}

#[test]
fn imported_generator_predicates_reuse_eager_checked_loop_state() {
    let provider = compilation(
        r#"
        module api;
        predicate generated(count: i32) = all({ each item in 0..count { yield item < count; } });
        predicate positive(count: i32) = any({ each item in 0..count { yield item > 0; } });
        const func all_values(pos count: i32) -> bool { return all({ each item in 0..count { yield item < count; } }); }
        const func any_values(pos count: i32) -> bool { return any({ each item in 0..count { yield item > 0; } }); }
        const func eager(pos flag: bool) -> bool {
            let mut finished: bool = false;
            let mut produced: i32 = 0;
            let values = { each item in 0..3 { produced += 1; yield false; finished = item == 2; yield flag; } };
            return finished && produced == 3 && !all(&values) && any(&values) == flag && produced == 3;
        }
    "#,
    );

    assert!(
        !provider.check_diagnostics().has_errors(),
        "{:#?}",
        provider.check_diagnostics()
    );

    let bundle = export(&provider);

    assert!(!bundle.constant_callable_bodies().is_empty());

    let consumer = crate::test_support::compilation_with_dependencies(
        r#"
        module app;
        using example.package.api;
        const EMPTY: bool = example.package.api.all_values(0) && !example.package.api.any_values(0);
        const ONE: bool = example.package.api.all_values(1) && !example.package.api.any_values(1);
        const MANY: bool = example.package.api.all_values(3) && example.package.api.any_values(3);
        const EAGER: bool = example.package.api.eager(true);
        func root(pos count: i32) requires(example.package.api.generated(count = count), example.package.api.eager(count > 0), EMPTY && ONE && MANY && EAGER) {}
    "#,
        [super::fixtures::implementation_dependency(bundle)],
    );

    assert!(
        !consumer.check_diagnostics().has_errors(),
        "{:#?}",
        consumer.check_diagnostics()
    );

    crate::test_support::assert_boolean_constants(
        &consumer,
        &[
            ("EMPTY", true),
            ("ONE", true),
            ("MANY", true),
            ("EAGER", true),
        ],
    );
}

#[test]
fn interleaved_guarded_postconditions_round_trip_in_source_order() {
    assert_execution_consumer_checks(
        r"
        trusted module api;
        struct Reference { address: usize; }
        trusted predicate retained(owner: &Reference);
        trusted predicate owned(owner: &Reference);
        trusted predicate available(owner: &Reference);
        trusted func preserve(pos owner: &Reference)
            requires(trusted retained(owner = owner))
            ensures(trusted retained(owner = owner))
            when(trusted owned(owner = owner))
            {
                ensures(trusted owned(owner = owner))
            }
            ensures(trusted available(owner = owner))
        {}
        ",
        r"
        trusted module app;
        using example.package.api;
        trusted func forward(pos owner: &example.package.api.Reference)
            requires(trusted example.package.api.retained(owner = owner))
            ensures(trusted example.package.api.retained(owner = owner))
            when(trusted example.package.api.owned(owner = owner))
            {
                ensures(trusted example.package.api.owned(owner = owner))
            }
            ensures(trusted example.package.api.available(owner = owner))
        { trusted example.package.api.preserve(owner); }
        ",
    );
}

#[test]
fn imported_address_retirement_preserves_independent_returned_guarantees() {
    let provider = compilation(
        r#"
        trusted module api;
        using core.memory;
        struct Marker {}
        struct Receipt { marker: Marker; pointer: DataPointer<u32>; }
        trusted predicate held(owner: &Marker);
        trusted func produce(pos payload: &u32) -> Receipt
            ensures(
                trusted held(owner = &result.marker),
                trusted core.memory.valid_read<u32>(pointer = result.pointer, count = 1)
            )
        { return { marker = Marker {}, pointer = core.memory.address_of<u32>(payload) }; }
        trusted func shifted(pos pointer: DataPointer<u32>) -> Receipt
            requires(trusted core.memory.valid_read<u32>(pointer = pointer, count = 1))
            ensures(
                trusted held(owner = &result.marker),
                trusted core.memory.valid_read<u32>(pointer = result.pointer, count = 1)
            )
        { return { marker = Marker {}, pointer = core.memory.offset<u32>(pointer, elements = 0) }; }
        trusted func derived(pos receipt: Receipt) -> DataPointer<u32>
            requires(trusted core.memory.valid_read<u32>(pointer = receipt.pointer, count = 1))
            ensures(trusted core.memory.valid_read<u32>(pointer = result, count = 1))
        { return core.memory.offset<u32>(receipt.pointer, elements = 0); }
        func forward(pos pointer: DataPointer<u32>) -> Receipt
            requires(trusted core.memory.valid_read<u32>(pointer = pointer, count = 1))
        { return trusted shifted(pointer); }
        func forward_explicit(pos pointer: DataPointer<u32>) -> Receipt
            requires(trusted core.memory.valid_read<u32>(pointer = pointer, count = 1))
            ensures(trusted core.memory.valid_read<u32>(pointer = result.pointer, count = 1))
        { return trusted shifted(pointer); }
        func forward_default(pos payload: &u32, pos receipt: Receipt = produce(payload)) -> Receipt
            requires(trusted held(owner = &receipt.marker), trusted core.memory.valid_read<u32>(pointer = receipt.pointer, count = 1))
        { return receipt; }
        trusted async func shifted_async(pos pointer: DataPointer<u32>) -> Receipt
            requires(trusted core.memory.valid_read<u32>(pointer = pointer, count = 1))
            ensures(trusted held(owner = &result.marker), trusted core.memory.valid_read<u32>(pointer = result.pointer, count = 1))
        { return trusted shifted(pointer); }
        func observe_raw(pos pointer: DataPointer<u32>)
            requires(trusted core.memory.valid_read<u32>(pointer = pointer, count = 1)) {}
        func observe_marker(pos receipt: &Receipt)
            requires(trusted held(owner = &receipt.marker)) {}
        func observe_address(pos receipt: &Receipt)
            requires(trusted core.memory.valid_read<u32>(pointer = receipt.pointer, count = 1)) {}
        "#,
    );

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    for (value, after, valid, asynchronous) in [
        (
            "example.package.api.produce(&payload)",
            "trusted example.package.api.observe_address(&receipt);",
            false,
            false,
        ),
        (
            "example.package.api.shifted(core.memory.address_of<u32>(&payload))",
            "trusted example.package.api.observe_address(&receipt);",
            false,
            false,
        ),
        (
            "example.package.api.derived(example.package.api.produce(&payload))",
            "trusted example.package.api.observe_raw(receipt);",
            false,
            false,
        ),
        (
            "example.package.api.forward(core.memory.address_of<u32>(&payload))",
            "trusted example.package.api.observe_address(&receipt);",
            false,
            false,
        ),
        (
            "example.package.api.forward_explicit(core.memory.address_of<u32>(&payload))",
            "trusted example.package.api.observe_address(&receipt);",
            false,
            false,
        ),
        (
            "example.package.api.forward_default(&payload)",
            "trusted example.package.api.observe_address(&receipt);",
            false,
            false,
        ),
        (
            "await example.package.api.shifted_async(core.memory.address_of<u32>(&payload))",
            "trusted example.package.api.observe_address(&receipt);",
            false,
            true,
        ),
    ] {
        // The future of the awaited call holds a raw pointer, which isn't transferable.
        let (asynchronous, requirement) = if asynchronous {
            ("async", "requires(same_thread_execution())")
        } else {
            ("", "")
        };

        let consumer = execution_consumer(
            &provider,
            &format!(
                r#"
            module app;
            using example.package.api;
            using core.memory;
            {asynchronous} func caller() {requirement} {{
                let receipt = {{
                    let payload: u32 = 0;
                    yield trusted {value};
                }};
                {after}
            }}
        "#
            ),
        );

        let diagnostics = consumer.check_diagnostics();

        bray_testing::assert_goal_state_diagnostic_outcome(
            diagnostics,
            (!valid).then_some(bray_diagnostics::DiagnosticKind::CheckingEscapingStorageDependency),
            after,
        );
    }
}

#[test]
fn imported_input_and_sibling_address_guarantees_keep_their_storage_bounds() {
    let provider = compilation(
        r#"
        trusted module api;
        using core.memory;
        struct Marker {}
        struct Receipt { marker: Marker; mut pointer: DataPointer<u32>; }
        trusted predicate held(owner: &Marker);
        trusted func empty() -> Receipt ensures(trusted held(owner = &result.marker))
        { return { marker = Marker {}, pointer = core.memory.null<u32>() }; }
        trusted func set(pos receipt: &mut Receipt, pos payload: &u32)
            requires(trusted held(owner = &receipt.marker))
            ensures(trusted held(owner = &receipt.marker), trusted core.memory.valid_read<u32>(pointer = receipt.pointer, count = 1))
        { receipt.pointer = core.memory.address_of<u32>(payload); }
        impl Receipt {
            trusted mut func set(pos payload: &u32)
                requires(trusted held(owner = &self.marker))
                ensures(trusted held(owner = &self.marker), trusted core.memory.valid_read<u32>(pointer = self.pointer, count = 1))
            { self.pointer = core.memory.address_of<u32>(payload); }
        }
        trusted func set_result(pos receipt: &mut Receipt, pos payload: &u32) -> Marker
            requires(trusted held(owner = &receipt.marker))
            ensures(trusted held(owner = &result) && trusted held(owner = &receipt.marker) && trusted core.memory.valid_read<u32>(pointer = receipt.pointer, count = 1))
        { receipt.pointer = core.memory.address_of<u32>(payload); return Marker {}; }
        func observe(pos pointer: DataPointer<u32>) requires(trusted core.memory.valid_read<u32>(pointer = pointer, count = 1)) {}
        func observe_marker(pos receipt: &Receipt) requires(trusted held(owner = &receipt.marker)) {}
        func observe_token(pos marker: &Marker) requires(trusted held(owner = marker)) {}
        struct Addresses { left: DataPointer<u32>; right: DataPointer<u32>; }
        trusted func produce(pos left: &u32, pos right: &u32) -> Addresses
            ensures(trusted core.memory.valid_read<u32>(pointer = result.left, count = 1), trusted core.memory.valid_read<u32>(pointer = result.right, count = 1))
        { return { left = core.memory.address_of<u32>(left), right = core.memory.address_of<u32>(right) }; }
        func forward(pos values: Addresses) -> Addresses
            requires(trusted core.memory.valid_read<u32>(pointer = values.left, count = 1), trusted core.memory.valid_read<u32>(pointer = values.right, count = 1))
            ensures(trusted core.memory.valid_read<u32>(pointer = result.left, count = 1), trusted core.memory.valid_read<u32>(pointer = result.right, count = 1))
        { return values; }
        trusted func derive(pos values: Addresses) -> Addresses
            requires(trusted core.memory.valid_read<u32>(pointer = values.left, count = 1), trusted core.memory.valid_read<u32>(pointer = values.right, count = 1))
            ensures(trusted core.memory.valid_read<u32>(pointer = result.left, count = 1), trusted core.memory.valid_read<u32>(pointer = result.right, count = 1))
        { return { left = core.memory.offset<u32>(values.left, elements = 0), right = core.memory.offset<u32>(values.right, elements = 0) }; }
    "#,
    );

    assert!(
        !provider.check_diagnostics().has_errors(),
        "{:#?}",
        provider.check_diagnostics()
    );

    for (body, valid) in [
        (
            "let payload: u32 = 0; trusted example.package.api.set(&mut receipt, &payload); trusted example.package.api.observe(receipt.pointer);",
            true,
        ),
        (
            "{ let payload: u32 = 0; trusted example.package.api.set(&mut receipt, &payload); } trusted example.package.api.observe(receipt.pointer);",
            false,
        ),
        (
            "{ let payload: u32 = 0; trusted example.package.api.set(&mut receipt, &payload); } trusted example.package.api.observe_marker(&receipt);",
            false,
        ),
        (
            "{ let payload: u32 = 0; trusted receipt.set(&payload); } trusted example.package.api.observe(receipt.pointer);",
            false,
        ),
        (
            "{ let payload: u32 = 0; trusted receipt.set(&payload); } trusted example.package.api.observe_marker(&receipt);",
            false,
        ),
        (
            "let token = { let payload: u32 = 0; yield trusted example.package.api.set_result(&mut receipt, &payload); }; trusted example.package.api.observe(receipt.pointer);",
            false,
        ),
        (
            "let token = { let payload: u32 = 0; yield trusted example.package.api.set_result(&mut receipt, &payload); }; trusted example.package.api.observe_marker(&receipt); trusted example.package.api.observe_token(&token);",
            false,
        ),
    ] {
        let consumer = execution_consumer(
            &provider,
            &format!(
                r#"
            module app;
            using example.package.api;
            func caller() {{ let mut receipt = example.package.api.empty(); {body} }}
        "#
            ),
        );

        let diagnostics = consumer.check_diagnostics();

        bray_testing::assert_goal_state_diagnostic_outcome(
            diagnostics,
            (!valid).then_some(bray_diagnostics::DiagnosticKind::CheckingEscapingStorageDependency),
            body,
        );
    }

    for forwarding in ["forward", "derive"] {
        let field = "left";

        let consumer = execution_consumer(
            &provider,
            &format!(
                r#"
            module app;
            using example.package.api;
            func caller() {{
                let retained: u32 = 1;
                let values = {{ let expired: u32 = 0; yield trusted example.package.api.{forwarding}(example.package.api.produce(&expired, &retained)); }};
                trusted example.package.api.observe(values.{field});
            }}
        "#
            ),
        );

        let diagnostics = consumer.check_diagnostics();

        bray_testing::assert_goal_state_diagnostic_outcome(
            diagnostics,
            Some(bray_diagnostics::DiagnosticKind::CheckingEscapingStorageDependency),
            format_args!("{forwarding}: {field}"),
        );
    }
}

#[test]
fn imported_address_store_keeps_destination_initialization_independent_of_the_pointee() {
    let provider = compilation(
        r#"
        trusted module api;
        using core.memory;
        trusted func store(pos slot: DataPointer<DataPointer<u32>>, pos value: DataPointer<u32>)
            requires(
                trusted core.memory.valid_write<DataPointer<u32>>(pointer = slot, count = 1),
                trusted core.memory.valid_read<DataPointer<u32>>(pointer = slot, count = 1),
                trusted core.memory.aligned_for<DataPointer<u32>>(pointer = slot)
            )
            ensures(
                trusted core.memory.valid_read<DataPointer<u32>>(pointer = slot, count = 1),
                trusted core.memory.aligned_for<DataPointer<u32>>(pointer = slot),
                trusted core.memory.initialized_as<DataPointer<u32>>(pointer = slot)
            )
            uses(raw_memory, unchecked_init)
        { trusted core.memory.write<DataPointer<u32>>(slot, value); }
        "#,
    );

    for (after, valid) in [
        ("_ = bits;", true),
        ("_ = trusted core.memory.read<u32>(bits);", false),
    ] {
        let source = format!(
            r#"
                trusted module app;
                using core.memory;
                using example.package.api;
                trusted func caller() uses(raw_memory) {{
                    let mut storage: DataPointer<u32> = core.memory.null<u32>();
                    let slot = core.memory.address_of_mut<DataPointer<u32>>(&mut storage);
                    {{
                        let payload: u32 = 7;
                        trusted example.package.api.store(slot, core.memory.address_of<u32>(&payload));
                    }}
                    let bits = trusted core.memory.read<DataPointer<u32>>(slot);
                    {after}
                }}
                "#
        );

        let consumer = execution_consumer(&provider, &source);
        let diagnostics = consumer.check_diagnostics();

        bray_testing::assert_error_free(diagnostics, valid, after);

        if !valid {
            let caller = crate::test_support::source_function_body_key(&consumer, "caller");
            let source_id = caller.source().source_id();

            assert!(
                diagnostics.iter().any(|diagnostic| {
                    diagnostic.kind() == bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven
                        && crate::test_support::diagnostic_at_call(
                            &consumer,
                            diagnostic,
                            source_id,
                            &source,
                            "core.memory.read<u32>(bits)",
                        )
                }),
                "{diagnostics:#?}"
            );
        }
    }
}

#[test]
fn imported_input_address_postconditions_preserve_independent_field_origins() {
    let provider = compilation(&format!(
        r#"
        trusted module api;
        {FIELD_ORIGIN_ADDRESS_DECLARATIONS}
    "#
    ));

    for (call, returned) in [
        ("set(&mut values, &expired, &retained);", false),
        ("values.set(&expired, &retained);", false),
        (
            "let sources = produce(&expired, &retained); trusted copy_owned(&mut values, sources);",
            false,
        ),
        (
            "let sources = produce(&expired, &retained); trusted copy_borrowed(&mut values, &sources);",
            false,
        ),
        (
            "let sources = produce(&expired, &retained); trusted derive_owned(&mut values, sources);",
            false,
        ),
        (
            "let sources = produce(&expired, &retained); trusted derive_borrowed(&mut values, &sources);",
            false,
        ),
        (
            "let sources = produce(&expired, &retained); yield trusted copy_from(&sources);",
            true,
        ),
    ] {
        let field = "left";

        let body = if returned {
            format!(
                "let retained: u32 = 1; let values = {{ let expired: u32 = 0; {call} }}; trusted observe(values.{field});"
            )
        } else {
            format!(
                "let retained: u32 = 1; let mut values = empty(); {{ let expired: u32 = 0; {call} }} trusted observe(values.{field});"
            )
        };

        let mut body = body;

        for function in [
            "empty",
            "produce",
            "copy_owned",
            "copy_borrowed",
            "derive_owned",
            "derive_borrowed",
            "copy_from",
            "observe",
        ] {
            body = body.replace(&format!("{function}("), &format!("example.package.api.{function}("));
        }

        body = body.replace(" set(", " example.package.api.set(");

        let consumer = execution_consumer(
            &provider,
            &format!("module app; using core.memory; using example.package.api; func caller() {{ {body} }}"),
        );

        let diagnostics = consumer.check_diagnostics();

        bray_testing::assert_goal_state_diagnostic_outcome(
            diagnostics,
            Some(bray_diagnostics::DiagnosticKind::CheckingEscapingStorageDependency),
            format_args!("{call}: {field}"),
        );
    }
}

#[test]
fn imported_mutated_address_sources_preserve_their_entry_bounds() {
    let provider = format!(
        r#"
        trusted module api;
        {MUTATED_ADDRESS_SOURCE_DECLARATIONS}
    "#
    );

    for operation in [
        "trusted transfer(&mut destination, &mut source);",
        "destination = trusted take(&mut source);",
        "trusted destination.receive(&mut source);",
        "destination = trusted source.take();",
    ] {
        for clear in [false, true] {
            for expired in [false, true] {
                let provider = if clear {
                    provider.to_owned()
                } else {
                    provider.replace("source.pointer = core.memory.null<u32>();", "")
                };

                let payload = if expired {
                    "expired"
                } else {
                    "retained"
                };

                let body = format!(
                    "let retained: u32 = 1; let mut source = produce(&retained); let mut destination = empty(); {{ let expired: u32 = 0; source = produce(&{payload}); {operation} }} trusted observe(destination.pointer);"
                );

                let provider = compilation(&provider);
                let mut body = body;

                for function in ["produce", "empty", "observe"] {
                    body = body.replace(&format!("{function}("), &format!("example.package.api.{function}("));
                }

                body = body
                    .replace(" transfer(", " example.package.api.transfer(")
                    .replace("= trusted take(", "= trusted example.package.api.take(");

                let consumer = execution_consumer(
                    &provider,
                    &format!("module app; using example.package.api; func caller() {{ {body} }}"),
                );

                let diagnostics = consumer.check_diagnostics();

                assert_eq!(
                    !diagnostics.has_errors(),
                    !expired,
                    "{operation}: clear={clear}, expired={expired}: {diagnostics:#?}"
                );

                if expired {
                    bray_testing::assert_goal_state_diagnostic_kind(
                        diagnostics,
                        bray_diagnostics::DiagnosticKind::CheckingEscapingStorageDependency,
                    );
                }
            }
        }
    }
}

#[test]
fn imported_trait_postconditions_bind_implementations_like_local_ones() {
    use bray_diagnostics::DiagnosticKind::CheckingPostconditionNotProven;

    for (member, implementation, expected) in [
        (
            "static func cap(pos extra: u32) -> u32 requires(extra < 9) ensures(result >= extra);",
            "static func cap(pos extra: u32) -> u32 requires(extra < 9) ensures(result >= extra) { return extra; }",
            None,
        ),
        (
            "static func cap(pos extra: u32) -> u32 requires(extra < 9) ensures(result >= extra);",
            "static func cap(pos extra: u32) -> u32 requires(extra < 9) { return extra; }",
            None,
        ),
        (
            "static func cap(pos extra: u32) -> u32 requires(extra < 9) ensures(result >= extra);",
            "static func cap(pos extra: u32) -> u32 requires(extra < 9) { return 0; }",
            Some(CheckingPostconditionNotProven),
        ),
        (
            "static const func cap() -> u32 ensures(result >= 1);",
            "static const func cap() -> u32 ensures(result >= 1) { return 2; }",
            None,
        ),
        (
            "func read(pos flag: bool) -> bool when(flag) { ensures(result) };",
            "func read(pos flag: bool) -> bool when(flag) { ensures(result) } { return flag; }",
            None,
        ),
        (
            "func read(pos flag: bool) -> bool when(flag) { ensures(result) };",
            "func read(pos flag: bool) -> bool when(flag) { ensures(true) } { return flag; }",
            Some(CheckingPostconditionNotProven),
        ),
    ] {
        let provider = compilation(&format!("module api; trait Limit {{ {member} }}"));

        assert!(provider.check_diagnostics().is_empty(), "{:?}", provider.check_diagnostics());

        let source = format!(
            r#"
            module app;

            using example.package.api;

            struct Low {{}}

            impl Low(example.package.api.Limit) {{ {implementation} }}
            "#
        );

        let consumer = crate::test_support::compilation_with_dependencies(
            &source,
            [super::fixtures::implementation_dependency(export(
                &provider,
            ))],
        );

        bray_testing::assert_goal_state_diagnostic_outcome(consumer.check_diagnostics(), expected, &source);
    }
}

#[test]
fn imported_postconditions_keep_what_they_say_about_earlier_values() {
    use bray_diagnostics::DiagnosticKind::CheckingPostconditionNotProven;

    let provider = compilation(
        r#"
        module api;

        struct Counter
        {
            mut count: usize;

            mut func add() requires(self.count < 10) ensures(self.count == old.self.count + 1) { self.count += 1; }
        }

        trait Growing
        {
            func grow(pos value: &mut usize) requires(value.* < 10) ensures(value.* == old.value.* + 1);
        }
        "#,
    );

    assert!(provider.check_diagnostics().is_empty(), "{:?}", provider.check_diagnostics());

    for (count, step, expected) in [
        (2, 1, None),
        (3, 1, Some(CheckingPostconditionNotProven)),
        (2, 2, Some(CheckingPostconditionNotProven)),
    ] {
        let source = format!(
            r#"
            module app;

            using example.package.api;

            func add_two(pos counter: &mut example.package.api.Counter)
                requires(counter.count == 0)
                ensures(counter.count == {count})
            {{
                counter.add();
                counter.add();
            }}

            struct Step {{}}

            impl Step(example.package.api.Growing)
            {{
                func grow(pos value: &mut usize) {{ value.* += {step}; }}
            }}
            "#
        );

        let consumer = crate::test_support::compilation_with_dependencies(
            &source,
            [super::fixtures::implementation_dependency(export(
                &provider,
            ))],
        );

        bray_testing::assert_goal_state_diagnostic_outcome(consumer.check_diagnostics(), expected, &source);
    }
}

#[test]
fn an_imported_callable_type_keeps_its_borrows_clause() {
    let provider = compilation(
        r#"
        module api;

        struct Item { mut id: i32; }

        callable Pick = func(pos left: &Item, pos right: &Item) -> &Item borrows(&left);
        "#,
    );

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    for (changed, valid) in [("right", true), ("left", false)] {
        let consumer = execution_consumer(
            &provider,
            &format!(
                r#"
                module app;

                using example.package.api;

                func caller(pos pick: example.package.api.Pick) -> i32
                {{
                    let mut left: example.package.api.Item = {{ id = 1 }};
                    let mut right: example.package.api.Item = {{ id = 2 }};
                    let kept = pick(&left, &right);

                    {changed}.id = 3;

                    return kept.id;
                }}
                "#
            ),
        );

        if valid {
            bray_testing::assert_diagnostic_free(consumer.check_diagnostics(), true, "");
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                consumer.check_diagnostics(),
                bray_diagnostics::DiagnosticKind::CheckingConflictingBorrow,
            );
        }
    }
}

#[test]
fn an_imported_write_set_keeps_the_static_parts_that_it_names() {
    let provider = compilation(
        r#"
        module api;

        using core.atomic;

        struct Stats { hits: core.atomic.Atomic<usize>; misses: core.atomic.Atomic<usize>; }

        static STATS: Stats = { hits = core.atomic.initialize<usize>(0), misses = core.atomic.initialize<usize>(0) };

        func hit() writes(STATS.hits) { core.atomic.store<usize, 0>(&STATS.hits, 1); }
        "#,
    );

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    for (clause, valid) in [
        ("example.package.api.STATS.hits", true),
        ("example.package.api.STATS", true),
        ("example.package.api.STATS.misses", false),
        ("external", false),
        ("", false),
    ] {
        let consumer = execution_consumer(
            &provider,
            &format!(
                "module app; using example.package.api; func caller() writes({clause}) {{ example.package.api.hit(); }}"
            ),
        );

        if valid {
            bray_testing::assert_diagnostic_free(consumer.check_diagnostics(), true, clause);
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                consumer.check_diagnostics(),
                bray_diagnostics::DiagnosticKind::CheckingWriteSetExceeded,
            );
        }
    }
}

#[test]
fn recursion_through_imported_generic_code_ends_when_every_call_goes_deeper() {
    let provider = compilation(
        r#"
        module api;

        trait Same { func same(pos other: &Self) -> bool executes(total); }

        struct List<T> { first: T; second: T; }

        impl ListSame = List<T>(Same) with(T: Same)
        {
            func same(pos other: &Self) -> bool executes(total)
            {
                return self.first.same(&other.first) && compare<T>(&self.second, &other.second);
            }
        }

        func compare<T>(pos left: &T, pos right: &T) -> bool with(T: Same) executes(total) { return left.same(right); }
        "#,
    );

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    for (comparison, valid) in [
        ("mine.same(&theirs)", true),
        ("example.package.api.compare<Tree>(&self, other)", false),
    ] {
        let dependency = super::fixtures::implementation_dependency(export(&provider));

        let consumer = crate::test_support::compilation_with_dependencies(
            &format!(
                r#"
                module app;

                using example.package.api;
                using example.package.api.ListSame;

                union Tree {{ Leaf(pos value: u32); Node(pos children: box example.package.api.List<Tree>); }}

                impl Tree(example.package.api.Same)
                {{
                    func same(pos other: &Self) -> bool executes(total)
                    {{
                        match self
                        {{
                            case .Leaf(_) {{ return true; }}
                            case .Node(box(mine))
                            {{
                                match other
                                {{
                                    case .Leaf(_) {{ return false; }}
                                    case .Node(box(theirs)) {{ return {comparison}; }}
                                }}
                            }}
                        }}
                    }}
                }}
                "#
            ),
            [dependency],
        );

        if valid {
            bray_testing::assert_diagnostic_free(consumer.check_diagnostics(), true, "");
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                consumer.check_diagnostics(),
                bray_diagnostics::DiagnosticKind::CheckingExecutionGuaranteeNotProven,
            );
        }
    }
}
