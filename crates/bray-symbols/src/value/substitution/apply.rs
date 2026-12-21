use super::context::{Substitution, SubstitutionMap};

use crate::value::{
    ConstantTermData, ConstantTermId, ConstantValueData, ConstantValueId, ConstantValueKind, GenericArgument,
    GenericSubstitutionId, SemanticValueStore, SemanticValueStoreError, TargetSizedIntegerType, TypeData, TypeId,
};
use crate::{
    GenericOwnerId, GenericParameterSymbolId, GenericSubstitutionData, IdMap, SelfTypeContext, SemanticValue,
    StaticReferenceSelection, SymbolIds,
};

impl SemanticValueStore {
    /// Applies one generic substitution throughout a canonical semantic type.
    pub fn substitute_type(
        &self,
        ty: TypeId,
        substitution: GenericSubstitutionId,
    ) -> Result<TypeId, SemanticValueStoreError> {
        let substitution = self.generic_substitution_data(substitution);

        self.substitute_type_data(ty, &Substitution::Generic(substitution))
    }

    /// Applies one generic substitution throughout a canonical constant term.
    pub fn substitute_constant_term(
        &self,
        term: ConstantTermId,
        substitution: GenericSubstitutionId,
    ) -> Result<ConstantTermId, SemanticValueStoreError> {
        let substitution = self.generic_substitution_data(substitution);

        self.substitute_constant_term_data(term, &Substitution::Generic(substitution))
    }

    /// Replaces every target-sized integer literal in a value, nested ones included, with a value of the selected
    /// target's `isize` or `usize` type.
    pub fn realize_target_integers<T: SemanticValue<SymbolIds>>(
        &self,
        value: &T,
        isize: TypeId,
        usize: TypeId,
    ) -> Result<T::Mapped<SymbolIds>, SemanticValueStoreError> {
        self.substitute_value_data(value, &Substitution::TargetIntegers { isize, usize })
    }

    /// Applies one generic substitution throughout a materializable constant value.
    pub fn substitute_constant_value(
        &self,
        value: ConstantValueId,
        substitution: GenericSubstitutionId,
    ) -> Result<ConstantValueId, SemanticValueStoreError> {
        let substitution = self.generic_substitution_data(substitution);

        SubstitutionMap::new(self, &Substitution::Generic(substitution)).constant_value(&value)
    }

    /// Applies one generic substitution throughout another generic substitution.
    pub fn substitute_generic_substitution(
        &self,
        nested: GenericSubstitutionId,
        substitution: GenericSubstitutionId,
    ) -> Result<GenericSubstitutionId, SemanticValueStoreError> {
        let substitution = self.generic_substitution_data(substitution);

        self.substitute_generic_substitution_data(nested, &Substitution::Generic(substitution))
    }

    /// Applies one generic substitution to an exact callable instance.
    pub fn substitute_callable_instance(
        &self,
        callable: crate::value::CallableInstanceId,
        substitution: GenericSubstitutionId,
    ) -> Result<crate::value::CallableInstanceId, SemanticValueStoreError> {
        let substitution = self.generic_substitution_data(substitution);

        self.substitute_callable_instance_data(callable, &Substitution::Generic(substitution))
    }

    /// Applies one generic substitution to an exact implementation witness.
    pub fn substitute_implementation_instance(
        &self,
        implementation: crate::value::ImplementationInstanceId,
        substitution: GenericSubstitutionId,
    ) -> Result<crate::value::ImplementationInstanceId, SemanticValueStoreError> {
        let substitution = self.generic_substitution_data(substitution);

        self.substitute_implementation_instance_data(implementation, &Substitution::Generic(substitution))
    }

    /// Applies one generic substitution throughout a trait application.
    pub fn substitute_trait_application(
        &self,
        application: crate::value::TraitApplicationId,
        substitution: GenericSubstitutionId,
    ) -> Result<crate::value::TraitApplicationId, SemanticValueStoreError> {
        let substitution = self.generic_substitution_data(substitution);

        self.substitute_trait_application_data(application, &Substitution::Generic(substitution))
    }

    pub(super) fn substitute_trait_application_data(
        &self,
        application: crate::value::TraitApplicationId,
        substitution: &Substitution<'_>,
    ) -> Result<crate::value::TraitApplicationId, SemanticValueStoreError> {
        let application = self.substitute_value_data(self.trait_application_data(application), substitution)?;

        self.intern_trait_application(application)
    }

    pub(in crate::value) fn substitute_type_data(
        &self,
        ty: TypeId,
        substitution: &Substitution<'_>,
    ) -> Result<TypeId, SemanticValueStoreError> {
        if let Some(replacement) = substitution.type_replacement(ty)
            && replacement != ty
        {
            return Ok(replacement);
        }

        let data = self.type_data(ty);

        if let TypeData::TypeParameter(parameter) = data
            && let Some(GenericArgument::Type(argument)) =
                substitution.argument_for(GenericParameterSymbolId::Type(*parameter))
        {
            return Ok(argument);
        }

        if let TypeData::ContextualSelf(context) = data
            && let Some((replaced, subject)) = substitution.generic().and_then(GenericSubstitutionData::contextual_self)
            && replaced == *context
        {
            return Ok(subject);
        }

        // A type's own members see its contextual `Self` as the substituted type.
        if let TypeData::ContextualSelf(SelfTypeContext::NamedType(definition)) = data
            && let Some(generic) = substitution.generic()
            && Some(generic.owner()) == GenericOwnerId::try_new(definition.into_any())
        {
            return self.intern_type(TypeData::Named {
                definition: *definition,
                substitution: self.intern_generic_substitution(generic.clone())?,
            });
        }

        let substituted = self.substitute_value_data(data, substitution)?;

        if substituted == *data {
            return Ok(ty);
        }

        let ty = self.intern_type(substituted)?;

        Ok(substitution.type_replacement(ty).unwrap_or(ty))
    }

    pub(in crate::value) fn substitute_generic_substitution_data(
        &self,
        nested: GenericSubstitutionId,
        substitution: &Substitution<'_>,
    ) -> Result<GenericSubstitutionId, SemanticValueStoreError> {
        let nested = self.substitute_value_data(self.generic_substitution_data(nested), substitution)?;

        self.intern_generic_substitution(nested)
    }

    pub(in crate::value) fn substitute_constant_term_data(
        &self,
        term: ConstantTermId,
        substitution: &Substitution<'_>,
    ) -> Result<ConstantTermId, SemanticValueStoreError> {
        let data = self.constant_term_data(term);

        if let ConstantTermData::Parameter(parameter) = data
            && let Some(GenericArgument::Constant(argument)) =
                substitution.argument_for(GenericParameterSymbolId::Const(*parameter))
        {
            return Ok(argument);
        }

        if let ConstantTermData::IntegerLiteral { ty, value } = data
            && let Substitution::TargetIntegers { isize, usize } = substitution
        {
            let ty = match ty {
                TargetSizedIntegerType::Isize => *isize,
                TargetSizedIntegerType::Usize => *usize,
            };

            let value =
                self.intern_constant_value(ConstantValueData::new(ty, ConstantValueKind::Integer(value.clone())))?;

            return self.intern_constant_term(ConstantTermData::Value(value));
        }

        let substituted = self.substitute_value_data(data, substitution)?;

        self.intern_constant_term(substituted)
    }

    pub(in crate::value) fn substitute_static_reference(
        &self,
        selection: &StaticReferenceSelection,
        substitution: &Substitution<'_>,
    ) -> Result<StaticReferenceSelection, SemanticValueStoreError> {
        if selection.closed_instance().is_some() {
            return Ok(selection.clone());
        }

        let instance = self.substitute_value_data(selection.instance(), substitution)?;

        Ok(match self.substitution_is_concrete(instance.substitution()) {
            true => StaticReferenceSelection::closed(instance),
            false => StaticReferenceSelection::open(instance),
        })
    }

    pub(super) fn substitute_callable_instance_data(
        &self,
        callable: crate::value::CallableInstanceId,
        substitution: &Substitution<'_>,
    ) -> Result<crate::value::CallableInstanceId, SemanticValueStoreError> {
        let callable = self.substitute_value_data(self.callable_instance_data(callable), substitution)?;

        self.intern_callable_instance(callable)
    }

    pub(super) fn substitute_implementation_instance_data(
        &self,
        implementation: crate::value::ImplementationInstanceId,
        substitution: &Substitution<'_>,
    ) -> Result<crate::value::ImplementationInstanceId, SemanticValueStoreError> {
        let implementation =
            self.substitute_value_data(self.implementation_instance_data(implementation), substitution)?;

        self.intern_implementation_instance(implementation)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::{
        AnySymbolId, CallableAbi, CallableConstness, CallableTrust, DependencyRequirementKind, FunctionSymbolId,
        GenericConstParameterSymbolId, GenericOwnerId, GenericParameterSymbolId, GenericTypeParameterSymbolId,
        SymbolId, SymbolOrdinal,
    };
    use crate::{
        CallableDependencyContracts, CallableTypeData, ConstantTermData, ConstantValueData, ConstantValueKind,
        DependencyContractTemplateData, DependencyGuard, DependencyProjection, DependencyRequirement,
        DependencySubject, DependencySubjectRoot, GenericArgument, GenericSubstitutionData, SemanticValueStore,
        TypeData,
    };

    #[test]
    fn dependency_parameter_occurrences_include_types_nested_in_constants() {
        let store = SemanticValueStore::try_new().expect("fixture semantic value store must be valid");

        let ty_parameter = GenericTypeParameterSymbolId::from_symbol_id(SymbolId::new(2));
        let unused = GenericTypeParameterSymbolId::from_symbol_id(SymbolId::new(3));
        let count = GenericConstParameterSymbolId::from_symbol_id(SymbolId::new(4));

        let owner = GenericOwnerId::try_new(AnySymbolId::from(FunctionSymbolId::from_symbol_id(SymbolId::new(1))))
            .expect("fixture generic owner id must be valid");

        let ty = store
            .intern_type(TypeData::TypeParameter(ty_parameter))
            .expect("fixture type must be interned");

        let value = store
            .intern_constant_value(ConstantValueData::new(ty, ConstantValueKind::Error))
            .expect("fixture constant value must be interned");

        let value = store
            .intern_constant_term(ConstantTermData::Value(value))
            .expect("fixture constant term must be interned");

        let count_term = store
            .intern_constant_term(ConstantTermData::Parameter(count))
            .expect("fixture constant term must be interned");

        let template = store
            .intern_dependency_contract_template(DependencyContractTemplateData::new([DependencyRequirement::guarded(
                DependencyGuard::NullablePresent(DependencySubject::root(DependencySubjectRoot::Receiver)),
                [DependencyRequirement::direct(
                    DependencySubject::new(
                        DependencySubjectRoot::Parameter(SymbolOrdinal::new(0)),
                        [
                            DependencyProjection::Element(value),
                            DependencyProjection::Element(count_term),
                        ],
                    ),
                    DependencyRequirementKind::ValueDependencies,
                )],
            )]))
            .expect("fixture dependency contract must be interned");

        for (parameter, expected) in [
            (GenericParameterSymbolId::Type(ty_parameter), true),
            (GenericParameterSymbolId::Const(count), true),
            (GenericParameterSymbolId::Type(unused), false),
        ] {
            assert_eq!(
                store
                    .dependency_contract_uses_parameter(template, owner, parameter)
                    .expect("fixture `dependency_contract_uses_parameter` call must succeed"),
                expected
            );
        }
    }

    #[test]
    fn substitutions_apply_to_types_retained_by_constant_values() {
        let store =
            SemanticValueStore::try_new().unwrap_or_else(|error| panic!("semantic store creation failed: {error:?}"));

        let parameter = GenericTypeParameterSymbolId::from_symbol_id(SymbolId::new(2));

        let source_type = store
            .intern_type(TypeData::TypeParameter(parameter))
            .unwrap_or_else(|error| panic!("source type interning failed: {error:?}"));

        let target_type = store
            .intern_type(TypeData::Tuple(Arc::from([])))
            .unwrap_or_else(|error| panic!("target type interning failed: {error:?}"));

        let value = store
            .intern_constant_value(ConstantValueData::new(source_type, ConstantValueKind::Error))
            .unwrap_or_else(|error| panic!("constant value interning failed: {error:?}"));

        let term = store
            .intern_constant_term(ConstantTermData::Value(value))
            .unwrap_or_else(|error| panic!("constant term interning failed: {error:?}"));

        let owner = GenericOwnerId::try_new(AnySymbolId::from(FunctionSymbolId::from_symbol_id(SymbolId::new(1))))
            .unwrap_or_else(|| panic!("function must support generic substitutions"));

        let substitution = GenericSubstitutionData::try_new(
            owner,
            [GenericParameterSymbolId::Type(parameter)],
            [GenericArgument::Type(target_type)],
        )
        .unwrap_or_else(|error| panic!("substitution construction failed: {error:?}"));

        let substitution = store
            .intern_generic_substitution(substitution)
            .unwrap_or_else(|error| panic!("substitution interning failed: {error:?}"));

        let term = store
            .substitute_constant_term(term, substitution)
            .unwrap_or_else(|error| panic!("constant substitution failed: {error:?}"));

        let term = store.constant_term_data(term);

        let ConstantTermData::Value(value) = term else {
            panic!("substituted term must remain a value");
        };

        let value = store.constant_value_data(*value);

        assert_eq!(value.ty(), target_type);
        assert_eq!(value.kind(), &ConstantValueKind::Error);
    }

    fn open_type_and_constant_substitution(
        store: &SemanticValueStore,
    ) -> (
        GenericSubstitutionData,
        (crate::TypeId, crate::ConstantTermId),
        (crate::TypeId, crate::ConstantTermId),
    ) {
        let source_type_parameter = GenericTypeParameterSymbolId::from_symbol_id(SymbolId::new(2));

        let source_const_parameter = GenericConstParameterSymbolId::from_symbol_id(SymbolId::new(3));

        let target_type_parameter = GenericTypeParameterSymbolId::from_symbol_id(SymbolId::new(4));

        let target_const_parameter = GenericConstParameterSymbolId::from_symbol_id(SymbolId::new(5));

        let source_type = store
            .intern_type(TypeData::TypeParameter(source_type_parameter))
            .unwrap_or_else(|error| panic!("source type interning failed: {error:?}"));

        let source_const = store
            .intern_constant_term(ConstantTermData::Parameter(source_const_parameter))
            .unwrap_or_else(|error| panic!("source constant interning failed: {error:?}"));

        let target_type = store
            .intern_type(TypeData::TypeParameter(target_type_parameter))
            .unwrap_or_else(|error| panic!("target type interning failed: {error:?}"));

        let target_const = store
            .intern_constant_term(ConstantTermData::Parameter(target_const_parameter))
            .unwrap_or_else(|error| panic!("target constant interning failed: {error:?}"));

        let function = AnySymbolId::from(FunctionSymbolId::from_symbol_id(SymbolId::new(1)));

        let owner =
            GenericOwnerId::try_new(function).unwrap_or_else(|| panic!("function must support generic substitutions"));

        let substitution = GenericSubstitutionData::try_new(
            owner,
            [
                GenericParameterSymbolId::Type(source_type_parameter),
                GenericParameterSymbolId::Const(source_const_parameter),
            ],
            [
                GenericArgument::Type(target_type),
                GenericArgument::Constant(target_const),
            ],
        )
        .unwrap_or_else(|error| panic!("substitution construction failed: {error:?}"));

        (substitution, (source_type, source_const), (target_type, target_const))
    }

    #[test]
    fn substitutions_apply_type_and_constant_arguments_through_arrays() {
        let store =
            SemanticValueStore::try_new().unwrap_or_else(|error| panic!("semantic store creation failed: {error:?}"));

        let (substitution, (source_type, source_const), (target_type, target_const)) =
            open_type_and_constant_substitution(&store);

        let subject = store
            .intern_type(TypeData::Array { element: source_type, length: source_const })
            .unwrap_or_else(|error| panic!("subject type interning failed: {error:?}"));

        let substitution = store
            .intern_generic_substitution(substitution)
            .unwrap_or_else(|error| panic!("substitution interning failed: {error:?}"));

        let substituted = store
            .substitute_type(subject, substitution)
            .unwrap_or_else(|error| panic!("type substitution failed: {error:?}"));

        let substituted = store.type_data(substituted);

        assert_eq!(substituted, &TypeData::Array { element: target_type, length: target_const });
    }

    #[test]
    fn target_integers_become_values_of_the_target_type_in_nested_types() {
        let store =
            SemanticValueStore::try_new().unwrap_or_else(|error| panic!("semantic store creation failed: {error:?}"));

        let intern_type = |data| {
            store
                .intern_type(data)
                .unwrap_or_else(|error| panic!("type interning failed: {error:?}"))
        };

        let intern_term = |data| {
            store
                .intern_constant_term(data)
                .unwrap_or_else(|error| panic!("constant term interning failed: {error:?}"))
        };

        let element = intern_type(TypeData::Tuple(Arc::from([])));
        let isize = intern_type(TypeData::Tuple(Arc::from([element])));
        let usize = intern_type(TypeData::Tuple(Arc::from([element, element])));

        let literal = |length| {
            intern_term(ConstantTermData::IntegerLiteral {
                ty: crate::TargetSizedIntegerType::Usize,
                value: crate::IntegerConstant::from_u64(length),
            })
        };

        let value = |length| {
            let value = store
                .intern_constant_value(ConstantValueData::new(
                    usize,
                    ConstantValueKind::Integer(crate::IntegerConstant::from_u64(length)),
                ))
                .unwrap_or_else(|error| panic!("constant value interning failed: {error:?}"));

            intern_term(ConstantTermData::Value(value))
        };

        // `[[(); 2]; 3]` spelled with literals and with values.
        let inner = intern_type(TypeData::Array { element, length: literal(2) });
        let written = TypeData::Array { element: inner, length: literal(3) };

        let inner = intern_type(TypeData::Array { element, length: value(2) });
        let evaluated = TypeData::Array { element: inner, length: value(3) };

        let realized = store
            .realize_target_integers(&written, isize, usize)
            .unwrap_or_else(|error| panic!("target integer realization failed: {error:?}"));

        assert_eq!(realized, evaluated);
    }

    #[test]
    fn substitutions_apply_to_open_scalar_conversions() {
        let store =
            SemanticValueStore::try_new().unwrap_or_else(|error| panic!("semantic store creation failed: {error:?}"));

        let (substitution, (source_type, source_const), (target_type, target_const)) =
            open_type_and_constant_substitution(&store);

        let conversion = store
            .intern_constant_term(ConstantTermData::Conversion { operand: source_const, target: source_type })
            .unwrap_or_else(|error| panic!("conversion interning failed: {error:?}"));

        let substituted = store
            .substitute_constant_term_data(conversion, &super::Substitution::Generic(&substitution))
            .unwrap_or_else(|error| panic!("constant substitution failed: {error:?}"));

        let substituted = store.constant_term_data(substituted);

        assert_eq!(
            substituted,
            &ConstantTermData::Conversion { operand: target_const, target: target_type }
        );
    }

    #[test]
    fn substitutions_apply_constant_arguments_through_callable_dependency_contracts() {
        let store =
            SemanticValueStore::try_new().unwrap_or_else(|error| panic!("semantic store creation failed: {error:?}"));

        let source_parameter = GenericConstParameterSymbolId::from_symbol_id(SymbolId::new(2));
        let target_parameter = GenericConstParameterSymbolId::from_symbol_id(SymbolId::new(3));

        let source_term = store
            .intern_constant_term(ConstantTermData::Parameter(source_parameter))
            .unwrap_or_else(|error| panic!("source constant interning failed: {error:?}"));

        let target_term = store
            .intern_constant_term(ConstantTermData::Parameter(target_parameter))
            .unwrap_or_else(|error| panic!("target constant interning failed: {error:?}"));

        let source_subject = DependencySubject::new(
            DependencySubjectRoot::Parameter(SymbolOrdinal::new(0)),
            [DependencyProjection::Element(source_term)],
        );

        let target_subject = DependencySubject::new(
            DependencySubjectRoot::Parameter(SymbolOrdinal::new(0)),
            [DependencyProjection::Element(target_term)],
        );

        let projected_reference = |index| {
            crate::DependencyBorrowRelation::new(
                Some(DependencySubject::root(DependencySubjectRoot::Parameter(SymbolOrdinal::new(0)))),
                DependencySubject::root(DependencySubjectRoot::Result),
                crate::DependencyReferenceKind::Borrow,
            )
            .with_target_projections([DependencyProjection::Element(index)])
            .with_exactness(false)
        };

        let stored_value = |index| {
            let source = DependencySubject::new(
                DependencySubjectRoot::Parameter(SymbolOrdinal::new(0)),
                [DependencyProjection::Element(index)],
            );

            crate::DependencyStoredValue::new(
                crate::DependencyStoredValuePath::new(
                    DependencySubject::new(DependencySubjectRoot::Result, [DependencyProjection::Element(index)]),
                    1,
                ),
                [
                    crate::DependencyStoredValuePath::new(source.clone(), 0),
                    crate::DependencyStoredValuePath::new(source, 1),
                ],
                true,
            )
        };

        let invocation = store
            .intern_dependency_contract_template(
                DependencyContractTemplateData::new([DependencyRequirement::direct(
                    source_subject.clone(),
                    DependencyRequirementKind::StorageAlive,
                )])
                .with_captured_values([crate::CapturedValueOutcome::new(None, [])
                    .with_storage([projected_reference(source_term)], [stored_value(source_term)])]),
            )
            .unwrap_or_else(|error| panic!("invocation contract interning failed: {error:?}"));

        let deferred = store
            .intern_dependency_contract_template(DependencyContractTemplateData::new([DependencyRequirement::guarded(
                DependencyGuard::NullablePresent(source_subject),
                [DependencyRequirement::direct(
                    DependencySubject::root(DependencySubjectRoot::Result),
                    DependencyRequirementKind::StorageInitialized,
                )],
            )]))
            .unwrap_or_else(|error| panic!("deferred contract interning failed: {error:?}"));

        let result = store
            .intern_type(TypeData::Error)
            .unwrap_or_else(|error| panic!("callable result interning failed: {error:?}"));

        let subject = store
            .intern_type(TypeData::Callable(CallableTypeData::new(
                [],
                result,
                CallableConstness::Runtime,
                CallableTrust::Safe,
                CallableAbi::Bray,
                CallableDependencyContracts::asynchronous(invocation, deferred),
            )))
            .unwrap_or_else(|error| panic!("callable type interning failed: {error:?}"));

        let function = AnySymbolId::from(FunctionSymbolId::from_symbol_id(SymbolId::new(1)));

        let owner =
            GenericOwnerId::try_new(function).unwrap_or_else(|| panic!("function must support generic substitutions"));

        let substitution = GenericSubstitutionData::try_new(
            owner,
            [GenericParameterSymbolId::Const(source_parameter)],
            [GenericArgument::Constant(target_term)],
        )
        .unwrap_or_else(|error| panic!("substitution construction failed: {error:?}"));

        let substitution = store
            .intern_generic_substitution(substitution)
            .unwrap_or_else(|error| panic!("substitution interning failed: {error:?}"));

        let substituted = store
            .substitute_type(subject, substitution)
            .unwrap_or_else(|error| panic!("type substitution failed: {error:?}"));

        let substituted = store.type_data(substituted);

        let TypeData::Callable(callable) = substituted else {
            panic!("substituted type must remain callable");
        };

        let contracts = callable.dependency_contracts();
        let invocation = store.dependency_contract_template_data(contracts.invocation());

        let deferred = contracts
            .deferred_execution()
            .unwrap_or_else(|| panic!("substituted callable must remain asynchronous"));

        let deferred = store.dependency_contract_template_data(deferred);

        assert_eq!(
            invocation,
            &DependencyContractTemplateData::new([DependencyRequirement::direct(
                target_subject.clone(),
                DependencyRequirementKind::StorageAlive,
            )])
            .with_captured_values([crate::CapturedValueOutcome::new(None, [])
                .with_storage([projected_reference(target_term)], [stored_value(target_term)])])
        );

        assert_eq!(
            deferred,
            &DependencyContractTemplateData::new([DependencyRequirement::guarded(
                DependencyGuard::NullablePresent(target_subject),
                [DependencyRequirement::direct(
                    DependencySubject::root(DependencySubjectRoot::Result),
                    DependencyRequirementKind::StorageInitialized,
                )],
            )])
        );
    }
}
