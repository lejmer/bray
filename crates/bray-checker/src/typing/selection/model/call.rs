use std::collections::BTreeSet;
use std::sync::Arc;

use bray_base::shared_slice;
use bray_bound_tree::{
    BoundArgument, BoundExpressionId, BoundGenericArgument, BoundResolvedCall, DeclaredValueTypeTerm, MemberTarget,
};
use bray_symbols::{
    CallableContractTemplate, CallableParameterDefaultProviderSymbolId, CallableParameterSymbolId, CallableSignature,
    GenericSubstitutionId, ImplementationRequirementKey, ImplementationSelection, TypeId,
};

use super::SelectionCandidateKey;

/// Receiver authority relevant to method candidate applicability.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ReceiverCapability {
    /// Shared observation only.
    Shared,
    /// Exclusive mutation without ownership transfer.
    Mutable,
    /// Ownership without mutable local authority.
    Owned,
    /// Ownership with mutable local authority.
    OwnedMutable,
}

/// The receiver occurrence and authority supplied by method-call syntax.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ReceiverSelection {
    expression: BoundExpressionId,
    capability: ReceiverCapability,
}

impl ReceiverSelection {
    /// Creates a method receiver selection input.
    pub const fn new(expression: BoundExpressionId, capability: ReceiverCapability) -> Self {
        Self { expression, capability }
    }

    /// Returns the receiver expression occurrence.
    pub const fn expression(self) -> BoundExpressionId {
        self.expression
    }

    /// Returns the receiver authority available to candidate selection.
    pub const fn capability(self) -> ReceiverCapability {
        self.capability
    }
}

/// Non-type participation state for one callable candidate.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum CallableCandidateState {
    /// The candidate is visible, target-available, and satisfies static constraints.
    Available,
    /// The candidate exists but is not visible from the requesting context.
    Inaccessible,
    /// Target availability or static constraints exclude the candidate.
    Unavailable,
    /// The candidate signature or declaration contains prior recovery.
    Recovered,
}

/// One typed implementation-selection result supplied with a candidate.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ImplementationSelectionEvidence {
    requirement: ImplementationRequirementKey,
    selection: ImplementationSelection,
}

impl ImplementationSelectionEvidence {
    /// Creates evidence for one exact implementation requirement.
    pub const fn new(requirement: ImplementationRequirementKey, selection: ImplementationSelection) -> Self {
        Self { requirement, selection }
    }

    /// Returns the exact implementation requirement.
    pub const fn requirement(&self) -> ImplementationRequirementKey {
        self.requirement
    }

    /// Returns the typed implementation-selection result.
    pub const fn selection(&self) -> &ImplementationSelection {
        &self.selection
    }
}

/// One callable target considered by exact argument and receiver applicability checking.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CallableCandidate {
    key: SelectionCandidateKey,
    resolution: BoundResolvedCall,
    callable_type: TypeId,
    declaration_signature: Option<CallableSignature>,
    parameter_borrows: Option<Arc<[Option<bray_symbols::BorrowKind>]>>,
    contract: Option<Arc<CallableContractTemplate>>,
    result: TypeId,
    defaults: Arc<[(CallableParameterSymbolId, CallableParameterDefaultProviderSymbolId)]>,
    generic_substitution: Option<GenericSubstitutionId>,
    implementation_selections: Arc<[ImplementationSelectionEvidence]>,
    state: CallableCandidateState,
}

impl CallableCandidate {
    /// Creates a callable candidate and its available runtime defaults.
    pub fn new(
        key: impl Into<SelectionCandidateKey>,
        resolution: BoundResolvedCall,
        signature: CallableSignature,
        defaults: impl IntoIterator<Item = (CallableParameterSymbolId, CallableParameterDefaultProviderSymbolId)>,
        state: CallableCandidateState,
    ) -> Self {
        let mut defaults = defaults.into_iter().collect::<Vec<_>>();

        let substitution = match resolution.target() {
            bray_bound_tree::BoundCallableTarget::Declaration(instance)
            | bray_bound_tree::BoundCallableTarget::TraitView { member: instance, .. } => Some(instance.substitution()),
            _ => None,
        };

        defaults.sort_unstable_by_key(|(parameter, _)| *parameter);

        Self {
            key: key.into(),
            resolution,
            callable_type: signature.callable_type(),
            result: signature.result(),
            declaration_signature: Some(signature),
            parameter_borrows: None,
            contract: None,
            defaults: defaults.into(),
            generic_substitution: substitution,
            implementation_selections: Arc::new([]),
            state,
        }
    }

    /// Creates a candidate from a value whose converged type is callable.
    pub(crate) fn value(
        key: DeclaredValueTypeTerm,
        resolution: BoundResolvedCall,
        callable_type: TypeId,
        result: TypeId,
        state: CallableCandidateState,
    ) -> Self {
        Self {
            key: SelectionCandidateKey::Value(key),
            resolution,
            callable_type,
            declaration_signature: None,
            parameter_borrows: None,
            contract: None,
            result,
            defaults: Arc::new([]),
            generic_substitution: None,
            implementation_selections: Arc::new([]),
            state,
        }
    }

    /// Retains the declaration semantics available for a directly selected callable member.
    pub(crate) fn with_declaration(
        mut self,
        signature: CallableSignature,
        defaults: impl IntoIterator<Item = (CallableParameterSymbolId, CallableParameterDefaultProviderSymbolId)>,
    ) -> Self {
        let substitution = match self.resolution.target() {
            bray_bound_tree::BoundCallableTarget::Declaration(instance)
            | bray_bound_tree::BoundCallableTarget::TraitView { member: instance, .. } => instance.substitution(),
            _ => unreachable!("declaration semantics require a declaration target"),
        };

        let mut defaults = defaults.into_iter().collect::<Vec<_>>();

        defaults.sort_unstable_by_key(|(parameter, _)| *parameter);

        self.declaration_signature = Some(signature);
        self.defaults = defaults.into();
        self.generic_substitution = Some(substitution);

        self
    }

    /// Creates a compile-time predicate candidate with a concrete callable surface.
    pub(crate) fn predicate(
        key: impl Into<SelectionCandidateKey>,
        resolution: BoundResolvedCall,
        callable_type: TypeId,
        result: TypeId,
        substitution: GenericSubstitutionId,
        state: CallableCandidateState,
    ) -> Self {
        Self {
            key: key.into(),
            resolution,
            callable_type,
            declaration_signature: None,
            parameter_borrows: None,
            contract: None,
            result,
            defaults: Arc::new([]),
            generic_substitution: Some(substitution),
            implementation_selections: Arc::new([]),
            state,
        }
    }

    /// Preserves declared parameter borrowing before generic substitution.
    pub(crate) fn with_parameter_borrows(
        mut self,
        borrows: impl IntoIterator<Item = Option<bray_symbols::BorrowKind>>,
    ) -> Self {
        self.parameter_borrows = Some(shared_slice(borrows));

        self
    }

    pub(crate) fn parameter_borrows(&self) -> Option<&[Option<bray_symbols::BorrowKind>]> {
        self.parameter_borrows.as_deref()
    }

    pub(crate) const fn with_generic_substitution(mut self, substitution: GenericSubstitutionId) -> Self {
        self.generic_substitution = Some(substitution);

        self
    }

    /// Supplies source or imported contract clauses for a declaration candidate.
    pub(crate) fn with_contract(mut self, contract: CallableContractTemplate) -> Self {
        self.contract = Some(Arc::new(contract));

        self
    }

    /// Preserves abstract member dispatch, whose subject is what the trait's `Self` stands for in the member.
    pub(crate) fn with_trait_dispatch(
        mut self,
        values: &bray_symbols::SemanticValueStore,
        dispatch: bray_symbols::ImplementationRequirementKey,
    ) -> Self {
        self.resolution = self.resolution.with_trait_dispatch(dispatch);

        if let Some(substitution) = self.generic_substitution {
            let trait_definition = values.trait_application_data(dispatch.trait_application()).definition();

            let substitution = values
                .generic_substitution_data(substitution)
                .clone()
                .with_contextual_self(bray_symbols::SelfTypeContext::Trait(trait_definition), dispatch.subject());

            self.generic_substitution = Some(
                values
                    .intern_generic_substitution(substitution)
                    .expect("a dispatched member's substitution interns with its receiver type"),
            );
        }

        self
    }

    /// Adds typed implementation-selection results used by the callable target.
    pub fn with_implementation_selections(
        mut self,
        selections: impl IntoIterator<Item = ImplementationSelectionEvidence>,
    ) -> Self {
        let mut selections = selections.into_iter().collect::<Vec<_>>();

        if selections.is_empty() {
            return self;
        }

        let witnesses = self
            .resolution
            .implementation_witnesses()
            .iter()
            .copied()
            .chain(selections.iter().filter_map(|selection| match selection.selection() {
                ImplementationSelection::Selected(witness) => Some(*witness),
                ImplementationSelection::Deferred
                | ImplementationSelection::Unavailable
                | ImplementationSelection::Ambiguous(_) => None,
            }))
            .collect::<Vec<_>>();

        selections.extend(self.implementation_selections.iter().cloned());
        selections.sort_unstable_by_key(ImplementationSelectionEvidence::requirement);
        selections.dedup();

        self.resolution = self.resolution.clone().with_implementation_witnesses(witnesses);

        self.implementation_selections = selections.into();

        self
    }

    /// Returns the stable semantic key used for deterministic ordering.
    pub const fn key(&self) -> &SelectionCandidateKey {
        &self.key
    }

    /// Returns the selected target and result this candidate would commit.
    pub const fn resolution(&self) -> &BoundResolvedCall {
        &self.resolution
    }

    /// Returns the canonical callable type.
    pub const fn callable_type(&self) -> TypeId {
        self.callable_type
    }

    /// Returns the declaration signature when the candidate names a declaration.
    pub(crate) const fn declaration_signature(&self) -> Option<&CallableSignature> {
        self.declaration_signature.as_ref()
    }

    pub(crate) fn contract(&self) -> Option<&CallableContractTemplate> {
        match &self.contract {
            Some(contract) => Some(contract.as_ref()),
            None => None,
        }
    }

    /// Returns the callable's checked result type before asynchronous wrapping.
    pub const fn result(&self) -> TypeId {
        self.result
    }

    /// Returns available parameter defaults in parameter-ID order.
    pub fn defaults(&self) -> &[(CallableParameterSymbolId, CallableParameterDefaultProviderSymbolId)] {
        &self.defaults
    }

    /// Returns this candidate's non-type participation state.
    pub const fn state(&self) -> CallableCandidateState {
        self.state
    }

    pub(crate) const fn generic_substitution(&self) -> Option<GenericSubstitutionId> {
        self.generic_substitution
    }

    pub(in crate::typing::selection) fn implementation_selections(&self) -> &[ImplementationSelectionEvidence] {
        &self.implementation_selections
    }
}

/// Inputs for selecting one exact callable and normalizing its argument mapping.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CallableSelectionRequest {
    pub(in crate::typing::selection) expression: BoundExpressionId,
    pub(in crate::typing::selection) callee_member: Option<MemberTarget>,
    pub(in crate::typing::selection) receiver: Option<ReceiverSelection>,
    pub(in crate::typing::selection) generic_arguments: Arc<[BoundGenericArgument]>,
    pub(in crate::typing::selection) arguments: Arc<[BoundArgument]>,
    pub(in crate::typing::selection) candidates: Vec<CallableCandidate>,
    pub(in crate::typing::selection) formed_views: BTreeSet<(BoundExpressionId, TypeId)>,
    pub(in crate::typing::selection) is_final: bool,
}

impl CallableSelectionRequest {
    /// Creates a callable selection request from binder-enumerated candidates.
    pub fn new(
        expression: BoundExpressionId,
        callee_member: Option<MemberTarget>,
        receiver: Option<ReceiverSelection>,
        generic_arguments: impl IntoIterator<Item = BoundGenericArgument>,
        arguments: impl IntoIterator<Item = BoundArgument>,
        candidates: impl IntoIterator<Item = CallableCandidate>,
    ) -> Self {
        let candidates = Self::canonical_candidates(candidates);

        Self {
            expression,
            callee_member,
            receiver,
            generic_arguments: shared_slice(generic_arguments),
            arguments: shared_slice(arguments),
            candidates,
            formed_views: BTreeSet::new(),
            is_final: false,
        }
    }

    /// Sets which values of the arguments can become the trait view that a parameter names, each with that view.
    pub(crate) fn with_formed_views(mut self, formed_views: BTreeSet<(BoundExpressionId, TypeId)>) -> Self {
        self.formed_views = formed_views;

        self
    }

    /// Sets whether an argument that has no type by now never gets one.
    pub(crate) const fn with_final_types(mut self, is_final: bool) -> Self {
        self.is_final = is_final;

        self
    }

    pub(crate) fn canonical_candidates(
        candidates: impl IntoIterator<Item = CallableCandidate>,
    ) -> Vec<CallableCandidate> {
        let mut candidates = candidates.into_iter().collect::<Vec<_>>();

        super::super::order::sort_by_key(&mut candidates, CallableCandidate::key);

        candidates
    }

    /// Returns the call expression occurrence that owns this selection.
    pub const fn expression(&self) -> BoundExpressionId {
        self.expression
    }

    /// Returns the exact selected member when the callee is a member access.
    pub const fn callee_member(&self) -> Option<&MemberTarget> {
        self.callee_member.as_ref()
    }

    /// Returns the method receiver when the call has one.
    pub const fn receiver(&self) -> Option<ReceiverSelection> {
        self.receiver
    }

    /// Returns explicit generic arguments in source order.
    pub fn generic_arguments(&self) -> &[BoundGenericArgument] {
        &self.generic_arguments
    }

    /// Returns explicit source arguments in evaluation order.
    pub fn arguments(&self) -> &[BoundArgument] {
        &self.arguments
    }
}
