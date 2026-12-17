use bray_symbols::{
    ConstantTermId, GenericSubstitutionId, ImplementationInstanceId, ImplementationRequirementKey, NamedTypeSymbolId,
    StructSymbolId, TypeId,
};

use crate::compilation::CodegenPreparationError;
use crate::compilation::Compilation;
use crate::compilation::product::{ProductDataKind, ProductQueryContext, ProductQueryFailure};
use crate::compilation::substitution::named_type;
use crate::fact::FactQueryError;

// Code generation spells every target-sized integer as a value of the selected target's type, nested ones included.
// Two instances that differ only in how they spell a constant, such as a literal `2` and an evaluated `2`, are then the
// same instance.
impl Compilation {
    pub(in crate::compilation::product) fn realize_codegen_substitution(
        &self,
        substitution: GenericSubstitutionId,
    ) -> Result<GenericSubstitutionId, CodegenPreparationError> {
        let values = self.semantic_value_store()?;

        let (isize, usize) = self.codegen_target_integer_types()?;

        let realized = values
            .realize_target_integers(values.generic_substitution_data(substitution), isize, usize)
            .and_then(|realized| values.intern_generic_substitution(realized))
            .map_err(FactQueryError::SemanticValueStore)?;

        Ok(realized)
    }

    pub(in crate::compilation::product) fn realize_codegen_constant_argument(
        &self,
        term: ConstantTermId,
    ) -> Result<ConstantTermId, CodegenPreparationError> {
        let values = self.semantic_value_store()?;

        let (isize, usize) = self.codegen_target_integer_types()?;

        let realized = values
            .realize_target_integers(values.constant_term_data(term), isize, usize)
            .and_then(|realized| values.intern_constant_term(realized))
            .map_err(FactQueryError::SemanticValueStore)?;

        Ok(realized)
    }

    pub(in crate::compilation::product) fn realize_codegen_witness(
        &self,
        witness: ImplementationInstanceId,
    ) -> Result<ImplementationInstanceId, CodegenPreparationError> {
        let values = self.semantic_value_store()?;

        let (isize, usize) = self.codegen_target_integer_types()?;

        let realized = values
            .realize_target_integers(values.implementation_instance_data(witness), isize, usize)
            .and_then(|realized| values.intern_implementation_instance(realized))
            .map_err(FactQueryError::SemanticValueStore)?;

        Ok(realized)
    }

    pub(in crate::compilation::product) fn realize_codegen_requirement(
        &self,
        requirement: ImplementationRequirementKey,
    ) -> Result<ImplementationRequirementKey, CodegenPreparationError> {
        let values = self.semantic_value_store()?;

        let (isize, usize) = self.codegen_target_integer_types()?;

        let subject = values
            .realize_target_integers(values.type_data(requirement.subject()), isize, usize)
            .and_then(|realized| values.intern_type(realized))
            .map_err(FactQueryError::SemanticValueStore)?;

        let application = values
            .realize_target_integers(values.trait_application_data(requirement.trait_application()), isize, usize)
            .and_then(|realized| values.intern_trait_application(realized))
            .map_err(FactQueryError::SemanticValueStore)?;

        Ok(ImplementationRequirementKey::new(subject, application))
    }

    fn codegen_target_integer_types(&self) -> Result<(TypeId, TypeId), CodegenPreparationError> {
        let values = self.semantic_value_store()?;

        let [isize, usize] = [
            bray_compiler_known::RepresentationRole::ScalarIsize,
            bray_compiler_known::RepresentationRole::ScalarUsize,
        ]
        .map(|role| -> Result<TypeId, CodegenPreparationError> {
            let definition = self
                .available_compiler_known_symbols()
                .representation_symbol::<StructSymbolId>(role)
                .ok_or_else(|| {
                    ProductQueryFailure::missing(
                        ProductQueryContext::CompilerKnownRepresentation(role),
                        ProductDataKind::CompilerKnownRepresentation,
                    )
                })?;

            Ok(named_type(values, NamedTypeSymbolId::Struct(definition))?)
        });

        Ok((isize?, usize?))
    }
}
