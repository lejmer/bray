use super::fixtures::compilation;
use bray_compiler_known::ImplementationHook;
use bray_ir::MirUnitKey;

#[test]
fn type_forms_compare_through_their_parts() {
    let program = r#"
        module app;

        func unchanged<T>(pos left: &T, pos right: &T) -> bool
            with(T: Equatable<T>)
        {
            return left.equals(right);
        }

        func main()
        {
            let first: u32? = none;
            let second: u32? = 7;
            let left: [u8; 2] = [1, 2];
            let right: [u8; 2] = [1, 3];
            let small: u8 = 1;
            let large: u8 = 2;
            let near: &u8 = &small;
            let far: &u8 = &large;
            let low: (u8, bool) = (1, true);
            let high: (u8, bool) = (1, false);
            let limit: u32 = 7;

            assert(first != second);
            assert(first < second);
            assert(left < right);
            assert(left == [1, 2]);
            assert(left[..] != right[..]);
            assert(unchanged<u32?>(&first, &second) == false);
            assert(unchanged<[u8; 2]>(&left, &right) == false);
            assert(unchanged<&u8>(&near, &far) == false);
            assert(low > high);
            assert(unchanged<(u8, bool)>(&low, &high) == false);
            assert(first < 7);
            assert(second == limit);
        }
    "#;

    let compilation = compilation(program);

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:#?}",
        compilation.check_diagnostics()
    );

    let symbols = compilation.available_compiler_known_symbols();

    // Each comparison of a type form reaches code generation with a valid body: `equals` of the nullable, array, slice,
    // borrow and tuple, and `compare` of the nullable, array and tuple. A plain value on the right of a nullable
    // comparison becomes present and uses the same bodies. The array `equals` called directly and through `same` is one
    // body.
    let bodies = compilation
        .codegen_instance_count_for_test(|key| {
            matches!(key, MirUnitKey::CompilerProvidedCallable(definition)
                if symbols
                    .symbol_implementation(definition.symbol())
                    .is_some_and(ImplementationHook::is_type_form_comparison))
        })
        .expect("the program must reach code generation");

    assert_eq!(bodies, 8);
}

#[test]
fn boxes_compare_their_contents() {
    let program = r#"
        module app;

        func unchanged<T>(pos left: &T, pos right: &T) -> bool
            with(T: Equatable<T>)
        {
            return left.equals(right);
        }

        func main()
        {
            let low: box[Heap] u32 = box[Heap](1);
            let high: box[Heap] u32 = box[Heap](2);

            assert(low < high);
            assert(unchanged<box[Heap] u32>(&low, &high) == false);
        }
    "#;

    let target = crate::SelectedTarget::baseline();

    let request = crate::CompilationRequest::with_options(
        crate::test_support::package_identity(),
        vec![crate::test_support::source_input(program, 0)],
        crate::CompilationOptions::new(
            crate::WorkerBudget::serial(),
            bray_symbols::ProductKind::Library,
            target.clone(),
        ),
    )
    .with_dependency_interfaces([crate::test_support::runtime_standard_library_dependency(
        &target,
    )]);

    let compilation = crate::Compilation::load(request).expect("the program must load");

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:#?}",
        compilation.check_diagnostics()
    );

    let symbols = compilation.available_compiler_known_symbols();

    // The box `equals` and `compare` each reach code generation with a valid body that borrows the contents through
    // the storage policy.
    let bodies = compilation
        .codegen_instance_count_for_test(|key| {
            matches!(key, MirUnitKey::CompilerProvidedCallable(definition)
                if symbols
                    .symbol_implementation(definition.symbol())
                    .is_some_and(ImplementationHook::is_type_form_comparison))
        })
        .expect("the program must reach code generation");

    assert_eq!(bodies, 2);
}
