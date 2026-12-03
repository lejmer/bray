use std::sync::Arc;

use super::{InterfaceGenericSubstitutionId, InterfaceIds};
use crate::InterfaceSymbolReference;

/// One artifact-stable generic argument.
pub type InterfaceGenericArgument = bray_symbols::GenericArgument<InterfaceIds>;

/// One artifact-stable generic substitution.
pub type InterfaceGenericSubstitution = bray_symbols::GenericSubstitutionData<InterfaceIds>;

/// One applied trait using artifact-local semantic references.
pub type InterfaceTraitApplication = bray_symbols::TraitApplicationData<InterfaceIds>;

/// One selected implementation witness using artifact-local semantic references.
pub type InterfaceImplementationInstance = bray_symbols::ImplementationInstanceData<InterfaceIds>;

/// One substituted callable definition using artifact-local semantic references.
pub type InterfaceCallableInstance = bray_symbols::CallableInstanceData<InterfaceIds>;

/// One exact selected static reference, with artifact-local semantic identities.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct InterfaceStaticReference {
    pub(crate) declaration: InterfaceSymbolReference,
    pub(crate) substitution: InterfaceGenericSubstitutionId,
    pub(crate) selected_witnesses: Arc<[super::InterfaceImplementationInstanceId]>,
    pub(crate) target: bray_target::TargetIdentity,
    pub(crate) closed: bool,
}

impl InterfaceStaticReference {
    /// Retains every identity component of an already selected static instance.
    pub fn new(declaration: InterfaceSymbolReference, substitution: InterfaceGenericSubstitutionId,
        selected_witnesses: impl IntoIterator<Item = super::InterfaceImplementationInstanceId>,
        target: bray_target::TargetIdentity, closed: bool,
    ) -> Self {
        Self { declaration, substitution, selected_witnesses: selected_witnesses.into_iter().collect(), target, closed }
    }
}
