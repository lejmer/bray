use std::collections::BTreeMap;

use bray_codegen::{CodegenFieldLayout, CodegenTypeKind, TargetAddressSpaceKind};
use bray_compiler_known::RepresentationRole;
use bray_symbols::testing::intern_type;
use bray_symbols::{BorrowKind, NamedTypeSymbolId, SymbolOrigin, TraitApplicationData, TypeData};
use bray_target::TargetValueLayout;

use super::targets::{baseline_codegen_target, codegen_target};
use super::type_fixtures::{realized_types, source_union_type};

use super::super::super::types::CodegenTypeRealization;
use crate::CancellationToken;
use crate::compilation::product::realization::support::layout::pointer_layout;
use crate::compilation::substitution::{empty_substitution, named_type};
use crate::test_support::compilation;

#[test]
fn nullable_and_union_codegen_use_checked_payload_layouts() {
    let compilation = compilation(concat!(
        "module app;\n",
        "@layout(stable, tag = u8)\n",
        "union Choice\n",
        "{\n",
        "    @tag(3)\n",
        "    Value(value: i32);\n",
        "    @tag(7)\n",
        "    Empty;\n",
        "}\n",
        "func main() {}\n",
    ));

    let target = codegen_target(&compilation);
    let union = source_union_type(&compilation);

    let values = compilation.semantic_value_store().expect("semantic values must resolve");

    let nullable = values
        .intern_type(TypeData::Nullable(union))
        .expect("nullable union type must intern");

    let mut mappings = BTreeMap::new();

    compilation
        .codegen_type(
            nullable,
            &mut CodegenTypeRealization::new(&target, &CancellationToken::new(), &mut mappings),
        )
        .expect("nullable union must realize");

    let nullable = mappings.get(&nullable).expect("nullable mapping must be present");

    // The largest tag is 7, so 8 names no variant.
    assert!(matches!(
        nullable.kind(),
        CodegenTypeKind::Nullable { element, absent }
            if *element == union && absent.offset_bytes() == 0 && absent.value() == 8
    ));

    let union = mappings.get(&union).expect("union mapping must be present");

    assert!(matches!(
        union.kind(),
        CodegenTypeKind::Union { variants, .. }
            if variants
                .iter()
                .map(|variant| variant.tag().and_then(|tag| tag.to_u64()))
                .collect::<Vec<_>>()
                == [Some(3), Some(7)]
    ));
}

#[test]
fn a_nullable_has_the_size_of_its_element_while_that_has_an_unused_bit_pattern() {
    let compilation = compilation("module app; func main() {}");
    let target = codegen_target(&compilation);

    let values = compilation.semantic_value_store().expect("semantic values must resolve");

    let known = |role| {
        compilation
            .compiler_known_type(role)
            .unwrap_or_else(|error| panic!("{role:?} must resolve: {error:?}"))
    };

    let nullable = |element| intern_type(values, TypeData::Nullable(element));
    let borrow = |target| intern_type(values, TypeData::Borrow { kind: BorrowKind::Shared, target });
    let pair = |left, right| intern_type(values, TypeData::tuple([left, right]));

    let byte = known(RepresentationRole::ScalarU8);
    let boolean = known(RepresentationRole::ScalarBool);
    let string = known(RepresentationRole::String);
    let word = known(RepresentationRole::ScalarU32);
    let slice = borrow(intern_type(values, TypeData::Slice(byte)));

    for (element, size) in [
        (boolean, 1),
        (nullable(boolean), 1),
        (known(RepresentationRole::ScalarChar), 4),
        (borrow(word), 8),
        // Null is the only address that no borrow has.
        (nullable(borrow(word)), 16),
        (slice, 16),
        (nullable(slice), 16),
        (string, 24),
        (pair(word, boolean), 8),
        (pair(word, borrow(word)), 16),
        // Every bit pattern of an integer is a value, but the byte that says whether it is there has unused ones.
        (word, 8),
        (nullable(word), 8),
    ] {
        let ty = nullable(element);
        let mappings = realized_types(&compilation, &target, [ty]);

        assert_eq!(
            mappings[&ty].layout().map(TargetValueLayout::size),
            Some(size),
            "nullable of {:?}",
            values.type_data(element)
        );
    }
}

#[test]
fn compiler_known_pointers_retain_their_semantic_pointee_and_address_space() {
    let compilation = compilation("module app; func main() {}");
    let target = codegen_target(&compilation);

    let values = compilation.semantic_value_store().expect("semantic values must resolve");

    let element = compilation
        .compiler_known_type(RepresentationRole::ScalarU8)
        .expect("byte representation must resolve");

    let pointer = |role| {
        compilation
            .available_compiler_known_symbols()
            .unary_representation_type(values, role, element)
            .unwrap_or_else(|error| panic!("{role:?} pointer type must intern: {error:?}"))
            .unwrap_or_else(|| panic!("{role:?} pointer type must resolve"))
    };

    let raw = pointer(RepresentationRole::RawPointer);
    let device = pointer(RepresentationRole::DevicePointer);
    let function = pointer(RepresentationRole::FunctionPointer);
    let mappings = realized_types(&compilation, &target, [raw, device, function]);

    assert!(matches!(
        mappings[&raw].kind(),
        CodegenTypeKind::Pointer {
            target,
            address_space: TargetAddressSpaceKind::Default,
        } if *target == element
    ));

    assert!(matches!(
        mappings[&function].kind(),
        CodegenTypeKind::Pointer {
            target,
            address_space: TargetAddressSpaceKind::Function,
        } if *target == element
    ));

    assert!(matches!(
        mappings[&device].kind(),
        CodegenTypeKind::Pointer {
            target,
            address_space: TargetAddressSpaceKind::Device,
        } if *target == element
    ));
}

#[test]
fn panic_report_semantic_layout_matches_the_native_report() {
    let compilation = compilation("module app; func main() {}");
    let target = codegen_target(&compilation);

    let report = compilation
        .codegen_representation_type(RepresentationRole::PanicReport)
        .expect("panic report representation must realize");

    let mappings = realized_types(&compilation, &target, [report]);

    let layout = mappings[&report].layout().expect("panic report must be sized");

    // The backend and the runtime give the native report the same size.
    assert_eq!(layout.size(), 168);
    assert_eq!(layout.alignment().get(), 8);
}

#[test]
fn sized_boxes_preserve_the_storage_policy_representation() {
    let compilation = compilation("module app;");
    let target = baseline_codegen_target();

    let values = compilation
        .semantic_value_store()
        .expect("fixture compilation must provide its semantic value store");

    let scalar = compilation
        .compiler_known_type(RepresentationRole::ScalarI64)
        .expect("fixture compiler-known type must resolve");

    let policy = intern_type(values, TypeData::tuple([scalar, scalar, scalar]));

    let owned = intern_type(values, TypeData::OwnedIndirection { storage: policy, target: scalar });

    let mappings = realized_types(&compilation, &target, [owned]);

    assert_eq!(mappings[&owned], mappings[&policy].representation_for(owned));

    assert_eq!(mappings[&owned].layout().map(TargetValueLayout::size), Some(24));
}

#[test]
fn unsized_subjects_receive_layout_only_at_indirection_boundaries() {
    let compilation = compilation("module app;\ntrait Marker {}\n");
    let target = baseline_codegen_target();

    let values = compilation
        .semantic_value_store()
        .unwrap_or_else(|error| panic!("semantic values must be available: {error:?}"));

    let scalar = compilation
        .compiler_known_type(RepresentationRole::ScalarI32)
        .unwrap_or_else(|error| panic!("i32 must be available: {error:?}"));

    let slice = intern_type(values, TypeData::Slice(scalar));

    let borrowed_slice = intern_type(values, TypeData::Borrow { kind: BorrowKind::Shared, target: slice });

    let owned_slice = intern_type(values, TypeData::OwnedIndirection { storage: scalar, target: slice });

    let symbols = compilation
        .symbol_graph()
        .unwrap_or_else(|error| panic!("symbol graph must be available: {error:?}"));

    let marker = symbols
        .traits()
        .iter()
        .find(|symbol| symbol.origin() == SymbolOrigin::Source)
        .unwrap_or_else(|| panic!("fixture must declare Marker"));

    let substitution = empty_substitution(values, marker.id().into())
        .unwrap_or_else(|error| panic!("trait substitution must be available: {error:?}"));

    let application = values
        .intern_trait_application(TraitApplicationData::new(marker.id(), substitution))
        .unwrap_or_else(|error| panic!("trait application must be valid: {error:?}"));

    let view = intern_type(values, TypeData::TraitView(application));

    let borrowed_view = intern_type(values, TypeData::Borrow { kind: BorrowKind::Shared, target: view });

    let owned_view = intern_type(values, TypeData::OwnedIndirection { storage: scalar, target: view });

    let mappings = realized_types(&compilation, &target, [borrowed_slice, owned_slice, borrowed_view, owned_view]);

    assert!(mappings[&slice].layout().is_none());

    assert!(matches!(
        mappings[&slice].kind(),
        CodegenTypeKind::UnsizedSlice { element } if *element == scalar
    ));

    assert!(mappings[&view].layout().is_none());

    assert!(matches!(mappings[&view].kind(), CodegenTypeKind::UnsizedTraitView));

    for boundary in [borrowed_slice, owned_slice, borrowed_view, owned_view] {
        let mapping = &mappings[&boundary];

        assert_eq!(
            mapping.layout().map(TargetValueLayout::size),
            Some(pointer_layout(&target).size() * 2)
        );

        assert!(matches!(
            mapping.kind(),
            CodegenTypeKind::Aggregate(fields) if fields.len() == 2
        ));
    }
}

#[test]
fn special_values_use_component_and_metadata_layouts() {
    let compilation = compilation("module app;\n");
    let target = baseline_codegen_target();

    let values = compilation
        .semantic_value_store()
        .unwrap_or_else(|error| panic!("semantic values must be available: {error:?}"));

    let scalar = compilation
        .compiler_known_type(RepresentationRole::ScalarI32)
        .unwrap_or_else(|error| panic!("i32 must be available: {error:?}"));

    let real = compilation
        .compiler_known_type(RepresentationRole::ScalarR64)
        .unwrap_or_else(|error| panic!("r64 must be available: {error:?}"));

    let complex = compilation
        .compiler_known_type(RepresentationRole::ScalarC128)
        .unwrap_or_else(|error| panic!("c128 must be available: {error:?}"));

    let nullable = intern_type(values, TypeData::Nullable(scalar));
    let generator = intern_type(values, TypeData::Generator(scalar));

    let mappings = realized_types(&compilation, &target, [complex, nullable, generator]);

    let CodegenTypeKind::Aggregate(complex_fields) = mappings[&complex].kind() else {
        panic!("complex values must map to their two real components");
    };

    assert_eq!(
        complex_fields
            .iter()
            .map(|field| (field.ty(), field.offset_bytes()))
            .collect::<Vec<_>>(),
        [(real, 0), (real, 8)]
    );

    assert_eq!(mappings[&complex].layout().map(TargetValueLayout::size), Some(16));

    let CodegenTypeKind::Aggregate(nullable_fields) = mappings[&nullable].kind() else {
        panic!("nullable values must map to state and payload");
    };

    assert_eq!(
        nullable_fields.iter().map(CodegenFieldLayout::offset_bytes).collect::<Vec<_>>(),
        [0, 4]
    );

    assert_eq!(mappings[&nullable].layout().map(TargetValueLayout::size), Some(8));

    assert_eq!(
        mappings[&generator].layout().map(TargetValueLayout::size),
        Some(pointer_layout(&target).size() * 3)
    );
}

#[test]
fn union_realization_uses_checked_tags_and_payload_layouts() {
    let compilation = compilation(concat!(
        "module app;\n",
        "union Choice\n",
        "{\n",
        "    Empty;\n",
        "    Number(value: i64);\n",
        "    Pair(small: i8, large: i64);\n",
        "}\n",
    ));

    let target = baseline_codegen_target();

    let symbols = compilation
        .symbol_graph()
        .unwrap_or_else(|error| panic!("symbol graph must be available: {error:?}"));

    let union = symbols
        .unions()
        .iter()
        .find(|symbol| symbol.origin() == SymbolOrigin::Source)
        .unwrap_or_else(|| panic!("fixture must declare Choice"));

    let values = compilation
        .semantic_value_store()
        .unwrap_or_else(|error| panic!("semantic values must be available: {error:?}"));

    let ty = named_type(values, NamedTypeSymbolId::Union(union.id()))
        .unwrap_or_else(|error| panic!("union type must be available: {error:?}"));

    let mappings = realized_types(&compilation, &target, [ty]);
    let mapping = &mappings[&ty];

    let CodegenTypeKind::Union { tag, variants } = mapping.kind() else {
        panic!("Choice must map to a tagged union");
    };

    assert_eq!(
        variants
            .iter()
            .map(|variant| variant.tag().and_then(|tag| tag.to_u64()))
            .collect::<Vec<_>>(),
        [Some(0), Some(1), Some(2)]
    );

    assert_eq!(
        variants
            .iter()
            .map(|variant| {
                variant
                    .fields()
                    .iter()
                    .map(CodegenFieldLayout::offset_bytes)
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>(),
        [vec![], vec![8], vec![8, 16]]
    );

    let tag = tag.unwrap_or_else(|| panic!("Choice must include tag storage"));

    assert_eq!(mappings[&tag].layout().map(TargetValueLayout::size), Some(1));

    assert_eq!(mapping.layout().map(TargetValueLayout::size), Some(24));
}

#[test]
fn empty_acquisition_permit_does_not_enlarge_guard_layout() {
    let compilation = compilation(
        r#"
        module app;
        struct Permit {}
        struct Baseline { owner: &u32; }
        struct Guard { owner: &u32; permit: Permit; }
    "#,
    );

    let target = baseline_codegen_target();

    let symbols = compilation
        .symbol_graph()
        .expect("fixture compilation must build its symbol graph");

    let values = compilation
        .semantic_value_store()
        .expect("fixture compilation must provide its semantic value store");

    let source_type = |name: &str| {
        let symbol = symbols
            .structures()
            .iter()
            .find(|symbol| {
                symbol.origin() == SymbolOrigin::Source
                    && symbols
                        .member_name(symbol.id().into())
                        .is_some_and(|actual| actual.as_str() == name)
            })
            .expect("fixture declares named type");

        named_type(values, NamedTypeSymbolId::Struct(symbol.id())).expect("fixture `named_type` call must succeed")
    };

    let permit = source_type("Permit");
    let baseline = source_type("Baseline");
    let guard = source_type("Guard");
    let mappings = realized_types(&compilation, &target, [permit, baseline, guard]);

    let permit_layout = mappings[&permit].layout().expect("fixture `layout` call must succeed");

    let baseline_layout = mappings[&baseline].layout().expect("fixture `layout` call must succeed");

    let guard_layout = mappings[&guard].layout().expect("fixture `layout` call must succeed");

    assert_eq!(permit_layout.size(), 0);
    assert_eq!(permit_layout.alignment().get(), 1);
    assert_eq!(baseline_layout, guard_layout);
}

#[test]
#[ignore = "tier:exhaustive"]
fn exact_integer_storage_layout_excludes_allocation_padding() {
    let compilation = compilation("module app;");

    let values = compilation
        .semantic_value_store()
        .expect("fixture compilation must provide its semantic value store");

    for native in bray_target::NativeTarget::ALL {
        let target = bray_codegen::CodegenTarget::for_native(native);

        for (width, bytes) in [
            (1, 1),
            (7, 1),
            (9, 2),
            (17, 3),
            (33, 5),
            (65, 9),
            (129, 17),
            (257, 33),
        ] {
            for signed in [false, true] {
                let bits = std::num::NonZeroU16::new(width).expect("fixture non zero u16 must be valid");

                let ty = intern_type(values, TypeData::ExactInteger { bits, signed });
                let mappings = realized_types(&compilation, &target, [ty]);

                assert_eq!(
                    mappings[&ty].layout().expect("fixture `layout` call must succeed").size(),
                    bytes,
                    "{native:?}, {width}, {signed}"
                );
            }
        }
    }
}
