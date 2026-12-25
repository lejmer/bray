use crate::test_support::{compilation, source_function_body_key};

#[test]
fn replacement_after_complete_conditional_and_partial_moves_lowers() {
    for body in [
        "let mut value: Guard = Guard {}; value = Guard {};",
        "let mut value: Guard = Guard {}; let taken = value; value = Guard {};",
        "let mut value: Guard = Guard {}; value = value;",
        "let mut value: Guard = Guard {}; if flag { take(value); } value = Guard {};",
        "let mut value: Pair = Pair { left = Guard {}, right = Guard {} }; let taken = value.left; value = Pair { left = Guard {}, right = Guard {} };",
    ] {
        let source = format!(
            "module app; struct Guard {{ destruct() {{}} }} struct Pair {{ left: Guard; right: Guard; }} func take(pos value: Guard) {{}} func probe(pos flag: bool) {{ {body} }}"
        );

        let compilation = compilation(&source);

        assert!(
            !compilation.check_diagnostics().has_errors(),
            "{source}: {:?}",
            compilation.check_diagnostics()
        );

        let key = source_function_body_key(&compilation, "probe");

        let lowered = compilation.lowered_unit(key).expect("fixture callable must lower successfully");

        assert!(
            lowered.value().as_ref().and_then(|unit| unit.mir()).is_some(),
            "{source}: {lowered:?}"
        );
    }
}

#[test]
fn replacement_lowering_covers_borrowed_projected_and_nullable_destinations() {
    for body in [
        "slot.value = Guard {};",
        "let mut value: Guard? = Guard {}; value = none;",
        "let mut values: [Guard; 2] = [Guard {}, Guard {}]; values[index()] = Guard {};",
    ] {
        let source = format!(
            "module app; struct Guard {{ destruct() {{}} }} struct Slot {{ mut value: Guard; }} func index() -> usize {{ return 1; }} func probe(pos slot: &mut Slot) {{ {body} }}"
        );

        let compilation = compilation(&source);

        assert!(
            !compilation.check_diagnostics().has_errors(),
            "{source}: {:?}",
            compilation.check_diagnostics()
        );

        let key = source_function_body_key(&compilation, "probe");

        let lowered = compilation.lowered_unit(key).expect("fixture callable must lower successfully");

        assert!(
            lowered.value().as_ref().and_then(|unit| unit.mir()).is_some(),
            "{source}: {lowered:?}"
        );
    }
}
