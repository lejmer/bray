use std::num::NonZeroU64;

use bray_codegen::{
    CodegenCallableSignature, CodegenParameterMapping, CodegenResultMapping, CodegenTypeKind, CodegenValueAttribute,
};
use bray_symbols::{BorrowKind, CallableAbi, TypeData, TypeId};

use super::super::types::CodegenTypeRealization;
use super::sysv;
use super::value::{AbiPosition, direct_value, indirect_parameter_kind, is_aggregate, transparent_storage};
use crate::compilation::{CodegenPreparationError, Compilation};

impl Compilation {
    pub(in crate::compilation::product::realization) fn classify_codegen_signature(
        &self,
        signature: CodegenCallableSignature,
        realization: &mut CodegenTypeRealization<'_>,
    ) -> Result<CodegenCallableSignature, CodegenPreparationError> {
        let result = match signature.result() {
            CodegenResultMapping::Void => CodegenResultMapping::Void,
            CodegenResultMapping::Direct { ty, .. } => {
                self.classify_codegen_result(*ty, signature.abi(), realization)?
            }
            CodegenResultMapping::Indirect { .. } => {
                panic!(
                    "ABI classification requires a semantic signature, got {signature:?} for {:?}",
                    realization.target
                );
            }
        };

        let mut registers = sysv::applies(signature.abi(), realization.target)
            .then(|| sysv::Registers::new(matches!(result, CodegenResultMapping::Indirect { .. })));

        let mut parameters = Vec::with_capacity(signature.parameters().len());

        for parameter in signature.parameters() {
            let ty = match parameter {
                CodegenParameterMapping::Direct { ty, .. } => *ty,
                CodegenParameterMapping::Ignore | CodegenParameterMapping::Indirect { .. } => {
                    panic!(
                        "ABI classification requires a semantic signature, got {signature:?} for {:?}",
                        realization.target
                    );
                }
            };

            let mut parameter =
                self.classify_codegen_parameter(ty, signature.abi(), signature.is_variadic(), realization)?;

            if let Some(registers) = registers.as_mut()
                && !registers.consume(&parameter, realization.mappings)
                && is_aggregate(realization.mappings[&transparent_storage(ty, realization.mappings)].kind())
            {
                // An aggregate uses registers only when every one of its pieces fits.
                parameter = self.indirect_codegen_parameter(ty, signature.abi(), realization)?;
            }

            parameters.push(parameter);
        }

        let classified = CodegenCallableSignature::new(parameters, result, signature.abi(), signature.is_variadic());

        if signature.has_panic_report_context() {
            Ok(classified.with_panic_report_context())
        } else {
            Ok(classified)
        }
    }

    pub(in crate::compilation::product::realization) fn classify_codegen_parameter(
        &self,
        ty: TypeId,
        abi: CallableAbi,
        variadic: bool,
        realization: &mut CodegenTypeRealization<'_>,
    ) -> Result<CodegenParameterMapping, CodegenPreparationError> {
        let mapping = realization
            .mappings
            .get(&ty)
            .unwrap_or_else(|| panic!("checked native UnresolvedType contract failed: {:?}", ty));

        let layout = mapping
            .layout()
            .unwrap_or_else(|| panic!("checked native UnsizedTypeByValue contract failed: {:?}", ty));

        if layout.size() == 0 {
            return Ok(CodegenParameterMapping::Ignore);
        }

        if let Some(value) = direct_value(
            ty,
            abi,
            AbiPosition::Parameter { variadic },
            realization.target,
            realization.mappings,
        )? {
            return Ok(match value.coercion {
                Some(coercion) => CodegenParameterMapping::coerced(ty, coercion, value.extension, value.attribute),
                None => CodegenParameterMapping::direct(ty, value.extension, self.borrow_attributes(ty, realization)?),
            });
        }

        self.indirect_codegen_parameter(ty, abi, realization)
    }

    /// Returns what the borrow rules guarantee about a borrowed parameter while the call runs.
    ///
    /// A borrow that a call receives stays active until the call returns, so its target stays alive and only changes
    /// through that borrow. Open storage changes behind a borrow, and another thread can free it before the call returns.
    fn borrow_attributes(
        &self,
        ty: TypeId,
        realization: &mut CodegenTypeRealization<'_>,
    ) -> Result<Vec<CodegenValueAttribute>, CodegenPreparationError> {
        let TypeData::Borrow { kind, target } = *self.semantic_value_store()?.type_data(ty) else {
            return Ok(Vec::new());
        };

        // The address of a slice or of a trait view shares its value with a length or with an implementation.
        if !matches!(realization.mappings[&ty].kind(), CodegenTypeKind::Pointer { .. }) {
            return Ok(Vec::new());
        }

        let mut attributes = vec![
            CodegenValueAttribute::NonNull,
            CodegenValueAttribute::NoUndef,
        ];

        self.codegen_type(target, realization)?;

        // A native type can be incomplete, and has no layout then.
        let layout = realization.mappings[&target].layout();

        attributes.extend(layout.map(|layout| CodegenValueAttribute::Aligned(layout.alignment())));

        if self.may_have_open_storage(target)? {
            return Ok(attributes);
        }

        attributes.push(CodegenValueAttribute::NoAlias);

        attributes.extend(
            layout
                .and_then(|layout| NonZeroU64::new(layout.size()))
                .map(CodegenValueAttribute::Dereferenceable),
        );

        if kind == BorrowKind::Shared {
            attributes.push(CodegenValueAttribute::ReadOnly);
        }

        Ok(attributes)
    }

    fn indirect_codegen_parameter(
        &self,
        ty: TypeId,
        abi: CallableAbi,
        realization: &mut CodegenTypeRealization<'_>,
    ) -> Result<CodegenParameterMapping, CodegenPreparationError> {
        let layout = realization.mappings[&ty]
            .layout()
            .expect("classified parameter has a sized layout");

        // Win64 callers such as Clang and rustc align aggregate temporaries only to their type.
        let alignment = if sysv::applies(abi, realization.target) {
            layout.alignment().max(NonZeroU64::new(8).expect("SysV stack alignment"))
        } else {
            layout.alignment()
        };

        let pointer = self.indirection_metadata_pointer(ty, BorrowKind::Shared)?;

        self.codegen_type(pointer, realization)?;

        Ok(CodegenParameterMapping::indirect(
            pointer,
            ty,
            indirect_parameter_kind(abi, realization.target),
            alignment,
            [CodegenValueAttribute::NonNull],
        ))
    }

    pub(in crate::compilation::product::realization) fn classify_codegen_result(
        &self,
        ty: TypeId,
        abi: CallableAbi,
        realization: &mut CodegenTypeRealization<'_>,
    ) -> Result<CodegenResultMapping, CodegenPreparationError> {
        let mapping = realization
            .mappings
            .get(&ty)
            .unwrap_or_else(|| panic!("checked native UnresolvedType contract failed: {:?}", ty));

        let layout = mapping
            .layout()
            .unwrap_or_else(|| panic!("checked native UnsizedTypeByValue contract failed: {:?}", ty));

        if layout.size() == 0 {
            return Ok(CodegenResultMapping::Void);
        }

        if let Some(value) = direct_value(ty, abi, AbiPosition::Result, realization.target, realization.mappings)? {
            return Ok(match value.coercion {
                Some(coercion) => CodegenResultMapping::coerced(ty, coercion, value.extension),
                None => CodegenResultMapping::direct(ty, value.extension, []),
            });
        }

        let pointer = self.indirection_metadata_pointer(ty, BorrowKind::Mutable)?;

        self.codegen_type(pointer, realization)?;

        Ok(CodegenResultMapping::indirect(
            pointer,
            ty,
            layout.alignment(),
            [
                CodegenValueAttribute::NoAlias,
                CodegenValueAttribute::NonNull,
            ],
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::num::{NonZeroU8, NonZeroU16, NonZeroU64};
    use std::sync::Arc;

    use bray_codegen::{
        CodeGenerator, CodeGeneratorRegistry, CodegenAbiScalar, CodegenCallableSignature, CodegenConfiguration,
        CodegenFieldLayout, CodegenIndirectParameterKind, CodegenIntegerExtension, CodegenParameterMapping,
        CodegenResultMapping, CodegenTarget, CodegenTypeKind, CodegenTypeMapping, CodegenValueAttribute,
    };
    use bray_compiler_known::RepresentationRole;
    use bray_symbols::testing::intern_type;
    use bray_symbols::{BorrowKind, CallableAbi, NamedTypeSymbolId, ProductKind, SymbolOrigin, TypeData, TypeId};
    use bray_target::{NativeTarget, TargetLayoutContract, TargetValueLayout};

    use super::super::super::types::CodegenTypeRealization;
    use super::sysv;
    use crate::compilation::CodegenPreparationError;
    use crate::compilation::substitution::named_type;
    use crate::test_support::{compilation, package_identity, runtime_standard_library_dependency, source_input};
    use crate::{CancellationToken, Compilation, CompilationOptions, CompilationRequest, SelectedTarget, WorkerBudget};

    #[test]
    fn foreign_aggregate_coercion_preserves_other_target_and_bray_contracts() {
        let compilation = compilation("module app;");

        let (scalar, pair) = pair_types(&compilation);

        for native in [
            NativeTarget::X86_64LinuxGnu,
            NativeTarget::X86_64MacOs,
            NativeTarget::X86_64WindowsMsvc,
            NativeTarget::Aarch64LinuxGnu,
            NativeTarget::Aarch64MacOs,
            NativeTarget::Aarch64WindowsMsvc,
        ] {
            for abi in [CallableAbi::C, CallableAbi::System, CallableAbi::Bray] {
                let target = CodegenTarget::for_native(native);
                let signature = classify(&compilation, &target, abi, [pair], pair);

                let sysv = abi != CallableAbi::Bray
                    && matches!(native, NativeTarget::X86_64LinuxGnu | NativeTarget::X86_64MacOs);

                let arm64 = abi != CallableAbi::Bray
                    && matches!(
                        native,
                        NativeTarget::Aarch64LinuxGnu | NativeTarget::Aarch64MacOs | NativeTarget::Aarch64WindowsMsvc
                    );

                match &signature.parameters()[0] {
                    CodegenParameterMapping::Direct { coercion, .. } => {
                        let pieces = coercion.as_ref().map(|coercion| {
                            coercion
                                .pieces()
                                .iter()
                                .map(|piece| (piece.offset_bytes, piece.scalar))
                                .collect::<Vec<_>>()
                        });

                        let expected = if sysv {
                            Some(vec![(0, integer(64)), (8, integer(64))])
                        } else if arm64 {
                            Some(vec![(0, CodegenAbiScalar::ConsecutiveIntegers)])
                        } else {
                            None
                        };

                        assert_eq!(pieces, expected, "{native:?} {abi:?}");
                    }
                    CodegenParameterMapping::Indirect { kind, .. } => {
                        assert_eq!(native, NativeTarget::X86_64WindowsMsvc);
                        assert_ne!(abi, CallableAbi::Bray);
                        assert_eq!(*kind, CodegenIndirectParameterKind::Reference);
                    }
                    CodegenParameterMapping::Ignore => panic!("nonempty pair must be passed"),
                }

                match signature.result() {
                    CodegenResultMapping::Direct { coercion, .. } => {
                        assert_eq!(coercion.is_some(), sysv || arm64)
                    }
                    CodegenResultMapping::Indirect { .. } => {
                        assert_eq!(native, NativeTarget::X86_64WindowsMsvc)
                    }
                    CodegenResultMapping::Void => panic!("nonempty pair must be returned"),
                }

                let scalar_signature = classify(&compilation, &target, abi, [scalar], scalar);

                assert!(matches!(
                    scalar_signature.parameters(),
                    [CodegenParameterMapping::Direct { coercion: None, .. }]
                ));
            }
        }
    }

    #[test]
    fn arm64_aggregates_keep_their_registers_together() {
        let compilation = compilation("module app;");

        let values = compilation
            .semantic_value_store()
            .expect("fixture compilation must provide its semantic value store");

        let scalar = |role| {
            compilation
                .compiler_known_type(role)
                .expect("fixture compiler-known type must resolve")
        };

        let word = scalar(RepresentationRole::ScalarU32);
        let long = scalar(RepresentationRole::ScalarU64);
        let single = scalar(RepresentationRole::ScalarR32);
        let double = scalar(RepresentationRole::ScalarR64);

        let cases = [
            (vec![word], Some(integer(64))),
            (vec![word, word], Some(integer(64))),
            (vec![word, word, word], Some(CodegenAbiScalar::ConsecutiveIntegers)),
            (vec![word, word, long], Some(CodegenAbiScalar::ConsecutiveIntegers)),
            (vec![single, double], Some(CodegenAbiScalar::ConsecutiveIntegers)),
            (vec![single, single, single], Some(floats(32, 3))),
            (vec![double, double, double, double], Some(floats(64, 4))),
            (vec![double, double, double, double, double], None),
            (vec![long, long, long], None),
        ];

        for native in [
            NativeTarget::Aarch64LinuxGnu,
            NativeTarget::Aarch64MacOs,
            NativeTarget::Aarch64WindowsMsvc,
        ] {
            let target = CodegenTarget::for_native(native);

            for (fields, expected) in &cases {
                let aggregate = intern_type(values, TypeData::tuple(fields.iter().copied()));
                let signature = classify(&compilation, &target, CallableAbi::C, [aggregate], aggregate);

                let parameter = match &signature.parameters()[0] {
                    CodegenParameterMapping::Direct { coercion, .. } => coercion.as_ref(),
                    CodegenParameterMapping::Indirect { kind, .. } => {
                        assert_eq!(*kind, CodegenIndirectParameterKind::Reference);

                        None
                    }
                    CodegenParameterMapping::Ignore => panic!("nonempty aggregate must be passed"),
                };

                let result = match signature.result() {
                    CodegenResultMapping::Direct { coercion, .. } => coercion.as_ref(),
                    CodegenResultMapping::Indirect { .. } => None,
                    CodegenResultMapping::Void => panic!("nonempty aggregate must be returned"),
                };

                for coercion in [parameter, result] {
                    let scalars = coercion.map(|coercion| {
                        coercion
                            .pieces()
                            .iter()
                            .map(|piece| (piece.offset_bytes, piece.scalar))
                            .collect::<Vec<_>>()
                    });

                    assert_eq!(scalars, expected.map(|scalar| vec![(0, scalar)]), "{native:?} {fields:?}");
                }
            }
        }
    }

    #[test]
    fn arm64_structures_match_the_c_signatures_of_each_target() {
        const LINUX: NativeTarget = NativeTarget::Aarch64LinuxGnu;
        const MAC: NativeTarget = NativeTarget::Aarch64MacOs;
        const WINDOWS: NativeTarget = NativeTarget::Aarch64WindowsMsvc;

        let pair = CodegenAbiScalar::ConsecutiveIntegers;

        // The expected registers are those that Clang selects for the same C structure.
        let cases = [
            (
                "@layout(c, align = 16) struct S { a: u64; b: u64; }",
                [pair, integer(128), integer(128)],
            ),
            (
                "@layout(c, align = 16) struct Inner { a: u64; b: u64; } @layout(c) struct S { inner: Inner; }",
                [integer(128); 3],
            ),
            (
                "@layout(c, align = 16) struct Inner { a: u64; b: u64; } @layout(transparent) struct S { inner: Inner; }",
                [pair, integer(128), integer(128)],
            ),
            ("@layout(c) struct S { items: [i32; 3]; }", [pair; 3]),
            ("@layout(c) struct S { items: [r32; 3]; }", [floats(32, 3); 3]),
            ("@layout(c) struct S { value: r32; items: [r32; 0]; }", [integer(64); 3]),
            (
                "@layout(c, tag = none) union U { A(value: r32); B(value: [r32; 2]); } @layout(c) struct S { value: U; }",
                [floats(32, 2); 3],
            ),
            (
                "@layout(c, tag = none) union U { A(value: r32); B(value: i32); } @layout(c) struct S { value: U; }",
                [integer(64); 3],
            ),
        ];

        for (source, expected) in cases {
            for (native, expected) in [LINUX, MAC, WINDOWS].into_iter().zip(expected) {
                let signature = classify_last_structure(source, native, false);

                assert_eq!(parameter_scalar(&signature), Some(expected), "{native:?} {source}");
            }
        }

        let aligned_floats =
            "@layout(c, align = 16) struct Inner { a: r64; b: r64; } @layout(c) struct S { inner: Inner; }";

        for (source, native, variadic, expected, attribute) in [
            (
                aligned_floats,
                LINUX,
                false,
                floats(64, 2),
                Some(CodegenValueAttribute::StackAlignment16),
            ),
            (
                aligned_floats,
                LINUX,
                true,
                floats(64, 2),
                Some(CodegenValueAttribute::StackAlignment16),
            ),
            (aligned_floats, MAC, true, floats(64, 2), None),
            (aligned_floats, WINDOWS, false, floats(64, 2), None),
            (aligned_floats, WINDOWS, true, integer(128), None),
            ("@layout(c) struct S { items: [r32; 3]; }", LINUX, true, floats(32, 3), None),
            ("@layout(c) struct S { items: [r32; 3]; }", WINDOWS, true, pair, None),
        ] {
            let signature = classify_last_structure(source, native, variadic);

            assert_eq!(parameter_scalar(&signature), Some(expected), "{native:?} {source}");

            let CodegenParameterMapping::Direct { attributes, .. } = &signature.parameters()[0] else {
                panic!("the structure uses registers");
            };

            assert_eq!(attributes.first().copied(), attribute, "{native:?} {source}");
        }
    }

    #[test]
    fn transparent_scalars_have_the_abi_of_their_field() {
        for native in [
            NativeTarget::X86_64LinuxGnu,
            NativeTarget::X86_64MacOs,
            NativeTarget::X86_64WindowsMsvc,
            NativeTarget::Aarch64LinuxGnu,
            NativeTarget::Aarch64MacOs,
            NativeTarget::Aarch64WindowsMsvc,
        ] {
            let small = matches!(
                native,
                NativeTarget::X86_64LinuxGnu | NativeTarget::X86_64MacOs | NativeTarget::Aarch64MacOs
            );

            let flag = small || native == NativeTarget::X86_64WindowsMsvc;

            for (role, field, width, extension) in [
                (
                    RepresentationRole::ScalarBool,
                    "bool",
                    Some(1),
                    flag.then_some(CodegenIntegerExtension::Zero),
                ),
                (
                    RepresentationRole::ScalarI8,
                    "i8",
                    Some(8),
                    small.then_some(CodegenIntegerExtension::Sign),
                ),
                (
                    RepresentationRole::ScalarU16,
                    "u16",
                    Some(16),
                    small.then_some(CodegenIntegerExtension::Zero),
                ),
                (RepresentationRole::ScalarI32, "i32", Some(32), None),
                (RepresentationRole::ScalarR64, "r64", None, None),
            ] {
                let source = format!("@layout(transparent) struct S {{ value: {field}; }}");
                let wrapped = classify_last_structure(&source, native, false);
                let compilation = compilation("module app;");

                let scalar = compilation
                    .compiler_known_type(role)
                    .expect("fixture compiler-known type must resolve");

                let target = CodegenTarget::for_native(native);
                let plain = classify(&compilation, &target, CallableAbi::C, [scalar], scalar);
                let bray = classify(&compilation, &target, CallableAbi::Bray, [scalar], scalar);

                for (signature, expected, coercion) in [
                    (&wrapped, extension, width.map(integer)),
                    (&plain, extension, None),
                    (&bray, None, None),
                ] {
                    let CodegenParameterMapping::Direct { extension: parameter, .. } = &signature.parameters()[0]
                    else {
                        panic!("a scalar is passed directly");
                    };

                    let CodegenResultMapping::Direct { extension: result, .. } = signature.result() else {
                        panic!("a scalar is returned directly");
                    };

                    assert_eq!((*parameter, *result), (expected, expected), "{native:?} {field}");
                    assert_eq!(parameter_scalar(signature), coercion, "{native:?} {field}");
                }
            }
        }
    }

    #[test]
    fn windows_passes_128_bit_integers_by_pointer_and_returns_them_in_a_vector() {
        let native = NativeTarget::X86_64WindowsMsvc;
        let compilation = compilation("module app;");

        let scalar = compilation
            .compiler_known_type(RepresentationRole::ScalarU128)
            .expect("fixture compiler-known type must resolve");

        let target = CodegenTarget::for_native(native);

        for signature in [
            classify(&compilation, &target, CallableAbi::C, [scalar], scalar),
            classify_last_structure("@layout(transparent) struct S { value: u128; }", native, false),
        ] {
            assert!(matches!(
                signature.parameters(),
                [CodegenParameterMapping::Indirect { kind: CodegenIndirectParameterKind::Reference, .. }]
            ));

            let CodegenResultMapping::Direct { coercion: Some(coercion), .. } = signature.result() else {
                panic!("the result uses a vector register");
            };

            assert_eq!(coercion.pieces()[0].scalar, CodegenAbiScalar::IntegerVector128);
        }
    }

    #[test]
    fn arm64_rejects_opaque_storage_that_could_hold_equal_floats() {
        let opaque = |size| format!("@layout(c, size = {size}, align = 8) struct Opaque;");
        let target = NativeTarget::Aarch64LinuxGnu;

        for source in [
            opaque(8),
            opaque(32),
            format!("{} @layout(c) struct S {{ value: r64; storage: Opaque; }}", opaque(8)),
        ] {
            let compilation = source_compilation(&format!("module app; {source}"), target);
            let types = source_structures(&compilation);

            let result = try_classify(
                &compilation,
                target,
                *types.last().expect("fixture declares a structure"),
                false,
            );

            assert_eq!(result, Err(CodegenPreparationError::UnsupportedType(types[0])), "{source}");
        }

        for (source, expected) in [
            (opaque(40), None),
            (
                format!("{} @layout(c) struct S {{ storage: Opaque; marker: u64; }}", opaque(8)),
                Some(CodegenAbiScalar::ConsecutiveIntegers),
            ),
            (
                format!("{} @layout(c) struct S {{ value: r32; storage: Opaque; }}", opaque(24)),
                None,
            ),
        ] {
            let signature = classify_last_structure(&source, target, false);

            assert_eq!(parameter_scalar(&signature), expected, "{source}");
        }
    }

    #[test]
    fn windows_aggregates_use_one_integer_register_or_a_naturally_aligned_temporary() {
        let compilation = compilation("module app;");
        let target = CodegenTarget::for_native(NativeTarget::X86_64WindowsMsvc);

        let values = compilation
            .semantic_value_store()
            .expect("fixture compilation must provide its semantic value store");

        let byte = compilation
            .compiler_known_type(RepresentationRole::ScalarU8)
            .expect("fixture compiler-known type must resolve");

        for bytes in [1, 2, 3, 4, 5, 8, 16] {
            let aggregate = intern_type(values, TypeData::tuple(std::iter::repeat_n(byte, bytes)));

            for abi in [CallableAbi::C, CallableAbi::System] {
                let signature = classify(&compilation, &target, abi, [aggregate], aggregate);

                if matches!(bytes, 1 | 2 | 4 | 8) {
                    let expected = [(
                        0,
                        integer(u16::try_from(bytes * 8).expect("fixture value must fit the requested representation")),
                    )];

                    let CodegenParameterMapping::Direct { coercion: Some(parameter), .. } = &signature.parameters()[0]
                    else {
                        panic!("small aggregate uses a register");
                    };

                    let CodegenResultMapping::Direct { coercion: Some(result), .. } = signature.result() else {
                        panic!("small result uses a register");
                    };

                    for coercion in [parameter, result] {
                        assert_eq!(
                            coercion
                                .pieces()
                                .iter()
                                .map(|piece| (piece.offset_bytes, piece.scalar))
                                .collect::<Vec<_>>(),
                            expected
                        );
                    }
                } else {
                    assert!(matches!(signature.parameters(), [CodegenParameterMapping::Indirect {
                        alignment, kind: CodegenIndirectParameterKind::Reference, ..
                    }] if alignment.get() == 1));

                    assert!(matches!(signature.result(), CodegenResultMapping::Indirect { .. }));
                }
            }

            let bray = classify(&compilation, &target, CallableAbi::Bray, [aggregate], aggregate);

            assert!(matches!(
                bray.parameters(),
                [CodegenParameterMapping::Direct { coercion: None, .. }]
            ));

            assert!(matches!(bray.result(), CodegenResultMapping::Direct { coercion: None, .. }));
        }

        let scalar = compilation
            .compiler_known_type(RepresentationRole::ScalarR32)
            .expect("fixture compiler-known type must resolve");

        let pair = intern_type(values, TypeData::tuple([scalar, scalar]));
        let floating = classify(&compilation, &target, CallableAbi::C, [pair], pair);

        let CodegenResultMapping::Direct { coercion: Some(coercion), .. } = floating.result() else {
            panic!("Win64 floating aggregate also uses an integer register");
        };

        assert_eq!(coercion.pieces()[0].scalar, integer(64));
    }

    #[test]
    fn aggregate_register_exhaustion_rolls_back_for_later_parameters_and_counts_sret() {
        let compilation = compilation("module app;");

        let (scalar, pair) = pair_types(&compilation);

        let values = compilation
            .semantic_value_store()
            .expect("fixture compilation must provide its semantic value store");

        let small = intern_type(values, TypeData::tuple([scalar]));
        let large = intern_type(values, TypeData::tuple([scalar, scalar, scalar]));
        let target = CodegenTarget::for_native(NativeTarget::X86_64LinuxGnu);

        let parameters = [scalar, scalar, scalar, scalar, scalar, pair, small];
        let direct = classify(&compilation, &target, CallableAbi::C, parameters, pair);

        assert!(matches!(
            direct.parameters()[5],
            CodegenParameterMapping::Indirect { kind: CodegenIndirectParameterKind::ByValue, .. }
        ));

        assert!(matches!(
            direct.parameters()[6],
            CodegenParameterMapping::Direct { coercion: Some(_), .. }
        ));

        let hidden = classify(&compilation, &target, CallableAbi::C, parameters, large);

        assert!(matches!(hidden.result(), CodegenResultMapping::Indirect { .. }));

        assert!(matches!(hidden.parameters()[5], CodegenParameterMapping::Indirect { .. }));

        assert!(matches!(hidden.parameters()[6], CodegenParameterMapping::Indirect { .. }));
    }

    #[test]
    fn unaligned_aggregate_fields_require_memory_even_when_the_value_fits_registers() {
        let compilation = compilation("module app;");

        let (scalar, pair) = pair_types(&compilation);

        let byte = compilation
            .compiler_known_type(RepresentationRole::ScalarU8)
            .expect("fixture compiler-known type must resolve");

        let mut mappings = BTreeMap::from([
            (
                scalar,
                CodegenTypeMapping::new(
                    scalar,
                    layout(8, 8),
                    CodegenTypeKind::UnsignedInteger(NonZeroU16::new(64).expect("fixture non zero u16 must be valid")),
                ),
            ),
            (
                byte,
                CodegenTypeMapping::new(
                    byte,
                    layout(1, 1),
                    CodegenTypeKind::UnsignedInteger(NonZeroU16::new(8).expect("fixture non zero u16 must be valid")),
                ),
            ),
            (
                pair,
                CodegenTypeMapping::new(
                    pair,
                    layout(9, 1),
                    CodegenTypeKind::aggregate([
                        CodegenFieldLayout::new(None, byte, 0),
                        CodegenFieldLayout::new(None, scalar, 1),
                    ]),
                ),
            ),
        ]);

        assert!(
            sysv::coercion(pair, &mappings)
                .expect("fixture `sysv::coercion` call must succeed")
                .is_none()
        );

        let target = CodegenTarget::for_native(NativeTarget::X86_64LinuxGnu);

        let signature = compilation
            .classify_codegen_signature(
                CodegenCallableSignature::new(
                    [CodegenParameterMapping::direct(pair, None, [])],
                    CodegenResultMapping::direct(pair, None, []),
                    CallableAbi::C,
                    false,
                ),
                &mut CodegenTypeRealization::new(&target, &CancellationToken::new(), &mut mappings),
            )
            .expect("fixture `classify_codegen_signature` call must succeed");

        assert!(
            matches!(signature.parameters(), [CodegenParameterMapping::Indirect { alignment, kind: CodegenIndirectParameterKind::ByValue, .. }] if alignment.get() == 8)
        );

        assert!(matches!(signature.result(), CodegenResultMapping::Indirect { alignment, .. } if alignment.get() == 1));
    }

    #[test]
    fn opaque_storage_requires_known_register_classes_but_large_values_use_memory() {
        let target = CodegenTarget::for_native(NativeTarget::X86_64LinuxGnu);

        let source = r#"
            module app;
            @layout(c, size = 8, align = 8)
            struct NativeOpaquePayload;
            @layout(c)
            struct Wrapped { storage: NativeOpaquePayload; marker: u64; }
            @layout(c, size = 24, align = 8)
            struct LargeStorage;
        "#;

        let compilation = source_compilation(source, NativeTarget::X86_64LinuxGnu);
        let types = source_structures(&compilation);

        assert_eq!(types.len(), 3);

        let mut mappings = compilation
            .codegen_types(types.iter().copied().collect(), None, &target, &CancellationToken::new())
            .expect("fixture `codegen_types` call must succeed")
            .into_iter()
            .map(|mapping| (mapping.ty(), mapping))
            .collect::<BTreeMap<_, _>>();

        let opaque = types
            .iter()
            .copied()
            .find(|ty| mappings[ty].layout().expect("fixture `layout` call must succeed").size() == 8)
            .expect("fixture lookup must find its expected value");

        for ty in types {
            let large = mappings[&ty].layout().expect("fixture `layout` call must succeed").size() > 16;

            let parameter = compilation.classify_codegen_parameter(
                ty,
                CallableAbi::C,
                false,
                &mut CodegenTypeRealization::new(&target, &CancellationToken::new(), &mut mappings),
            );

            let result = compilation.classify_codegen_result(
                ty,
                CallableAbi::C,
                &mut CodegenTypeRealization::new(&target, &CancellationToken::new(), &mut mappings),
            );

            if large {
                assert!(matches!(
                    parameter.expect("fixture `parameter` call must succeed"),
                    CodegenParameterMapping::Indirect { kind: CodegenIndirectParameterKind::ByValue, .. }
                ));

                assert!(matches!(
                    result.expect("fixture `result` call must succeed"),
                    CodegenResultMapping::Indirect { .. }
                ));
            } else {
                assert_eq!(parameter, Err(CodegenPreparationError::UnsupportedType(opaque)));

                assert_eq!(result, Err(CodegenPreparationError::UnsupportedType(opaque)));
            }
        }
    }

    fn source_compilation(source: &str, native: NativeTarget) -> Compilation {
        let selected = SelectedTarget::for_native(native);

        let backend = Arc::new(
            bray_codegen_llvm::LlvmCodeGenerator::try_new().expect("fixture llvm code generator must be valid"),
        );

        let registry = CodeGeneratorRegistry::try_new([Arc::clone(&backend) as Arc<dyn CodeGenerator>])
            .expect("fixture code generator registry must be valid");

        let codegen = CodegenConfiguration::try_new(registry, backend.identity().clone())
            .expect("fixture codegen configuration must be valid");

        let request = CompilationRequest::with_options(
            package_identity(),
            vec![source_input(source, 0)],
            CompilationOptions::new(WorkerBudget::serial(), ProductKind::Library, selected.clone()),
        )
        .with_dependency_interfaces([runtime_standard_library_dependency(&selected)]);

        let compilation = Compilation::load_with_codegen(request, codegen);

        assert!(
            compilation.check_diagnostics().is_empty(),
            "{:?}",
            compilation.check_diagnostics()
        );

        compilation
    }

    fn source_structures(compilation: &Compilation) -> Vec<TypeId> {
        let values = compilation
            .semantic_value_store()
            .expect("fixture compilation must provide its semantic value store");

        let symbols = compilation
            .symbol_graph()
            .expect("fixture compilation must build its symbol graph");

        symbols
            .structures()
            .iter()
            .filter(|symbol| symbol.origin() == SymbolOrigin::Source)
            .map(|symbol| {
                named_type(values, NamedTypeSymbolId::Struct(symbol.id()))
                    .expect("fixture `named_type` call must succeed")
            })
            .collect()
    }

    #[test]
    fn a_borrow_of_plain_storage_carries_what_the_borrow_rules_guarantee() {
        let compilation = compilation("module app;");

        let (_, pair) = pair_types(&compilation);

        let unshared = [
            CodegenValueAttribute::NoAlias,
            CodegenValueAttribute::NonNull,
            CodegenValueAttribute::NoUndef,
            CodegenValueAttribute::Aligned(NonZeroU64::new(8).expect("the alignment isn't zero")),
            CodegenValueAttribute::Dereferenceable(NonZeroU64::new(16).expect("the size isn't zero")),
        ];

        assert_eq!(borrow_attributes(&compilation, BorrowKind::Mutable, pair), unshared);

        let mut read_only = unshared.to_vec();

        read_only.push(CodegenValueAttribute::ReadOnly);
        read_only.sort();

        assert_eq!(borrow_attributes(&compilation, BorrowKind::Shared, pair), read_only);
    }

    #[test]
    fn a_borrow_of_storage_that_others_can_change_only_carries_its_address() {
        let compilation = compilation(
            r#"
            module app;

            using core.atomic;
            using core.memory;

            struct Counter { hits: core.atomic.Atomic<u64>; }
            struct Cell { content: core.memory.Guarded<u64>; }
            struct Job { task: Task<u64>; }
            struct Later { work: Future<u64>; }
            struct Holder<T> { value: T; }
            struct Generic { held: Holder<Counter>; }
            struct Nested { cells: [(Cell?, u64); 2]; }
            "#,
        );

        bray_testing::assert_error_free(compilation.check_diagnostics(), true, "storage that others can change");

        let values = compilation
            .semantic_value_store()
            .expect("fixture compilation must provide its semantic value store");

        let symbols = compilation
            .symbol_graph()
            .expect("fixture compilation must build its symbol graph");

        for name in ["Counter", "Cell", "Job", "Later", "Generic", "Nested"] {
            let structure = symbols
                .structures()
                .iter()
                .filter(|structure| structure.origin() == SymbolOrigin::Source)
                .find(|structure| {
                    symbols
                        .member_name(structure.id().into())
                        .is_some_and(|found| found.as_str() == name)
                })
                .unwrap_or_else(|| panic!("the fixture declares {name}"));

            let ty = named_type(values, NamedTypeSymbolId::Struct(structure.id()))
                .expect("fixture `named_type` call must succeed");

            for kind in [BorrowKind::Shared, BorrowKind::Mutable] {
                let attributes = borrow_attributes(&compilation, kind, ty);

                assert!(
                    matches!(
                        attributes[..],
                        [
                            CodegenValueAttribute::NonNull,
                            CodegenValueAttribute::NoUndef,
                            CodegenValueAttribute::Aligned(_)
                        ]
                    ),
                    "{name} {kind:?}: {attributes:?}"
                );
            }
        }
    }

    #[test]
    fn a_raw_pointer_carries_no_borrow_attributes() {
        let compilation = compilation("module app;");

        let (_, pair) = pair_types(&compilation);

        let values = compilation
            .semantic_value_store()
            .expect("fixture compilation must provide its semantic value store");

        let pointer = compilation
            .available_compiler_known_symbols()
            .unary_representation_type(values, RepresentationRole::RawPointer, pair)
            .expect("fixture compiler-known type must resolve")
            .expect("a pair has a raw pointer type");

        assert_eq!(parameter_attributes(&compilation, pointer), []);
    }

    fn borrow_attributes(compilation: &Compilation, kind: BorrowKind, target: TypeId) -> Vec<CodegenValueAttribute> {
        let values = compilation
            .semantic_value_store()
            .expect("fixture compilation must provide its semantic value store");

        parameter_attributes(compilation, intern_type(values, TypeData::Borrow { kind, target }))
    }

    fn parameter_attributes(compilation: &Compilation, ty: TypeId) -> Vec<CodegenValueAttribute> {
        let target = CodegenTarget::for_native(NativeTarget::X86_64LinuxGnu);
        let signature = classify(compilation, &target, CallableAbi::Bray, [ty], ty);

        let [CodegenParameterMapping::Direct { attributes, .. }] = signature.parameters() else {
            panic!("an address is passed directly");
        };

        attributes.to_vec()
    }

    fn pair_types(compilation: &Compilation) -> (TypeId, TypeId) {
        let scalar = compilation
            .compiler_known_type(RepresentationRole::ScalarU64)
            .expect("fixture compiler-known type must resolve");

        let pair = intern_type(
            compilation
                .semantic_value_store()
                .expect("fixture compilation must provide its semantic value store"),
            TypeData::tuple([scalar, scalar]),
        );

        (scalar, pair)
    }

    fn classify(
        compilation: &Compilation,
        target: &CodegenTarget,
        abi: CallableAbi,
        parameters: impl IntoIterator<Item = TypeId>,
        result: TypeId,
    ) -> CodegenCallableSignature {
        let parameters = parameters.into_iter().collect::<Vec<_>>();

        let mut mappings = compilation
            .codegen_types(
                parameters.iter().copied().chain([result]).collect(),
                None,
                target,
                &CancellationToken::new(),
            )
            .expect("fixture `codegen_types` call must succeed")
            .into_iter()
            .map(|mapping| (mapping.ty(), mapping))
            .collect();

        compilation
            .classify_codegen_signature(
                CodegenCallableSignature::new(
                    parameters.into_iter().map(|ty| CodegenParameterMapping::direct(ty, None, [])),
                    CodegenResultMapping::direct(result, None, []),
                    abi,
                    false,
                ),
                &mut CodegenTypeRealization::new(target, &CancellationToken::new(), &mut mappings),
            )
            .expect("fixture `classify_codegen_signature` call must succeed")
    }

    /// Classifies a function that takes and returns the last structure of a source.
    fn classify_last_structure(source: &str, native: NativeTarget, variadic: bool) -> CodegenCallableSignature {
        let compilation = source_compilation(&format!("module app; {source}"), native);
        let types = source_structures(&compilation);
        let ty = *types.last().expect("fixture declares a structure");

        try_classify(&compilation, native, ty, variadic).expect("fixture structure must have a C ABI")
    }

    fn try_classify(
        compilation: &Compilation,
        native: NativeTarget,
        ty: TypeId,
        variadic: bool,
    ) -> Result<CodegenCallableSignature, CodegenPreparationError> {
        let target = CodegenTarget::for_native(native);

        let mut mappings = compilation
            .codegen_types([ty].into(), None, &target, &CancellationToken::new())
            .expect("fixture `codegen_types` call must succeed")
            .into_iter()
            .map(|mapping| (mapping.ty(), mapping))
            .collect();

        compilation.classify_codegen_signature(
            CodegenCallableSignature::new(
                [CodegenParameterMapping::direct(ty, None, [])],
                CodegenResultMapping::direct(ty, None, []),
                CallableAbi::C,
                variadic,
            ),
            &mut CodegenTypeRealization::new(&target, &CancellationToken::new(), &mut mappings),
        )
    }

    /// Returns the single register representation of the first parameter, unless it keeps its own type or is indirect.
    fn parameter_scalar(signature: &CodegenCallableSignature) -> Option<CodegenAbiScalar> {
        match &signature.parameters()[0] {
            CodegenParameterMapping::Direct { coercion: Some(coercion), .. } => {
                assert_eq!(coercion.pieces().len(), 1);

                Some(coercion.pieces()[0].scalar)
            }
            _ => None,
        }
    }

    fn floats(bits: u16, count: u8) -> CodegenAbiScalar {
        CodegenAbiScalar::ConsecutiveFloats {
            bits: NonZeroU16::new(bits).expect("fixture width must be valid"),
            count: NonZeroU8::new(count).expect("fixture count must be valid"),
        }
    }

    fn integer(bits: u16) -> CodegenAbiScalar {
        CodegenAbiScalar::Integer(NonZeroU16::new(bits).expect("fixture non zero u16 must be valid"))
    }

    fn layout(size: u64, alignment: u64) -> TargetValueLayout {
        TargetValueLayout::new(
            size,
            NonZeroU64::new(alignment).expect("fixture non zero u64 must be valid"),
            TargetLayoutContract::C,
        )
    }
}
