use bray_symbols::{
    ConstantTermData, ConstantValueData, ConstantValueKind, GenericArgument, GenericSubstitutionData,
    GenericSubstitutionId, NamedTypeSymbolId, StructSymbolId, TargetSizedIntegerType,
};

use crate::compilation::CodegenPreparationError;
use crate::compilation::Compilation;
use crate::compilation::product::{ProductDataKind, ProductQueryContext, ProductQueryFailure};
use crate::compilation::substitution::named_type;
use crate::fact::FactQueryError;

impl Compilation {
    pub(in crate::compilation::product) fn realize_codegen_substitution(
        &self,
        substitution: GenericSubstitutionId,
    ) -> Result<GenericSubstitutionId, CodegenPreparationError> {
        let values = self.semantic_value_store()?;

        let data = values.generic_substitution_data(substitution);

        let arguments = data
            .bindings()
            .iter()
            .map(|binding| match binding.argument() {
                GenericArgument::Type(ty) => Ok(GenericArgument::Type(ty)),
                GenericArgument::Constant(term) => {
                    self.realize_codegen_constant_argument(term).map(GenericArgument::Constant)
                }
            })
            .collect::<Result<Vec<_>, CodegenPreparationError>>()?;

        let realized = GenericSubstitutionData::try_new(
            data.owner(),
            data.bindings().iter().map(|binding| binding.parameter()),
            arguments,
        )
        .map_err(|cause| ProductQueryFailure::GenericSubstitution { substitution: Some(substitution), cause })?;

        let realized = values
            .intern_generic_substitution(realized)
            .map_err(FactQueryError::SemanticValueStore)?;

        Ok(realized)
    }

    pub(in crate::compilation::product) fn realize_codegen_constant_argument(
        &self,
        term: bray_symbols::ConstantTermId,
    ) -> Result<bray_symbols::ConstantTermId, CodegenPreparationError> {
        let values = self.semantic_value_store()?;

        let data = values.constant_term_data(term);

        let ConstantTermData::IntegerLiteral { ty, value } = data else {
            return Ok(term);
        };

        let role = match ty {
            TargetSizedIntegerType::Isize => bray_compiler_known::RepresentationRole::ScalarIsize,
            TargetSizedIntegerType::Usize => bray_compiler_known::RepresentationRole::ScalarUsize,
        };

        let definition = self
            .available_compiler_known_symbols()
            .representation_symbol::<StructSymbolId>(role)
            .ok_or_else(|| {
                ProductQueryFailure::missing(
                    ProductQueryContext::CompilerKnownRepresentation(role),
                    ProductDataKind::CompilerKnownRepresentation,
                )
            })?;

        let ty = named_type(values, NamedTypeSymbolId::Struct(definition));

        let value = values
            .intern_constant_value(ConstantValueData::new(ty?, ConstantValueKind::Integer(value.clone())))
            .map_err(FactQueryError::SemanticValueStore)?;

        values
            .intern_constant_term(ConstantTermData::Value(value))
            .map_err(|error| FactQueryError::SemanticValueStore(error).into())
    }
}
