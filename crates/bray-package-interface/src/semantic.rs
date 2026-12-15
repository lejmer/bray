mod codec;
mod construction;
mod interning;
mod model;
mod validation;

pub(crate) use codec::{
    COMPLETE_SEMANTIC_SECTIONS, SemanticDecodeContext, SemanticRecordIndex, decode_inspection_records,
    decode_selected_semantic_graph, decode_selected_template_values, decode_semantics_with_context,
    decode_template_payload, decode_variant, encode_template_payload, encode_validated_semantics, encode_value,
    read_symbol_reference, selected_semantic_sections, validate_decode_allocation, write_symbol_reference,
};
pub use codec::{EncodedSemanticSection, decode_semantics, encode_semantics};
pub use construction::{
    InterfaceSemanticCommitError, InterfaceSemanticIdRemap, InterfaceSemanticTableKind,
    commit_interface_semantic_fragments,
};
pub use interning::{
    ImportedGenericDeclaration, ImportedImplementation, ImportedRuntimeRequirement, ImportedSemanticRecord,
    ImportedSemantics, ImportedSourceProvenance, InterfaceSemanticInternError, InterfaceSymbolResolver,
};
pub use model::{
    ImportedAbiDependency, ImportedCallFacts, ImportedCallableContract, ImportedCallableParameterDefault,
    ImportedCallableSignature, ImportedConstraint, ImportedDeclarationTemplate, ImportedDeclaredType,
    ImportedPredicateDefinition, ImportedTargetProperty, ImportedTypeRequirements, InterfaceAbiDependency,
    InterfaceCallFacts, InterfaceCallableContract, InterfaceCallableInstance, InterfaceCallableInstanceId,
    InterfaceCallableParameterDefault, InterfaceCallableSignature, InterfaceCheckedTemplate,
    InterfaceCheckedTemplateBehavior, InterfaceCheckedTemplateDispatch, InterfaceCheckedTemplateInputKind,
    InterfaceCheckedTemplateNode, InterfaceCheckedTemplateOperation, InterfaceCoherenceRecord,
    InterfaceConstantProjection, InterfaceConstantTerm, InterfaceConstantTermId, InterfaceConstantValue,
    InterfaceConstantValueId, InterfaceConstantValueKind, InterfaceConstraint, InterfaceDeclarationTemplate,
    InterfaceDeclaredType, InterfaceDependencyContract, InterfaceDependencyContractId, InterfaceFailureOutcome,
    InterfaceGenericArgument, InterfaceGenericDeclaration, InterfaceGenericSubstitution,
    InterfaceGenericSubstitutionId, InterfaceIds, InterfaceImplementationInstance, InterfaceImplementationInstanceId,
    InterfaceImplementationRecord, InterfaceNormalOutcome, InterfacePredicateDefinition, InterfaceRuntimeRequirement,
    InterfaceSemanticRecord, InterfaceSemanticRecordKind, InterfaceSemantics, InterfaceSourceProvenance,
    InterfaceStaticReference, InterfaceStorageEffect, InterfaceTargetPropertyDependency, InterfaceTraitApplication,
    InterfaceTraitApplicationId, InterfaceType, InterfaceTypeId, InterfaceTypeRepresentation,
    InterfaceTypeRequirements,
};
pub(crate) use validation::validate_constraint_templates;
