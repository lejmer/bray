mod application;
mod bundle;
mod constant;
mod declaration;
mod dependency;
mod id;
mod record;
mod template;
mod ty;

pub use application::{
    InterfaceCallableInstance, InterfaceGenericArgument, InterfaceGenericSubstitution, InterfaceImplementationInstance,
    InterfaceStaticReference, InterfaceTraitApplication,
};
pub use bundle::InterfaceSemantics;
pub use constant::{
    InterfaceConstantProjection, InterfaceConstantTerm, InterfaceConstantValue, InterfaceConstantValueKind,
};
pub use declaration::{
    ImportedAbiDependency, ImportedCallFacts, ImportedCallableContract, ImportedCallableParameterDefault,
    ImportedCallableSignature, ImportedConstraint, ImportedDeclarationTemplate, ImportedDeclaredType,
    ImportedPredicateDefinition, ImportedTargetProperty, ImportedTypeRequirements, InterfaceAbiDependency,
    InterfaceCallFacts, InterfaceCallableContract, InterfaceCallableParameterDefault, InterfaceCallableSignature,
    InterfaceCoherenceRecord, InterfaceConstraint, InterfaceDeclarationTemplate, InterfaceDeclaredType,
    InterfaceGenericDeclaration, InterfaceImplementationRecord, InterfacePredicateDefinition,
    InterfaceTargetPropertyDependency, InterfaceTypeRepresentation, InterfaceTypeRequirements,
};
pub use dependency::{
    InterfaceDependencyContract, InterfaceFailureOutcome, InterfaceNormalOutcome, InterfaceStorageEffect,
};
pub use id::{
    InterfaceCallableInstanceId, InterfaceConstantTermId, InterfaceConstantValueId, InterfaceDependencyContractId,
    InterfaceGenericSubstitutionId, InterfaceIds, InterfaceImplementationInstanceId, InterfaceTraitApplicationId,
    InterfaceTypeId,
};
pub(in crate::semantic) use id::{Renumber, RenumberIds};
pub use record::{
    InterfaceRuntimeRequirement, InterfaceSemanticRecord, InterfaceSemanticRecordKind, InterfaceSourceProvenance,
};
pub use template::{
    InterfaceCheckedTemplate, InterfaceCheckedTemplateBehavior, InterfaceCheckedTemplateDispatch,
    InterfaceCheckedTemplateInputKind, InterfaceCheckedTemplateNode, InterfaceCheckedTemplateOperation,
};
pub use ty::InterfaceType;
