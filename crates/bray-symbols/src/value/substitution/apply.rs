use super::context::{Substitution, SubstitutionMap};

use crate::value::{
    ConstantTermData, ConstantTermId, ConstantValueId, GenericArgument, GenericSubstitutionId, SemanticValueStore,
    SemanticValueStoreError, TypeData, TypeId,
};
use crate::{
    ConstraintChoice, GenericParameterSymbolId, GenericSubstitutionData, IdMap, SatisfiedConstraint, SemanticValue,
    SymbolIds,
};

impl SemanticValueStore {
    /// Applies one generic substitution throughout a canonical semantic type.
    pub fn substitute_type(
        &self,
        ty: TypeId,
        substitution: GenericSubstitutionId,
    ) -> Result<TypeId, SemanticValueStoreError> {
        let substitution = self.generic_substitution_data(substitution);

        SubstitutionMap::new(self, &Substitution::Generic(substitution)).ty(&ty)
    }

    /// Applies one generic substitution throughout a canonical constant term.
    pub fn substitute_constant_term(
        &self,
        term: ConstantTermId,
        substitution: GenericSubstitutionId,
    ) -> Result<ConstantTermId, SemanticValueStoreError> {
        let substitution = self.generic_substitution_data(substitution);

        SubstitutionMap::new(self, &Substitution::Generic(substitution)).constant_term(&term)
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

        SubstitutionMap::new(self, &Substitution::Generic(substitution)).substitution(&nested)
    }

    /// Applies one generic substitution to an exact callable instance.
    pub fn substitute_callable_instance(
        &self,
        callable: crate::value::CallableInstanceId,
        substitution: GenericSubstitutionId,
    ) -> Result<crate::value::CallableInstanceId, SemanticValueStoreError> {
        let substitution = self.generic_substitution_data(substitution);

        SubstitutionMap::new(self, &Substitution::Generic(substitution)).callable_instance(&callable)
    }

    /// Applies one generic substitution to an exact implementation witness.
    pub fn substitute_implementation_instance(
        &self,
        implementation: crate::value::ImplementationInstanceId,
        substitution: GenericSubstitutionId,
    ) -> Result<crate::value::ImplementationInstanceId, SemanticValueStoreError> {
        let substitution = self.generic_substitution_data(substitution);

        SubstitutionMap::new(self, &Substitution::Generic(substitution)).implementation_instance(&implementation)
    }

    /// Applies one generic substitution throughout a trait application.
    pub fn substitute_trait_application(
        &self,
        application: crate::value::TraitApplicationId,
        substitution: GenericSubstitutionId,
    ) -> Result<crate::value::TraitApplicationId, SemanticValueStoreError> {
        let substitution = self.generic_substitution_data(substitution);

        SubstitutionMap::new(self, &Substitution::Generic(substitution)).trait_application(&application)
    }

    /// Replaces the choices that refer to constraints for which `outer` has arguments.
    pub(super) fn substitute_choices(
        &self,
        choices: &[SatisfiedConstraint],
        outer: &GenericSubstitutionData,
    ) -> Vec<SatisfiedConstraint> {
        choices
            .iter()
            .filter_map(|satisfied| {
                let choice = match satisfied.choice() {
                    ConstraintChoice::Implementation { implementation, nested } => ConstraintChoice::Implementation {
                        implementation: *implementation,
                        nested: self.substitute_choices(nested, outer).into(),
                    },
                    ConstraintChoice::Constraint { constraint, parameter } => match outer.choice(constraint) {
                        // The nested choices are shared.
                        Some(choice) => choice.clone(),
                        // Without a stated choice, the package that supplies the argument selects the implementation.
                        None if self.replaces_parameter(outer, *parameter) => return None,
                        None => satisfied.choice().clone(),
                    },
                };

                Some(SatisfiedConstraint::new(*satisfied.constraint(), choice))
            })
            .collect()
    }

    /// Whether a substitution has an argument for a parameter other than the parameter itself.
    fn replaces_parameter(&self, substitution: &GenericSubstitutionData, parameter: GenericParameterSymbolId) -> bool {
        match (substitution.argument_for(parameter), parameter) {
            (None, _) => false,
            (Some(GenericArgument::Type(ty)), GenericParameterSymbolId::Type(parameter)) => {
                *self.type_data(ty) != TypeData::TypeParameter(parameter)
            }
            (Some(GenericArgument::Constant(term)), GenericParameterSymbolId::Const(parameter)) => {
                *self.constant_term_data(term) != ConstantTermData::Parameter(parameter)
            }
            (Some(argument), parameter) => {
                panic!("an argument has the kind of its parameter: {argument:?}, {parameter:?}")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::{
        AnySymbolId, CallableAbi, CallableConstness, CallableTrust, FunctionSymbolId, GenericConstParameterSymbolId,
        GenericOwnerId, GenericParameterSymbolId, GenericTypeParameterSymbolId, SymbolId,
    };
    use crate::{
        CallableExecution, CallableTypeData, ConstantTermData, ConstantValueData, ConstantValueKind, GenericArgument,
        GenericSubstitutionData, GenericSubstitutionId, SemanticValueStore, TypeData,
    };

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
        GenericSubstitutionId,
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

        let substitution = store
            .intern_generic_substitution(substitution)
            .unwrap_or_else(|error| panic!("substitution interning failed: {error:?}"));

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
            .substitute_constant_term(conversion, substitution)
            .unwrap_or_else(|error| panic!("constant substitution failed: {error:?}"));

        let substituted = store.constant_term_data(substituted);

        assert_eq!(
            substituted,
            &ConstantTermData::Conversion { operand: target_const, target: target_type }
        );
    }

    #[test]
    fn substitutions_reach_the_conditions_of_both_callable_phases() {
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

        let requirement =
            |term| crate::PredicateSemanticSummary::new().with_condition(Some(term), crate::PredicateDomain::Value);

        let result = store
            .intern_type(TypeData::Error)
            .unwrap_or_else(|error| panic!("callable result interning failed: {error:?}"));

        let phases = |term| {
            let behaviors = crate::CallablePhaseBehaviors::empty(CallableExecution::Asynchronous)
                .with_predicates([requirement(term)], []);

            CallableTypeData::new(
                [],
                result,
                CallableConstness::Runtime,
                CallableTrust::Safe,
                CallableAbi::Bray,
                CallableExecution::Asynchronous,
            )
            .with_phase_behaviors(behaviors)
        };

        let subject = store
            .intern_type(TypeData::Callable(phases(source_term)))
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

        assert_eq!(substituted, &TypeData::Callable(phases(target_term)));
    }
}
