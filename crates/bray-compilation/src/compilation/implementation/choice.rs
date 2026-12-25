//! The implementations that satisfy the trait constraints of generic instances, where a package states them.

use std::sync::Arc;

use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_diagnostics::DiagnosticResult;
use bray_symbols::{
    AnySymbolId, ConstantTermData, ConstraintChoice, ConstraintReference, GenericDeclarationTemplateQuery,
    GenericOwnerId, GenericParameterSymbolId, GenericSubstitutionId, ImplementationInstanceData,
    ImplementationInstanceId, ImplementationRequirementKey, ImplementationSelection, ImplementationSymbolId,
    NamedTypeSymbolId, SatisfiedConstraint, SemanticReference, SymbolQueryRequest, TypeData, TypeId,
};

use super::super::Compilation;
use super::super::substitution::identity_substitution;
use crate::compilation::binder::binding_query_error;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Returns the declarations whose trait constraints a generic instance satisfies: its own one, and the type or the
    /// implementation that contains it.
    pub(in crate::compilation) fn constrained_declarations(
        &self,
        owner: AnySymbolId,
        cancellation: &CancellationToken,
    ) -> Result<impl Iterator<Item = GenericOwnerId> + use<>, FactQueryError> {
        let container = self
            .binding_context(cancellation)?
            .containing_symbol(owner)
            .map_err(binding_query_error)?
            .filter(|container| {
                NamedTypeSymbolId::try_from_any(*container).is_some()
                    || ImplementationSymbolId::try_from_any(*container).is_some()
            });

        Ok([Some(owner), container]
            .into_iter()
            .flatten()
            .filter_map(GenericOwnerId::try_new))
    }

    /// Returns what satisfies the trait constraints of a generic instance, for a package that can select other
    /// implementations. A built-in implementation is the same in every package, so only its own constraints can need a
    /// choice.
    pub(in crate::compilation) fn stated_choices(
        &self,
        substitution: GenericSubstitutionId,
        cancellation: &CancellationToken,
    ) -> Result<Vec<SatisfiedConstraint>, FactQueryError> {
        cancellation.check()?;

        let data = self.semantic_value_store()?.generic_substitution_data(substitution);

        if data.bindings().is_empty() {
            return Ok(Vec::new());
        }

        let mut choices = Vec::new();

        for declaration in self.constrained_declarations(data.owner().symbol(), cancellation)? {
            for requirement in self.constraint_requirements(declaration, substitution, cancellation)?.value() {
                let constraint = ConstraintReference::new(declaration, requirement.position);

                let choice = match data.choice(&constraint) {
                    Some(choice) => Some(choice.clone()),
                    None => self.constraint_choice(requirement.required, cancellation)?,
                };

                choices.extend(choice.map(|choice| SatisfiedConstraint::new(constraint, choice)));
            }
        }

        Ok(choices)
    }

    fn constraint_choice(
        &self,
        requirement: ImplementationRequirementKey,
        cancellation: &CancellationToken,
    ) -> Result<Option<ConstraintChoice>, FactQueryError> {
        if let Some(choice) = self.satisfying_constraint(requirement, cancellation)? {
            return Ok(Some(choice));
        }

        let selection = self.implementation_selection_result_with_cancellation(requirement, cancellation)?;

        // An erroneous requirement has no implementation to state.
        let ImplementationSelection::Selected(instance) = selection.value() else {
            return Ok(None);
        };

        let instance = self.semantic_value_store()?.implementation_instance_data(*instance);
        let nested = self.stated_choices(instance.substitution(), cancellation)?;

        let is_built_in = self
            .available_compiler_known_symbols()
            .contains(instance.definition().into_any());

        if is_built_in && nested.is_empty() {
            return Ok(None);
        }

        Ok(Some(ConstraintChoice::Implementation {
            implementation: instance.definition(),
            nested: nested.into(),
        }))
    }

    /// Finds the constraint that asks for the same as a requirement about generic parameters.
    fn satisfying_constraint(
        &self,
        requirement: ImplementationRequirementKey,
        cancellation: &CancellationToken,
    ) -> Result<Option<ConstraintChoice>, FactQueryError> {
        let context = self.binding_context(cancellation)?;

        for parameter in self.generic_parameters_of(requirement)? {
            let declaration = context
                .containing_symbol(parameter.into_any())
                .map_err(binding_query_error)?
                .and_then(GenericOwnerId::try_new)
                .expect("a generic parameter belongs to a generic declaration");

            let template = context
                .resolve_symbol_query(SymbolQueryRequest::<GenericDeclarationTemplateQuery>::new(declaration))
                .map_err(binding_query_error)?;

            let identity =
                identity_substitution(self.semantic_value_store()?, declaration, template.value().parameters())?;

            let requirements = self.constraint_requirements(declaration, identity, cancellation)?;

            if let Some(satisfying) = requirements
                .value()
                .iter()
                .find(|constraint| constraint.required == requirement)
            {
                return Ok(Some(ConstraintChoice::Constraint {
                    constraint: ConstraintReference::new(declaration, satisfying.position),
                    parameter,
                }));
            }
        }

        Ok(None)
    }

    /// Returns the generic parameters that a requirement names.
    fn generic_parameters_of(
        &self,
        requirement: ImplementationRequirementKey,
    ) -> Result<Vec<GenericParameterSymbolId>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut pending = vec![SemanticReference::ImplementationRequirement(requirement)];
        let mut visited = std::collections::HashSet::new();
        let mut parameters = Vec::new();

        while let Some(reference) = pending.pop() {
            if !visited.insert(reference.clone()) {
                continue;
            }

            let parameter = match reference {
                SemanticReference::Type(ty) => match values.type_data(ty) {
                    TypeData::TypeParameter(parameter) => Some(GenericParameterSymbolId::Type(*parameter)),
                    _ => None,
                },
                SemanticReference::ConstantTerm(term) => match values.constant_term_data(term) {
                    ConstantTermData::Parameter(parameter) => Some(GenericParameterSymbolId::Const(*parameter)),
                    _ => None,
                },
                _ => None,
            };

            if let Some(parameter) = parameter {
                parameters.push(parameter);

                continue;
            }

            values.written_references(reference, |reference| pending.push(reference));
        }

        Ok(parameters)
    }

    /// Returns the implementation that a generic instance states for a requirement of its constraints.
    pub(in crate::compilation) fn stated_requirement_implementation(
        &self,
        substitution: GenericSubstitutionId,
        requirement: ImplementationRequirementKey,
        cancellation: &CancellationToken,
    ) -> Result<Option<ImplementationInstanceId>, FactQueryError> {
        let data = self.semantic_value_store()?.generic_substitution_data(substitution);

        if data.choices().is_empty() {
            return Ok(None);
        }

        for declaration in self.constrained_declarations(data.owner().symbol(), cancellation)? {
            for constraint in self
                .constraint_requirements(declaration, substitution, cancellation)?
                .value()
                .iter()
                .filter(|constraint| constraint.required == requirement)
            {
                let reference = ConstraintReference::new(declaration, constraint.position);

                if let Some(ConstraintChoice::Implementation { implementation, nested }) = data.choice(&reference) {
                    return self
                        .stated_implementation_instance(*implementation, nested, requirement, cancellation)
                        .map(Some);
                }
            }
        }

        Ok(None)
    }

    /// Returns the implementation that a generic instance states for a requirement of its constraints, or the one that
    /// this package selects.
    pub(in crate::compilation) fn satisfying_implementation(
        &self,
        substitution: GenericSubstitutionId,
        requirement: ImplementationRequirementKey,
        cancellation: &CancellationToken,
    ) -> Result<Arc<DiagnosticResult<ImplementationSelection>>, FactQueryError> {
        match self.stated_requirement_implementation(substitution, requirement, cancellation)? {
            Some(stated) => Ok(Arc::new(DiagnosticResult::without_diagnostics(
                ImplementationSelection::Selected(stated),
            ))),
            None => self.implementation_selection_result_with_cancellation(requirement, cancellation),
        }
    }

    /// Returns what the use of a trait's member with `member` states for the constraints of the declaration that
    /// implements the member with `fulfillment`. The two declarations can state equal constraints in another order.
    pub(in crate::compilation) fn fulfillment_choices(
        &self,
        member: GenericSubstitutionId,
        fulfillment: GenericSubstitutionId,
        cancellation: &CancellationToken,
    ) -> Result<Vec<SatisfiedConstraint>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let member_data = values.generic_substitution_data(member);
        let declaration = member_data.owner();

        if member_data
            .choices()
            .iter()
            .all(|choice| choice.constraint().declaration() != declaration)
        {
            return Ok(Vec::new());
        }

        let stated = self.constraint_requirements(declaration, member, cancellation)?;
        let fulfilling = values.generic_substitution_data(fulfillment).owner();

        let choices = self
            .constraint_requirements(fulfilling, fulfillment, cancellation)?
            .value()
            .iter()
            .filter_map(|requirement| {
                let stated = stated.value().iter().find(|stated| stated.required == requirement.required)?;

                let choice = member_data.choice(&ConstraintReference::new(declaration, stated.position))?;

                // The nested choices are shared.
                Some(SatisfiedConstraint::new(
                    ConstraintReference::new(fulfilling, requirement.position),
                    choice.clone(),
                ))
            })
            .collect();

        Ok(choices)
    }

    /// Returns the first two implementations that satisfy the same trait constraint of two types that don't differ in
    /// anything before it.
    pub(in crate::compilation) fn differing_implementations(
        &self,
        first: TypeId,
        second: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<Option<[ImplementationSymbolId; 2]>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut pair = [first, second].map(SemanticReference::Type);

        loop {
            if let [
                SemanticReference::Substitution(first),
                SemanticReference::Substitution(second),
            ] = pair
            {
                let [first_data, second_data] = [first, second].map(|id| values.generic_substitution_data(id));

                if first_data.owner() == second_data.owner() && first_data.bindings() == second_data.bindings() {
                    return Ok(first_difference(
                        &self.stated_choices(first, cancellation)?,
                        &self.stated_choices(second, cancellation)?,
                    ));
                }
            }

            let [first, second] = pair.map(|reference| {
                let mut references = Vec::new();

                values.written_references(reference, |reference| references.push(reference));

                references
            });

            let Some((first, second)) = first.into_iter().zip(second).find(|(first, second)| first != second) else {
                return Ok(None);
            };

            pair = [first, second];
        }
    }

    /// Returns the instance of an implementation that a package states for a constraint.
    pub(in crate::compilation) fn stated_implementation_instance(
        &self,
        implementation: ImplementationSymbolId,
        nested: &[SatisfiedConstraint],
        requirement: ImplementationRequirementKey,
        cancellation: &CancellationToken,
    ) -> Result<ImplementationInstanceId, FactQueryError> {
        let values = self.semantic_value_store()?;
        let context = self.binding_context(cancellation)?;
        let participating = self.implementation_header_index(cancellation)?;

        let imported = match participating.value().header(implementation) {
            Some(_) => None,
            None => {
                let key = context
                    .symbol_key(implementation.into_any())
                    .map_err(binding_query_error)?
                    .expect("an imported implementation has a key");

                self.imported_implementation_header(&context, key, implementation)?
            }
        };

        let header = imported
            .as_ref()
            .or_else(|| participating.value().header(implementation))
            .unwrap_or_else(|| panic!("a stated implementation has a header: {implementation:?}"));

        let substitution = self
            .match_implementation_header(header, requirement.subject(), requirement.trait_application(), cancellation)?
            .unwrap_or_else(|| {
                panic!("a stated implementation fits its constraint: {implementation:?}, {requirement:?}")
            });

        // The nested choices are shared.
        let substitution = values
            .intern_generic_substitution(
                values
                    .generic_substitution_data(substitution)
                    .clone()
                    .with_choices(nested.iter().cloned()),
            )
            .map_err(FactQueryError::SemanticValueStore)?;

        values
            .intern_implementation_instance(ImplementationInstanceData::new(implementation, substitution))
            .map_err(FactQueryError::SemanticValueStore)
    }
}

/// Finds the first constraint that different implementations satisfy, also where one of them needs another one.
fn first_difference(
    first: &[SatisfiedConstraint],
    second: &[SatisfiedConstraint],
) -> Option<[ImplementationSymbolId; 2]> {
    first
        .iter()
        .zip(second)
        .find_map(|(first, second)| match (first.choice(), second.choice()) {
            (
                ConstraintChoice::Implementation { implementation: first, nested: first_nested },
                ConstraintChoice::Implementation { implementation: second, nested: second_nested },
            ) if first == second => first_difference(first_nested, second_nested),
            (
                ConstraintChoice::Implementation { implementation: first, .. },
                ConstraintChoice::Implementation { implementation: second, .. },
            ) => Some([*first, *second]),
            _ => None,
        })
}
