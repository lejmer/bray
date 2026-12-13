use super::{execution_condition_from_term, execution_condition_term};
use crate::execution_guarantees::ExecutionCondition;
use crate::test_support::{TestCheckerContext, callable_instance, empty_substitution, semantic_values};
use bray_bound_tree::BoundReferenceTarget;
use bray_symbols::{
    CallImplementation, CallableParameterSymbolId, FunctionSymbolId, ImplementationInstanceData,
    ImplementationSymbolId, SymbolId, UnnamedTraitImplementationSymbolId,
};

#[test]
fn portable_descriptor_calls_keep_their_observation_after_substitution() {
    let values = semantic_values();
    let context = TestCheckerContext::new(false);

    let boolean_type = crate::representation::representation_type_for_context(
        &context,
        bray_compiler_known::RepresentationRole::ScalarBool,
    );

    let parameter = BoundReferenceTarget::Surface(CallableParameterSymbolId::from_symbol_id(SymbolId::new(904)).into());

    let callable = callable_instance(FunctionSymbolId::from_symbol_id(SymbolId::new(905)).into());

    let condition = ExecutionCondition::call(
        callable,
        None,
        [],
        vec![
            ExecutionCondition::new(crate::ExecutionConditionKind::Input(parameter.into()))
                .descriptor(crate::execution_guarantees::ExecutionDescriptorKind::Reference),
        ],
        None,
    );

    let term = execution_condition_term(values, &condition, &[parameter], boolean_type)
        .expect("descriptor call encodes")
        .expect("descriptor call is portable");

    let decoded = execution_condition_from_term(values, term, &[parameter]).expect("descriptor call decodes");

    assert_eq!(decoded, condition);

    let owner = ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::argument(
        bray_symbols::SymbolOrdinal::new(0),
    )));

    let actual = ExecutionCondition::reference_value(owner.clone().borrowed(), ExecutionCondition::unknown());

    let substituted = decoded.substitute(&|_| actual.clone(), &ExecutionCondition::unknown());

    assert_eq!(
        substituted,
        ExecutionCondition::call(
            callable,
            None,
            [],
            vec![owner.descriptor(crate::execution_guarantees::ExecutionDescriptorKind::Reference)],
            None
        )
    );

    let raw = ExecutionCondition::new(crate::ExecutionConditionKind::Input(parameter.into()))
        .descriptor(crate::execution_guarantees::ExecutionDescriptorKind::Value);

    let term = execution_condition_term(values, &raw, &[parameter], boolean_type)
        .expect("raw descriptor encodes")
        .expect("raw descriptor is portable");

    let decoded = execution_condition_from_term(values, term, &[parameter]).expect("raw descriptor decodes");

    assert_eq!(decoded, raw);

    assert_eq!(
        decoded.substitute(&|_| actual.clone(), &ExecutionCondition::unknown(),),
        ExecutionCondition::unknown(),
        "a known view descriptor cannot invent the unknown raw pointer stored through it"
    );
}

#[test]
fn portable_calls_preserve_witness_choices_and_argument_substitution() {
    let values = semantic_values();
    let context = TestCheckerContext::new(false);

    let boolean_type = crate::representation::representation_type_for_context(
        &context,
        bray_compiler_known::RepresentationRole::ScalarBool,
    );

    let callable = callable_instance(FunctionSymbolId::from_symbol_id(SymbolId::new(900)).into());

    let witnesses = [901, 902].map(|ordinal| {
        let definition = ImplementationSymbolId::UnnamedTrait(UnnamedTraitImplementationSymbolId::from_symbol_id(
            SymbolId::new(ordinal),
        ));

        values
            .intern_implementation_instance(ImplementationInstanceData::new(
                definition,
                empty_substitution(definition.into_any()),
            ))
            .expect("checked implementation belongs to this semantic store")
    });

    let selected = Some(CallImplementation::Selected(witnesses[0]));

    let parameter = BoundReferenceTarget::Surface(CallableParameterSymbolId::from_symbol_id(SymbolId::new(903)).into());

    let argument = ExecutionCondition::new(crate::ExecutionConditionKind::Input(parameter.into()));

    let condition = ExecutionCondition::call(callable, selected, [witnesses[1]], vec![argument.clone()], None);

    let other = ExecutionCondition::call(callable, selected, [witnesses[0]], vec![argument], None);

    assert_ne!(condition, other);

    let term = execution_condition_term(values, &condition, &[parameter], boolean_type)
        .expect("portable call encodes")
        .expect("checked call is portable");

    let decoded = execution_condition_from_term(values, term, &[parameter]).expect("portable call decodes");

    assert_eq!(decoded, condition);

    let substituted = decoded.substitute(&|_| ExecutionCondition::boolean(true), &ExecutionCondition::unknown());

    let expected = ExecutionCondition::call(
        callable,
        selected,
        [witnesses[1]],
        vec![ExecutionCondition::boolean(true)],
        None,
    );

    assert_eq!(substituted, expected);

    let reference_type = values
        .intern_type(bray_symbols::TypeData::Borrow {
            kind: bray_symbols::BorrowKind::Shared,
            target: boolean_type,
        })
        .expect("checked borrowed result type");

    let borrowed = ExecutionCondition::call(
        callable,
        selected,
        [witnesses[1]],
        vec![ExecutionCondition::new(
            crate::ExecutionConditionKind::Input(parameter.into()),
        )],
        Some(crate::execution_guarantees::ExecutionCallResult::new(values, reference_type)),
    )
    .borrowed();

    let term = execution_condition_term(values, &borrowed, &[parameter], boolean_type)
        .expect("typed reference computation encodes")
        .expect("typed reference computation is portable");

    assert_eq!(
        execution_condition_from_term(values, term, &[parameter]).expect("typed reference computation decodes"),
        borrowed
    );

    assert_eq!(borrowed.ownership_identity(), None);
}
