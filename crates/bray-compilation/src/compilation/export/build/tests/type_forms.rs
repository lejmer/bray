use super::fixtures::compilation;
use bray_compiler_known::ImplementationHook;
use bray_ir::MirUnitKey;

#[test]
fn type_forms_compare_through_their_parts() {
    let program = r#"
        module app;

        func same<T>(pos left: &T, pos right: &T) -> bool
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

            assert(first != second);
            assert(first < second);
            assert(left < right);
            assert(left[..] != right[..]);
            assert(same<u32?>(&first, &second) == false);
            assert(same<[u8; 2]>(&left, &right) == false);
            assert(same<&u8>(&near, &far) == false);
        }
    "#;

    let compilation = compilation(program);

    assert!(
        compilation.check_diagnostics().is_empty(),
        "{:#?}",
        compilation.check_diagnostics()
    );

    let symbols = compilation.available_compiler_known_symbols();

    // Each comparison of a type form reaches code generation with a valid body: `equals` of the nullable, array, slice and
    // borrow, and `compare` of the nullable and array.
    let bodies = compilation
        .codegen_instance_count_for_test(|key| {
            matches!(key, MirUnitKey::CompilerProvidedCallable(definition)
                if symbols
                    .symbol_implementation(definition.symbol())
                    .is_some_and(ImplementationHook::is_type_form_comparison))
        })
        .expect("the program must reach code generation");

    assert_eq!(bodies, 6);
}
