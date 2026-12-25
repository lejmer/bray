use crate::call_requirements::unproven_calls;
use crate::test_support::source_function_diagnostics;
use bray_compilation::{Compilation, CompilationRequest};
use bray_diagnostics::DiagnosticKind;
use bray_symbols::PackageIdentity;

#[test]
fn in_place_write_returns_initialized_borrowed_storage() {
    let compilation = standard_memory_compilation(
        r#"trusted module std.test;

        using core.memory;
        using std.memory;

        func main()
        {
            let mut storage: Uninit<u32> = std.memory.uninit<u32>();
            {
                let mut placement = std.memory.in_place<u32>(&mut storage);
                let value: u32 = 42;

                let take_over = trusted lambda(pos value: &u32)
                    ensures(trusted core.memory.cleanup_taken_over<u32>(value = value))
                    executes(pure, total) {};

                take_over(&value);

                let placed: &mut u32 = placement.write(value);

                assert(placed == 42);
            };
        }
        "#,
    );

    let lowered = crate::test_support::source_function_lowering(&compilation, "main");

    assert!(lowered.diagnostics().is_empty(), "{:?}", lowered.diagnostics());

    assert!(lowered.value().is_some());
}

#[test]
fn raw_pointer_use_does_not_extend_the_source_borrow() {
    assert_standard_memory_body_has_no_conflicting_borrow(
        r#"module std.test;

using std.memory;
func main()
{
    let mut value: i32 = 1;
    let pointer: DataPointer<i32> = std.memory.address_of<i32>(&value);
    std.memory.is_null<i32>(pointer);
    value = 2;
}
"#,
    );
}

#[test]
fn borrow_of_recovered_storage_preserves_the_original_diagnostic() {
    let source = r#"trusted module std.test;

using std.memory;
trusted func main() -> DataPointer<u8> uses(layout_reinterpret) {
    let mut report: Missing = {};
    return trusted std.memory.reinterpret<u8, Missing>(std.memory.address_of_mut(&mut report));
}
"#;

    let compilation = assert_standard_memory_body_has_no_diagnostic(source, DiagnosticKind::CheckingConflictingBorrow);
    let diagnostics = compilation.check_diagnostics();

    assert!(
        diagnostics.by_kind(DiagnosticKind::BindingUnresolvedName).any(|diagnostic| {
            diagnostic.primary_span().is_some_and(|span| {
                ["Missing = {}", "Missing>(std.memory"].into_iter().any(|site| {
                    crate::test_support::diagnostic_at_call(&compilation, diagnostic, span.source_id(), source, site)
                })
            })
        }),
        "{diagnostics:?}"
    );
}

#[test]
fn mutable_owned_aggregate_can_be_addressed_inside_pointer_reinterpretation() {
    assert_standard_memory_body_has_no_conflicting_borrow(
        r#"trusted module std.test;

using std.memory;
struct Report { mut cause: u32; }
trusted func main() -> DataPointer<u8> uses(layout_reinterpret) {
    let mut report: Report = empty_report();
    if report.cause == 0 { report.cause = 1; }
    let result: DataPointer<u8> = trusted std.memory.reinterpret<u8, Report>(std.memory.address_of_mut(&mut report));
    return result;
}
func empty_report() -> Report { return { cause = 0 }; }
"#,
    );
}

#[test]
fn mutable_slice_element_can_be_reborrowed_for_a_raw_pointer() {
    assert_standard_memory_body_has_no_conflicting_borrow(
        r#"module std.test;

using std.memory;
func main(pos bytes: & mut [u8]) -> DataPointer<u8>
{
    if bytes.is_empty()
    {
        return std.memory.null<u8>();
    }

    return std.memory.address_of_mut<u8>(& mut bytes[0]);
}
"#,
    );
}

fn assert_standard_memory_body_has_no_conflicting_borrow(source: &str) {
    assert_standard_memory_body_has_no_diagnostic(source, DiagnosticKind::CheckingConflictingBorrow);
}

fn assert_standard_memory_body_has_no_diagnostic(source: &str, diagnostic: DiagnosticKind) -> Compilation {
    let compilation = standard_memory_compilation(source);

    let diagnostics = source_function_diagnostics(&compilation, "main");

    assert!(diagnostics.by_kind(diagnostic).next().is_none(), "{diagnostics:#?}");

    compilation
}

fn standard_memory_compilation(source: &str) -> Compilation {
    let package = PackageIdentity::try_new("std").unwrap_or_else(|| panic!("standard library identity must be valid"));

    let request = CompilationRequest::with_options(
        package,
        crate::test_support::source_inputs(&[
            repository_text!("standard-library/std/src/std.bray"),
            repository_text!("standard-library/std/src/memory/pointer.bray"),
            repository_text!("standard-library/std/src/memory/storage.bray"),
            repository_text!("standard-library/std/src/memory/allocation.bray"),
            repository_text!("standard-library/std/src/numeric/policy.bray"),
            repository_text!("standard-library/std/src/numeric/limits.bray"),
            repository_text!("standard-library/std/src/memory/buffer.bray"),
            repository_text!("standard-library/std/src/memory/function.bray"),
            source,
        ]),
        bray_compilation::CompilationOptions::new(
            bray_compilation::WorkerBudget::serial(),
            bray_symbols::ProductKind::Library,
            bray_compilation::SelectedTarget::baseline(),
        )
        .with_native_link_inputs([bray_symbols::NativeLinkRequirement::new(
            bray_base::NonEmptySharedStr::try_new("native").expect("fixture link name"),
            bray_symbols::NativeLinkKind::Dynamic,
        )]),
    )
    .with_standard_library_source_authority();

    Compilation::load(request)
}

#[test]
fn standard_spin_lock_guard_has_verified_non_reporting_cleanup() {
    let compilation = standard_memory_compilation(&format!(
        "{}\ntrusted predicate witnessed();\n",
        repository_text!("standard-library/std/src/sync/spin_lock.bray"),
    ));

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:?}",
        compilation.check_diagnostics()
    );
}

#[test]
fn terminal_destructor_rejects_protected_payload_initialization() {
    let compilation = standard_memory_compilation(
        r#"
        trusted module std.test;

        using core.memory;
        using std.memory;

        struct Child
        {
            finalize() {}
        }

        struct Owner
        {
            mut slot: Uninit<Child>;

            trusted destruct()
            {
                let child = Child {};

                let take_over = trusted lambda(pos value: &Child)
                    ensures(trusted core.memory.cleanup_taken_over<Child>(value = value))
                    executes(pure, total) {};

                take_over(&child);

                _ = trusted std.memory.uninit_write<Child>(&mut self.slot, child);

                _ = trusted std.memory.move_initialized<Child>(&mut self.slot);
            }
        }
        "#,
    );

    bray_testing::assert_goal_state_diagnostic_kind(
        compilation.check_diagnostics(),
        DiagnosticKind::CheckingDestructorOwnershipIntroduction,
    );
}

#[test]
fn terminal_destructor_rejects_unknown_foreign_writes_through_receiver() {
    let compilation = standard_memory_compilation(
        r#"
        trusted module std.test;

        using std.memory;

        @abi(c)
        @symbol(name = "change")
        @link(name = "native")
        extern trusted func change(pos target: DataPointer<i32>)
            uses(foreign_call);

        struct Owner
        {
            mut value: i32;

            finalize() {}

            trusted destruct()
                uses(foreign_call)
            {
                trusted change(std.memory.address_of_mut<i32>(&mut self.value));
            }
        }
        "#,
    );

    bray_testing::assert_goal_state_diagnostic_kind(
        compilation.check_diagnostics(),
        DiagnosticKind::CheckingUnprovedDestructorEffects,
    );
}

#[test]
fn terminal_destructor_distinguishes_local_address_formation_from_escape() {
    for (operation, accepted) in [
        ("trusted opaque();", true),
        ("increment(&mut self.value); trusted opaque();", true),
        ("trusted publish(pointer); trusted opaque();", false),
    ] {
        let compilation = standard_memory_compilation(&format!(
            r#"
            trusted module std.test;

            using std.memory;

            @abi(c)
            @symbol(name = "opaque")
            @link(name = "native")
            extern trusted func opaque() uses(foreign_call);

            @abi(c)
            @symbol(name = "publish")
            @link(name = "native")
            extern trusted func publish(pos pointer: DataPointer<i32>) uses(foreign_call);

            func increment(pos value: &mut i32)
            {{
                value.* += 1;
            }}

            struct Owner
            {{
                mut value: i32;

                finalize() {{}}

                trusted destruct()
                    uses(foreign_call)
                {{
                    let pointer = std.memory.address_of_mut<i32>(&mut self.value);
                    {operation}
                }}
            }}
            "#
        ));

        let diagnostics = compilation.check_diagnostics();

        if accepted {
            assert!(!diagnostics.has_errors(), "{diagnostics:?}");
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                diagnostics,
                DiagnosticKind::CheckingUnprovedDestructorEffects,
            );
        }
    }
}

#[test]
fn terminal_destructor_checks_unnamed_retained_dependency() {
    let compilation = standard_memory_compilation(
        r#"
        trusted module std.test;

        @abi(c)
        @symbol(name = "opaque")
        @link(name = "native")
        extern trusted func opaque()
            uses(foreign_call);

        struct Child
        {
            finalize() {}
        }

        struct Owner
        {
            child: &mut Child;

            finalize() {}

            trusted destruct()
                uses(foreign_call)
            {
                trusted opaque();
            }
        }
        "#,
    );

    bray_testing::assert_goal_state_diagnostic_kind(
        compilation.check_diagnostics(),
        DiagnosticKind::CheckingUnprovedDestructorEffects,
    );
}

#[test]
fn a_raw_pointer_to_a_field_reaches_nothing_around_it() {
    let source = r#"
trusted module app;

using core.memory;

struct Pair { mut first: u32; mut second: u32; }

func high(pos value: u32) requires(value > 5) {}
func reach(pos pointer: DataPointer<u32>) {}

trusted func local() uses(raw_memory, unchecked_init)
{
    let mut pair: Pair = { first = 6, second = 6 };
    let pointer = core.memory.address_of_mut<u32>(&mut pair.first);

    trusted core.memory.write<u32>(pointer, 1);
    reach(pointer);
    high(pair.second);
    high(pair.first);
}

trusted func borrowed(pos input: &mut Pair) requires(input.first > 5, input.second > 5)
    uses(raw_memory, unchecked_init)
{
    let pointer = core.memory.address_of_mut<u32>(&mut input.first);

    trusted core.memory.write<u32>(pointer, 1);
    reach(pointer);
    high(input.second);
    high(input.first);
}

trusted func element() uses(raw_memory, unchecked_init)
{
    let mut values: [u32; 2] = [6, 6];
    let pointer = core.memory.address_of_mut<u32>(&mut values[0]);

    trusted core.memory.write<u32>(pointer, 1);
    reach(pointer);
    high(values[1]);
}
"#;

    assert_eq!(
        unproven_calls(source, &[]),
        ["high(pair.first)", "high(input.first)", "high(values[1])"]
    );
}

#[test]
fn an_owner_that_only_frees_memory_needs_no_room_for_a_panic_report() {
    let compilation = standard_memory_compilation(
        r#"trusted module std.test;

        using std.memory;

        struct Failing
        {
            destruct()
            {
                panic("the end fails");
            }
        }

        trusted func freed() uses(manual_alloc)
        {
            let owner: std.memory.RawAllocation = trusted std.memory.allocate({ bytes = 8, align = 8 });
        }

        func failing()
        {
            let owner: Failing = {};
        }
        "#,
    );

    let reserves = |name: &str| {
        let lowered = crate::test_support::source_function_lowering(&compilation, name);

        assert!(!lowered.diagnostics().has_errors(), "{name}: {lowered:#?}");

        crate::test_support::lowered_mir(&lowered)
            .operations()
            .iter()
            .any(|operation| matches!(operation.kind(), bray_ir::MirOperationKind::AdmitOutgoing { .. }))
    };

    assert!(!reserves("freed"));
    assert!(reserves("failing"));
}
