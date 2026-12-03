
use bray_base::StableDigestHasher;
use bray_symbols::{
    AnySymbolId, ConstantTermId, ConstantValueId, DependencyContractTemplateId,
    GenericSubstitutionId, ImplementationInstanceId, SemanticValueStore, TraitApplicationId,
    TypeId,
};

use super::encoding::StructuralValueEncoder;
use crate::compilation::binder::CompilationBindingContext;
use crate::fact::FactQueryError;

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub(in crate::compilation::product) enum StructuralSemanticValue {
    Symbol(AnySymbolId),
    Type(TypeId),
    ConstantValue(ConstantValueId),
    ConstantTerm(ConstantTermId),
    Substitution(GenericSubstitutionId),
    TraitApplication(TraitApplicationId),
    Implementation(ImplementationInstanceId),
    DependencyContract(DependencyContractTemplateId),
}

pub(in crate::compilation::product) fn structural_semantic_identity(
    values: &SemanticValueStore,
    binding_context: &CompilationBindingContext<'_>,
    value: StructuralSemanticValue,
) -> Result<[u8; 32], FactQueryError> {
    let mut encoder = StructuralValueEncoder {
        values,
        binding_context,
        digest: StableDigestHasher::new(),
        allow_static_address: true,
    };

    encoder.bytes(b"bray.codegen-mir-semantic.v1");

    match value {
        StructuralSemanticValue::Symbol(id) => {
            encoder.tag(7);
            encoder.symbol(id)?;
        }
        StructuralSemanticValue::Type(id) => {
            encoder.tag(0);
            encoder.ty(id)?;
        }
        StructuralSemanticValue::ConstantValue(id) => {
            encoder.tag(1);
            encoder.constant_value(id)?;
        }
        StructuralSemanticValue::ConstantTerm(id) => {
            encoder.tag(2);
            encoder.constant_term(id)?;
        }
        StructuralSemanticValue::Substitution(id) => {
            encoder.tag(3);
            encoder.substitution(id)?;
        }
        StructuralSemanticValue::TraitApplication(id) => {
            encoder.tag(4);
            encoder.trait_application(id)?;
        }
        StructuralSemanticValue::Implementation(id) => {
            encoder.tag(5);
            encoder.implementation_instance(id)?;
        }
        StructuralSemanticValue::DependencyContract(id) => {
            encoder.tag(6);
            encoder.dependency_contract(id)?;
        }
    }

    Ok(encoder.digest.finalize())
}
