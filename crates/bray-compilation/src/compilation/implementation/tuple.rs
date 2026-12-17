use bray_binder::BindingQueryContext;
use bray_checker::{ConstantEvaluationLimits, EvaluatedConstantCall};
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_symbols::{
    AnyConstantDefinitionId, AnySymbolId, ConstantDefinitionState, ConstantInstanceKey, ConstantValueData,
    ConstantValueKind, GenericArgument, GenericSubstitutionData, GenericSubstitutionId, SemanticValueStore, TypeData,
};

use crate::compilation::Compilation;
use crate::compilation::binder::binding_query_error;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Whether `implementation` is a built-in implementation for tuples of any length. Each of its parameters stands
    /// for the list of element types of a tuple.
    pub(in crate::compilation) fn is_tuple_implementation(&self, implementation: impl Into<AnySymbolId>) -> bool {
        self.available_compiler_known_symbols().symbol_implementation(implementation)
            == Some(bray_compiler_known::ImplementationHook::TupleElements)
    }

    /// Returns the substitutions under which the constraints and constants of `owner` hold, one for each pair of
    /// elements when `owner` is a built-in implementation for tuples, and `substitution` itself otherwise.
    ///
    /// Each parameter of a tuple implementation stands for a list of element types, such as `T = (u32, string)`. Its
    /// constraint `T: Equatable<U>` means that each element of `T` implements `Equatable` of the element of `U` at the
    /// same position. Its substitution for one position binds each parameter to the element at that position. While
    /// an argument isn't a tuple yet, there are no positions to tell apart, and `substitution` stands for itself.
    pub(in crate::compilation) fn element_substitutions(
        &self,
        owner: impl Into<AnySymbolId>,
        substitution: GenericSubstitutionId,
    ) -> Result<Vec<GenericSubstitutionId>, FactQueryError> {
        if !self.is_tuple_implementation(owner) {
            return Ok(vec![substitution]);
        }

        let values = self.semantic_value_store()?;

        element_substitutions(values, substitution)
            .map(|substitutions| substitutions.unwrap_or_else(|| vec![substitution]))
            .map_err(FactQueryError::SemanticValueStore)
    }

    /// Returns the value of a constant of a built-in implementation for tuples, which holds when it holds for each
    /// pair of elements, such as `TOTAL_ORDER`. Returns nothing for any other constant.
    pub(in crate::compilation) fn tuple_constant_instance(
        &self,
        instance: ConstantInstanceKey,
        limits: ConstantEvaluationLimits,
        cancellation: &CancellationToken,
    ) -> Result<Option<DiagnosticResult<EvaluatedConstantCall>>, FactQueryError> {
        if !matches!(instance.definition(), AnyConstantDefinitionId::TraitFulfillment(_)) {
            return Ok(None);
        }

        let Some(owner) = self
            .binding_context(cancellation)?
            .containing_symbol(instance.definition().into_any())
            .map_err(binding_query_error)?
        else {
            return Ok(None);
        };

        let substitutions = self.element_substitutions(owner, instance.substitution())?;

        if substitutions == [instance.substitution()] {
            return Ok(None);
        }

        let mut diagnostics = DiagnosticBag::new();

        for substitution in substitutions {
            let element = self.constant_instance_with_limits(
                ConstantInstanceKey::new(instance.definition(), substitution, None),
                limits,
                cancellation,
            )?;

            diagnostics.add_range(element.diagnostics().iter().cloned());

            let values = self.semantic_value_store()?;

            if values.constant_value_data(element.value().value()).kind() != &ConstantValueKind::Boolean(true) {
                return Ok(Some(DiagnosticResult::new(element.value().clone(), diagnostics)));
            }
        }

        let definition = self.constant_definition_with_cancellation(instance.definition(), cancellation)?;

        let ConstantDefinitionState::Defined(definition) = definition.value() else {
            panic!("a built-in tuple constant has a definition: {instance:?}");
        };

        let values = self.semantic_value_store()?;

        let value = values
            .intern_constant_value(ConstantValueData::new(definition.ty(), ConstantValueKind::Boolean(true)))
            .map_err(FactQueryError::SemanticValueStore)?;

        Ok(Some(DiagnosticResult::new(
            EvaluatedConstantCall::new(value, Default::default()),
            diagnostics,
        )))
    }
}

fn element_substitutions(
    values: &SemanticValueStore,
    substitution: GenericSubstitutionId,
) -> Result<Option<Vec<GenericSubstitutionId>>, bray_symbols::SemanticValueStoreError> {
    let data = values.generic_substitution_data(substitution);

    let Some(lists) = data
        .bindings()
        .iter()
        .map(|binding| match binding.argument() {
            GenericArgument::Type(ty) => match values.type_data(ty) {
                TypeData::Tuple(elements) => Some(elements.clone()),
                _ => None,
            },
            GenericArgument::Constant(_) => None,
        })
        .collect::<Option<Vec<_>>>()
    else {
        return Ok(None);
    };

    let length = lists.first().map_or(0, |list| list.len());

    assert!(
        lists.iter().all(|list| list.len() == length),
        "a tuple implementation binds element lists of one length: {data:?}"
    );

    (0..length)
        .map(|position| {
            let element = GenericSubstitutionData::try_new(
                data.owner(),
                data.bindings().iter().map(|binding| binding.parameter()),
                lists.iter().map(|list| GenericArgument::Type(list[position])),
            )
            .unwrap_or_else(|cause| panic!("an element substitution keeps the shape of {data:?}: {cause:?}"));

            values.intern_generic_substitution(element)
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}
