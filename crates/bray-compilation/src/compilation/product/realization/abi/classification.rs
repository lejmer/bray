use std::num::NonZeroU64;

use bray_codegen::{
    CodegenCallableSignature, CodegenParameterMapping, CodegenResultMapping, CodegenTypeKind, CodegenValueAttribute,
};
use bray_symbols::{BorrowKind, CallableAbi, TypeData, TypeId};

use super::super::support::{direct_abi_coercion, indirect_abi_value, indirect_parameter_kind, is_aggregate};
use super::super::types::CodegenTypeRealization;
use super::sysv;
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

            let mut parameter = self.classify_codegen_parameter(ty, signature.abi(), realization)?;

            if let Some(registers) = registers.as_mut()
                && !registers.consume(&parameter, realization.mappings)
                && matches!(parameter, CodegenParameterMapping::Direct { coercion: Some(_), .. })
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

        if sysv::applies(abi, realization.target) && is_aggregate(mapping.kind()) {
            if let Some(coercion) = sysv::coercion(ty, realization.mappings)? {
                return Ok(CodegenParameterMapping::coerced(ty, coercion));
            }
        } else if !indirect_abi_value(abi, mapping.kind(), layout, realization.target, realization.mappings) {
            return Ok(match direct_abi_coercion(abi, mapping.kind(), layout, realization.target) {
                Some(coercion) => CodegenParameterMapping::coerced(ty, coercion),
                None => CodegenParameterMapping::direct(ty, None, self.borrow_attributes(ty, realization)?),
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

        if sysv::applies(abi, realization.target) && is_aggregate(mapping.kind()) {
            if let Some(coercion) = sysv::coercion(ty, realization.mappings)? {
                return Ok(CodegenResultMapping::coerced(ty, coercion));
            }
        } else if !indirect_abi_value(abi, mapping.kind(), layout, realization.target, realization.mappings) {
            return Ok(match direct_abi_coercion(abi, mapping.kind(), layout, realization.target) {
                Some(coercion) => CodegenResultMapping::coerced(ty, coercion),
                None => CodegenResultMapping::direct(ty, None, []),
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
    use std::num::{NonZeroU16, NonZeroU64};
    use std::sync::Arc;

    use bray_codegen::{
        CodeGenerator, CodeGeneratorRegistry, CodegenAbiScalar, CodegenCallableSignature, CodegenConfiguration,
        CodegenFieldLayout, CodegenIndirectParameterKind, CodegenParameterMapping, CodegenResultMapping, CodegenTarget,
        CodegenTypeKind, CodegenTypeMapping, CodegenValueAttribute,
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

                match &signature.parameters()[0] {
                    CodegenParameterMapping::Direct { coercion, .. } => {
                        assert_eq!(coercion.is_some(), sysv, "{native:?} {abi:?}");

                        if let Some(coercion) = coercion {
                            assert_eq!(
                                coercion
                                    .pieces()
                                    .iter()
                                    .map(|piece| (piece.offset_bytes, piece.scalar))
                                    .collect::<Vec<_>>(),
                                [(0, integer(64)), (8, integer(64))]
                            );
                        }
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
                        assert_eq!(coercion.is_some(), sysv)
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

        let selected = SelectedTarget::for_native(NativeTarget::X86_64LinuxGnu);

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

        let values = compilation
            .semantic_value_store()
            .expect("fixture compilation must provide its semantic value store");

        let symbols = compilation
            .symbol_graph()
            .expect("fixture compilation must build its symbol graph");

        let types = symbols
            .structures()
            .iter()
            .filter(|symbol| symbol.origin() == SymbolOrigin::Source)
            .map(|symbol| {
                named_type(values, NamedTypeSymbolId::Struct(symbol.id()))
                    .expect("fixture `named_type` call must succeed")
            })
            .collect::<Vec<_>>();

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
