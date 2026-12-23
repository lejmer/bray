use std::collections::{BTreeMap, BTreeSet};

use bray_symbols::{
    CallableParameterData, ConstantTermData, ConstantTermId, GenericArgument, GenericArgumentTemplate,
    GenericConstParameterSymbolId, GenericDeclarationTemplate, GenericParameterSymbolId, GenericSubstitutionData,
    GenericSubstitutionId, GenericTypeParameterSymbolId, SemanticReference, SemanticValueStore,
    SemanticValueStoreError, TraitApplicationId, TypeData, TypeExpressionTemplate, TypeId,
};

pub(in crate::compilation::overlap) struct SemanticUnifier<'values> {
    parameters: BTreeSet<GenericParameterSymbolId>,
    type_bindings: BTreeMap<GenericTypeParameterSymbolId, TypeId>,
    constant_bindings: BTreeMap<GenericConstParameterSymbolId, ConstantTermId>,
    pub(super) values: &'values SemanticValueStore,
}

impl<'values> SemanticUnifier<'values> {
    pub(in crate::compilation::overlap) fn new(
        left: &[GenericParameterSymbolId],
        right: &[GenericParameterSymbolId],
        values: &'values SemanticValueStore,
    ) -> Self {
        Self {
            parameters: left.iter().chain(right).copied().collect(),
            type_bindings: BTreeMap::new(),
            constant_bindings: BTreeMap::new(),
            values,
        }
    }

    pub(in crate::compilation::overlap) fn types_may_overlap(&mut self, left: TypeId, right: TypeId) -> bool {
        if left == right {
            return true;
        }

        if let Some(parameter) = self.header_type_parameter(left) {
            if let Some(bound) = self.type_bindings.get(&parameter).copied() {
                return self.types_may_overlap(bound, right);
            }

            return self.bind_type_parameter(parameter, right);
        }

        if let Some(parameter) = self.header_type_parameter(right) {
            if let Some(bound) = self.type_bindings.get(&parameter).copied() {
                return self.types_may_overlap(left, bound);
            }

            return self.bind_type_parameter(parameter, left);
        }

        let left_data = self.values.type_data(left);
        let right_data = self.values.type_data(right);

        match (left_data, right_data) {
            (TypeData::Error, _) | (_, TypeData::Error) => false,
            (
                TypeData::Named {
                    definition: left_definition,
                    substitution: left_substitution,
                },
                TypeData::Named {
                    definition: right_definition,
                    substitution: right_substitution,
                },
            ) => {
                if left_definition != right_definition {
                    return false;
                }

                self.substitutions_may_overlap(*left_substitution, *right_substitution)
            }
            (
                TypeData::TypeValuedMemberProjection {
                    subject: left_subject,
                    application: left_application,
                    member: left_member,
                },
                TypeData::TypeValuedMemberProjection {
                    subject: right_subject,
                    application: right_application,
                    member: right_member,
                },
            ) => {
                if left_member != right_member || !self.types_may_overlap(*left_subject, *right_subject) {
                    return false;
                }

                self.trait_applications_may_overlap(*left_application, *right_application)
            }
            (TypeData::Tuple(left), TypeData::Tuple(right)) => self.type_lists_may_overlap(left, right),
            (
                TypeData::Array { element: left_element, length: left_length },
                TypeData::Array { element: right_element, length: right_length },
            ) => {
                if !self.types_may_overlap(*left_element, *right_element) {
                    return false;
                }

                self.constants_may_overlap(*left_length, *right_length)
            }
            (TypeData::Slice(left), TypeData::Slice(right))
            | (TypeData::Generator(left), TypeData::Generator(right))
            | (TypeData::Nullable(left), TypeData::Nullable(right)) => self.types_may_overlap(*left, *right),
            (
                TypeData::Borrow { kind: left_kind, target: left_target },
                TypeData::Borrow { kind: right_kind, target: right_target },
            ) => {
                if left_kind != right_kind {
                    return false;
                }

                self.types_may_overlap(*left_target, *right_target)
            }
            (TypeData::TraitView(left), TypeData::TraitView(right)) => {
                self.trait_applications_may_overlap(*left, *right)
            }
            (
                TypeData::OwnedIndirection { storage: left_storage, target: left_target },
                TypeData::OwnedIndirection { storage: right_storage, target: right_target },
            ) => {
                if !self.types_may_overlap(*left_storage, *right_storage) {
                    return false;
                }

                self.types_may_overlap(*left_target, *right_target)
            }
            (TypeData::Callable(left), TypeData::Callable(right)) => self.callables_may_overlap(left, right),
            _ => false,
        }
    }

    pub(in crate::compilation::overlap) fn type_templates_may_overlap(
        &mut self,
        left: &TypeExpressionTemplate,
        right: &TypeExpressionTemplate,
    ) -> bool {
        match (left, right) {
            (TypeExpressionTemplate::Resolved(left), TypeExpressionTemplate::Resolved(right)) => {
                self.types_may_overlap(*left, *right)
            }
            (
                TypeExpressionTemplate::Named {
                    definition: left_definition,
                    arguments: left_arguments,
                    ..
                },
                TypeExpressionTemplate::Named {
                    definition: right_definition,
                    arguments: right_arguments,
                    ..
                },
            ) => {
                if left_definition != right_definition || left_arguments.len() != right_arguments.len() {
                    return false;
                }

                for (left, right) in left_arguments.iter().zip(right_arguments.iter()) {
                    match (left, right) {
                        (GenericArgumentTemplate::Resolved(left), GenericArgumentTemplate::Resolved(right))
                            if left != right =>
                        {
                            return false;
                        }
                        (
                            GenericArgumentTemplate::Resolved(GenericArgument::Type(left)),
                            GenericArgumentTemplate::Type(right),
                        ) if !self.type_templates_may_overlap(&TypeExpressionTemplate::Resolved(*left), right) => {
                            return false;
                        }
                        (
                            GenericArgumentTemplate::Type(left),
                            GenericArgumentTemplate::Resolved(GenericArgument::Type(right)),
                        ) if !self.type_templates_may_overlap(left, &TypeExpressionTemplate::Resolved(*right)) => {
                            return false;
                        }
                        (GenericArgumentTemplate::Type(left), GenericArgumentTemplate::Type(right))
                            if !self.type_templates_may_overlap(left, right) =>
                        {
                            return false;
                        }
                        (GenericArgumentTemplate::Type(_), GenericArgumentTemplate::Constant(_))
                        | (GenericArgumentTemplate::Constant(_), GenericArgumentTemplate::Type(_))
                        | (
                            GenericArgumentTemplate::Resolved(GenericArgument::Type(_)),
                            GenericArgumentTemplate::Constant(_),
                        )
                        | (
                            GenericArgumentTemplate::Constant(_),
                            GenericArgumentTemplate::Resolved(GenericArgument::Type(_)),
                        )
                        | (
                            GenericArgumentTemplate::Resolved(GenericArgument::Constant(_)),
                            GenericArgumentTemplate::Type(_),
                        )
                        | (
                            GenericArgumentTemplate::Type(_),
                            GenericArgumentTemplate::Resolved(GenericArgument::Constant(_)),
                        ) => return false,
                        _ => {}
                    }
                }

                true
            }
            (
                TypeExpressionTemplate::TypeValuedMemberProjection {
                    subject: left_subject,
                    application: left_application,
                    member: left_member,
                },
                TypeExpressionTemplate::TypeValuedMemberProjection {
                    subject: right_subject,
                    application: right_application,
                    member: right_member,
                },
            ) => {
                if left_member != right_member || left_application.definition() != right_application.definition() {
                    return false;
                }

                self.type_templates_may_overlap(left_subject, right_subject)
            }
            (TypeExpressionTemplate::Tuple(left), TypeExpressionTemplate::Tuple(right)) => {
                if left.len() != right.len() {
                    return false;
                }

                for (left, right) in left.iter().zip(right.iter()) {
                    if !self.type_templates_may_overlap(left, right) {
                        return false;
                    }
                }

                true
            }
            (
                TypeExpressionTemplate::Array { element: left, .. },
                TypeExpressionTemplate::Array { element: right, .. },
            )
            | (TypeExpressionTemplate::Slice(left), TypeExpressionTemplate::Slice(right))
            | (TypeExpressionTemplate::Nullable(left), TypeExpressionTemplate::Nullable(right)) => {
                self.type_templates_may_overlap(left, right)
            }
            (
                TypeExpressionTemplate::Borrow { kind: left_kind, target: left_target },
                TypeExpressionTemplate::Borrow { kind: right_kind, target: right_target },
            ) => {
                if left_kind != right_kind {
                    return false;
                }

                self.type_templates_may_overlap(left_target, right_target)
            }
            (TypeExpressionTemplate::TraitView(left), TypeExpressionTemplate::TraitView(right)) => {
                left.definition() == right.definition()
            }
            (
                TypeExpressionTemplate::OwnedIndirection { storage: left_storage, target: left_target },
                TypeExpressionTemplate::OwnedIndirection { storage: right_storage, target: right_target },
            ) => {
                if !self.type_templates_may_overlap(left_storage, right_storage) {
                    return false;
                }

                self.type_templates_may_overlap(left_target, right_target)
            }
            (TypeExpressionTemplate::Callable(left), TypeExpressionTemplate::Callable(right)) => {
                if left.parameters().len() != right.parameters().len() || left.is_variadic() != right.is_variadic() {
                    return false;
                }

                for (left, right) in left.parameters().iter().zip(right.parameters()) {
                    if left.name() != right.name()
                        || left.position() != right.position()
                        || left.mode() != right.mode()
                        || !self.type_templates_may_overlap(left.ty(), right.ty())
                    {
                        return false;
                    }
                }

                self.type_templates_may_overlap(left.result(), right.result())
            }
            (TypeExpressionTemplate::Resolved(_), _) | (_, TypeExpressionTemplate::Resolved(_)) => true,
            _ => false,
        }
    }

    pub(in crate::compilation::overlap) fn bind_type_parameter(
        &mut self,
        parameter: GenericTypeParameterSymbolId,
        value: TypeId,
    ) -> bool {
        if self.contains_parameter(SemanticReference::Type(value), parameter.into()) {
            return false;
        }

        self.type_bindings.insert(parameter, value);

        true
    }

    /// Returns the substitution of a declaration's parameters that the unification found. A parameter stands for
    /// itself when the unification left it open or bound it to a type that still names parameters.
    pub(in crate::compilation::overlap) fn substitution(
        &self,
        generic: &GenericDeclarationTemplate,
    ) -> Result<GenericSubstitutionId, SemanticValueStoreError> {
        let mut arguments = Vec::with_capacity(generic.parameters().len());

        for parameter in generic.parameters() {
            let bound = match *parameter {
                GenericParameterSymbolId::Type(parameter) => self.resolved_type(parameter).map(GenericArgument::Type),
                GenericParameterSymbolId::Const(parameter) => {
                    self.resolved_constant(parameter).map(GenericArgument::Constant)
                }
            };

            arguments.push(match bound {
                Some(argument) => argument,
                None => self.values.intern_generic_parameter_argument(*parameter)?,
            });
        }

        let data = GenericSubstitutionData::try_new(generic.owner(), generic.parameters().iter().copied(), arguments)
            .expect("a unified implementation header binds each parameter to an argument of its kind");

        self.values.intern_generic_substitution(data)
    }

    fn resolved_type(&self, mut parameter: GenericTypeParameterSymbolId) -> Option<TypeId> {
        loop {
            let bound = self.type_bindings.get(&parameter).copied()?;

            match self.header_type_parameter(bound) {
                Some(next) => parameter = next,
                None => return self.values.type_is_concrete(bound).then_some(bound),
            }
        }
    }

    fn resolved_constant(&self, mut parameter: GenericConstParameterSymbolId) -> Option<ConstantTermId> {
        loop {
            let bound = self.constant_bindings.get(&parameter).copied()?;

            match self.header_const_parameter(bound) {
                Some(next) => parameter = next,
                None => {
                    let open = self
                        .parameters
                        .iter()
                        .any(|parameter| self.contains_parameter(SemanticReference::ConstantTerm(bound), *parameter));

                    return (!open).then_some(bound);
                }
            }
        }
    }

    fn header_type_parameter(&self, ty: TypeId) -> Option<GenericTypeParameterSymbolId> {
        let ty = self.values.type_data(ty);

        match ty {
            TypeData::TypeParameter(parameter)
                if self.parameters.contains(&GenericParameterSymbolId::Type(*parameter)) =>
            {
                Some(*parameter)
            }
            _ => None,
        }
    }

    pub(in crate::compilation::overlap) fn trait_applications_may_overlap(
        &mut self,
        left: TraitApplicationId,
        right: TraitApplicationId,
    ) -> bool {
        let left = self.values.trait_application_data(left);
        let right = self.values.trait_application_data(right);

        if left.definition() != right.definition() {
            return false;
        }

        self.substitutions_may_overlap(left.substitution(), right.substitution())
    }

    fn substitutions_may_overlap(
        &mut self,
        left: bray_symbols::GenericSubstitutionId,
        right: bray_symbols::GenericSubstitutionId,
    ) -> bool {
        let left = self.values.generic_substitution_data(left);
        let right = self.values.generic_substitution_data(right);

        if left.owner() != right.owner() || left.bindings().len() != right.bindings().len() {
            return false;
        }

        for (left, right) in left.bindings().iter().zip(right.bindings()) {
            if left.parameter() != right.parameter() || !self.arguments_may_overlap(left.argument(), right.argument()) {
                return false;
            }
        }

        true
    }

    fn arguments_may_overlap(&mut self, left: GenericArgument, right: GenericArgument) -> bool {
        match (left, right) {
            (GenericArgument::Type(left), GenericArgument::Type(right)) => self.types_may_overlap(left, right),
            (GenericArgument::Constant(left), GenericArgument::Constant(right)) => {
                self.constants_may_overlap(left, right)
            }
            _ => false,
        }
    }

    fn type_lists_may_overlap(&mut self, left: &[TypeId], right: &[TypeId]) -> bool {
        if left.len() != right.len() {
            return false;
        }

        for (left, right) in left.iter().zip(right) {
            if !self.types_may_overlap(*left, *right) {
                return false;
            }
        }

        true
    }

    fn constants_may_overlap(&mut self, left: ConstantTermId, right: ConstantTermId) -> bool {
        if left == right {
            return true;
        }

        if let Some(parameter) = self.header_const_parameter(left) {
            if let Some(bound) = self.constant_bindings.get(&parameter).copied() {
                return self.constants_may_overlap(bound, right);
            }

            return self.bind_const_parameter(parameter, right);
        }

        if let Some(parameter) = self.header_const_parameter(right) {
            if let Some(bound) = self.constant_bindings.get(&parameter).copied() {
                return self.constants_may_overlap(left, bound);
            }

            return self.bind_const_parameter(parameter, left);
        }

        let left_integer = self.values.constant_term_integer(left);
        let right_integer = self.values.constant_term_integer(right);

        let left = self.values.constant_term_data(left);
        let right = self.values.constant_term_data(right);

        match (left, right) {
            (ConstantTermData::Value(left), ConstantTermData::Value(right)) => left == right,
            (ConstantTermData::Parameter(left), ConstantTermData::Parameter(right)) => left == right,
            _ => match (left_integer, right_integer) {
                // The length of an array type is a literal, and a generic argument is a value.
                (Some(left), Some(right)) => left == right,
                _ => true,
            },
        }
    }

    fn bind_const_parameter(&mut self, parameter: GenericConstParameterSymbolId, value: ConstantTermId) -> bool {
        if self.contains_parameter(SemanticReference::ConstantTerm(value), parameter.into()) {
            return false;
        }

        self.constant_bindings.insert(parameter, value);

        true
    }

    fn header_const_parameter(&self, term: ConstantTermId) -> Option<GenericConstParameterSymbolId> {
        let term = self.values.constant_term_data(term);

        match term {
            ConstantTermData::Parameter(parameter)
                if self.parameters.contains(&GenericParameterSymbolId::Const(*parameter)) =>
            {
                Some(*parameter)
            }
            _ => None,
        }
    }

    fn callables_may_overlap(
        &mut self,
        left: &bray_symbols::CallableTypeData,
        right: &bray_symbols::CallableTypeData,
    ) -> bool {
        if left.constness() != right.constness()
            || left.execution() != right.execution()
            || left.trust() != right.trust()
            || left.abi() != right.abi()
            || left.is_variadic() != right.is_variadic()
            || left.parameters().len() != right.parameters().len()
        {
            return false;
        }

        for (left, right) in left.parameters().iter().zip(right.parameters()) {
            if !self.callable_parameters_may_overlap(left, right) {
                return false;
            }
        }

        self.types_may_overlap(left.result(), right.result())
    }

    fn callable_parameters_may_overlap(&mut self, left: &CallableParameterData, right: &CallableParameterData) -> bool {
        if left.name() != right.name() || left.position() != right.position() || left.mode() != right.mode() {
            return false;
        }

        self.types_may_overlap(left.ty(), right.ty())
    }
}
