mod application;
mod bundle;
mod constant;
mod declaration;
mod dependency;
mod id;
mod record;
mod support;
mod template;
mod ty;

pub use application::{
    InterfaceCallableInstance, InterfaceGenericArgument, InterfaceGenericBinding,
    InterfaceGenericSubstitution, InterfaceImplementationInstance, InterfaceStaticReference, InterfaceTraitApplication,
};
pub use bundle::InterfaceSemantics;
pub use constant::{
    InterfaceConstantProjection, InterfaceConstantTerm, InterfaceConstantValue,
    InterfaceConstantValueKind,
};
pub use declaration::{
    InterfaceCallableParameterDefault, InterfaceCallableReceiver, InterfaceCallableSignature,
    InterfaceDeclaredType, InterfaceGenericDeclaration, InterfacePredicateDefinition,
    InterfacePredicateDefinitionState, InterfaceStorageMember, InterfaceStorageShape,
    InterfaceTypeRepresentation, InterfaceUnionStorageVariant, InterfaceUnionTag,
};
pub use dependency::{
    InterfaceDependencyContract, InterfaceFailureOutcome, InterfaceNormalOutcome, InterfaceStorageEffect,
};
pub(in crate::semantic) use id::{Renumber, RenumberIds};
pub use id::{
    InterfaceCallableInstanceId, InterfaceCheckedTemplateId, InterfaceConstantTermId,
    InterfaceConstantValueId, InterfaceDependencyContractId, InterfaceGenericSubstitutionId,
    InterfaceIds, InterfaceImplementationInstanceId, InterfaceTraitApplicationId, InterfaceTypeId,
};
pub use record::{
    InterfaceAbiDependency, InterfaceCallableContract,         InterfaceCoherenceRecord, InterfaceConstraint,
    InterfaceImplementationRecord,     InterfaceRuntimeRequirement, InterfaceSemanticRecord, InterfaceSemanticRecordKind,
    InterfaceSourceProvenance, InterfaceTargetPropertyDependency,
    };
pub use support::{
    InterfaceImplementationReference, InterfaceSupportEntity, InterfaceSupportImplementation,
    InterfaceTemplateReference,
};
pub use template::{
    InterfaceCheckedTemplate, InterfaceCheckedTemplateBehavior, InterfaceCheckedTemplateDispatch,
    InterfaceCheckedTemplateExecution, InterfaceCheckedTemplateIndexCall,
    InterfaceCheckedTemplateInput, InterfaceCheckedTemplateInputKind, InterfaceCheckedTemplateNode,
    InterfaceCheckedTemplateOperation, InterfaceCheckedTemplateTemporary,
    InterfaceDeclarationTemplate,
};
pub(crate) use template::InterfaceTemplateReferenceMap;
pub use ty::{InterfaceCallableParameter, InterfaceType};
