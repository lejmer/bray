use bray_symbols::{
    AnySymbolId, GenericArgument, GenericSubstitutionData, GenericSubstitutionId, SemanticValueStore, TypeData,
};

use crate::compilation::Compilation;
use crate::fact::FactQueryError;

impl Compilation {
    /// Whether `implementation` is a built-in implementation for tuples of any length. Its one parameter stands for
    /// the tuple.
    pub(in crate::compilation) fn is_tuple_implementation(&self, implementation: impl Into<AnySymbolId>) -> bool {
        self.available_compiler_known_symbols().symbol_implementation(implementation)
            == Some(bray_compiler_known::ImplementationHook::TupleElements)
    }

    /// Returns the substitutions under which the constraints and constants of `owner` hold, one for each element when
    /// `owner` is a built-in implementation for tuples, and `substitution` itself otherwise.
    ///
    /// The parameter of a tuple implementation stands for the tuple, such as `T = (u32, string)`. Its constraint
    /// `T: Equatable<T>` means that each element implements `Equatable` of itself, so its substitution for one element
    /// binds the parameter to that element. While the argument isn't a tuple yet, there are no elements to tell
    /// apart, and `substitution` stands for itself.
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
}

/// Splits a substitution that binds each parameter to the same tuple into one substitution for each element. The
/// substitution of a member also binds the trait's parameters, and they name the same tuple.
fn element_substitutions(
    values: &SemanticValueStore,
    substitution: GenericSubstitutionId,
) -> Result<Option<Vec<GenericSubstitutionId>>, bray_symbols::SemanticValueStoreError> {
    let data = values.generic_substitution_data(substitution);

    let mut arguments = data.bindings().iter().map(|binding| binding.argument());

    let Some(GenericArgument::Type(tuple)) = arguments.next() else {
        panic!("a tuple implementation's parameter is a type: {data:?}");
    };

    assert!(
        arguments.all(|argument| argument == GenericArgument::Type(tuple)),
        "every parameter of a tuple implementation names the same tuple: {data:?}"
    );

    let TypeData::Tuple(elements) = values.type_data(tuple) else {
        return Ok(None);
    };

    elements
        .iter()
        .map(|element| {
            let element = GenericSubstitutionData::try_new(
                data.owner(),
                data.bindings().iter().map(|binding| binding.parameter()),
                data.bindings().iter().map(|_| GenericArgument::Type(*element)),
            )
            .unwrap_or_else(|cause| panic!("an element substitution keeps the shape of {data:?}: {cause:?}"));

            values.intern_generic_substitution(element)
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}
