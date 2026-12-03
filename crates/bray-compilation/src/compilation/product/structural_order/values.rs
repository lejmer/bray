use super::encoding::OrderKey;
use super::encoding::sequence;
use crate::compilation::{CodegenPreparationError, Compilation, binder::CompilationBindingContext};
use bray_symbols::{
    ConstantTermId, ConstantValueId, GenericSubstitutionId, ImplementationInstanceId,
    TraitApplicationId, TypeData, TypeId,
};

pub(super) struct OrderEncoder<'context, 'compilation> {
    pub(super) compilation: &'compilation Compilation,
    pub(super) context: &'context CompilationBindingContext<'compilation>,
}

impl OrderEncoder<'_, '_> {
    pub(super) fn substitution(
        &self,
        id: GenericSubstitutionId,
    ) -> Result<OrderKey, CodegenPreparationError> {
        let values = self.compilation.semantic_value_store()?;
        let substitution = values.generic_substitution_data(id);

        let arguments = substitution
            .bindings()
            .iter()
            .map(|binding| self.value(&binding.argument()))
            .collect::<Result<Vec<_>, _>>()?;

        Ok(sequence(arguments))
    }

    pub(super) fn implementation(
        &self,
        id: ImplementationInstanceId,
    ) -> Result<OrderKey, CodegenPreparationError> {
        let values = self.compilation.semantic_value_store()?;

        self.value(values.implementation_instance_data(id))
    }

    pub(super) fn trait_application(
        &self,
        id: TraitApplicationId,
    ) -> Result<OrderKey, CodegenPreparationError> {
        let values = self.compilation.semantic_value_store()?;

        self.value(values.trait_application_data(id))
    }

    pub(super) fn ty(&self, id: TypeId) -> Result<OrderKey, CodegenPreparationError> {
        let values = self.compilation.semantic_value_store()?;
        let data = values.type_data(id);

        assert!(
            !matches!(
                data,
                TypeData::Error
                    | TypeData::TypeParameter(_)
                    | TypeData::ContextualSelf(_)
                    | TypeData::TypeValuedMemberProjection { .. }
            ),
            "closed static cleanup key contains unresolved type {data:?}"
        );

        self.value(data)
    }

    pub(super) fn constant(&self, id: ConstantTermId) -> Result<OrderKey, CodegenPreparationError> {
        self.value(self.compilation.semantic_value_store()?.constant_term_data(id))
    }

    pub(super) fn constant_value(&self, id: ConstantValueId) -> Result<OrderKey, CodegenPreparationError> {
        let data = self.compilation.semantic_value_store()?.constant_value_data(id);

        assert!(
            data.kind().is_portable(),
            "closed static cleanup key contains a compiler-only constant {data:?}"
        );

        self.value(data)
    }
}

#[cfg(test)]
mod tests {
    use super::OrderEncoder;
    use crate::fact::CancellationToken;
    use bray_symbols::{
        ConstantBinaryOperation, ConstantProjection, ConstantProjectionKind, ConstantTermData,
        SymbolOrdinal,
    };

    fn symbolic_key(padding: bool, ordinal: u32, upper: bool) -> std::sync::Arc<[u8]> {
        let compilation = crate::test_support::compilation("module app;");
        let cancellation = CancellationToken::new();

        let context = compilation
            .binding_context(&cancellation)
            .expect("fixture compilation must provide a binding context");

        let values = compilation
            .semantic_value_store()
            .expect("fixture compilation must provide its semantic value store");

        if padding {
            values
                .intern_constant_term(ConstantTermData::CallableArgument(SymbolOrdinal::new(99)))
                .expect("fixture constant term must be interned");
        }

        let argument = values
            .intern_constant_term(ConstantTermData::CallableArgument(SymbolOrdinal::new(
                ordinal,
            )))
            .expect("fixture constant term must be interned");

        let sum = values
            .intern_constant_term(ConstantTermData::Binary {
                operation: ConstantBinaryOperation::Add,
                left: argument,
                right: argument,
            })
            .expect("fixture constant term must be interned");

        let projection = values
            .intern_constant_term(ConstantTermData::Projection(ConstantProjection::new(
                argument,
                ConstantProjectionKind::ArraySlice {
                    lower: Some(sum),
                    upper: upper.then_some(sum),
                },
            )))
            .expect("fixture constant term must be interned");

        OrderEncoder {
            compilation: &compilation,
            context: &context,
        }
        .constant(projection)
        .expect("fixture `constant` call must succeed")
        .into_bytes()
    }

    #[test]
    fn callable_dependency_terms_compare_structure_independently_of_interning_order() {
        let first = symbolic_key(false, 0, false);

        assert_eq!(first, symbolic_key(true, 0, false));
        assert!(first < symbolic_key(false, 1, false));
        assert_ne!(first, symbolic_key(false, 0, true));
    }
}
