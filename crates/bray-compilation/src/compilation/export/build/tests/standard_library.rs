use crate::test_support::CLEANUP_TAKEOVER_SOURCE;
use std::collections::BTreeSet;
use std::sync::Arc;

use bray_compiler_known::RecognizedStandardLibraryDeclarationKey;
use bray_ir::{MirOperationKind, MirProjectionKind};
use bray_package_interface::{
    InterfaceLanguageRevision, InterfaceProductIdentity, PackageImplementationArtifact, ValidatedPackageInterface,
    encode_package_interface,
};
use bray_runtime_interface::{PlatformServiceBinding, PlatformServiceRole};
use bray_source::{SourceIdentity, SourceInput, SourceVersion};
use bray_symbols::{MemberLookupResult, ModulePathKey, PackageIdentity, ProductKind};
use bray_syntax::{SyntaxWalkControl, SyntaxWalkEvent, walk_syntax_tree};
use bray_testing::test_source_inputs;

use crate::test_support::{
    PLATFORM_FLUSH_IMPLEMENTATION_SOURCE, core_library_compilation, core_library_dependency, core_library_with,
    declaration_diagnostics, native_library, source_function_body_key, source_module_function_body_key,
    source_named_trait_callable_fulfillment_body_key,
};
use crate::{
    Compilation, CompilationOptions, CompilationRequest, DependencyInterfaceInput, SelectedTarget, WorkerBudget,
};

use super::fixtures::{
    LIST_SOURCES, SPIN_LOCK_SOURCES, compilation_from_sources_for_product_with_platform_services, export,
    standard_library_compilation, standard_library_compilation_with_options,
};

#[test]
fn disposing_a_nested_buffer_invalidates_only_its_backing() {
    let api = r#"
        trusted module std.cleanup_fixture;

        using core.memory;

        struct Marker
        {
        }

        struct Frame
        {
            marker: Marker;
        }

        struct Row
        {
            buffer: core.memory.RawBuffer<u8>;
        }

        struct Layer
        {
            buffers: core.memory.RawBuffer<Row>?;
        }

        struct Packet
        {
            mut payload: Uninit<Layer>;
        }

        trusted predicate live(owner: &Marker);

        trusted predicate readable(pointer: DataPointer<Packet>);

        func observe_marker(pos owner: &Frame)
            requires(trusted live(&owner.marker))
        {
        }

        func observe_backing(pos pointer: DataPointer<Row>)
            requires(trusted core.memory.valid_write<Row>(pointer = pointer, count = 1))
        {
        }

        trusted func dispose(pos packet: Packet)
            requires(trusted core.memory.uninit_initialized<Layer>(storage = &packet.payload))
            uses(raw_memory, unchecked_init)
        {
            let pointer = core.memory.address_of<Packet>(&packet);
            let recovered = trusted core.memory.read<Packet>(pointer);
            let contents = trusted core.memory.assume_initialized<Layer>(recovered.payload);
        }

        trusted func take(pos pointer: DataPointer<Packet>) -> Packet
            requires(
                trusted readable(pointer),
                trusted core.memory.valid_read<Packet>(pointer = pointer, count = 1),
                trusted core.memory.initialized_as<Packet>(pointer = pointer),
                trusted core.memory.aligned_for<Packet>(pointer = pointer),
            )
            ensures(
                trusted core.memory.uninit_initialized<Layer>(storage = &result.payload),
                !trusted readable(pointer),
                !trusted core.memory.initialized_as<Packet>(pointer = pointer),
            )
            uses(raw_memory)
        {
            return trusted core.memory.read<Packet>(pointer);
        }

        trusted func dispose_incoming(pos pointer: DataPointer<Packet>)
            requires(
                trusted readable(pointer),
                trusted core.memory.valid_read<Packet>(pointer = pointer, count = 1),
                trusted core.memory.initialized_as<Packet>(pointer = pointer),
                trusted core.memory.aligned_for<Packet>(pointer = pointer),
            )
            ensures(
                !trusted readable(pointer),
                !trusted core.memory.initialized_as<Packet>(pointer = pointer),
            )
            uses(unchecked_init)
        {
            let acquired = trusted take(pointer);
            let contents = trusted core.memory.assume_initialized<Layer>(acquired.payload);
        }
    "#;

    let provider = standard_library_compilation([api]);

    assert!(
        !provider.check_diagnostics().has_errors(),
        "{:#?}",
        provider.check_diagnostics()
    );

    for (replacement, rejected) in [
        (
            "_ = trusted core.memory.read<Packet>(pointer);",
            "_ = trusted core.memory.read<Packet>(pointer)",
        ),
        (
            "recovered.payload = core.memory.uninit<Layer>();\n            let contents = trusted core.memory.assume_initialized<Layer>(recovered.payload);",
            "assume_initialized<Layer>(recovered.payload)",
        ),
    ] {
        let invalid = api.replacen("let recovered =", "let mut recovered =", 1).replacen(
            "let contents = trusted core.memory.assume_initialized<Layer>(recovered.payload);",
            replacement,
            1,
        );

        let application = standard_library_compilation([invalid.as_str()]);
        let diagnostics = application.check_diagnostics();

        bray_testing::assert_goal_state_diagnostic_kind(
            diagnostics,
            bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven,
        );

        let source = source_function_body_key(&application, "dispose").source().source_id();

        assert!(
            diagnostics
                .iter()
                .filter(|diagnostic| diagnostic.kind()
                    == bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven)
                .all(|diagnostic| crate::test_support::diagnostic_at_call(
                    &application,
                    diagnostic,
                    source,
                    &invalid,
                    rejected
                )),
            "{replacement}: {diagnostics:#?}"
        );
    }

    for imported in [false, true] {
        for (initialized, observation, rejected) in [
            (true, "observe_marker(owner);", None),
            (true, "observe_backing(saved);", Some("observe_backing(saved)")),
            (false, "observe_marker(owner);", Some("dispose(packet)")),
        ] {
            let payload = if initialized {
                r#"kept<std.cleanup_fixture.Layer>(
                            {
                                buffers = storage,
                            }
                        )"#
            } else {
                "core.memory.uninit<std.cleanup_fixture.Layer>()"
            };

            let caller = format!(
                r#"
                trusted module app;

                using core.memory;
                using std.cleanup_fixture;
{CLEANUP_TAKEOVER_SOURCE}

                trusted func caller(
                    pos storage: core.memory.RawBuffer<std.cleanup_fixture.Row>,
                    pos owner: &std.cleanup_fixture.Frame,
                )
                    requires(
                        trusted std.cleanup_fixture.live(&owner.marker),
                        trusted core.memory.valid_write<std.cleanup_fixture.Row>(pointer = storage.pointer.address, count = 1),
                    )
                {{
                    let saved = storage.pointer.address;
                    let packet: std.cleanup_fixture.Packet =
                    {{
                        payload = {payload},
                    }};

                    trusted std.cleanup_fixture.dispose(packet);
                    trusted std.cleanup_fixture.{observation}
                }}
            "#
            );

            let application = if imported {
                super::fixtures::execution_consumer(&provider, &caller)
            } else {
                standard_library_compilation([api, caller.as_str()])
            };

            let diagnostics = application.check_diagnostics();

            bray_testing::assert_goal_state_diagnostic_outcome(
                diagnostics,
                rejected.map(|_| bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven),
                &caller,
            );

            if let Some(rejected) = rejected {
                let source = source_function_body_key(&application, "caller").source().source_id();

                assert!(
                    diagnostics
                        .iter()
                        .filter(|diagnostic| diagnostic.kind()
                            == bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven)
                        .any(|diagnostic| crate::test_support::diagnostic_at_call(
                            &application,
                            diagnostic,
                            source,
                            &caller,
                            rejected
                        )),
                    "rejection must identify {rejected}: {diagnostics:#?}"
                );
            }
        }
    }
}

#[test]
fn platform_allocation_origins_survive_nullable_forwarding_without_access_authority() {
    let declarations = r#"
        trusted module core.platform.heap;

        @link(name = "native")
        @symbol(name = "aligned_allocate")
        extern trusted func aligned_allocate(pos bytes: usize, pos alignment: usize) -> DataPointer<u8>
            uses(foreign_call);
    "#;

    let wrapper = r#"
        trusted module std.allocation_fixture;

        using core.memory;
        using core.platform.heap;

        trusted func forward(pos overflow: bool) -> DataPointer<u8>
            uses(foreign_call)
        {
            if overflow
            {
                return core.memory.null<u8>();
            }

            return trusted core.platform.heap.aligned_allocate(8, 8);
        }
    "#;

    let caller = r#"
        trusted module app;

        using core.memory;
        using std.allocation_fixture;

        trusted func relay(pos overflow: bool) -> DataPointer<u8>
        {
            return std.allocation_fixture.forward(overflow);
        }
    "#;

    let provider = standard_library_compilation([declarations, wrapper]);

    assert!(
        !provider.check_diagnostics().has_errors(),
        "{:#?}",
        provider.check_diagnostics()
    );

    for imported in [false, true] {
        let application = if imported {
            super::fixtures::execution_consumer(&provider, caller)
        } else {
            standard_library_compilation([declarations, wrapper, caller])
        };

        let diagnostics = application.check_diagnostics();

        assert!(!diagnostics.has_errors(), "imported={imported}: {diagnostics:#?}");

        let invalid = caller.replace("-> DataPointer<u8>", "-> u8\n            uses(raw_memory)").replace(
            "return std.allocation_fixture.forward(overflow);",
            "let pointer = std.allocation_fixture.forward(overflow);\n            return trusted core.memory.read<u8>(pointer);",
        );

        let application = if imported {
            super::fixtures::execution_consumer(&provider, &invalid)
        } else {
            standard_library_compilation([declarations, wrapper, invalid.as_str()])
        };

        let diagnostics = application.check_diagnostics();

        bray_testing::assert_goal_state_diagnostic_kind(
            diagnostics,
            bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven,
        );

        let source = source_function_body_key(&application, "relay").source().source_id();

        assert!(
            diagnostics.iter().any(|diagnostic| crate::test_support::diagnostic_at_call(
                &application,
                diagnostic,
                source,
                &invalid,
                "core.memory.read<u8>(pointer)",
            )),
            "origin separation cannot authorize the raw read: {diagnostics:#?}"
        );

        let invalid = caller.replace(
            "-> DataPointer<u8>\n",
            "-> DataPointer<u8>\n            ensures(!core.memory.is_null<u8>(result))\n",
        );

        let application = if imported {
            super::fixtures::execution_consumer(&provider, &invalid)
        } else {
            standard_library_compilation([declarations, wrapper, invalid.as_str()])
        };

        bray_testing::assert_goal_state_diagnostic_kind(
            application.check_diagnostics(),
            bray_diagnostics::DiagnosticKind::CheckingPostconditionNotProven,
        );
    }
}

#[test]
fn platform_service_implementations_publish_their_role_with_the_root_template() {
    let Some(binding) = PlatformServiceBinding::try_new(PlatformServiceRole::StandardOutputFlush, "app.flush") else {
        panic!("test platform binding must be valid");
    };

    let compilation = compilation_from_sources_for_product_with_platform_services(
        [PLATFORM_FLUSH_IMPLEMENTATION_SOURCE],
        ProductKind::Library,
        [binding],
    );

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:#?}",
        compilation.check_diagnostics()
    );

    let bundle = export(&compilation);

    let platform_templates = bundle
        .executable_templates()
        .iter()
        .filter(|template| template.platform_service().is_some())
        .collect::<Vec<_>>();

    assert_eq!(platform_templates.len(), 1);

    assert_eq!(platform_templates[0].identity(), bray_ir::MirExecutableTemplateId::ROOT);

    assert_eq!(
        platform_templates[0].platform_service(),
        Some(PlatformServiceRole::StandardOutputFlush)
    );
}

#[test]
fn raw_buffer_views_share_the_owners_declared_backing_type() {
    let compilation = standard_library_compilation([r#"
            trusted module app;

            using core.memory;

            trusted func inspect(
                pos buffer: core.memory.RawBuffer<u8>,
                pos use_slice: bool,
            ) -> core.memory.RawBuffer<u8>
                uses(raw_memory)
            {
                if use_slice
                {
                    _ = trusted core.memory.initialized_slice<u8>(&buffer);
                }
                else
                {
                    _ = core.memory.pointer<u8>(&buffer);
                }

                return buffer;
            }
        "#]);

    let checked = crate::test_support::source_function_lowering(&compilation, "inspect");

    assert!(!checked.diagnostics().has_errors(), "{checked:#?}");
}

#[test]
fn releasing_or_replacing_a_buffer_uses_what_its_declaration_lists() {
    for (call, capabilities, expected) in [
        (
            "trusted internal core.memory.raw_buffer_release<u8>(&mut buffer);",
            "uses(manual_alloc)",
            None,
        ),
        (
            "trusted internal core.memory.raw_buffer_release<u8>(&mut buffer);",
            "",
            Some(bray_diagnostics::DiagnosticKind::CheckingUndeclaredTrustedCapability),
        ),
        (
            "trusted internal core.memory.raw_buffer_replace<u8>(&mut buffer, replacement);",
            "uses(manual_alloc)",
            None,
        ),
        (
            "trusted internal core.memory.raw_buffer_replace<u8>(&mut buffer, replacement);",
            "",
            Some(bray_diagnostics::DiagnosticKind::CheckingUndeclaredTrustedCapability),
        ),
    ] {
        let source = format!(
            r#"
            trusted module app;

            using core.memory;

            trusted func renew(
                pos source: core.memory.RawBuffer<u8>,
                pos replacement: core.memory.RawBuffer<u8>,
            ) -> core.memory.RawBuffer<u8>
                {capabilities}
            {{
                let mut buffer = source;

                {call}

                return buffer;
            }}
        "#
        );

        let compilation = standard_library_compilation([source.as_str()]);

        bray_testing::assert_goal_state_diagnostic_outcome(compilation.check_diagnostics(), expected, &source);
    }
}

#[test]
fn a_buffer_keeps_what_its_type_requires_after_a_second_write_through_a_view() {
    // The promise makes the body prove what the types of the values that it changes require.
    let compilation = standard_library_compilation([r#"
            trusted module app;

            using core.memory;

            struct Holder
            {
                mut buffer: core.memory.RawBuffer<usize>;
            }

            trusted func fill(pos holder: &mut Holder, pos again: bool) -> usize
                ensures(result == 0)
                uses(raw_memory)
            {
                {
                    let first: &mut [usize] = trusted core.memory.initialized_slice_mut<usize>(&mut holder.buffer);

                    first[0] = 1;
                }

                if again
                {
                    let second: &mut [usize] = trusted core.memory.initialized_slice_mut<usize>(&mut holder.buffer);

                    second[0] = 2;
                }

                return 0;
            }
        "#]);

    let diagnostics = compilation.check_diagnostics();

    assert!(!diagnostics.has_errors(), "{diagnostics:#?}");
}

#[test]
fn readdressed_borrowed_views_preserve_the_original_storage_type() {
    let compilation = standard_library_compilation([r#"
            trusted module app;
            using core.memory;

            struct Acquisition {}
            struct Owner { acquisition: Acquisition; resource: DataPointer<u8>; }
            struct Header { value: u64; }
            trusted predicate held(owner: &Acquisition);

            trusted func header(pos owner: &Owner) -> &Header
                requires(trusted held(owner = &owner.acquisition))
                uses(raw_memory, unchecked_alias, layout_reinterpret)
            {
                let pointer = core.memory.reinterpret<Header, u8>(owner.resource);
                let permit = trusted lambda(pos owner: &Owner, pos pointer: DataPointer<Header>)
                    requires(trusted held(owner = &owner.acquisition))
                    ensures(
                        trusted core.memory.valid_read<Header>(pointer = pointer, count = 1),
                        trusted core.memory.aligned_for<Header>(pointer = pointer),
                        trusted core.memory.initialized_as<Header>(pointer = pointer),
                        trusted core.memory.shared_alias_valid<Header>(pointer = pointer, count = 1),
                        trusted core.memory.epoch_current<Header>(pointer = pointer, count = 1),
                        trusted core.memory.synchronized_access<Header>(pointer = pointer, count = 1),
                        trusted core.memory.movement_stable<Header>(pointer = pointer, count = 1),
                        trusted core.memory.finalization_pending<Header>(pointer = pointer, count = 1)
                    )
                    executes(pure, total) {};

                trusted permit(owner, pointer);
                return trusted &pointer.*;
            }

            func readdress(pos owner: Owner) -> Owner
                requires(trusted held(owner = &owner.acquisition))
            {
                let selected = trusted header(&owner);

                _ = core.memory.address_of<Header>(selected);
                return owner;
            }
        "#]);

    let checked = crate::test_support::source_function_lowering(&compilation, "readdress");

    assert!(!checked.diagnostics().has_errors(), "{checked:#?}");
}

#[test]
fn copied_raw_buffer_fields_do_not_establish_initialized_ownership() {
    for (initialized, access) in [
        (1, "_ = trusted core.memory.initialized_slice<u8>(&buffer);"),
        (
            0,
            "let pointer = trusted core.memory.spare_pointer<u8>(&mut buffer); trusted core.memory.write<u8>(pointer, 1);",
        ),
    ] {
        let source = format!(
            r#"
        trusted module app;

        using core.memory;

        trusted func forged_buffer() uses(raw_memory) {{
            let mut buffer: core.memory.RawBuffer<u8> = {{
                pointer = {{ address = core.memory.null<u8>() }}, capacity = 1, initialized = {initialized},
            }};
            {access}
        }}
    "#
        );

        let compilation = standard_library_compilation([source.as_str()]);

        bray_testing::assert_goal_state_diagnostic_kind(
            compilation.check_diagnostics(),
            bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven,
        );
    }
}

#[test]
fn raw_addresses_keep_the_borrows_and_local_storage_they_were_made_from() {
    let compilation = standard_library_compilation([r#"
            module app;

            using core.memory;

            func shared_address() -> DataPointer<i32> {
                let local: i32 = 1;
                return core.memory.address_of(&local);
            }

            func mutable_address() -> DataPointer<i32> {
                let mut local: i32 = 1;
                let pointer = core.memory.address_of_mut(&mut local);
                local = 2;
                return pointer;
            }

            func protected_address() -> DataPointer<i32> {
                let local: Uninit<i32> = core.memory.uninit<i32>();
                return core.memory.uninit_pointer(&local);
            }

            func protected_mutable_address() -> DataPointer<i32> {
                let mut local: Uninit<i32> = core.memory.uninit<i32>();
                return core.memory.uninit_pointer_mut(&mut local);
            }
        "#]);

    let kinds = compilation
        .check_diagnostics()
        .iter()
        .map(bray_diagnostics::Diagnostic::kind)
        .collect::<Vec<_>>();

    assert_eq!(
        kinds,
        [
            bray_diagnostics::DiagnosticKind::CheckingEscapingStorageDependency,
            bray_diagnostics::DiagnosticKind::CheckingConflictingBorrow,
            bray_diagnostics::DiagnosticKind::CheckingEscapingStorageDependency,
            bray_diagnostics::DiagnosticKind::CheckingEscapingStorageDependency,
        ],
        "{:#?}",
        compilation.check_diagnostics()
    );
}

const BOX_BORROW_PRELUDE: &str = r#"
    trusted module app;

    struct Payload { mut value: i32; }

    struct Inline { mut payload: Payload; }

    impl Inline(Storage<Payload>)
    {
        trusted static func create(pos value: Payload) -> Self { loop {} }

        static func borrow(pos storage: &Self) -> &Payload executes(pure, total)
        {
            return &storage.payload;
        }

        static func borrow_mut(pos storage: &mut Self) -> &mut Payload executes(pure, total)
        {
            return &mut storage.payload;
        }

        trusted static func release(pos storage: Self) { loop {} }
    }
"#;

#[test]
fn box_targets_reach_payloads_of_default_and_custom_storage() {
    for (policy, construction) in [("Heap", "box"), ("Inline", "box[Inline]")] {
        let source = format!(
            r#"
            {BOX_BORROW_PRELUDE}

            func update() -> i32
            {{
                let mut owner: box[{policy}] Payload = {construction}(Payload {{ value = 1 }});

                owner.value += 1;
                (&mut owner.*).value += 1;

                return (&owner.*).value + owner.value;
            }}
            "#
        );

        let compilation = standard_library_compilation([source.as_str()]);

        assert!(
            compilation.check_diagnostics().is_empty(),
            "{source}\n{:#?}",
            compilation.check_diagnostics(),
        );
    }
}

#[test]
fn box_targets_keep_ordinary_borrow_restrictions() {
    for (body, expected) in [
        (
            r#"
        func escape() -> &Payload
        {
            let owner: box Payload = box(Payload { value = 1 });

            return &owner.*;
        }
        "#,
            bray_diagnostics::DiagnosticKind::CheckingEscapingStorageDependency,
        ),
        (
            r#"
        func conflict() -> i32
        {
            let mut owner: box Payload = box(Payload { value = 1 });
            let shared: &Payload = &owner.*;

            owner.value = 2;

            return shared.value;
        }
        "#,
            bray_diagnostics::DiagnosticKind::CheckingConflictingBorrow,
        ),
    ] {
        let source = format!("{BOX_BORROW_PRELUDE}\n{body}");

        let compilation = standard_library_compilation([source.as_str()]);

        let kinds = compilation
            .check_diagnostics()
            .iter()
            .map(bray_diagnostics::Diagnostic::kind)
            .collect::<Vec<_>>();

        assert_eq!(kinds, [expected], "{source}");
    }
}

#[test]
fn raw_buffer_nullable_views_retain_the_borrowed_owner() {
    for borrow in ["", "mut "] {
        let helper = if borrow.is_empty() {
            "initialized_slice"
        } else {
            "initialized_slice_mut"
        };

        let source = format!(
            r#"
            trusted module app;

            using core.memory;

            struct Holder<T> {{ mut storage: core.memory.RawBuffer<(T?)>; }}

            trusted func element<T>(pos holder: &{borrow}Holder<T>) -> &{borrow}T
                uses(raw_memory)
            {{
                let slots: &{borrow}[(T?)] = trusted core.memory.{helper}<(T?)>(&{borrow}holder.storage);

                return match slots[0]
                {{
                    case ?{borrow}value {{ yield &{borrow}value; }}
                    case none {{ panic("empty slot"); }}
                }};
            }}

            trusted func caller<T>(pos holder: &{borrow}Holder<T>) -> &{borrow}T
            {{
                return element<T>(holder);
            }}
            "#
        );

        let compilation = standard_library_compilation([source.as_str()]);

        assert!(
            compilation.check_diagnostics().is_empty(),
            "{source}\n{:#?}",
            compilation.check_diagnostics(),
        );
    }
}

#[test]
fn checked_slice_prefix_addresses_establish_the_exact_extent() {
    let compilation = standard_library_compilation([r#"
            module app;

            using core.memory;

            func consume_pair(pos pointer: DataPointer<i32>)
                requires(
                    trusted core.memory.valid_write<i32>(pointer = pointer, count = 2),
                    trusted core.memory.aligned_for<i32>(pointer = pointer),
                ) {}

            func from_array() {
                let mut pair: [i32; 2] = [-1, -1];
                let values: &mut [i32] = &mut pair[0..2];
                if !(2 <= values.length()) { panic("storage too small"); }
                let pointer = internal core.memory.slice_pointer_mut<i32>(values, count = 2);
                let copied = pointer;

                trusted consume_pair(copied);
                pair[0] = 1;
            }

            func from_slice(pos values: &mut [i32]) {
                if !(2 <= values.length()) { panic("storage too small"); }
                trusted consume_pair(internal core.memory.slice_pointer_mut<i32>(values, count = 2));
            }

            func empty_address(pos values: &[i32]) -> DataPointer<i32> {
                return internal core.memory.slice_pointer<i32>(&values[0..0], count = 0);
            }
        "#]);

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:#?}",
        compilation.check_diagnostics()
    );
}

#[test]
fn checked_slice_prefix_authority_expires_with_its_storage() {
    let compilation = standard_library_compilation([r#"
            module app;

            using core.memory;

            func observe(pos pointer: DataPointer<i32>)
                requires(trusted core.memory.valid_read<i32>(pointer = pointer, count = 2))
            {
            }

            func active()
            {
                let values: [i32; 2] = [1, 2];
                let pointer = internal core.memory.slice_pointer<i32>(&values[0..2], count = 2);

                trusted observe(pointer);
            }

            func expired()
            {
                let pointer: DataPointer<i32> =
                {
                    let values: [i32; 2] = [1, 2];

                    yield internal core.memory.slice_pointer<i32>(&values[0..2], count = 2);
                };

                trusted observe(pointer);
            }
        "#]);

    let active = crate::test_support::source_function_lowering(&compilation, "active");

    assert!(!active.diagnostics().has_errors(), "{:?}", active.diagnostics());

    bray_testing::assert_goal_state_diagnostic_kind(
        compilation.check_diagnostics(),
        bray_diagnostics::DiagnosticKind::CheckingEscapingStorageDependency,
    );
}

#[test]
fn raw_buffer_subslices_preserve_disjoint_field_authority() {
    let source = r#"
module std.slice_field_probe;

using core.memory;

trait Writer { mut func write(pos values: &[u8]); }
struct Buffer
{
    mut storage: core.memory.RawBuffer<u8>;

    func as_slice() -> &[u8]
    {
        return trusted core.memory.initialized_slice<u8>(&self.storage);
    }
}

struct Pair<S>
{
    mut storage: Buffer;
    mut sink: S;
    start: usize;
}

func run<S>(pos pair: &mut Pair<S>)
    with(S: Writer)
{
    let values: &[u8] = pair.storage.as_slice();
    let pending: &[u8] = &values[pair.start..values.length()];

    pair.sink.write(pending);
}

func conflict<S>(pos pair: &mut Pair<S>)
    with(S: Writer)
{
    let values: &[u8] = pair.storage.as_slice();
    let pending: &[u8] = &values[pair.start..values.length()];
    let replacement: &mut [u8] = trusted core.memory.initialized_slice_mut<u8>(&mut pair.storage.storage);

    pair.sink.write(pending);

    _ = replacement;
}
    "#;

    let compilation = standard_library_compilation([source]);

    for (name, expected) in [
        ("run", None),
        ("conflict", Some(bray_diagnostics::DiagnosticKind::CheckingConflictingBorrow)),
    ] {
        let checked = crate::test_support::source_function_lowering(&compilation, name);

        bray_testing::assert_goal_state_diagnostic_outcome(checked.diagnostics(), expected, name);
    }
}

#[test]
fn values_from_guard_helpers_keep_what_the_guard_requires() {
    let compilation = standard_library_compilation(SPIN_LOCK_SOURCES.into_iter().chain([r#"
        module app;

        using std.sync;

        struct State { mut count: i32; }

        func state(pos guard: &mut std.sync.SpinLockGuard<State>) -> &mut State
            requires(trusted std.sync.spin_lock.acquired(&guard.acquisition))
            ensures(trusted std.sync.spin_lock.acquired(&guard.acquisition))
            borrows(guard)
        {
            return guard.get_mut();
        }

        func bump(pos state: &mut State) { state.count += 1; }

        func increment(pos lock: &std.sync.SpinLock<State>)
            requires(trusted std.sync.spin_lock.valid(marker = &lock.instance))
        {
            let mut guard: std.sync.SpinLockGuard<State> = lock.lock();
            let value = trusted state(&mut guard);

            bump(value);
            guard.unlock();
        }
    "#]));

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:#?}",
        compilation.check_diagnostics()
    );
}

#[test]
fn lock_guard_borrows_end_before_unlock_and_keep_the_lock_alive() {
    let compilation = standard_library_compilation(SPIN_LOCK_SOURCES.into_iter().chain([r#"
        module app;

        using core.target;

        using std.sync;

        func increment(pos lock: &std.sync.SpinLock<i32>)
            requires(trusted std.sync.spin_lock.valid(marker = &lock.instance)) {
            let mut guard: std.sync.SpinLockGuard<i32> = lock.lock();
            let value: &mut i32 = guard.get_mut();

            value.* += 1;

            guard.unlock();
        }
    "#]));

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:#?}. Source: {:?}",
        compilation.check_diagnostics(),
        crate::test_support::diagnostic_source_fragments(&compilation, compilation.check_diagnostics()),
    );

    for (source, kind) in [
        (
            r#"
            module app;

            using core.target;

            using std.sync;

            func escape() -> &mut i32 {
                let lock: std.sync.SpinLock<i32> = std.sync.SpinLock<i32>(7);
                let mut guard: std.sync.SpinLockGuard<i32> = lock.lock();

                return guard.get_mut();
            }
        "#,
            bray_diagnostics::DiagnosticKind::CheckingEscapingStorageDependency,
        ),
        (
            r#"
            module app;

            using core.target;

            using std.sync;

            func use_after_unlock(pos lock: &std.sync.SpinLock<i32>)
                requires(trusted std.sync.spin_lock.valid(marker = &lock.instance)) {
                let mut guard: std.sync.SpinLockGuard<i32> = lock.lock();
                let value: &mut i32 = guard.get_mut();

                guard.unlock();

                value.* += 1;
            }
        "#,
            bray_diagnostics::DiagnosticKind::CheckingConflictingBorrow,
        ),
    ] {
        let compilation = standard_library_compilation(SPIN_LOCK_SOURCES.into_iter().chain([source]));

        bray_testing::assert_goal_state_diagnostic_kind(compilation.check_diagnostics(), kind);
    }
}

#[test]
fn sparse_hash_table_access_retains_its_owner_and_rejects_removal_while_borrowed() {
    let sources = [include_str!(
        "../../../../../../../library/std/src/collection/hash_table.bray"
    )];

    let compilation = standard_library_compilation(sources.into_iter().chain([r#"
        trusted module std.collection;

        internal func read(pos table: &HashTable<i32>, index: usize) -> &i32 {
            return hash_table_item(table, index = index);
        }

        internal func update(pos table: &mut HashTable<i32>, index: usize) {
            let value: &mut i32 = hash_table_item_mut(table, index = index);
            value.* += 1;
        }

        internal func remove(pos table: &mut HashTable<i32>, index: usize) -> i32 {
            return hash_table_take(table, index = index);
        }
        "#]));

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:#?}",
        compilation.check_diagnostics(),
    );

    let provider = standard_library_compilation(sources);

    for (source, kind) in [
        (
            r#"
            module app;

            using core.memory;
            using internal std.collection;

            internal func escape() -> &i32 {
                let table = std.collection.HashTable<i32>.with_capacity(4);
                return std.collection.hash_table_item<i32>(&table, index = 0);
            }
            "#,
            bray_diagnostics::DiagnosticKind::CheckingEscapingStorageDependency,
        ),
        (
            r#"
            module app;

            using internal std.collection;

            internal func use_after_remove(pos table: &mut std.collection.HashTable<i32>, index: usize) {
                let value: &mut i32 = std.collection.hash_table_item_mut<i32>(table, index = index);
                let removed: i32 = std.collection.hash_table_take<i32>(table, index = index);
                value.* += removed;
            }
            "#,
            bray_diagnostics::DiagnosticKind::CheckingConflictingBorrow,
        ),
        (
            r#"
            module app;

            using internal std.collection;

            internal func metadata_while_borrowed(pos table: &mut std.collection.HashTable<i32>, index: usize) {
                let value = std.collection.hash_table_item_mut<i32>(table, index = index);
                table.count = 0;
                value.* += 1;
            }
            "#,
            bray_diagnostics::DiagnosticKind::CheckingConflictingBorrow,
        ),
    ] {
        for compilation in [
            standard_library_compilation(sources.into_iter().chain([source])),
            super::fixtures::execution_consumer(&provider, source),
        ] {
            bray_testing::assert_goal_state_diagnostic_kind(compilation.check_diagnostics(), kind);
        }
    }

    let source = r#"
        module app;

        using internal std.collection;

        internal func metadata(pos table: &mut std.collection.HashTable<i32>, index: usize) {
            let value = std.collection.hash_table_item_mut<i32>(table, index = index);
            value.* += 1;
            table.count = 0;
        }
        internal func independent(
            pos left: &mut std.collection.HashTable<i32>,
            pos right: &mut std.collection.HashTable<i32>,
            index: usize
        ) {
            let value = std.collection.hash_table_item_mut<i32>(left, index = index);
            let removed = std.collection.hash_table_take<i32>(right, index = index);
            value.* += removed;
        }
    "#;

    for compilation in [
        standard_library_compilation(sources.into_iter().chain([source])),
        super::fixtures::execution_consumer(&provider, source),
    ] {
        assert!(
            !compilation.check_diagnostics().has_errors(),
            "{:?}",
            compilation.check_diagnostics()
        );
    }
}

#[test]
fn bulk_writes_to_a_list_publish_the_initialized_prefix() {
    let compilation = standard_library_compilation(LIST_SOURCES.into_iter().chain([
        include_str!("../../../../../../../library/core/src/simd/elements.bray"),
        include_str!("../../../../../../../library/core/src/simd/mask.bray"),
        include_str!("../../../../../../../library/core/src/simd/operators.bray"),
        include_str!("../../../../../../../library/core/src/simd/vector.bray"),
        r#"
            module app;

            using std.collection;
            using core.memory;

            func exercise() -> usize {
                let bytes: [u8; 2] = [1, 2];
                let mut buffer: std.collection.List<u8> = std.collection.List<u8>.from(&bytes[..]);

                buffer.append(&bytes[..]);
                buffer.append(7, count = 2);
                buffer.resize(new_length = 8, fill = 9);
                buffer.truncate(new_length = 3);

                return buffer.as_slice().length();
            }
        "#,
    ]));

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:#?}",
        compilation.check_diagnostics(),
    );
}

#[test]
fn integer_truncation_certifies_execution_without_certifying_other_calls_or_numeric_domains() {
    let compilation = standard_library_compilation([r#"
        module app;

        func narrow(pos value: u128) -> u8 executes(pure, total) {
            return value.truncate_to<u8>();
        }

        func wire_count(pos value: u64) -> usize executes(pure, total) {
            return value.truncate_to<usize>();
        }

        func flags(pos value: u32) -> u32 executes(pure, total) {
            return (value | 1) & ~2 ^ 3;
        }
        "#]);

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:#?}",
        compilation.check_diagnostics()
    );

    for (source, kind) in [
        (
            r#"
        module app;

        func truncate_to(pos value: u64) -> usize { loop {} }

        func ordinary_call(pos value: u64) -> usize executes(pure, total) {
            return truncate_to(value);
        }
        "#,
            bray_diagnostics::DiagnosticKind::CheckingExecutionGuaranteeNotProven,
        ),
        (
            r#"
        module app;

        func floating_truncation(pos value: r64) -> i32 executes(pure, total) {
            return value.truncate_to<i32>();
        }
        "#,
            bray_diagnostics::DiagnosticKind::CheckingRequirementNotProven,
        ),
    ] {
        let compilation = standard_library_compilation([source]);

        assert!(
            compilation
                .check_diagnostics()
                .iter()
                .any(|diagnostic| diagnostic.kind() == kind),
            "{:#?}",
            compilation.check_diagnostics()
        );
    }
}

#[test]
fn nul_terminated_storage_conditions_do_not_turn_addresses_into_owned_witnesses() {
    let declarations = r#"
        trusted module app;

        using core.memory;

        trusted func preserve_text(pos pointer: DataPointer<u8>) -> DataPointer<u8>
            requires(trusted core.memory.nul_terminated_read(pointer = pointer))
            ensures(trusted core.memory.nul_terminated_read(pointer = result))
        {
            return pointer;
        }
    "#;

    for (element, predicate) in [
        ("u8", "nul_terminated_read"),
        ("u16", "wide_nul_terminated_read"),
    ] {
        let declarations = declarations.replace("u8", element).replace("nul_terminated_read", predicate);

        let copying = r#"
        trusted module app;

        using core.memory;

        trusted func copy_address(pos pointer: DataPointer<u8>) -> DataPointer<u8>
            requires(trusted core.memory.nul_terminated_read(pointer = pointer))
            ensures(trusted core.memory.nul_terminated_read(pointer = result))
        {
            let address: DataPointer<u8> = trusted preserve_text(pointer);
            let copied: DataPointer<u8> = address;

            return copied;
        }
        "#
        .replace("u8", element)
        .replace("nul_terminated_read", predicate);

        let compilation = standard_library_compilation([&declarations, &copying]);

        assert!(
            !compilation.check_diagnostics().has_errors(),
            "{:#?}",
            compilation.check_diagnostics()
        );

        for source in [
            r#"
        trusted module app;

        func missing_termination(pos pointer: DataPointer<u8>) -> DataPointer<u8>
        {
            return trusted preserve_text(pointer);
        }
        "#,
            r#"
        trusted module app;

        using core.memory;

        trusted func changed_termination(pos pointer: DataPointer<u8>) -> DataPointer<u8>
            requires(
                trusted core.memory.nul_terminated_read(pointer = pointer),
                trusted core.memory.valid_write<u8>(pointer = pointer, count = 1),
                trusted core.memory.aligned_for<u8>(pointer = pointer),
            )
        {
            trusted core.memory.write<u8>(pointer, value = 1);

            return trusted preserve_text(pointer);
        }
        "#,
        ] {
            let source = source.replace("u8", element).replace("nul_terminated_read", predicate);

            let compilation = standard_library_compilation([&declarations, &source]);

            bray_testing::assert_goal_state_diagnostic_kind(
                compilation.check_diagnostics(),
                bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven,
            );
        }
    }
}

#[test]
fn native_nul_guarantees_follow_the_selected_pointer_null_guard() {
    for (guard, valid) in [
        ("if core.memory.is_null<u8>(pointer) { return; }", true),
        ("", false),
    ] {
        let source = format!(
            r#"
            trusted module app;

            using core.memory;

            @link(name = "c", kind = system)
            @symbol(name = "getcwd")
            @abi(c)
            extern trusted func native_directory(pos destination: DataPointer<u8>, pos capacity: usize) -> DataPointer<u8>
                requires(capacity != 0, trusted core.memory.valid_write<u8>(pointer = destination, count = capacity))
                ensures(core.memory.is_null<u8>(result) || trusted core.memory.nul_terminated_read(pointer = result))
                uses(foreign_call);

            trusted func preserve_text(pos pointer: DataPointer<u8>) -> DataPointer<u8>
                requires(trusted core.memory.nul_terminated_read(pointer = pointer))
            {{
                return pointer;
            }}

            trusted func consume_directory(pos destination: DataPointer<u8>, pos capacity: usize)
                requires(capacity != 0, trusted core.memory.valid_write<u8>(pointer = destination, count = capacity))
                uses(foreign_call)
            {{
                let pointer: DataPointer<u8> = trusted native_directory(destination, capacity);
                {guard}

                _ = trusted preserve_text(pointer);
            }}
        "#
        );

        let options = CompilationOptions::new(WorkerBudget::default(), ProductKind::Library, SelectedTarget::default())
            .with_native_link_inputs([bray_symbols::NativeLinkRequirement::new(
                bray_base::NonEmptySharedStr::try_new("c").expect("native library name is valid"),
                bray_symbols::NativeLinkKind::System,
            )]);

        let compilation = Compilation::load(
            CompilationRequest::with_options(
                PackageIdentity::try_new("std").expect("standard-library identity is valid"),
                test_source_inputs("native-directory", [&source]),
                options,
            )
            .with_standard_library_source_authority(),
        );

        if valid {
            assert!(
                !compilation.check_diagnostics().has_errors(),
                "{:#?}",
                compilation.check_diagnostics()
            );
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                compilation.check_diagnostics(),
                bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven,
            );
        }
    }
}

#[test]
fn native_environment_cursor_requires_live_provider_storage() {
    let section = standard_library_source_section;

    let unix = include_str!("../../../../../../../library/std/src/platform/unix.bray");
    let linux = include_str!("../../../../../../../library/std/src/platform/linux.bray");

    // The excerpts are compiled without `std.hash`.
    let representation = include_str!("../../../../../../../library/std/src/platform/representation.bray")
        .replace(", std.hash.Hashable", "");

    let sdk = include_str!("../../../../../../../library/std/src/os/generated/x86_64_unknown_linux_gnu.bray");

    let os = include_str!("../../../../../../../library/std/src/os/unix/linux.bray");

    let native = format!(
        r#"module std.os {{}} trusted module std.os.linux {{
using core.memory;
@link(name = "c", kind = system)
{}
@link(name = "c", kind = system)
{};
}}
trusted module std.os.unix {{
using core.memory;
using std.os.linux;
{}
}}"#,
        section(sdk, "@symbol(name = \"strnlen\")", "// Error state: returns minus one"),
        section(sdk, "@symbol(name = \"environ\")", ";"),
        section(os, "trusted func narrow_string_length", "trusted func open_file"),
    );

    let linux_platform = format!(
        r#"trusted internal module std.platform;
using core.memory;
using std.os.linux;
using std.os.unix;
{}
{}
{}
{}
trusted internal func observe_cursor() {{ BODY _ = trusted internal native_text_cursor_entry(&cursor); }}"#,
        section(
            unix,
            "internal struct NativeTextCursor",
            "trusted internal func prepare_native_text_copy"
        ),
        section(
            unix,
            "trusted internal func terminated_byte_length",
            "trusted internal func descriptor_read"
        ),
        section(
            &representation,
            "trusted internal func read_native_pointer",
            "trusted internal func pointer_handle"
        ),
        section(
            linux,
            "trusted internal func environment_storage_address",
            "trusted internal func argument_storage"
        ),
    );

    let windows = include_str!("../../../../../../../library/std/src/platform/windows_process_state.bray");

    let windows_sdk = include_str!("../../../../../../../library/std/src/os/generated/x86_64_pc_windows_msvc.bray");

    let mut windows_native = "module std.os {} trusted module std.os.windows { using core.memory; ".to_owned();

    windows_native.push_str(section(
        windows_sdk,
        "const BCRYPT_USE_SYSTEM_PREFERRED_RNG",
        "callable BeginThreadRoutine",
    ));

    for (library, symbol) in [
        ("Kernel32", "GetEnvironmentStringsW"),
        ("Kernel32", "FreeEnvironmentStringsW"),
        ("Kernel32", "lstrlenW"),
        ("Kernel32", "GetCommandLineW"),
        ("Kernel32", "LocalFree"),
        ("Shell32", "CommandLineToArgvW"),
        ("Kernel32", "GetLastError"),
    ] {
        windows_native.push_str(section(
            windows_sdk,
            &format!("@link(name = \"{library}\", kind = system)\n@symbol(name = \"{symbol}\")"),
            "\n// ",
        ));
    }

    windows_native.push('}');

    let mut windows_platform = format!(
        "trusted internal module std.platform; using core.memory; using std.os.windows; {} {} {} {} {} {} {} {} trusted internal func observe_cursor() {{ BODY _ = trusted internal native_environment_entry(&owner); }}",
        section(
            &representation,
            "@parts(Copyable)\n@layout(c)\ninternal struct PlatformStatus",
            "@parts(Copyable)\n@layout(c)\ninternal struct NativeTextPair"
        ),
        section(
            windows,
            "internal struct LocalAllocation",
            "trusted internal func process_number"
        ),
        section(
            windows,
            "trusted internal func terminated_u16_length",
            "trusted internal predicate native_arguments_live"
        ),
        section(
            windows,
            "trusted internal predicate native_arguments_live",
            "trusted internal func native_arguments"
        ),
        section(
            windows,
            "trusted internal func native_arguments()",
            "trusted internal func native_environment()"
        ),
        section(
            windows,
            "trusted internal func copy_native_argument",
            "trusted internal func environment_keys_equal"
        ),
        section(
            &representation,
            "trusted internal func read_native_pointer",
            "trusted internal func pointer_handle"
        ),
        section(
            windows,
            "trusted internal func native_environment()",
            "trusted internal func fill_working_directory"
        ),
    );

    windows_platform.push_str(section(
        windows,
        "trusted internal func argument_storage()",
        "trusted internal func copy_native_argument",
    ));

    let error_status = include_str!("../../../../../../../library/std/src/platform/windows_error_status.bray");

    windows_platform.push_str(
        &error_status[error_status
            .find("trusted internal func windows_error_status()")
            .expect("the last Windows error has a status")..],
    );

    let status = include_str!("../../../../../../../library/std/src/platform/status.bray");

    windows_platform.push_str(
        &status[status
            .find("internal func native_status")
            .expect("native status constructor exists")..],
    );

    for (target, library, native, platform, bodies) in [
        (
            SelectedTarget::default(),
            &["c"][..],
            &native,
            &linux_platform,
            [
                "let cursor: NativeTextCursor = internal environment_cursor();",
                "let mut cursor: NativeTextCursor = internal environment_cursor(); cursor.current = core.memory.null<DataPointer<u8>>();",
                "let cursor: NativeTextCursor = { first = core.memory.null<DataPointer<u8>>(), limit = 1, current = core.memory.null<DataPointer<u8>>(), remaining = 1 };",
            ],
        ),
        (
            SelectedTarget::for_native(bray_target::NativeTarget::X86_64WindowsMsvc),
            &["Kernel32", "Shell32"][..],
            &windows_native,
            &windows_platform,
            [
                "{ let arguments: LocalAllocation = internal native_arguments(); if arguments.count > 0 { _ = trusted internal native_argument(&arguments, index = 0); } }; let owner: EnvironmentBlock = internal native_environment();",
                "let original = internal native_environment(); let owner: EnvironmentBlock = { identity = original.identity, pointer = original.pointer, current = core.memory.null<u16>() };",
                "let owner: EnvironmentBlock = { identity = NativeTextOwner {}, pointer = core.memory.null<u16>(), current = core.memory.null<u16>() };",
            ],
        ),
    ] {
        for (index, body) in bodies.into_iter().enumerate() {
            let platform = platform.replace("BODY", body);

            let options = CompilationOptions::new(WorkerBudget::default(), ProductKind::Library, target.clone())
                .with_native_link_inputs(library.iter().map(|library| {
                    bray_symbols::NativeLinkRequirement::new(
                        bray_base::NonEmptySharedStr::try_new(*library).expect("native library name is valid"),
                        bray_symbols::NativeLinkKind::System,
                    )
                }));

            let compilation = standard_library_compilation_with_options([native, &platform], options);

            if index == 0 {
                assert!(
                    !compilation.check_diagnostics().has_errors(),
                    "{:#?}",
                    compilation.check_diagnostics()
                );

                export(&compilation);
            } else {
                bray_testing::assert_goal_state_diagnostic_kind(
                    compilation.check_diagnostics(),
                    if target == SelectedTarget::for_native(bray_target::NativeTarget::X86_64WindowsMsvc) && index == 1
                    {
                        bray_diagnostics::DiagnosticKind::CheckingIncompleteLifecycleStorage
                    } else {
                        bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven
                    },
                );
            }
        }
    }
}
#[test]
fn native_thread_payloads_move_into_memory_and_back() {
    let operations = include_str!("../../../../../../../library/std/src/thread/boundary.bray")
        .split_once("trusted internal func take_transferred_value")
        .expect("native threads must take their payload out of memory")
        .1
        .split_once("@abi(c)")
        .expect("native thread memory operations must terminate")
        .0;

    let thread = format!(
        r#"trusted internal module std.thread;

using core.memory;
using internal core.memory;

trusted internal func take_transferred_value{operations}"#
    );

    for (ty, value) in [
        ("u32", "42"),
        ("unit", "unit"),
        (
            "core.memory.RawAllocation",
            "(core.memory.MemoryLayout { bytes = 1, align = 1 }).allocate()",
        ),
    ] {
        let source = format!(
            r#"trusted module app;

using core.memory;
using internal std.thread;

trusted func round_trip() -> {ty} {{ return internal std.thread.take_transferred_value<{ty}>(internal core.memory.allocate_value<{ty}>({value})); }}"#
        );

        let compilation = standard_library_compilation([thread.as_str(), source.as_str()]);

        assert!(
            !compilation.check_diagnostics().has_errors(),
            "{:#?}",
            compilation.check_diagnostics()
        );
    }
}

#[test]
fn returned_tuple_and_array_components_retain_initialized_storage_contracts() {
    for (result_type, result_value, projection) in [
        ("(usize, bool)", "(initialized, true)", ".0"),
        ("[usize; 2]", "[initialized, 1]", "[0]"),
    ] {
        let source = format!(
            r#"
            trusted module std.platform;

            using core.memory;

            trusted func fill_prefix(
                pos buffer: &mut core.memory.RawBuffer<u8>, count: usize,
            ) -> {result_type}
                ensures(
                    result{projection} <= buffer.capacity,
                    trusted core.memory.initialized_range_as<u8>(pointer = buffer.pointer.address, count = result{projection}),
                )
            {{
                let initialized: usize = internal core.memory.fill_spare_bytes(buffer, value = 11, count = count);

                return {result_value};
            }}

            trusted internal func consume_prefix(pos buffer: &mut core.memory.RawBuffer<u8>, count: usize) uses(unchecked_init) {{
                let prefix: {result_type} = internal fill_prefix(buffer, count = count);

                trusted core.memory.set_initialized_count<u8>(buffer, count = prefix{projection});
            }}
        "#
        );

        let compilation = standard_library_compilation([source.as_str()]);

        assert!(
            !compilation.check_diagnostics().has_errors(),
            "{result_type}: {:#?}",
            compilation.check_diagnostics()
        );

        let artifact =
            encode_package_interface(export(&compilation)).expect("initialized-prefix interface must encode");

        let dependency = DependencyInterfaceInput::new(
            PackageIdentity::try_new("std").expect("standard-library identity is valid"),
            InterfaceProductIdentity::try_new("library").expect("library identity is valid"),
            "std.brayi",
            artifact.shared_bytes(),
            InterfaceLanguageRevision::new(0),
        );

        let consumer_source = format!(
            r#"
            trusted module app;

            using core.memory;
            using internal std.platform;

            trusted func consume_prefix(pos buffer: &mut core.memory.RawBuffer<u8>, count: usize)
                uses(unchecked_init)
            {{
                let prefix: {result_type} = std.platform.fill_prefix(buffer, count = count);

                trusted core.memory.set_initialized_count<u8>(buffer, count = prefix{projection});
            }}
        "#
        );

        let consumer = Compilation::load(
            CompilationRequest::new(
                crate::test_support::package_identity(),
                test_source_inputs("consumer", [&consumer_source]),
            )
            .with_dependency_interfaces([
                core_library_dependency(&SelectedTarget::default()),
                dependency,
            ]),
        );

        assert!(
            !consumer.check_diagnostics().has_errors(),
            "{result_type}: {:#?}",
            consumer.check_diagnostics()
        );

        if projection == "[0]" {
            let source = source.replace("count = prefix[0]", "count = prefix[1]");

            let compilation = standard_library_compilation([&source]);

            let caller = source_function_body_key(&compilation, "consume_prefix");
            let source_id = caller.source().source_id();
            let diagnostics = compilation.check_diagnostics();

            assert!(
                diagnostics.iter().any(|diagnostic| {
                    diagnostic.kind() == bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven
                        && crate::test_support::diagnostic_at_call(
                            &compilation,
                            diagnostic,
                            source_id,
                            &source,
                            "trusted core.memory.set_initialized_count<u8>(buffer, count = prefix[1])",
                        )
                }),
                "{diagnostics:#?}"
            );
        }
    }
}

#[test]
fn raw_byte_access_requires_initialized_extents_and_rejects_index_overflow() {
    use bray_diagnostics::{DiagnosticArgValue, DiagnosticKind};

    let target = SelectedTarget::baseline();

    let guards = [
        ("4 <= count", true),
        ("count >= 4", true),
        ("3 < count", true),
        ("count > 3", true),
        ("3 <= count", false),
        ("count >= 3", false),
        ("2 < count", false),
        ("count > 2", false),
    ];

    let mut source = "trusted module core.memory;\n\nusing core.memory;\n".to_owned();

    for (case, (guard, _)) in guards.into_iter().enumerate() {
        source.push_str(&format!(
            r#"
            trusted internal func read_prefix_{case}(pos pointer: DataPointer<u8>, count: usize) -> u8
                requires(
                    trusted core.memory.valid_read<u8>(pointer = pointer, count = count),
                    trusted core.memory.initialized_range_as<u8>(pointer = pointer, count = count),
                )
                uses(raw_memory)
            {{
                if !({guard}) {{ return 0; }}
                return trusted internal byte_buffer_read(pointer, index = 3);
            }}
        "#
        ));
    }

    let compilation = core_library_compilation(&target, &source);
    let mut reported = 0;

    for (case, (guard, valid)) in guards.into_iter().enumerate() {
        let function =
            source_module_function_body_key(&compilation, &["core", "memory"], &format!("read_prefix_{case}"));

        let diagnostics = declaration_diagnostics(&compilation, &function);

        bray_testing::assert_goal_state_diagnostic_outcome(
            &diagnostics,
            (!valid).then_some(DiagnosticKind::CheckingTrustedObligationNotProven),
            guard,
        );

        reported += diagnostics.len();
    }

    assert_eq!(
        compilation.check_diagnostics().len(),
        reported,
        "only the functions report errors"
    );

    let compilation = core_library_compilation(
        &target,
        r#"
        trusted module core.memory;

        using core.memory;

        trusted internal func fill_widened_count(pos destination: DataPointer<u8>, length: u64)
            requires(trusted core.memory.valid_write<u8>(pointer = destination, count = length as usize))
            uses(raw_memory, unchecked_init) {
            trusted internal byte_buffer_fill(destination, value = 7, count = length as usize);
        }

        internal func fill_with_widened_count(pos bytes: &mut [u8]) {
            let count: usize = bytes.length();
            let byte_pointer: DataPointer<u8> = internal slice_pointer_mut(bytes, count = count);
            trusted internal fill_widened_count(byte_pointer, length = count as u64);
        }

        internal struct ByteSpan
        {
            address: DataPointer<u8>;
            count: usize;
        }

        internal func returned_bytes(pos source: &[u8]) -> &[u8] executes(pure, total) {
            return source;
        }

        internal func checked_span(pos source: &[u8]) -> ByteSpan
            ensures(
                trusted core.memory.valid_read<u8>(pointer = result.address, count = result.count),
                trusted core.memory.initialized_range_as<u8>(pointer = result.address, count = result.count),
            ) executes(pure) {
            let bytes: &[u8] = returned_bytes(source);

            return {
                address = internal slice_pointer(bytes, count = bytes.length()),
                count = bytes.length(),
            };
        }

        trusted internal func read_two_checked_spans(pos left: &[u8], pos right: &[u8]) -> u8 uses(raw_memory) {
            let left_span: ByteSpan = checked_span(left);
            let right_span: ByteSpan = checked_span(right);

            if !(1 <= left_span.count) || !(1 <= right_span.count) { panic("source empty"); }

            let left_byte: u8 = trusted internal byte_buffer_read(left_span.address, index = 0);
            let right_byte: u8 = trusted internal byte_buffer_read(right_span.address, index = 0);
            return left_byte ^ right_byte;
        }

        trusted internal func read_wire_span(pos source: &[u8]) -> u8 uses(raw_memory) {
            let span: ByteSpan = checked_span(source);
            let length: u64 = span.count as u64;
            let count: usize = length as usize;

            if !(1 <= count) { return 0; }

            return trusted internal byte_buffer_read(span.address, index = 0);
        }

        trusted internal func read_after_pointer_and_scalar_calculations(pos bytes: &[u8]) -> u8 uses(raw_memory) {
            if !(1 <= bytes.length()) { panic("source empty"); }
            let byte_pointer: DataPointer<u8> = internal slice_pointer(bytes, count = 1);
            _ = core.memory.offset(byte_pointer, elements = 1);
            _ = core.memory.byte_offset(byte_pointer, bytes = 1);
            _ = core.memory.is_null(core.memory.null<u8>());
            _ = size_of<u32>();
            _ = align_of<u32>();
            _ = bytes.length().truncate_to<u32>();
            return trusted internal byte_buffer_read(byte_pointer, index = 0);
        }

        trusted internal func read_loop(pos bytes: &[u8]) uses(raw_memory) {
            let count: usize = bytes.length();
            let byte_pointer: DataPointer<u8> = internal slice_pointer(bytes, count = count);
            let mut index: usize = 0;

            while index < count && index != usize.MAX {
                _ = trusted internal byte_buffer_read(byte_pointer, index = index);
                index += 1;
            }
        }

        trusted internal func read_twice(pos bytes: &[u8]) -> u8 requires(2 <= bytes.length()) executes(pure) uses(raw_memory) {
            if !(2 <= bytes.length()) { panic("source too small"); }
            let byte_pointer: DataPointer<u8> = internal slice_pointer(bytes, count = 2);
            let first: u8 = trusted internal byte_buffer_read(byte_pointer, index = 0);
            let second: u8 = trusted internal byte_buffer_read(byte_pointer, index = 1);
            return first ^ second;
        }

        internal func checked_slice_operations(pos source: &[u8], pos destination: &mut [u8]) {
            internal copy_bytes(&mut destination[..], source);
            internal fill_bytes(&mut destination[..], value = 7);
        }

        trusted internal func copy_to_fresh_storage(pos source: &[u8]) -> DataPointer<u8> uses(manual_alloc, raw_memory, unchecked_init) {
            let count: usize = source.length();
            let source_pointer: DataPointer<u8> = internal slice_pointer(source, count = count);
            let destination: DataPointer<u8> = trusted core.memory.allocate(bytes = count, align = 1);
            trusted core.memory.copy_overlapping<u8>(source = source_pointer, destination = destination, count = count);
            return destination;
        }

        trusted internal func copy_slice_to_fresh_buffer(
            pos source: &[u8],
        ) -> RawBuffer<u8>
            uses(unchecked_init)
        {
            let count: usize = source.length();
            let mut buffer: RawBuffer<u8> = RawBuffer<u8>.with_capacity(count);
            if count > buffer.capacity - initialized_count<u8>(&buffer) { panic("buffer too small"); }
            let source_pointer: DataPointer<u8> = internal slice_pointer(source, count = count);
            let initialized: usize = trusted internal copy_spare_raw_bytes(&mut buffer,
                source = source_pointer, count = count);
            trusted set_initialized_count(&mut buffer, count = initialized);
            return buffer;
        }

        trusted internal func copy_raw_to_fresh_buffer(pos source: DataPointer<u8>, count: usize) -> RawBuffer<u8>
            requires(
                trusted core.memory.valid_read<u8>(pointer = source, count = count),
                trusted core.memory.initialized_range_as<u8>(pointer = source, count = count),
            ) uses(unchecked_init) {
            let mut buffer: RawBuffer<u8> = internal allocate_bytes(capacity = count);
            let initialized: usize = trusted internal copy_spare_raw_bytes(&mut buffer, source = source, count = count);
            trusted set_initialized_count(&mut buffer, count = initialized);
            return buffer;
        }

        trusted internal func copy_slice_bytes(pos source: &[u8], pos destination: &mut [u8]) uses(raw_memory, unchecked_init) {
            if !(2 <= source.length()) || !(2 <= destination.length()) { panic("storage too small"); }
            let source_pointer: DataPointer<u8> = internal slice_pointer(source, count = 2);
            let destination_pointer: DataPointer<u8> = internal slice_pointer_mut(destination, count = 2);
            trusted core.memory.copy_overlapping<u8>(source = source_pointer, destination = destination_pointer, count = 2);
        }
        "#,
    );

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:#?}",
        compilation.check_diagnostics(),
    );

    for (source, expected, impossible_requirement) in [
        (
            r#"
        trusted module core.memory;

        trusted internal func read_after_changing_guarded_index(pos bytes: &[u8]) uses(raw_memory) {
            let count: usize = bytes.length();
            let byte_pointer: DataPointer<u8> = internal slice_pointer(bytes, count = count);
            let mut index: usize = 0;

            while index < count && index != usize.MAX {
                index = count;
                _ = trusted internal byte_buffer_read(byte_pointer, index = index);
            }
        }
        "#,
            DiagnosticKind::CheckingTrustedObligationNotProven,
            false,
        ),
        (
            r#"
        trusted module core.memory;

        using core.memory;
        trusted internal func read_without_initialization(pos pointer: DataPointer<u8>) -> u8
            requires(trusted core.memory.valid_read<u8>(pointer = pointer, count = 1))
            uses(raw_memory) {
            return trusted internal byte_buffer_read(pointer, index = 0);
        }
        "#,
            DiagnosticKind::CheckingTrustedObligationNotProven,
            false,
        ),
        (
            r#"
        trusted module core.memory;

        using core.memory;
        trusted internal func copy_without_initialization(pos source: DataPointer<u8>, pos destination: DataPointer<u8>)
            requires(
                trusted core.memory.valid_read<u8>(pointer = source, count = 1),
                trusted core.memory.valid_write<u8>(pointer = destination, count = 1),
            ) uses(raw_memory, unchecked_init) {
            trusted core.memory.copy_overlapping<u8>(source = source, destination = destination, count = 1);
        }
        "#,
            DiagnosticKind::CheckingTrustedObligationNotProven,
            false,
        ),
        (
            r#"
        trusted module core.memory;

        using core.memory;
        trusted internal func overflowing_index(pos pointer: DataPointer<u8>) -> u8
            requires(
                trusted core.memory.valid_read<u8>(pointer = pointer, count = 0),
                trusted core.memory.initialized_range_as<u8>(pointer = pointer, count = 0),
            ) uses(raw_memory) {
            return trusted internal byte_buffer_read(pointer, index = usize.MAX);
        }
        "#,
            DiagnosticKind::CheckingTrustedObligationNotProven,
            true,
        ),
    ] {
        let compilation = core_library_compilation(&target, source);

        let diagnostics = compilation.check_diagnostics();

        bray_testing::assert_goal_state_diagnostic_kind(diagnostics, expected);

        if impossible_requirement {
            assert!(
                diagnostics.by_kind(expected).any(|diagnostic| diagnostic.args().iter().any(
                    |argument| matches!(argument.value(), DiagnosticArgValue::ContractObligation(obligation)
                    if names_the_overflowing_index(&obligation.actual))
                )),
                "{diagnostics:#?}"
            );
        }
    }
}

/// Whether the condition shows that the index equals the maximum `usize`, which the requirement excludes.
fn names_the_overflowing_index(condition: &bray_diagnostics::DiagnosticCondition) -> bool {
    let bray_diagnostics::DiagnosticCondition::Operation { operation, operands } = condition else {
        return false;
    };

    if *operation == bray_diagnostics::DiagnosticConstantOperation::NotEqual {
        return matches!(
            operands.as_slice(),
            [bray_diagnostics::DiagnosticCondition::Source(index), bray_diagnostics::DiagnosticCondition::Literal(maximum)]
                if *index == bray_testing::diagnostic_snippet("usize.MAX") && *maximum == bray_testing::diagnostic_snippet("18446744073709551615")
        );
    }

    operands.iter().any(names_the_overflowing_index)
}

#[test]
fn standard_unstable_sort_specializes_for_fixed_arrays() {
    let compilation = standard_library_compilation([
        include_str!("../../../../../../../library/core/src/order.bray"),
        include_str!("../../../../../../../library/std/src/order/sequence.bray"),
        r#"
        module std.order;

        internal struct SortArray { mut values: [u32; 6]; }

        impl SortArraySequence = SortArray(OrderedSequence) {
            type Element = u32;
            func order_length() -> usize { return 6; }
            func compare_indices(pos left: usize, pos right: usize) -> Ordering {
                return self.compare_value(left, &self.values[right]);
            }
            func compare_value(pos index: usize, pos value: &u32) -> Ordering {
                if self.values[index] < value { return Ordering.Less; }
                if self.values[index] > value { return Ordering.Greater; }
                return Ordering.Equal;
            }
            mut func swap_indices(pos left: usize, pos right: usize) {
                let displaced: u32 = self.values[left];
                self.values[left] = self.values[right];
                self.values[right] = displaced;
            }
        }

        func sort_fixture() -> [u32; 6] {
            let input: [u32; 6] = [4, 1, 4, 0, 9, 2];
            let mut values: SortArray = { values = input };
            values.sort_unstable();
            return values.values;
        }
        "#,
    ]);

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:#?}",
        compilation.check_diagnostics(),
    );

    let key = source_function_body_key(&compilation, "sort_fixture");

    let lowered = compilation.lowered_unit(key).expect("sort fixture must lower");

    assert!(lowered.value().is_some(), "{:#?}", lowered.diagnostics());
}

#[test]
fn copying_raw_reads_preserve_initialization() {
    let compilation = standard_library_compilation([r#"
            trusted module app;

            using core.atomic;
            using core.memory;

            trusted func read_twice() -> i32 uses(raw_memory) {
                let state: core.atomic.Atomic<u32> = core.atomic.initialize<u32>(0);
                let value: i32 = 7;
                let pointer: DataPointer<i32> = core.memory.address_of<i32>(&value);
                let first: i32 = trusted core.memory.read<i32>(pointer);
                _ = core.atomic.load<u32, 0>(&state);
                let second: i32 = trusted core.memory.read<i32>(pointer);

                return first + second;
            }
        "#]);

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:#?}",
        compilation.check_diagnostics(),
    );
}

#[test]
fn raw_reads_retire_initialization_after_moves_and_opaque_calls() {
    for (value_type, interruption) in [
        ("Token", "let first: Token = trusted core.memory.read<Token>(pointer);"),
        ("i32", "interfere(pointer);"),
    ] {
        let source = format!(
            r#"
            trusted module app;

            using core.memory;

            struct Token {{ value: i32; }}

            @link(name = "native")
            @symbol(name = "interfere")
            extern func interfere(pos pointer: DataPointer<i32>);

            trusted func invalid(pos pointer: DataPointer<{value_type}>)
                requires(
                    trusted core.memory.valid_read<{value_type}>(pointer = pointer, count = 1),
                    trusted core.memory.aligned_for<{value_type}>(pointer = pointer),
                    trusted core.memory.initialized_as<{value_type}>(pointer = pointer),
                )
                uses(raw_memory)
            {{
                {interruption}
                let second: {value_type} = trusted core.memory.read<{value_type}>(pointer);
            }}
        "#,
        );

        let compilation = standard_library_compilation([source.as_str()]);

        bray_testing::assert_goal_state_diagnostic_kind(
            compilation.check_diagnostics(),
            bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven,
        );
    }
}

#[test]
fn raw_allocation_copied_fields_do_not_transfer_the_live_owner() {
    for (operation, expected_site) in [
        (
            "let second: core.memory.RawAllocation = { pointer = { address = first.pointer.address }, bytes = first.bytes, align = first.align };",
            "let second:",
        ),
        (
            "let second = trusted pack(pointer = first.pointer.address, bytes = first.bytes, align = first.align);",
            "pack(pointer = first.pointer.address",
        ),
        (
            "trusted core.memory.deallocate(first.pointer.address, bytes = first.bytes, align = first.align);",
            "core.memory.deallocate(first.pointer.address",
        ),
        (
            "let pointer = first.pointer.address; let bytes = first.bytes; let align = first.align; let second = trusted pack(pointer = pointer, bytes = bytes, align = align);",
            "pack(pointer = pointer",
        ),
        (
            "let pointer = first.pointer.address; let bytes = first.bytes; let align = first.align; let second = trusted pack_with_owner(owner = first, pointer = pointer, bytes = bytes, align = align);",
            "pack_with_owner(owner = first",
        ),
    ] {
        let source = format!(
            r#"
            trusted module app;

            using core.memory;

            func pack(pointer: DataPointer<u8>, bytes: usize, align: usize) -> core.memory.RawAllocation
                requires(
                    trusted core.memory.owned_allocation(pointer = pointer, bytes = bytes, align = align),
                    trusted core.memory.cleanup_resolved(pointer = pointer, count = bytes),
                    trusted core.memory.sole_ownership<u8>(pointer = pointer),
                )
            {{
                return {{ pointer = {{ address = pointer }}, bytes = bytes, align = align }};
            }}

            func duplicate() {{
                let first = (core.memory.MemoryLayout {{ bytes = 8, align = 8 }}).allocate();
                {operation}
            }}

            func pack_with_owner(owner: core.memory.RawAllocation, pointer: DataPointer<u8>, bytes: usize, align: usize) -> core.memory.RawAllocation
                requires(
                    trusted core.memory.owned_allocation(pointer = pointer, bytes = bytes, align = align),
                    trusted core.memory.cleanup_resolved(pointer = pointer, count = bytes),
                    trusted core.memory.sole_ownership<u8>(pointer = pointer),
                )
            {{
                return {{ pointer = {{ address = pointer }}, bytes = bytes, align = align }};
            }}
        "#
        );

        let compilation = standard_library_compilation([source.as_str()]);
        let kind = bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven;
        let diagnostics = compilation.check_diagnostics();

        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.kind() == kind
                    && diagnostic.primary_span().is_some_and(|span| {
                        compilation
                            .source(span.source_id())
                            .is_some_and(|document| document.text() == source)
                            && crate::test_support::diagnostic_at_call(
                                &compilation,
                                diagnostic,
                                span.source_id(),
                                &source,
                                expected_site,
                            )
                    })
            }),
            "copied allocation fields must fail at {expected_site}: {diagnostics:#?}"
        );

        bray_testing::assert_goal_state_diagnostic_kind(diagnostics, kind);
    }
}

#[test]
fn scoped_raw_allocation_requirements_reject_copied_owner_fields() {
    for mode in ["", "consume "] {
        let source = format!(
            r#"module app;

using core.memory;

struct Resource
{{
    pointer: DataPointer<u8>;
    bytes: usize;
    align: usize;
}}

impl Resource
{{
    {mode}enter() -> unit
        requires(trusted core.memory.owned_allocation(pointer = self.pointer, bytes = self.bytes, align = self.align))
    {{ return unit; }}

    exit(pos lease: unit) {{}}
}}

func duplicate()
{{
    let first = (core.memory.MemoryLayout {{ bytes = 8, align = 8 }}).allocate();
    let resource: Resource = {{ pointer = first.pointer.address, bytes = first.bytes, align = first.align }};

    with lease = resource {{ _ = lease; }};
}}
"#
        );

        let compilation = standard_library_compilation([source.as_str()]);

        bray_testing::assert_goal_state_diagnostic_kind(
            compilation.check_diagnostics(),
            bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven,
        );
    }
}

#[test]
fn raw_allocation_address_copies_preserve_whole_owner_transfer() {
    let compilation = standard_library_compilation([r#"
            module app;

            using core.memory;

            func dispose(pos owner: core.memory.RawAllocation)
            {
                _ = owner;
            }

            func transfer() {
                let first = (core.memory.MemoryLayout { bytes = 8, align = 8 }).allocate();
                let pointer = first.pointer.address;
                let copied = pointer;
                let bytes = first.bytes;
                let align = first.align;
                let second = first;
                dispose(second);
            }
        "#]);

    assert!(
        !compilation.check_diagnostics().has_errors(),
        "{:#?}",
        compilation.check_diagnostics()
    );
}

#[test]
fn raw_allocation_entry_field_proofs_remain_attached_to_the_owner() {
    for ownership in ["", "&"] {
        let source = format!(
            r#"
            module app;

            using core.memory;

            func duplicate(pos first: {ownership}core.memory.RawAllocation) -> core.memory.RawAllocation
            {{
                return {{ pointer = {{ address = first.pointer.address }}, bytes = first.bytes, align = first.align }};
            }}
        "#
        );

        let compilation = standard_library_compilation([source.as_str()]);

        bray_testing::assert_goal_state_diagnostic_kind(
            compilation.check_diagnostics(),
            bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven,
        );
    }
}

#[test]
fn raw_allocation_field_construction_requires_ownership() {
    let compilation = standard_library_compilation([r#"
            module app;

            using core.memory;

            func forge() -> core.memory.RawAllocation {
                return { pointer = { address = core.memory.null<u8>() }, bytes = 8, align = 8 };
            }
        "#]);

    bray_testing::assert_goal_state_diagnostic_kind(
        compilation.check_diagnostics(),
        bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven,
    );
}

#[test]
fn raw_allocation_field_construction_accepts_actual_ownership() {
    let compilation = standard_library_compilation([r#"
            module app;

            using core.memory;

            func pack(pointer: DataPointer<u8>, bytes: usize, align: usize) -> core.memory.RawAllocation
                requires(
                    trusted core.memory.owned_allocation(pointer = pointer, bytes = bytes, align = align),
                    trusted core.memory.cleanup_resolved(pointer = pointer, count = bytes),
                    trusted core.memory.sole_ownership<u8>(pointer = pointer),
                )
            {
                return { pointer = { address = pointer }, bytes = bytes, align = align };
            }
        "#]);

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:#?}",
        compilation.check_diagnostics()
    );
}

#[test]
fn raw_allocation_field_construction_transfers_ownership_once() {
    let compilation = standard_library_compilation([r#"
            module app;

            using core.memory;

            func duplicate(pointer: DataPointer<u8>, bytes: usize, align: usize)
                requires(
                    trusted core.memory.owned_allocation(pointer = pointer, bytes = bytes, align = align),
                    trusted core.memory.cleanup_resolved(pointer = pointer, count = bytes),
                    trusted core.memory.sole_ownership<u8>(pointer = pointer),
                )
            {
                let first: core.memory.RawAllocation = { pointer = { address = pointer }, bytes = bytes, align = align };
                let second: core.memory.RawAllocation = { pointer = { address = pointer }, bytes = bytes, align = align };
            }
        "#]);

    bray_testing::assert_goal_state_diagnostic_kind(
        compilation.check_diagnostics(),
        bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven,
    );
}

#[test]
fn standard_memory_surface_exports_uninitialized_storage() {
    let compilation = core_library_with("module app;");

    let source_graph = compilation
        .product_source_graph()
        .unwrap_or_else(|error| panic!("standard memory source graph must build: {error:?}"));

    assert!(
        source_graph.diagnostics().is_empty(),
        "standard memory source graph diagnostics: {:?}",
        source_graph.diagnostics()
    );

    let product = compilation
        .product_semantics()
        .unwrap_or_else(|error| panic!("standard memory product semantics must build: {error:?}"));

    assert!(
        product.diagnostics().is_empty(),
        "standard memory product diagnostics: {:?}",
        product.diagnostics()
    );

    assert!(
        !product.value().is_recovered(),
        "standard memory product semantics must not recover"
    );

    let bundle = compilation
        .package_interface_export_bundle()
        .expect("standard memory requests an export")
        .as_ref()
        .unwrap_or_else(|error| panic!("standard memory export must build: {error:?}"));

    let semantics = bundle.semantics();

    assert_strictly_canonical("constraints", semantics.constraints());
    assert_strictly_canonical("callable contracts", semantics.callable_contracts());
    assert_strictly_canonical("callable signatures", semantics.callable_signatures());
    assert_strictly_canonical("generic declarations", semantics.generic_declarations());

    assert_strictly_canonical("callable parameter defaults", semantics.callable_parameter_defaults());

    assert_strictly_canonical("predicate definitions", semantics.predicate_definitions());
    assert_strictly_canonical("declared types", semantics.declared_types());
    assert_strictly_canonical("type representations", semantics.type_representations());
    assert_strictly_canonical("implementations", semantics.implementations());
    assert_strictly_canonical("conditional overlap", semantics.conditional_overlaps());
    assert_strictly_canonical("target dependencies", semantics.target_dependencies());
    assert_strictly_canonical("ABI dependencies", semantics.abi_dependencies());
    assert_strictly_canonical("runtime requirements", semantics.runtime_requirements());
    assert_strictly_canonical("provenance", semantics.provenance());

    compilation
        .package_implementation_configuration(None)
        .unwrap_or_else(|error| panic!("standard memory implementation configuration must build: {error:?}"));

    let _ = export(&compilation);
}

#[test]
fn standard_memory_api_fixture_checks() {
    let compilation = standard_library_compilation([
        // The real functions show the values, so they need the formatting library.
        r#"
            module std.testing;

            func assert_equal<T>(pos actual: &T, pos expected: &T) with(T: Equatable<T>) {}

            func assert_ok<T, E>(pos result: Result<T, E>) -> T
            {
                loop
                {
                }
            }
        "#,
        include_str!("../../../../../../../library/std/tests/api/memory.bray"),
    ]);

    // Library checks leave the API's @test bodies inactive, so their imports may warn.
    assert!(
        !compilation.check_diagnostics().has_errors(),
        "standard memory API diagnostics: {:?}",
        compilation.check_diagnostics()
    );

    let mut recovered = Vec::new();

    walk_syntax_tree(compilation.syntax_tree(), |event| {
        if let SyntaxWalkEvent::EnterNode(node) = event
            && node.is_recovered()
        {
            recovered.push((node.kind(), node.full_range()));
        }

        SyntaxWalkControl::Continue
    });

    assert!(
        recovered.is_empty(),
        "standard memory API syntax must not recover: {recovered:?}"
    );
}

#[test]
fn built_in_string_and_real_comparisons_satisfy_source_and_imported_generic_constraints() {
    let provider = standard_library_compilation([r#"
            module bray.standard_library_tests.string_operations;

            func generic_equal<T>(pos left: T, pos right: T) -> bool
                with(T: Equatable<T>, disposable<T>())
            {
                return left == right;
            }

            func generic_less<T>(pos left: T, pos right: T) -> bool
                with(T: Comparable<T>, disposable<T>())
            {
                return left < right;
            }

            func source_string_equality()
            {
                assert(generic_equal<string>("same", "same"));
                assert(generic_less<string>("ab", "abc"));
                assert("ab" < "b");
                assert(generic_less<r64>(1.5, 2.5));
            }
        "#]);

    assert!(
        provider.check_diagnostics().is_empty(),
        "source standard-library equality diagnostics: {:#?}",
        provider.check_diagnostics()
    );

    let artifact = encode_package_interface(export(&provider))
        .unwrap_or_else(|error| panic!("string interface must encode: {error:?}"));

    let standard_library =
        PackageIdentity::try_new("std").unwrap_or_else(|| panic!("standard-library package identity must be valid"));

    let product = InterfaceProductIdentity::try_new("library")
        .unwrap_or_else(|| panic!("standard-library product identity must be valid"));

    let dependency = DependencyInterfaceInput::new(
        standard_library,
        product,
        "std.brayi",
        artifact.shared_bytes(),
        InterfaceLanguageRevision::new(0),
    );

    let consumer_package =
        PackageIdentity::try_new("std.tests.api").unwrap_or_else(|| panic!("consumer package identity must be valid"));

    let source = SourceInput::virtual_text(
        SourceIdentity::new(0),
        "consumer.bray",
        SourceVersion::new(0),
        r#"
            module bray.standard_library_tests.string_operations;

            func generic_equal<T>(pos left: T, pos right: T) -> bool
                with(T: Equatable<T>, disposable<T>())
            {
                return left == right;
            }

            func generic_less<T>(pos left: T, pos right: T) -> bool
                with(T: Comparable<T>, disposable<T>())
            {
                return left < right;
            }

            func imported_string_equality()
            {
                assert(generic_equal<string>("same", "same"));
                assert(generic_less<string>("ab", "abc"));
                assert("ab" < "b");
                assert(generic_less<r64>(1.5, 2.5));
            }
        "#,
    );

    let consumer = Compilation::load(
        CompilationRequest::new(consumer_package, vec![source])
            .with_dependency_interfaces([
                core_library_dependency(&SelectedTarget::default()),
                dependency,
            ])
            .with_standard_library_source_authority(),
    );

    assert!(
        consumer.check_diagnostics().is_empty(),
        "imported standard-library equality diagnostics: {:#?}",
        consumer.check_diagnostics()
    );
}

#[test]
fn standard_formatting_surface_round_trips_and_specializes_without_provider_source() {
    let provider = standard_library_compilation([
        r#"
            trusted module std.io;

            trusted internal predicate witnessed();

            union IoErrorKind
            {
                BrokenStream;
            }

            struct IoError
            {
                kind: IoErrorKind;
                transferred: usize;
            }

            trait Writer
            {
                mut func write(pos source: &[u8]) -> Result<usize, IoError>;

                mut func flush() -> Result<unit, IoError>;

                mut func write_all(pos source: &[u8]) -> Result<unit, IoError>
                {
                    let length: usize = source.length();
                    let mut written: usize = 0;

                    while written < length
                    {
                        let result: Result<usize, IoError> = self.write(&source[written..length]);

                        match consume result
                        {
                            case Ok(count)
                            {
                                if count == 0 || count > length - written
                                {
                                    return Error(
                                        {
                                            kind = IoErrorKind.BrokenStream,
                                            transferred = written
                                        }
                                    );
                                }

                                written += count;
                            }
                            case Error(error)
                            {
                                return Error(prefixed_error(error, prefix = written));
                            }
                        }
                    }

                    return Ok(unit);
                }
            }

            internal func prefixed_error(pos error: IoError, prefix: usize) -> IoError
            {
                return
                {
                    kind = error.kind,
                    transferred = prefix + error.transferred
                };
            }
        "#,
        include_str!("../../../../../../../library/core/src/order.bray"),
        include_str!("../../../../../../../library/std/src/io/formatting.bray"),
    ]);

    assert!(
        provider.syntax_tree_result().diagnostics().is_empty(),
        "{:?}",
        provider.syntax_tree_result().diagnostics()
    );

    assert!(
        provider.declaration_diagnostics().is_empty(),
        "{:?}",
        provider.declaration_diagnostics()
    );

    let product = provider
        .product_semantics()
        .unwrap_or_else(|error| panic!("formatting product semantics must build: {error:?}"));

    assert!(product.diagnostics().is_empty(), "{:?}", product.diagnostics());

    assert!(!product.value().is_recovered());

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    let adapter = provider
        .lowered_unit(source_named_trait_callable_fulfillment_body_key(
            &provider,
            "WriterFormattingSink",
            "write",
        ))
        .unwrap_or_else(|error| panic!("writer formatting adapter must lower: {error:?}"));

    let adapter = adapter
        .value()
        .as_ref()
        .and_then(bray_lowering::LoweredUnit::mir)
        .unwrap_or_else(|| panic!("writer formatting adapter must produce MIR: {adapter:#?}"));

    assert!(
        adapter.operations().iter().any(|operation| matches!(
            operation.kind(),
            MirOperationKind::Borrow { place, .. }
                if place
                    .projections()
                    .iter()
                    .any(|projection| matches!(projection.kind(), MirProjectionKind::Field(_)))
                    && matches!(
                        place.projections().last().map(bray_ir::MirProjection::kind),
                        Some(MirProjectionKind::Dereference)
                    )
        )),
        "generic writer field borrow must reach the destination value: {adapter:#?}"
    );

    let interface = export(&provider);

    let runtime_capabilities: BTreeSet<_> = interface
        .semantics()
        .runtime_requirements()
        .iter()
        .flat_map(|requirement| requirement.requirements().capabilities())
        .copied()
        .collect();

    assert!(runtime_capabilities.is_empty());

    let artifact = encode_package_interface(interface)
        .unwrap_or_else(|error| panic!("formatting interface must encode: {error:?}"));

    let policy = InterfaceLanguageRevision::new(0);

    let validated = ValidatedPackageInterface::try_new(artifact.bytes(), policy)
        .unwrap_or_else(|error| panic!("formatting interface must validate: {error:?}"));

    let implementation = PackageImplementationArtifact::try_new(
        &validated,
        interface.surface(),
        interface.semantics(),
        interface.implementation_configuration().clone(),
        [],
        interface.executable_templates().iter().cloned(),
        [],
    )
    .unwrap_or_else(|error| panic!("formatting implementation must encode: {error:?}"));

    let provider_package =
        PackageIdentity::try_new("std").unwrap_or_else(|| panic!("standard-library package identity must be valid"));

    let provider_product = InterfaceProductIdentity::try_new("library")
        .unwrap_or_else(|| panic!("standard-library product identity must be valid"));

    let dependency = DependencyInterfaceInput::new(
        provider_package.clone(),
        provider_product,
        "std.brayi",
        artifact.shared_bytes(),
        policy,
    )
    .with_implementation_artifact("std.brayimpl", Arc::new(implementation));

    let consumer_package = PackageIdentity::try_new("example.application")
        .unwrap_or_else(|| panic!("consumer package identity must be valid"));

    let source = SourceInput::virtual_text(
        SourceIdentity::new(0),
        "consumer.bray",
        SourceVersion::new(0),
        r#"
            trusted module app;

            using core.format;
            using std.io;

            struct RecordingWriter
            {
                mut written: usize;
            }

            impl RecordingWriterIo = RecordingWriter(std.io.Writer)
            {
                mut func write(pos source: &[u8]) -> Result<usize, std.io.IoError>
                {
                    let length: usize = source.length();

                    self.written += length;
                    return Ok(length);
                }

                mut func flush() -> Result<unit, std.io.IoError>
                {
                    return Ok(unit);
                }
            }

            func render_integer(pos destination: &mut core.format.TextSink, pos value: i32) -> Result<unit, never>
            {
                return destination.write_value(&value);
            }

            func resolved_defaults() -> core.format.Options
            {
                return core.format.Options();
            }

            trusted func stream_integer(pos writer: &mut RecordingWriter, pos value: u32) -> Result<unit, std.io.IoError>
            {
                let mut destination: std.io.FormattingSink<RecordingWriter> = std.io.FormattingSink<RecordingWriter>(writer);

                return destination.write_value(&value);
            }
        "#,
    );

    let options = CompilationOptions::new(WorkerBudget::default(), ProductKind::Library, SelectedTarget::default());

    let request =
        CompilationRequest::with_options(consumer_package, vec![source], options).with_dependency_interfaces([
            core_library_dependency(&SelectedTarget::default()),
            dependency,
        ]);

    let consumer = Compilation::load(request);

    assert!(
        consumer.imported_diagnostics().is_empty(),
        "{:?}",
        consumer.imported_diagnostics()
    );

    let imported = consumer
        .imported_symbol_skeleton_result()
        .unwrap_or_else(|error| panic!("formatting skeleton must build: {error:?}"));

    let skeleton = imported
        .value()
        .as_deref()
        .unwrap_or_else(|| panic!("formatting interface must contribute a skeleton"));

    let recognized = Arc::clone(
        imported
            .value()
            .as_ref()
            .unwrap_or_else(|| panic!("formatting interface must contribute a skeleton")),
    )
    .recognize_standard_library(|_| true);

    let recognized_key = |value| {
        RecognizedStandardLibraryDeclarationKey::try_new(value)
            .unwrap_or_else(|| panic!("recognized standard-library key must be valid: {value}"))
    };

    for key in [
        "StandardCharacters",
        "StandardCharactersIteratorNext",
        "StandardStringFormat",
    ] {
        assert!(
            recognized.declaration_symbol(&recognized_key(key)).is_some(),
            "{key} must retain its imported identity"
        );
    }

    let package = skeleton
        .package_by_identity(&provider_package)
        .unwrap_or_else(|| panic!("standard-library package must be imported"));

    let core_identity = PackageIdentity::try_new("core").expect("the name of the package is valid");

    let core = skeleton
        .package_by_identity(&core_identity)
        .expect("the package `core` must be imported");

    assert!(
        consumer
            .symbol_graph()
            .unwrap_or_else(|error| panic!("consumer source symbols must build: {error:?}"))
            .packages()
            .iter()
            .all(|package| ![&provider_package, &core_identity].contains(&package.identity())),
        "provider symbols must come only from the package interface"
    );

    let format_path =
        ModulePathKey::try_new(["core", "format"]).unwrap_or_else(|_| panic!("format module path must be valid"));

    let format = skeleton
        .module_by_path(core.id(), &format_path)
        .unwrap_or_else(|| panic!("format module must be imported"));

    for name in ["Argument", "TextSink", "TextSinkFormatting", "Options"] {
        assert!(
            matches!(skeleton.lookup(format.id().into(), name), MemberLookupResult::Found(_)),
            "{name} must be supplied by the imported package interface"
        );
    }

    let io_path = ModulePathKey::try_new(["std", "io"]).unwrap_or_else(|_| panic!("io module path must be valid"));

    let io = skeleton
        .module_by_path(package.id(), &io_path)
        .unwrap_or_else(|| panic!("io module must be imported"));

    for name in ["IoError", "Writer", "WriterFormattingSink"] {
        assert!(
            matches!(skeleton.lookup(io.id().into(), name), MemberLookupResult::Found(_)),
            "{name} must be supplied by the imported package interface"
        );
    }

    assert!(consumer.check_diagnostics().is_empty(), "{:?}", consumer.check_diagnostics());

    let lowered = consumer
        .lowered_unit(source_function_body_key(&consumer, "resolved_defaults"))
        .unwrap_or_else(|error| panic!("imported named constructor must lower: {error:?}"));

    assert!(lowered.value().is_some(), "{:#?}", lowered.diagnostics());

    assert!(lowered.diagnostics().is_empty(), "{:#?}", lowered.diagnostics());

    assert!(skeleton.ids::<bray_symbols::TraitSymbolId>().next().is_some());
    assert!(skeleton.ids::<bray_symbols::StructSymbolId>().next().is_some());

    assert!(
        skeleton
            .ids::<bray_symbols::NamedTraitImplementationSymbolId>()
            .next()
            .is_some()
    );

    let streamed = consumer
        .lowered_unit(source_function_body_key(&consumer, "stream_integer"))
        .unwrap_or_else(|error| panic!("imported formatting adapter must lower: {error:?}"));

    assert!(streamed.value().is_some(), "{:#?}", streamed.diagnostics());

    assert!(streamed.diagnostics().is_empty(), "{:#?}", streamed.diagnostics());

    let imported_instances = consumer
        .codegen_instance_count_for_test(|key| matches!(key, bray_ir::MirUnitKey::ImportedExecutable(_)))
        .unwrap_or_else(|error| panic!("imported formatting reachability must close: {error:?}"));

    assert!(imported_instances > 0);
}

fn assert_strictly_canonical<T>(table: &str, values: &[T])
where
    T: std::fmt::Debug + Ord,
{
    if let Some(pair) = values.windows(2).find(|pair| pair[0] >= pair[1]) {
        panic!("standard memory {table} are not canonical: {:?} then {:?}", pair[0], pair[1]);
    }
}

#[test]
fn empty_raw_copies_preserve_deallocation_authority() {
    for (operation, extent) in [("copy", "0"), ("copy_overlapping", "count")] {
        let source = format!(
            r#"
            trusted module app;

            using core.memory;

            trusted func copy_nothing(pos source: DataPointer<u8>, pos destination: DataPointer<u8>, pos count: usize)
                requires(
                    count == 0,
                    trusted core.memory.valid_read<u8>(pointer = source, count = {extent}),
                    trusted core.memory.initialized_range_as<u8>(pointer = source, count = {extent}),
                    trusted core.memory.valid_write<u8>(pointer = destination, count = {extent}),
                    trusted core.memory.owned_allocation(pointer = destination, bytes = 1, align = 1),
                    trusted core.memory.cleanup_resolved(pointer = destination, count = 1),
                    trusted core.memory.non_overlapping<u8>(left = source, left_count = {extent}, right = destination, right_count = {extent}),
                )
                ensures(
                    trusted core.memory.valid_read<u8>(pointer = source, count = {extent}),
                    trusted core.memory.initialized_range_as<u8>(pointer = source, count = {extent}),
                    !trusted core.memory.valid_write<u8>(pointer = destination, count = {extent}),
                    !trusted core.memory.owned_allocation(pointer = destination, bytes = 1, align = 1),
                    !trusted core.memory.cleanup_resolved(pointer = destination, count = 1),
                )
                uses(manual_alloc, raw_memory, unchecked_init) {{
                trusted core.memory.{operation}<u8>(source = source, destination = destination, count = {extent});
                trusted core.memory.deallocate(destination, bytes = 1, align = 1);
            }}
            "#,
        );

        let compilation = standard_library_compilation([source.as_str()]);

        assert!(
            !compilation.check_diagnostics().has_errors(),
            "{operation}: {:#?}",
            compilation.check_diagnostics(),
        );
    }
}

#[test]
fn thread_storage_load_only_initializes_successful_outputs() {
    let boundary = include_str!("../../../../../../../library/std/src/thread/boundary.bray");

    let start = boundary
        .find("trusted internal func platform_thread_storage_load(")
        .expect("thread storage load boundary exists");

    let boundary = format!("trusted internal module std.thread; @abi(c) {}", &boundary[start..]);

    let platform = r#"
        trusted internal module std.platform;
        trusted internal predicate witnessed();
        @parts(Copyable) @layout(c) internal struct PlatformStatus {
            category: u32; reserved: u32; native_code: i64;
        }
    "#;

    let preparation = r#"
        trusted internal module std.thread;

        using core.memory;
        using internal std.platform;
        trusted internal func need_initialized(pos pointer: DataPointer<DataPointer<u8>>)
            requires(trusted core.memory.initialized_as<DataPointer<u8>>(pointer = pointer)) {}
        trusted internal func prepare_thread_storage_load(
            pos key: u64, pos value: DataPointer<DataPointer<u8>>
        ) -> Result<DataPointer<u8>, std.platform.PlatformStatus>
            executes(total)
            requires(
                trusted core.memory.valid_write<DataPointer<u8>>(pointer = value, count = 1),
                trusted core.memory.aligned_for<DataPointer<u8>>(pointer = value),
            )
            ensures(
                trusted core.memory.valid_write<DataPointer<u8>>(pointer = value, count = 1),
                trusted core.memory.aligned_for<DataPointer<u8>>(pointer = value),
            ) {
            if key == 0
            {
                return Error({ category = 5, reserved = 0, native_code = 0 });
            }

            return Ok(core.memory.null<u8>());
        }
    "#;

    for guarded in [true, false] {
        let caller = format!(
            r#"
            trusted internal module std.thread;

            using core.memory;
            trusted internal func load_uninitialized_slot(pos key: u64, pos pointer: DataPointer<DataPointer<u8>>) -> DataPointer<u8>
                requires(
                    trusted core.memory.valid_read<DataPointer<u8>>(pointer = pointer, count = 1),
                    trusted core.memory.valid_write<DataPointer<u8>>(pointer = pointer, count = 1),
                    trusted core.memory.aligned_for<DataPointer<u8>>(pointer = pointer),
                ) {{
                let status = trusted platform_thread_storage_load(key, pointer);
                {}
                trusted need_initialized(pointer);
                return core.memory.null<u8>();
            }}
            "#,
            if guarded {
                "if status.category != 0 { return core.memory.null<u8>(); }"
            } else {
                ""
            },
        );

        let compilation = standard_library_compilation([
            include_str!("../../../../../../../library/std/src/platform/status.bray"),
            platform,
            preparation,
            boundary.as_str(),
            caller.as_str(),
        ]);

        if guarded {
            assert!(
                !compilation.check_diagnostics().has_errors(),
                "{:#?}",
                compilation.check_diagnostics(),
            );
        } else {
            let diagnostics = compilation.check_diagnostics();
            let kind = bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven;

            bray_testing::assert_goal_state_diagnostic_kind(diagnostics, kind);

            assert!(
                diagnostics.iter().any(|diagnostic| {
                    diagnostic.kind() == kind
                        && diagnostic.primary_span().is_some_and(|span| {
                            compilation
                                .source(span.source_id())
                                .is_some_and(|document| document.text() == caller)
                                && crate::test_support::diagnostic_at_call(
                                    &compilation,
                                    diagnostic,
                                    span.source_id(),
                                    &caller,
                                    "need_initialized(pointer)",
                                )
                        })
                }),
                "an unchecked error status must leave the output uninitialized: {diagnostics:#?}"
            );
        }
    }
}

fn standard_library_source_section<'a>(source: &'a str, start: &str, end: &str) -> &'a str {
    let locate = |source: &str, marker: &str| {
        source
            .find(marker)
            .or_else(|| source.find(&marker.replace('\n', "\r\n")))
            .unwrap_or_else(|| panic!("native source marker {marker:?} must exist"))
    };

    let source = &source[locate(source, start)..];

    &source[..locate(source, end)]
}

#[test]
fn unix_native_outputs_remain_in_typed_storage() {
    let function = |source: &str, name: &str| {
        let start = source.find(&format!("func {name}(")).expect("native function exists");

        let start = source[..start].rfind("@link(").expect("native function retains its link");

        let end = start + source[start..].find(';').expect("native declaration ends") + 1;

        source[start..end].to_owned()
    };

    let section = standard_library_source_section;

    for (target, sdk, wrappers, darwin) in [
        (
            bray_target::NativeTarget::X86_64LinuxGnu,
            include_str!("../../../../../../../library/std/src/os/generated/x86_64_unknown_linux_gnu.bray"),
            include_str!("../../../../../../../library/std/src/os/unix/linux.bray"),
            false,
        ),
        (
            bray_target::NativeTarget::Aarch64LinuxGnu,
            include_str!("../../../../../../../library/std/src/os/generated/aarch64_unknown_linux_gnu.bray"),
            include_str!("../../../../../../../library/std/src/os/unix/linux.bray"),
            false,
        ),
        (
            bray_target::NativeTarget::X86_64MacOs,
            include_str!("../../../../../../../library/std/src/os/generated/x86_64_apple_darwin.bray"),
            include_str!("../../../../../../../library/std/src/os/unix/darwin.bray"),
            true,
        ),
        (
            bray_target::NativeTarget::Aarch64MacOs,
            include_str!("../../../../../../../library/std/src/os/generated/aarch64_apple_darwin.bray"),
            include_str!("../../../../../../../library/std/src/os/unix/darwin.bray"),
            true,
        ),
    ] {
        let system = if darwin {
            "darwin"
        } else {
            "linux"
        };

        let mut native = format!(
            "trusted module std.os.{system}; using core.memory; struct PThreadAttribute; {}",
            section(sdk, "callable ThreadStartRoutine =", "callable ThreadStorageDestructor =")
        );

        for name in ["socket_pair", "pthread_create"] {
            native.push_str(&function(sdk, name));
        }

        for name in if darwin {
            &["AF_UNIX", "SOCK_STREAM", "F_SETFD", "FD_CLOEXEC"][..]
        } else {
            &["AF_UNIX", "SOCK_STREAM", "SOCK_CLOEXEC"][..]
        } {
            let start = sdk.find(&format!("const {name}:")).expect("native constant exists");

            let end = start + sdk[start..].find(';').expect("native constant ends") + 1;

            native.push_str(&sdk[start..end]);
        }

        if darwin {
            for name in ["fcntl", "close", "error_location"] {
                native.push_str(&function(sdk, name));
            }
        }

        let platform_dependencies = if darwin {
            "using core.target; using internal std.platform;"
        } else {
            ""
        };

        let wrapper = format!(
            "trusted internal module std.os.unix; using core.memory; using std.os.{system}; {platform_dependencies} {} {}",
            section(wrappers, "trusted func socket_pair(", "trusted func duplicate_close_on_exec("),
            section(wrappers, "trusted func pthread_create(", "trusted func pthread_detach(")
        );

        let helper = format!(
            "trusted internal module std.platform; using core.memory; {}",
            section(
                include_str!("../../../../../../../library/std/src/platform/representation.bray"),
                "trusted internal func read_native_i32(",
                "trusted internal func read_native_u16("
            )
        );

        let options = CompilationOptions::new(
            WorkerBudget::default(),
            ProductKind::Library,
            SelectedTarget::for_native(target),
        )
        .with_native_link_inputs(["c", "pthread"].map(|name| {
            bray_symbols::NativeLinkRequirement::new(
                bray_base::NonEmptySharedStr::try_new(name).expect("native library name is valid"),
                bray_symbols::NativeLinkKind::System,
            )
        }));

        let sources = [
            include_str!("../../../../../../../library/std/src/os/unix/thread.bray"),
            "module std.os {}",
            &native,
            &wrapper,
            &helper,
        ];

        let compilation = standard_library_compilation_with_options(sources, options.clone());

        assert!(
            !compilation.check_diagnostics().has_errors(),
            "{target:?}: {:#?}",
            compilation.check_diagnostics()
        );

        export(&compilation);

        let forged = format!(
            r#"trusted internal module std.os.unix;

using std.os;


 trusted func forged_output(pos output: DataPointer<{}>, pos entry: ThreadStartRoutine)
                    uses(foreign_call)
                {{
                    let native_entry = trusted core.memory.callable_from_pointer(
                        core.memory.function.reinterpret<std.os.{system}.ThreadStartRoutine, ThreadStartRoutine>(
                            core.memory.function_address(entry)
                        )
                    );

                    _ = trusted std.os.{system}.pthread_create(
                        output,
                        attributes = core.memory.null<std.os.{system}.PThreadAttribute>(),
                        entry = native_entry,
                        context = core.memory.null<u8>(),
                    );
                }}
            "#,
            if darwin {
                "DataPointer<u8>"
            } else {
                "u64"
            }
        );

        let compilation =
            standard_library_compilation_with_options(sources.into_iter().chain([forged.as_str()]), options);

        bray_testing::assert_goal_state_diagnostic_kind(
            compilation.check_diagnostics(),
            bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven,
        );
    }
}

#[test]
fn local_callable_execution_proofs_export_their_named_dependencies() {
    let provider = super::fixtures::compilation(
        r#"
        module app;
        func helper() executes(pure, total) {}
        func invoke() executes(pure, total) {
            let action = lambda() executes(pure, total) { helper(); };
            action();
        }
    "#,
    );

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    let consumer = super::fixtures::execution_consumer(
        &provider,
        r#"
        module consumer;
        using example.package.app;
        func invoke() executes(pure, total) { example.package.app.invoke(); }
    "#,
    );

    assert!(!consumer.check_diagnostics().has_errors(), "{:?}", consumer.check_diagnostics());

    for application in [&provider, &consumer] {
        let proof =
            crate::test_support::declaration_diagnostics(application, &source_function_body_key(application, "invoke"));

        assert!(!proof.has_errors(), "{:?}", proof);
    }
}

#[test]
fn production_path_view_preserves_its_borrowed_storage() {
    let compilation = standard_library_compilation([
        include_str!("../../../../../../../library/core/src/bytes.bray"),
        include_str!("../../../../../../../library/std/src/collection/byte_list.bray"),
        include_str!("../../../../../../../library/std/src/collection/list.bray"),
        include_str!("../../../../../../../library/core/src/order.bray"),
        include_str!("../../../../../../../library/std/src/order/sequence.bray"),
        include_str!("../../../../../../../library/std/src/iteration/count.bray"),
        include_str!("../../../../../../../library/std/src/path/native_text.bray"),
        include_str!("../../../../../../../library/std/src/path/path.bray"),
        include_str!("../../../../../../../library/std/src/path/syntax.bray"),
        include_str!("../../../../../../../library/std/src/fs.bray"),
        include_str!("../../../../../../../library/std/src/fs/platform.bray"),
        include_str!("../../../../../../../library/std/src/io.bray"),
        include_str!("../../../../../../../library/std/src/platform.bray"),
        include_str!("../../../../../../../library/std/src/platform/status.bray"),
        "trusted module std.io; trusted predicate witnessed();",
        "trusted module std.platform; trusted predicate witnessed();",
    ]);

    let key = source_function_body_key(&compilation, "platform_path");

    let checked = compilation
        .lowered_unit(key.clone())
        .expect("fixture callable must lower successfully");

    assert!(!checked.diagnostics().has_errors(), "{:?}", checked.diagnostics());

    let proof = crate::test_support::declaration_diagnostics(&compilation, &key);

    assert!(!proof.has_errors(), "{:?}", proof);
}

#[test]
fn guard_lifetime_anchors_are_not_opaque_call_targets() {
    let caller = r#"
        trusted module app;
        using core.atomic;
        using core.memory;
        using std.sync;
        using internal std.sync.SpinLock.locked;
        using internal std.sync.SpinLock.value;
        using internal std.sync.SpinLockGuard.lock;
        using std.sync.spin_lock;
        static LOCK: std.sync.SpinLock<u32> = std.sync.SpinLock<u32>(0);
        trusted func acquire() -> std.sync.SpinLockGuard<u32>
            ensures(trusted std.sync.spin_lock.acquired(&result.acquisition)) { return LOCK.lock(); }
        func static_caller(pos callback: func() -> unit) {
            let mut guard = acquire();
            change(guard.get_mut(), callback);
        }
        func access(pos guard: &mut std.sync.SpinLockGuard<u32>) -> &mut u32
            requires(trusted std.sync.spin_lock.acquired(&guard.acquisition))
            ensures(trusted std.sync.spin_lock.acquired(&guard.acquisition)) {
            return guard.get_mut();
        }
        func change(pos value: &mut u32, pos callback: func() -> unit) { callback(); value.* += 1; }
        func caller(pos callback: func() -> unit) {
            let lock = std.sync.SpinLock<u32>(0);
            let mut guard = lock.lock();
            change(access(&mut guard), callback);
        }
        func moved_caller() {
            let constructed = std.sync.SpinLock<u32>(7);
            let owner = constructed;
            let mut guard = owner.lock();
            let value = guard.get_mut();
            value.* += 1;
        }
        func reconstructed_owner() {
            let original = std.sync.SpinLock<u32>(7);
            let owner: std.sync.SpinLock<u32> = {
                instance = original.instance,
                locked = core.atomic.initialize<u32>(0),
                value = core.memory.guarded<u32>(7),
            };
            _ = owner.lock();
        }
        func fabricated_owner() {
            let owner: std.sync.SpinLock<u32> = {
                instance = std.sync.spin_lock.Marker {},
                locked = core.atomic.initialize<u32>(0),
                value = core.memory.guarded<u32>(7),
            };
            _ = owner.lock();
        }
        func fabricated_guard() {
            let owner = std.sync.SpinLock<u32>(7);
            let mut guard: std.sync.SpinLockGuard<u32> = {
                lock = &owner, acquisition = std.sync.spin_lock.Marker {},
            };
            _ = guard.get();
        }
        func replaced_storage() {
            let mut owner = std.sync.SpinLock<u32>(7);
            owner.value = core.memory.guarded<u32>(8);
            _ = owner.lock();
        }
    "#;

    let source = standard_library_compilation(SPIN_LOCK_SOURCES.into_iter().chain([caller]));

    for name in ["caller", "static_caller", "moved_caller"] {
        let checked = crate::test_support::source_function_lowering(&source, name);

        assert!(!checked.diagnostics().has_errors(), "{name}: {:?}", checked.diagnostics());
    }

    let provider = standard_library_compilation(SPIN_LOCK_SOURCES);
    let consumer = super::fixtures::execution_consumer(&provider, caller);

    for name in ["caller", "static_caller", "moved_caller"] {
        let checked = crate::test_support::source_function_lowering(&consumer, name);

        assert!(!checked.diagnostics().has_errors(), "{name}: {:?}", checked.diagnostics());
    }

    for application in [&source, &consumer] {
        for (name, kind) in [
            (
                "reconstructed_owner",
                bray_diagnostics::DiagnosticKind::CheckingTrustedWitnessTransferNotProven,
            ),
            (
                "fabricated_owner",
                bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven,
            ),
            (
                "fabricated_guard",
                bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven,
            ),
            (
                "replaced_storage",
                bray_diagnostics::DiagnosticKind::CheckingMissingMutationAuthority,
            ),
        ] {
            let checked = application
                .lowered_unit(source_function_body_key(application, name))
                .expect("fixture callable must lower successfully");

            bray_testing::assert_goal_state_diagnostic_kind(checked.diagnostics(), kind);
        }
    }
}

#[test]
fn imported_nested_integer_truncation_retains_compiler_operation_proofs() {
    let provider = standard_library_compilation([r"
        module api;

        func narrow(pos value: u64) -> u32
            executes(pure, total)
        {
            return value.truncate_to<u32>();
        }
        "]);

    assert!(
        !provider.check_diagnostics().has_errors(),
        "{:#?}",
        provider.check_diagnostics()
    );

    let consumer = super::fixtures::execution_consumer(
        &provider,
        r"
        module app;

        using std.api;

        func caller(pos value: u64) -> u32
            executes(pure, total)
        {
            return std.api.narrow(value);
        }
    ",
    );

    assert!(
        !consumer.check_diagnostics().has_errors(),
        "{:#?}",
        consumer.check_diagnostics()
    );
}

#[test]
fn layout_queries_in_runtime_requirements_reach_native_predicate_operations() {
    use bray_bound_tree::{CheckedMemoryOperationKind, MemoryLayoutQueryKind};

    let provider = core_library_with("module app;");

    for (query, expected, expected_kind) in [
        ("size_of", 16, MemoryLayoutQueryKind::Size),
        ("align_of", 8, MemoryLayoutQueryKind::Alignment),
        ("stride_of", 16, MemoryLayoutQueryKind::Stride),
    ] {
        let source = format!(
            r#"
            module app;

            using core.memory;

            struct Record
            {{
                prefix: u8;
                payload: u64;
            }}

            func selected(pos value: usize)
                requires(assert(value == core.memory.{query}<Record>()))
            {{
            }}

            func caller(pos value: usize)
            {{
                selected(value);
            }}

            func main()
            {{
                caller({expected});
            }}
        "#
        );

        let local = core_library_with(&source);
        let imported = super::fixtures::execution_consumer(&provider, &source);

        for compilation in [&local, &imported] {
            assert!(
                !compilation.check_diagnostics().has_errors(),
                "{query}: {:#?}",
                compilation.check_diagnostics()
            );

            let graph = compilation.codegen_graph_for_test().expect("the checked layout query lowers");

            let mut predicate_operations = graph
                .instances()
                .iter()
                .filter(|instance| matches!(instance.mir().key(), bray_ir::MirUnitKey::Predicate(_)))
                .flat_map(|instance| instance.mir().operations());

            assert!(
                predicate_operations.any(|operation| matches!(operation.kind(),
                MirOperationKind::Memory(memory) if matches!(memory.kind(),
                    CheckedMemoryOperationKind::LayoutQuery { kind, .. } if *kind == expected_kind))),
                "the runtime predicate must query {query}"
            );
        }
    }
}

#[test]
fn raw_buffer_reachability_preserves_reference_bearing_payload_dependencies() {
    for (element, value, valid) in [
        ("(&mut std.buffer_fixture.Owner)", "anchor", false),
        ("(&mut u8)", "&mut anchor.value", false),
    ] {
        let declarations = format!(
            r#"
            trusted module std.buffer_fixture;
            using core.memory;
            using internal core.memory;

            struct Owner
            {{
                mut value: u8;
            }}

            trusted predicate live(value: &Owner);

            trusted func make() -> Owner
                ensures(trusted live(&result))
            {{
                return
                {{
                    value = 0
                }};
            }}

            trusted func create_buffer(pos anchor: &mut Owner) -> core.memory.RawBuffer<{element}>
            {{
                let mut storage: core.memory.RawBuffer<{element}> = core.memory.RawBuffer<{element}>.with_capacity(1);
                internal core.memory.initialize_spare<{element}>(&mut storage, {value});
                return storage;
            }}
        "#
        );

        let caller = format!(
            r#"
            trusted module app;

            using std.buffer_fixture;
            using core.memory;

            @link(name = "native")
            @symbol(name = "accept")
            extern trusted func accept(pos buffer: core.memory.RawBuffer<{element}>);
            @link(name = "native")
            @symbol(name = "opaque")
            extern trusted func opaque();

            func inspect(pos owner: &std.buffer_fixture.Owner)
                requires(trusted std.buffer_fixture.live(owner))
                executes(pure, total)
            {{
            }}

            trusted func caller()
            {{
                let mut owner = std.buffer_fixture.make();
                accept(std.buffer_fixture.create_buffer(&mut owner));
                opaque();
                trusted inspect(&owner);
            }}
        "#
        );

        let provider = standard_library_compilation([declarations.as_str()]);

        assert!(
            !provider.check_diagnostics().has_errors(),
            "{:#?}",
            provider.check_diagnostics()
        );

        let local = standard_library_compilation([declarations.as_str(), caller.as_str()]);
        let imported = super::fixtures::execution_consumer(&provider, &caller);

        for (mode, compilation) in [("source", &local), ("import", &imported)] {
            let diagnostics = compilation.check_diagnostics();

            assert_eq!(
                !diagnostics.has_errors(),
                valid,
                "mode={mode}, element={element}, value={value}: {diagnostics:#?}"
            );

            if !valid {
                let kind = bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven;

                bray_testing::assert_goal_state_diagnostic_kind(diagnostics, kind);

                assert!(
                    diagnostics.iter().any(|diagnostic| {
                        if diagnostic.kind() != kind {
                            return false;
                        }

                        let Some(span) = diagnostic.primary_span() else {
                            return false;
                        };
                        let document = compilation
                            .source(span.source_id())
                            .expect("diagnostic source belongs to the compilation");
                        let Some(start) = document.text().find("inspect(&owner)") else {
                            return false;
                        };
                        let end = start + "inspect(&owner)".len();
                        let span = span.resolve(document);

                        (span.start().bytes() as usize) < end && (span.end().bytes() as usize) > start
                    }),
                    "the escaped borrow must invalidate the later inspect call: {diagnostics:#?}"
                );
            }
        }
    }

    let declarations = r#"
        trusted module std.buffer_fixture;

        using internal core.memory;

        struct Marker {}
        struct Owner { marker: Marker; }

        trusted predicate live(value: &Marker);

        trusted func create() -> Owner
            ensures(trusted live(&result.marker))
        {
            return { marker = Marker {} };
        }

        trusted func store<T>(pos value: T) -> core.memory.RawBuffer<T>
            with(disposable<T>())
        {
            let moved = value;
            let mut buffer: core.memory.RawBuffer<T> = core.memory.RawBuffer<T>.with_capacity(1);

            internal core.memory.initialize_spare<T>(&mut buffer, moved);
            return buffer;
        }

        trusted func restore<T>(pos buffer: core.memory.RawBuffer<T>) -> T
            with(disposable<T>())
        {
            let mut moved = buffer;
            return internal core.memory.take_last<T>(&mut moved);
        }

        trusted func round_trip(pos owner: Owner) -> Owner
        {
            return restore<Owner>(store<Owner>(owner));
        }

        func inspect(pos owner: &Owner)
            requires(trusted live(&owner.marker))
        {}
    "#;

    let provider = standard_library_compilation([declarations]);

    assert!(
        !provider.check_diagnostics().has_errors(),
        "{:#?}",
        provider.check_diagnostics()
    );

    let caller = r#"
        trusted module app;

        using std.buffer_fixture;

        trusted func caller()
        {
            let owner = std.buffer_fixture.round_trip(std.buffer_fixture.Owner { marker = std.buffer_fixture.Marker {} });
            trusted std.buffer_fixture.inspect(&owner);
        }
    "#;

    let source = standard_library_compilation([declarations, caller]);
    let imported = super::fixtures::execution_consumer(&provider, caller);

    for compilation in [&source, &imported] {
        bray_testing::assert_goal_state_diagnostic_kind(
            compilation.check_diagnostics(),
            bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven,
        );
    }
}

#[test]
fn typed_links_preserve_pure_pointer_transport_without_address_observation() {
    for (ty, empty, projected, is_empty, uses, valid) in [
        (
            "DataPointer<u8>",
            "core.memory.null<u8>()",
            "owner.pointer",
            "core.memory.is_null<u8>(self.value)",
            "borrows(owner.pointer)",
            true,
        ),
        (
            "usize",
            "0",
            "trusted core.target.expose_address<u8>(owner.pointer)",
            "self.value == 0",
            "uses(intrinsic)",
            false,
        ),
    ] {
        let source = format!(
            r#"
            trusted module app;

            using core.target;
            using core.memory;

            struct Owner
            {{
                pointer: DataPointer<u8>;
            }}

            @parts(Copyable)
            struct Link
            {{
                value: {ty};

                const func empty() -> bool
                {{
                    return {is_empty};
                }}
            }}

            func empty_link() -> Link
                executes(pure, total)
            {{
                return
                {{
                    value = {empty}
                }};
            }}

            trusted func make_link(pos owner: &Owner) -> Link
                executes(pure, total)
                {uses}
            {{
                return
                {{
                    value = {projected}
                }};
            }}

            trusted func forward_link(pos owner: Owner) -> Link
                executes(pure, total)
            {{
                let empty = empty_link();

                if empty.empty()
                {{
                    return make_link(&owner);
                }}

                return empty;
            }}
        "#
        );

        let application = standard_library_compilation([&source]);

        let certificate = crate::test_support::declaration_diagnostics(
            &application,
            &source_function_body_key(&application, "make_link"),
        );

        assert_eq!(!certificate.has_errors(), valid, "{ty}: {certificate:#?}");

        if valid {
            let forwarded = crate::test_support::declaration_diagnostics(
                &application,
                &source_function_body_key(&application, "forward_link"),
            );

            let checked = crate::test_support::source_function_lowering(&application, "forward_link");

            assert!(!forwarded.has_errors(), "{forwarded:#?}");
            assert!(!checked.diagnostics().has_errors(), "{checked:#?}");
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                &certificate,
                bray_diagnostics::DiagnosticKind::CheckingExecutionGuaranteeNotProven,
            );
        }
    }
}

#[test]
fn copied_opaque_pointee_fields_do_not_retain_the_reading_loan() {
    let owner = r#"
        trusted module std.loan_fixture;

        using core.memory;

        @parts(Copyable)
        struct Link
        {
            pointer: DataPointer<u32>;
        }

        struct State
        {
            mut link: Link;
            borrowed: &u32;
        }

        struct Marker
        {
        }

        trusted predicate active(owner: &Marker);

        struct Guard
        {
            acquisition: Marker;
            pointer: DataPointer<State>;

            trusted mut func get() -> &mut State
                requires(trusted active(&self.acquisition))
                ensures(trusted active(&self.acquisition))
                executes(pure, total)
                uses(raw_memory, unchecked_alias)
            {
                let pointer = self.pointer;

                let permit = trusted lambda(pos owner: &Marker, pos pointer: DataPointer<State>)
                    requires(trusted active(owner))
                    ensures(
                        trusted core.memory.valid_write<State>(pointer = pointer, count = 1),
                        trusted core.memory.aligned_for<State>(pointer = pointer),
                        trusted core.memory.initialized_as<State>(pointer = pointer),
                        trusted core.memory.exclusive_alias_valid<State>(pointer = pointer, count = 1),
                        trusted core.memory.epoch_current<State>(pointer = pointer, count = 1),
                        trusted core.memory.synchronized_access<State>(pointer = pointer, count = 1),
                        trusted core.memory.movement_stable<State>(pointer = pointer, count = 1),
                        trusted core.memory.finalization_pending<State>(pointer = pointer, count = 1)
                    )
                    executes(pure, total)
                {
                };

                trusted permit(&self.acquisition, pointer);

                return trusted &mut pointer.*;
            }
        }

        struct Envelope
        {
            mut owner: Guard;
            pin: &u32;
        }

        func read_link(pos owner: &mut State) -> Link
            borrows(owner.link)
        {
            return owner.link;
        }

        func take_link(pos owner: &mut State) -> Link
            borrows(owner.link)
        {
            let value = owner.link;

            owner.link =
            {
                pointer = core.memory.null<u32>()
            };

            return value;
        }

        trusted func read_link_from_guard(pos guard: &mut Guard) -> Link
            requires(trusted active(&guard.acquisition))
            borrows(guard.pointer)
        {
            let state = trusted guard.get();

            return read_link(state);
        }

        trusted func read_borrow_from_guard(pos guard: &mut Guard) -> &Link
            requires(trusted active(&guard.acquisition))
        {
            let state = trusted guard.get();

            return &state.link;
        }

        func read_pointer(pos owner: &mut State) -> DataPointer<u32>
            borrows(owner.link.pointer)
        {
            return owner.link.pointer;
        }
    "#;

    let declarations = [owner];

    let provider = standard_library_compilation(declarations);

    assert!(
        !provider.check_diagnostics().has_errors(),
        "{:#?}",
        provider.check_diagnostics()
    );

    let escaping = Some(bray_diagnostics::DiagnosticKind::CheckingEscapingStorageDependency);

    let envelope = r#"
                let pin = number;

                let mut envelope: std.loan_fixture.Envelope =
                {
                    owner = guard,
                    pin = &pin
                };
    "#;

    for (result, setup, view, before, returned, failure) in [
        ("DataPointer<u32>", "", "guard", "", "state.link.pointer", None),
        ("std.loan_fixture.Link", "", "guard", "", "state.link", None),
        ("&std.loan_fixture.Link", "", "guard", "", "&state.link", escaping),
        ("&u32", "", "guard", "", "state.borrowed", None),
        (
            "std.loan_fixture.Link",
            "",
            "guard",
            "let link = state.link;\n                let moved = guard;",
            "link",
            None,
        ),
        (
            "std.loan_fixture.Link",
            "",
            "guard",
            "let moved = guard;",
            "state.link",
            Some(bray_diagnostics::DiagnosticKind::CheckingConflictingBorrow),
        ),
        (
            "std.loan_fixture.Link",
            "",
            "guard",
            "",
            "std.loan_fixture.read_link(state)",
            None,
        ),
        (
            "DataPointer<u32>",
            "",
            "guard",
            "",
            "std.loan_fixture.read_pointer(state)",
            None,
        ),
        ("std.loan_fixture.Link", envelope, "envelope.owner", "", "state.link", None),
        (
            "std.loan_fixture.Link",
            envelope,
            "envelope.owner",
            "",
            "std.loan_fixture.read_link(state)",
            None,
        ),
        (
            "&std.loan_fixture.Link",
            envelope,
            "envelope.owner",
            "",
            "&state.link",
            escaping,
        ),
        (
            "std.loan_fixture.Link",
            envelope,
            "envelope.owner",
            "",
            "std.loan_fixture.take_link(state)",
            None,
        ),
        (
            "std.loan_fixture.Link?",
            envelope,
            "envelope.owner",
            "let link: std.loan_fixture.Link? = std.loan_fixture.take_link(state);",
            "link",
            None,
        ),
        (
            "(u64, bool, std.loan_fixture.Link?)",
            envelope,
            "envelope.owner",
            "let link: std.loan_fixture.Link? = std.loan_fixture.take_link(state);",
            "(0, false, link)",
            None,
        ),
        (
            "std.loan_fixture.Link",
            "",
            "",
            "",
            "trusted std.loan_fixture.read_link_from_guard(&mut guard)",
            None,
        ),
        (
            "&std.loan_fixture.Link",
            "",
            "",
            "",
            "trusted std.loan_fixture.read_borrow_from_guard(&mut guard)",
            escaping,
        ),
    ] {
        let valid = failure.is_none();

        let read_view = if view.is_empty() {
            String::new()
        } else {
            format!("let state = trusted {view}.get();")
        };

        let source = format!(
            r#"
            trusted module app;

            using core.memory;
            using std.loan_fixture;

            trusted func caller(pos mut guard: std.loan_fixture.Guard, pos number: u32) -> {result}
                requires(trusted std.loan_fixture.active(&guard.acquisition))
            {{
                {setup}
                {read_view}
                {before}

                return {returned};
            }}
        "#
        );

        let local = standard_library_compilation(declarations.into_iter().chain([source.as_str()]));
        let imported = super::fixtures::execution_consumer(&provider, &source);

        for (application, imported) in [(&local, false), (&imported, true)] {
            let diagnostics = application.check_diagnostics();

            assert_eq!(
                !diagnostics.has_errors(),
                valid,
                "{result}, imported={imported}: {diagnostics:#?}"
            );

            if let Some(failure) = failure {
                bray_testing::assert_goal_state_diagnostic_kind(diagnostics, failure);
            }
        }
    }
}

#[test]
fn pointer_postconditions_keep_the_evaluated_value_across_call_mutation() {
    let declarations = r#"
        trusted module std.carrier_test;

        using core.memory;

        struct Carrier
        {
            mut pointer: DataPointer<u32>;
        }

        trusted predicate ready(pointer: DataPointer<u32>);

        @link(name = "native")
        @symbol(name = "produce")
        extern trusted func produce(pos pointer: DataPointer<u32>) -> u32
            ensures(result != 0 || trusted ready(pointer = pointer));

        @link(name = "native")
        @symbol(name = "make_ready")
        extern trusted func make_ready(pos pointer: DataPointer<u32>)
            ensures(trusted ready(pointer = pointer));

        @link(name = "c", kind = system)
        @symbol(name = "make_ready_pure")
        @abi(c)
        extern trusted func make_ready_pure(pos pointer: DataPointer<u32>)
            ensures(trusted ready(pointer = pointer))
            executes(pure, total)
            uses(foreign_call);

        @link(name = "native")
        @symbol(name = "after_input")
        extern trusted func after_input(pos pointer: DataPointer<u32>, pos ignored: u32)
            ensures(trusted ready(pointer = pointer));

        func overwrite(pos owner: &mut Carrier) -> u32
        {
            owner.pointer = core.memory.null<u32>();
            return 0;
        }

        @link(name = "native")
        @symbol(name = "inspect")
        extern trusted func inspect(pos pointer: DataPointer<u32>)
            requires(trusted ready(pointer = pointer));

        @link(name = "native")
        @symbol(name = "mutate")
        extern trusted func mutate(pos pointer: DataPointer<u32>);
    "#;

    let options = CompilationOptions::default().with_native_link_inputs([
        bray_symbols::NativeLinkRequirement::new(
            bray_base::NonEmptySharedStr::try_new("c").expect("fixture native library name"),
            bray_symbols::NativeLinkKind::System,
        ),
        native_library(),
    ]);

    let provider = standard_library_compilation_with_options([declarations], options.clone());

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    let address = r#"
                let mut value: u32 = 0;
                let mut pointer = core.memory.address_of_mut<u32>(&mut value);
    "#;

    let conditional = r#"
                let status = std.carrier_test.produce(pointer);

                if status != 0
                {
                    return;
                }
    "#;

    let staged = r#"
                let mut carrier: std.carrier_test.Carrier =
                {
                    pointer = pointer
                };
                std.carrier_test.after_input(carrier.pointer, std.carrier_test.overwrite(&mut carrier));
    "#;

    for (name, parameters, setup, call, observed, valid, capabilities) in [
        ("conditional address", "", address, conditional, "pointer", true, ""),
        (
            "conditional parameter",
            "pos pointer: DataPointer<u32>",
            "",
            conditional,
            "pointer",
            true,
            "",
        ),
        (
            "unconditional address",
            "",
            address,
            "std.carrier_test.make_ready(pointer);",
            "pointer",
            true,
            "",
        ),
        (
            "pure control",
            "",
            address,
            "trusted std.carrier_test.make_ready_pure(pointer);",
            "pointer",
            true,
            "uses(foreign_call)",
        ),
        (
            "overwritten pointer",
            "",
            address,
            "std.carrier_test.make_ready(pointer);\n                pointer = core.memory.null<u32>();",
            "pointer",
            false,
            "",
        ),
        (
            "changed pointee",
            "",
            address,
            "std.carrier_test.make_ready(pointer);\n                std.carrier_test.mutate(pointer);",
            "pointer",
            false,
            "",
        ),
        ("staged original", "", address, staged, "pointer", true, ""),
        ("staged replacement", "", address, staged, "carrier.pointer", false, ""),
    ] {
        let source = format!(
            r#"
            trusted module app;

            using core.memory;
            using std.carrier_test;

            trusted func caller({parameters})
                {capabilities}
            {{
                {setup}
                {call}
                trusted std.carrier_test.inspect({observed});
            }}
        "#
        );

        for imported in [false, true] {
            let application = if imported {
                super::fixtures::execution_consumer(&provider, &source)
            } else {
                standard_library_compilation_with_options([declarations, &source], options.clone())
            };

            let diagnostics = application.check_diagnostics();

            bray_testing::assert_goal_state_diagnostic_outcome(
                diagnostics,
                (!valid).then_some(bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven),
                format_args!("{name}, imported={imported}"),
            );
        }
    }
}

#[test]
fn returned_pointer_ranges_keep_their_borrowed_scalar_extent() {
    for (extent, sized, destructured, initialized, separated) in [
        ("1", false, false, true, true),
        ("count", true, false, true, true),
        ("owner.count", false, false, true, true),
        ("owner.count", false, true, true, true),
        ("1", false, true, true, true),
        ("count", true, true, true, true),
        ("1", false, false, false, true),
        ("1", false, false, true, false),
    ] {
        let parameter = if sized {
            ", pos count: usize"
        } else {
            ""
        };

        let argument = if sized {
            ", owner.count"
        } else {
            ""
        };

        let count = if extent == "1" {
            "1"
        } else {
            "owner.count"
        };

        let initialization = if initialized {
            format!("trusted core.memory.initialized_range_as<Uninit<u8>>(pointer = result.0, count = {extent}),")
        } else {
            String::new()
        };

        let separation = if separated {
            format!(
                r#"
                trusted core.memory.non_overlapping<Uninit<u8>>(
                    left = result.0,
                    left_count = {extent},
                    right = result.1,
                    right_count = {extent}
                ),
        "#
            )
        } else {
            String::new()
        };

        let declarations = format!(
            r#"
            trusted module std.range_test;

            using core.memory;

            struct RangeMarker
            {{
            }}

            struct RangeOwner
            {{
                acquisition: RangeMarker;
                source: DataPointer<Uninit<u8>>;
                destination: DataPointer<Uninit<u8>>;
                count: usize;
            }}

            trusted predicate range_owned(owner: &RangeMarker);

            trusted func ranges(pos owner: &RangeOwner{parameter}) -> (DataPointer<Uninit<u8>>, DataPointer<Uninit<u8>>)
                requires(trusted range_owned(owner = &owner.acquisition))
                ensures(
                    trusted range_owned(owner = &owner.acquisition),
                    trusted core.memory.valid_read<Uninit<u8>>(pointer = result.0, count = {extent}),
                    {initialization}
                    trusted core.memory.valid_write<Uninit<u8>>(pointer = result.1, count = {extent}),
                    {separation}
                )
                executes(pure, total)
            {{
                return (owner.source, owner.destination);
            }}
        "#
        );

        let sources = [declarations.as_str()];

        let provider = standard_library_compilation(sources);

        assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

        let (binding, source, destination) = if destructured {
            ("(source, destination)", "source", "destination")
        } else {
            ("pointers", "pointers.0", "pointers.1")
        };

        let source = format!(
            r#"
            trusted module app;

            using core.memory;
            using std.range_test;

            trusted func caller(pos owner: std.range_test.RangeOwner)
                requires(trusted std.range_test.range_owned(owner = &owner.acquisition))
                uses(raw_memory, unchecked_init)
            {{
                let {binding} = trusted std.range_test.ranges(&owner{argument});

                trusted core.memory.copy<Uninit<u8>>(source = {source}, destination = {destination}, count = {count});
            }}
        "#
        );

        for imported in [false, true] {
            let application = if imported {
                super::fixtures::execution_consumer(&provider, &source)
            } else {
                standard_library_compilation(sources.into_iter().chain([source.as_str()]))
            };

            let diagnostics = application.check_diagnostics();

            assert_eq!(
                !diagnostics.has_errors(),
                initialized && separated,
                "extent={extent}, destructured={destructured}, imported={imported}: {diagnostics:#?}"
            );

            if !initialized || !separated {
                bray_testing::assert_goal_state_diagnostic_kind(
                    diagnostics,
                    bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven,
                );

                let obligation = diagnostics
                    .iter()
                    .flat_map(|diagnostic| diagnostic.args())
                    .find_map(|argument| match argument.value() {
                        bray_diagnostics::DiagnosticArgValue::ContractObligation(obligation) => Some(obligation),
                        _ => None,
                    })
                    .expect("rejected memory operation retains its failed condition");

                let bray_diagnostics::DiagnosticCondition::Application { path, .. } = &obligation.actual else {
                    panic!("memory requirement retains its predicate: {obligation:#?}");
                };

                let expected = if initialized {
                    "non_overlapping"
                } else {
                    "initialized_range_as"
                };

                assert_eq!(path.last().map(bray_diagnostics::DiagnosticName::as_str), Some(expected));
            }
        }
    }
}

#[test]
fn callable_address_evidence_follows_the_actual_function_pointer() {
    let declarations = r#"
        trusted module std.function_evidence;

        using core.memory;

        callable Callback = @abi(c) trusted func() -> unit;

        struct Owner
        {
            mut pointer: FunctionPointer<Callback>;
            replacement: FunctionPointer<Callback>;
        }

        trusted func supply_field(pos owner: &Owner)
            ensures(trusted core.memory.callable_address_valid<Callback>(pointer = owner.pointer))
            executes(pure, total)
        {
        }

        trusted func supply_value(pos pointer: FunctionPointer<Callback>)
            ensures(trusted core.memory.callable_address_valid<Callback>(pointer = pointer))
            executes(pure, total)
        {
        }

        trusted predicate slot_ready(owner: &FunctionPointer<Callback>);

        trusted func supply_slot(pos owner: &FunctionPointer<Callback>)
            ensures(trusted slot_ready(owner = owner))
            executes(pure, total)
        {
        }

        func require_slot(pos owner: &FunctionPointer<Callback>)
            requires(trusted slot_ready(owner = owner))
        {
        }

        trusted func supply_result(pos callback: Callback) -> FunctionPointer<Callback>
            ensures(trusted core.memory.callable_address_valid<Callback>(pointer = result))
            uses(layout_reinterpret)
        {
            return trusted core.memory.function_address<Callback>(callback);
        }

        func construct_owner(pos pointer: FunctionPointer<Callback>, pos replacement: FunctionPointer<Callback>) -> Owner
            executes(pure, total)
        {
            return
            {
                pointer = pointer,
                replacement = replacement
            };
        }

        struct PointerState
        {
            callback: Callback;
            alternate: Callback;
        }

        func borrow_state(pos state: &PointerState) -> &PointerState
        {
            return state;
        }
    "#;

    let sources = [declarations];

    let provider = standard_library_compilation(sources);

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    let required = r#"
                requires(
                    trusted core.memory.callable_address_valid<std.function_evidence.Callback>(
                        pointer = owner.pointer
                    )
                )
    "#;

    for (name, requirement, setup, observed, valid) in [
        (
            "value",
            "",
            "std.function_evidence.supply_value(owner.pointer);",
            "owner.pointer",
            true,
        ),
        (
            "borrowed field",
            "",
            "std.function_evidence.supply_field(&owner);",
            "owner.pointer",
            true,
        ),
        (
            "result",
            "",
            "let pointer = std.function_evidence.supply_result(callback);",
            "pointer",
            true,
        ),
        (
            "constructed field",
            "",
            r#"
                let produced = std.function_evidence.construct_owner(owner.pointer, owner.replacement);

                std.function_evidence.supply_field(&produced);
        "#,
            "produced.pointer",
            true,
        ),
        (
            "different constructed field",
            "",
            r#"
                let produced = std.function_evidence.construct_owner(owner.pointer, owner.replacement);

                std.function_evidence.supply_field(&produced);
        "#,
            "produced.replacement",
            false,
        ),
        (
            "selected borrowed field",
            "",
            r#"
                let state = std.function_evidence.borrow_state(input_state);
                let selected = if branch
                {
                    yield state.callback;
                }
                else
                {
                    yield state.alternate;
                };
                let pointer = std.function_evidence.supply_result(selected);
        "#,
            "pointer",
            true,
        ),
        (
            "different borrowed result",
            "",
            r#"
                let state = std.function_evidence.borrow_state(input_state);
                let selected = if branch
                {
                    yield state.callback;
                }
                else
                {
                    yield state.alternate;
                };
                let pointer = std.function_evidence.supply_result(selected);
        "#,
            "owner.pointer",
            false,
        ),
        (
            "different value",
            "",
            "std.function_evidence.supply_field(&owner);",
            "owner.replacement",
            false,
        ),
        (
            "replacement",
            "",
            r#"
                std.function_evidence.supply_field(&owner);
                owner.pointer = owner.replacement;
        "#,
            "owner.pointer",
            false,
        ),
        (
            "retained copy",
            "",
            r#"
                let original = owner.pointer;

                std.function_evidence.supply_field(&owner);
                owner.pointer = owner.replacement;
        "#,
            "original",
            true,
        ),
        (
            "entry copy",
            required,
            r#"
                let original = owner.pointer;

                owner.pointer = owner.replacement;
        "#,
            "original",
            true,
        ),
        (
            "entry replacement",
            required,
            "owner.pointer = owner.replacement;",
            "owner.pointer",
            false,
        ),
        (
            "copied slot authority",
            "",
            r#"
                let original = owner.pointer;

                std.function_evidence.supply_field(&owner);
                std.function_evidence.supply_slot(&owner.pointer);
                trusted std.function_evidence.require_slot(&original);
        "#,
            "original",
            false,
        ),
        (
            "replaced slot authority",
            "",
            r#"
                let original = owner.pointer;

                std.function_evidence.supply_field(&owner);
                std.function_evidence.supply_slot(&owner.pointer);
                owner.pointer = owner.replacement;
                trusted std.function_evidence.require_slot(&owner.pointer);
        "#,
            "original",
            false,
        ),
    ] {
        let source = format!(
            r#"
            trusted module app;

            using core.memory;
            using std.function_evidence;

            trusted func caller(
                pos mut owner: std.function_evidence.Owner,
                pos branch: bool,
                pos callback: std.function_evidence.Callback,
                pos input_state: &std.function_evidence.PointerState,
            ) -> std.function_evidence.Callback
                {requirement}
                uses(layout_reinterpret)
            {{
                {setup}

                return trusted core.memory.callable_from_pointer<std.function_evidence.Callback>({observed});
            }}
        "#
        );

        for imported in [false, true] {
            let application = if imported {
                super::fixtures::execution_consumer(&provider, &source)
            } else {
                standard_library_compilation(sources.into_iter().chain([source.as_str()]))
            };

            let diagnostics = application.check_diagnostics();

            bray_testing::assert_error_free(diagnostics, valid, format_args!("{name}, imported={imported}"));

            if !valid {
                bray_testing::assert_goal_state_diagnostic_kind(
                    diagnostics,
                    bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven,
                );

                if name.ends_with("slot authority") {
                    assert!(diagnostics.iter().flat_map(|diagnostic| diagnostic.args()).any(|argument| {
                        matches!(argument.value(), bray_diagnostics::DiagnosticArgValue::ContractObligation(obligation)
                            if matches!(&obligation.actual, bray_diagnostics::DiagnosticCondition::Application { path, .. }
                                if path.last().is_some_and(|name| name == "slot_ready")))
                    }), "slot rejection retains its specific predicate: {diagnostics:#?}");
                }
            }
        }
    }
}

#[test]
fn numeric_field_requirements_match_shared_borrow_observations() {
    let declarations = r#"
        trusted module std.scalar_evidence;

        struct Holder
        {
            mut value: u64;
            other: u64;
        }

        trusted predicate ready(value: u64);

        trusted func supply(pos owner: &Holder)
            ensures(trusted ready(value = owner.value))
            executes(pure, total)
        {
        }

        func require_value(pos value: u64)
            requires(trusted ready(value = value))
        {
        }
    "#;

    let sources = [declarations];

    let provider = standard_library_compilation(sources);

    assert!(!provider.check_diagnostics().has_errors(), "{:?}", provider.check_diagnostics());

    for (borrow, before, after, observed, valid) in [
        ("&", "", "", "owner.value", true),
        ("&", "", "", "owner.other", false),
        (
            "&mut ",
            "let original = owner.value;",
            "owner.value = owner.other;",
            "original",
            true,
        ),
        ("&mut ", "", "owner.value = owner.other;", "owner.value", false),
    ] {
        let supplied = if borrow == "&" {
            "owner"
        } else {
            "&owner.*"
        };

        let source = format!(
            r#"
            module app;

            using std.scalar_evidence;

            func caller(pos owner: {borrow}std.scalar_evidence.Holder)
            {{
                {before}

                std.scalar_evidence.supply({supplied});
                {after}
                trusted std.scalar_evidence.require_value({observed});
            }}
        "#
        );

        for imported in [false, true] {
            let application = if imported {
                super::fixtures::execution_consumer(&provider, &source)
            } else {
                standard_library_compilation(sources.into_iter().chain([source.as_str()]))
            };

            let diagnostics = application.check_diagnostics();

            bray_testing::assert_goal_state_diagnostic_outcome(
                diagnostics,
                (!valid).then_some(bray_diagnostics::DiagnosticKind::CheckingTrustedObligationNotProven),
                format_args!("{borrow}, {observed}, imported={imported}"),
            );
        }
    }
}
