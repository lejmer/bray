use std::collections::HashSet;
use std::sync::Arc;

use bray_bound_tree::BoundUnitKey;
use bray_symbols::{AnySymbolId, CallableDefinitionId, ProductIdentity};

use crate::{
    MirBlock, MirBlockId, MirCleanupPhase, MirFrameDescriptor, MirHelperReference, MirOperand, MirOperation,
    MirOperationId, MirOperationKind, MirScopeEnd, MirSourceOrigin, MirStorage, MirStorageId, MirTargetContract,
    MirTerminator, MirTerminatorKind, MirUnitId, MirUnitKind, MirValue, MirValueId,
};

/// Stable role of one generated lifecycle definition.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum MirGeneratedLifecycleRole {
    /// Resolves child runs without consuming the retained incident.
    Quiesce,
    /// Runs semantic finalization while preserving its completion.
    StaticFinalize,
    /// Runs semantic destruction.
    Destroy(crate::MirDestructionDisposition),
    /// Resolves buffer contents while retaining the live buffer's local allowance.
    ReleaseBuffer,
    /// Releases an owned indirection's storage without cleaning its moved-out target.
    ReleaseOwnedStorage,
    /// Runs one checked cleanup phase.
    Cleanup(MirCleanupPhase),
}

impl MirGeneratedLifecycleRole {
    /// Returns the semantic operation implemented by this generated role.
    pub const fn phase(self) -> bray_bound_tree::LifecyclePhase {
        use bray_bound_tree::LifecyclePhase;

        match self {
            MirGeneratedLifecycleRole::StaticFinalize => LifecyclePhase::Finalize,
            MirGeneratedLifecycleRole::Destroy(_)
            | MirGeneratedLifecycleRole::ReleaseBuffer
            | MirGeneratedLifecycleRole::ReleaseOwnedStorage => LifecyclePhase::Destroy,
            MirGeneratedLifecycleRole::Quiesce => LifecyclePhase::Quiesce,
            MirGeneratedLifecycleRole::Cleanup(MirCleanupPhase::TaskCancellation) => LifecyclePhase::Cancel,
            MirGeneratedLifecycleRole::Cleanup(MirCleanupPhase::LifecycleResolution) => LifecyclePhase::Resolve,
        }
    }

    /// Returns the stable role represented by an exact lifecycle helper reference.
    pub const fn from_reference(reference: &MirHelperReference) -> Option<Self> {
        match reference {
            MirHelperReference::Quiesce(_) => Some(Self::Quiesce),
            MirHelperReference::StaticFinalize(_) => Some(Self::StaticFinalize),
            MirHelperReference::Destroy(_, disposition) => Some(Self::Destroy(*disposition)),
            MirHelperReference::ReleaseBuffer(_) => Some(Self::ReleaseBuffer),
            MirHelperReference::ReleaseOwnedStorage(_) => Some(Self::ReleaseOwnedStorage),
            MirHelperReference::Cleanup { phase, .. } => Some(Self::Cleanup(*phase)),
            MirHelperReference::LifecycleFrame { role, .. } => Some(*role),
            MirHelperReference::AnonymousCallable(_)
            | MirHelperReference::DeclaredCallable(_)
            | MirHelperReference::TraitViewEntry(_)
            | MirHelperReference::DefaultValue(_)
            | MirHelperReference::Predicate(_)
            | MirHelperReference::TypeForm(_)
            | MirHelperReference::Conversion(_)
            | MirHelperReference::PanicReport
            | MirHelperReference::StandardLibrary(_)
            | MirHelperReference::CreateFrame(_)
            | MirHelperReference::ComposeAwaitedFrame(_)
            | MirHelperReference::CommitAwaitedCompletion(_)
            | MirHelperReference::DestroyTerminalTask => None,
        }
    }
}

/// Stable identity of one generated lifecycle definition.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MirGeneratedLifecycleKey {
    role: MirGeneratedLifecycleRole,
    type_identity: [u8; 32],
    execution: bray_symbols::CallableExecution,
}

#[cfg(test)]
mod tests {
    use super::{MirGeneratedLifecycleKey, MirGeneratedLifecycleRole};
    use crate::MirCleanupPhase;

    #[test]
    fn generated_lifecycle_identity_uses_role_and_structural_type_identity() {
        let identity = [7; 32];

        let finalize = MirGeneratedLifecycleKey::new(MirGeneratedLifecycleRole::StaticFinalize, identity);

        let destroy = MirGeneratedLifecycleKey::new(
            MirGeneratedLifecycleRole::Destroy(crate::MirDestructionDisposition::Dynamic),
            identity,
        );

        let cleanup = MirGeneratedLifecycleKey::new(
            MirGeneratedLifecycleRole::Cleanup(MirCleanupPhase::LifecycleResolution),
            identity,
        );

        assert_ne!(finalize, destroy);
        assert_ne!(destroy, cleanup);

        let equivalent_type = MirGeneratedLifecycleKey::new(MirGeneratedLifecycleRole::StaticFinalize, identity);

        assert_eq!(finalize, equivalent_type);

        let other_type_identity = MirGeneratedLifecycleKey::new(MirGeneratedLifecycleRole::StaticFinalize, [8; 32]);

        assert_ne!(finalize, other_type_identity);
    }
}

impl MirGeneratedLifecycleKey {
    /// Creates a stable generated lifecycle identity.
    pub const fn new(role: MirGeneratedLifecycleRole, type_identity: [u8; 32]) -> Self {
        Self {
            role,
            type_identity,
            execution: bray_symbols::CallableExecution::Synchronous,
        }
    }

    /// Selects an admitted protected frame for this generated lifecycle definition.
    pub const fn with_execution(mut self, execution: bray_symbols::CallableExecution) -> Self {
        self.execution = execution;

        self
    }

    /// Returns whether the definition is a direct helper or an admitted frame factory.
    pub const fn execution(&self) -> bray_symbols::CallableExecution {
        self.execution
    }

    /// Returns the generated lifecycle role.
    pub const fn role(&self) -> MirGeneratedLifecycleRole {
        self.role
    }

    /// Returns the stable structural type identity.
    pub const fn type_identity(&self) -> [u8; 32] {
        self.type_identity
    }
}

/// Artifact-local identity of one independently encoded executable template.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MirExecutableTemplateId(u32);

impl MirExecutableTemplateId {
    /// The declaration-owned root body in an executable-template family.
    pub const ROOT: Self = Self(0);

    /// Creates an executable-template identity from its canonical family ordinal.
    pub const fn new(raw: u32) -> Self {
        Self(raw)
    }

    /// Returns the canonical family ordinal.
    pub const fn raw(self) -> u32 {
        self.0
    }
}

/// Stable identity of one imported root or nested executable template.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MirImportedExecutableKey {
    owner: AnySymbolId,
    template: MirExecutableTemplateId,
    platform_service: Option<bray_runtime_interface::PlatformServiceRole>,
}

impl MirImportedExecutableKey {
    /// Creates one imported executable identity within a declaration-owned template family.
    pub const fn new(owner: AnySymbolId, template: MirExecutableTemplateId) -> Self {
        Self { owner, template, platform_service: None }
    }

    /// Returns an imported executable associated with a private platform-service role.
    pub const fn with_platform_service(mut self, role: Option<bray_runtime_interface::PlatformServiceRole>) -> Self {
        self.platform_service = role;

        self
    }

    /// Returns the imported declaration that owns the template family.
    pub const fn owner(&self) -> AnySymbolId {
        self.owner
    }

    /// Returns the artifact-local template identity.
    pub const fn template(&self) -> MirExecutableTemplateId {
        self.template
    }

    /// Returns the private platform-service role implemented by this executable.
    pub const fn platform_service(self) -> Option<bray_runtime_interface::PlatformServiceRole> {
        self.platform_service
    }
}

/// Stable semantic key of one MIR unit.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum MirUnitKey {
    /// MIR lowered from one checked bound unit.
    Bound(BoundUnitKey),
    /// MIR synthesized for one executable product host.
    ExecutableHost(ProductIdentity),
    /// MIR synthesized for one type-specialized lifecycle role.
    GeneratedLifecycle(MirGeneratedLifecycleKey),
    /// MIR lowered from a concrete checked predicate graph.
    Predicate(crate::MirPredicateKey),
    /// MIR supplied by the compiler for one exact callable declaration.
    CompilerProvidedCallable(CallableDefinitionId),
    /// A bodyless callable referenced by generated MIR.
    ExternalCallable(CallableDefinitionId),
    /// A body reconstructed from a dependency's checked executable template.
    ImportedExecutable(MirImportedExecutableKey),
    /// A bodyless runtime-default provider referenced from another package.
    ExternalRuntimeDefault(AnySymbolId),
}

impl MirUnitKey {
    /// Whether the unit belongs to a static, not to something that can be called.
    pub fn belongs_to_static(&self) -> bool {
        match self {
            Self::Bound(key) => key.declared_owner().kind() == bray_symbols::SymbolKind::Static,
            Self::ImportedExecutable(key) => matches!(key.owner(), AnySymbolId::Static(_)),
            Self::ExecutableHost(_)
            | Self::GeneratedLifecycle(_)
            | Self::Predicate(_)
            | Self::CompilerProvidedCallable(_)
            | Self::ExternalCallable(_)
            | Self::ExternalRuntimeDefault(_) => false,
        }
    }
}

/// One immutable backend-independent MIR unit.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct MirUnit {
    pub(super) key: MirUnitKey,
    pub(super) unit: MirUnitId,
    pub(super) source: MirSourceOrigin,
    pub(super) target: MirTargetContract,
    pub(super) kind: MirUnitKind,
    pub(super) frame_descriptor: Option<MirFrameDescriptor>,
    pub(super) cleanup_continuation: Option<crate::MirCleanupContinuation>,
    pub(super) cleanup_candidates: Arc<[MirOperationId]>,
    /// How control leaves at each cleanup candidate, in the order of the candidates.
    pub(super) cleanup_exits: Arc<[crate::MirCleanupExit]>,
    pub(super) asserted_checks: Arc<[MirBlockId]>,
    pub(super) entry_checks: Arc<[MirBlockId]>,
    pub(super) required_proofs: Arc<[(MirBlockId, crate::MirRequiredProof)]>,
    pub(super) scope_ends: Arc<[MirScopeEnd]>,
    pub(super) entry: MirBlockId,
    pub(super) blocks: Arc<[MirBlock]>,
    pub(super) operations: Arc<[MirOperation]>,
    pub(super) storages: Arc<[MirStorage]>,
    pub(super) values: Arc<[MirValue]>,
    /// The properties of the target that the flow checker relied on when it decided about the body.
    pub(super) assumed_targets: bray_symbols::TargetInputs,
}

impl MirUnit {
    /// Verifies the complete structural contract of a unit at an explicit boundary.
    ///
    /// # Errors
    ///
    /// Returns the first broken rule and the unit part where validation found it.
    pub fn validate(&self) -> Result<(), crate::MirValidationError> {
        super::validation::validate_unit(self)
    }

    /// Returns the stable semantic unit key.
    pub const fn key(&self) -> &MirUnitKey {
        &self.key
    }

    /// Returns the compilation-local MIR unit identity.
    pub const fn unit(&self) -> MirUnitId {
        self.unit
    }

    /// Returns the source or generated-product origin.
    pub const fn source(&self) -> &MirSourceOrigin {
        &self.source
    }

    /// Returns target properties used to construct this MIR.
    pub const fn target(&self) -> &MirTargetContract {
        &self.target
    }

    /// Returns the unit's representation category.
    pub const fn kind(&self) -> &MirUnitKind {
        &self.kind
    }

    /// Returns the hidden protected-frame descriptor when this unit owns one.
    pub const fn frame_descriptor(&self) -> Option<&MirFrameDescriptor> {
        self.frame_descriptor.as_ref()
    }

    /// Returns receiver cleanup that resumes in the caller's owning continuation.
    pub const fn cleanup_continuation(&self) -> Option<&crate::MirCleanupContinuation> {
        self.cleanup_continuation.as_ref()
    }

    /// Returns the cleanup candidates that elaboration has not replaced yet, in operation order.
    pub fn cleanup_candidates(&self) -> &[MirOperationId] {
        &self.cleanup_candidates
    }

    /// Returns whether an operation is a cleanup candidate.
    pub fn is_cleanup_candidate(&self, operation: MirOperationId) -> bool {
        self.cleanup_candidates.binary_search(&operation).is_ok()
    }

    /// Returns how control leaves at a cleanup candidate.
    pub fn cleanup_exit(&self, candidate: MirOperationId) -> crate::MirCleanupExit {
        let index = self
            .cleanup_candidates
            .binary_search(&candidate)
            .unwrap_or_else(|_| panic!("{candidate:?} is a cleanup candidate of {:?}", self.key));

        self.cleanup_exits[index]
    }

    /// Returns the blocks that end in an asserted check the flow checker has not decided yet, in block order.
    pub fn asserted_checks(&self) -> &[MirBlockId] {
        &self.asserted_checks
    }

    /// Returns the blocks that end in a check of what the declaration asserts beyond the trait member that it fulfills, in
    /// block order. Only a call through the trait runs them, because any other caller checks the conditions itself.
    pub fn entry_checks(&self) -> &[MirBlockId] {
        &self.entry_checks
    }

    /// Returns the block behind the entry check that ends `block`, if one does.
    pub fn after_entry_check(&self, block: MirBlockId) -> Option<&crate::MirEdge> {
        self.entry_checks.binary_search(&block).ok()?;

        match self.block(block)?.terminator().kind() {
            MirTerminatorKind::Branch { then_edge, .. } => Some(then_edge),
            terminator => panic!("the entry check of {block:?} is a branch: {terminator:?}"),
        }
    }

    /// Returns what the flow checker has to prove at the end of some blocks, in block order. Only a body that the body
    /// check has not accepted yet has any.
    pub fn required_proofs(&self) -> &[(MirBlockId, crate::MirRequiredProof)] {
        &self.required_proofs
    }

    /// Returns the points of a block where control leaves a lexical scope, in the order in which they are reached.
    /// Only a body that the flow checker has not accepted yet has any.
    pub fn scope_ends(&self, block: MirBlockId) -> &[MirScopeEnd] {
        let start = self.scope_ends.partition_point(|end| end.block() < block);
        let length = self.scope_ends[start..].partition_point(|end| end.block() == block);

        &self.scope_ends[start..start + length]
    }

    /// Returns the properties of the target that the flow checker relied on when it decided about the body.
    pub const fn assumed_targets(&self) -> &bray_symbols::TargetInputs {
        &self.assumed_targets
    }

    /// Records the properties of the target that the flow checker relied on.
    #[must_use]
    pub fn with_assumed_targets(
        mut self,
        _capability: bray_mir_construction::MirConstructionCapability,
        targets: bray_symbols::TargetInputs,
    ) -> Self {
        self.assumed_targets = targets;

        self
    }

    /// Applies what the flow checker decided: each block in `results` continues where the proven result of its check
    /// leads, and the other checks stay for run time. Nothing changes its identity, so a plan for the body still
    /// applies.
    pub fn with_decided_checks(
        mut self,
        _capability: bray_mir_construction::MirConstructionCapability,
        results: &std::collections::BTreeMap<MirBlockId, bool>,
    ) -> Self {
        let blocks = Arc::make_mut(&mut self.blocks);

        for (block, holds) in results {
            assert!(
                self.asserted_checks.binary_search(block).is_ok(),
                "{block:?} ends in an asserted check"
            );

            let index = block.to_index().expect("a check's block has a local slot");
            let terminator = &mut blocks[index].terminator;

            let MirTerminatorKind::Branch { then_edge, else_edge, .. } = terminator.kind() else {
                panic!("the asserted check of {block:?} is a branch");
            };

            let edge = if *holds {
                then_edge
            } else {
                else_edge
            };

            // The terminator is replaced, so its edge and source move into the new one as copies.
            *terminator = MirTerminator::new(terminator.source().clone(), MirTerminatorKind::Goto(edge.clone()));
        }

        self.asserted_checks = Arc::from([]);
        self.required_proofs = Arc::from([]);
        self.scope_ends = Arc::from([]);

        self
    }

    /// Retains only the synchronous body after its cleanup entries have been handed to callers.
    pub fn synchronous_body(
        &self,
        capability: bray_mir_construction::MirConstructionCapability,
    ) -> Result<Self, super::MirCapacityError> {
        // Node tables remain shared until reconstruction removes the external tail roots.
        let mut body = self.clone();

        body.cleanup_continuation = None;

        super::reconstruction::reconstruct_reachable(capability, &body).map(|(body, _)| body)
    }

    /// Realizes callback execution requirements without changing control flow or identity.
    pub fn with_frame_execution_requirements(
        mut self,
        _capability: bray_mir_construction::MirConstructionCapability,
        requirements: &[[&'static [bray_runtime_interface::ExecutionLaneRequirement]; 3]],
    ) -> Self {
        self.frame_descriptor
            .as_mut()
            .expect("callback requirements belong to a protected frame")
            .set_execution_requirements(requirements);

        self
    }

    /// Selects the runtime roles that also secure a wait for the admissions and discharges in `waiting`.
    pub fn with_waiting_owners(
        mut self,
        _capability: bray_mir_construction::MirConstructionCapability,
        waiting: &std::collections::BTreeSet<MirOperationId>,
    ) -> Self {
        let operations = Arc::make_mut(&mut self.operations);

        for id in waiting {
            let operation = id
                .to_index()
                .and_then(|index| operations.get_mut(index))
                .expect("a waiting owner belongs to the body");

            let (runtime, role) = match &mut operation.kind {
                crate::MirOperationKind::AdmitOutgoing { runtime, .. } => {
                    (runtime, bray_runtime_interface::RuntimeAbiRole::WaitingAdmission)
                }
                crate::MirOperationKind::DischargeOutgoing { runtime, .. } => {
                    (runtime, bray_runtime_interface::RuntimeAbiRole::WaitingDischarge)
                }
                kind => panic!("only an admission or a discharge can secure a wait, got {kind:?}"),
            };

            *runtime = crate::MirRuntimeReference::new(role, runtime.abi_version());
        }

        self
    }

    /// Replaces what calls of the body promise with stronger contracts than the ones they select. A call that can't fail
    /// any more continues where it completes. Nothing changes its identity.
    pub fn with_call_behaviors(
        mut self,
        _capability: bray_mir_construction::MirConstructionCapability,
        behaviors: impl IntoIterator<Item = (MirOperationId, Arc<bray_symbols::CallablePhaseBehaviors>)>,
    ) -> Self {
        let operations = Arc::make_mut(&mut self.operations);
        let mut completing = std::collections::BTreeSet::new();

        for (id, behavior) in behaviors {
            let operation = id.to_index().and_then(|index| operations.get_mut(index));

            let Some(
                crate::MirOperationKind::Call(call)
                | crate::MirOperationKind::Async(crate::MirAsyncOperation::CreateFrame {
                    initializer: crate::MirFrameInitializer::Callable(call),
                    ..
                }),
            ) = operation.map(|operation| &mut operation.kind)
            else {
                panic!("{id:?} is a call of {:?}", self.key);
            };

            **call = call.as_ref().clone().with_phase_behaviors(behavior);

            if call.has_non_unwinding_invocation() {
                completing.insert(id);
            }
        }

        if completing.is_empty() {
            return self;
        }

        for block in Arc::make_mut(&mut self.blocks) {
            let completes = block.operations().last().is_some_and(|last| completing.contains(last));

            if let MirTerminatorKind::CheckCallOutcome { completed, .. } = block.terminator.kind()
                && completes
            {
                block.terminator =
                    MirTerminator::new(block.terminator.source().clone(), MirTerminatorKind::Goto(completed.clone()));
            }
        }

        self
    }

    /// Adds storage that the body reaches without naming it, and returns its identity.
    pub fn with_reached_storage(
        mut self,
        _capability: bray_mir_construction::MirConstructionCapability,
        source: crate::MirSourceAnchor,
        kind: crate::MirStorageKind,
        ty: bray_symbols::TypeId,
    ) -> (Self, MirStorageId) {
        let slot = u32::try_from(self.storages.len()).expect("a body has few storages");
        let storage = crate::MirStorage::new(source, kind, ty, None);

        self.storages = self.storages.iter().cloned().chain([storage]).collect();

        let id = MirStorageId::from_slot(self.unit, slot);

        (self, id)
    }

    /// Records the places of the body that raw memory operations reach through their pointers.
    pub fn with_accessed_places(
        mut self,
        _capability: bray_mir_construction::MirConstructionCapability,
        places: impl IntoIterator<Item = (MirOperationId, crate::MirPlace)>,
    ) -> Self {
        let operations = Arc::make_mut(&mut self.operations);

        for (id, place) in places {
            let operation = id.to_index().and_then(|index| operations.get_mut(index));

            let Some(crate::MirOperationKind::Memory(memory)) = operation.map(|operation| &mut operation.kind) else {
                panic!("{id:?} is a raw memory operation of {:?}", self.key);
            };

            assert!(memory.pointee_effect().is_some(), "{id:?} moves or stores one value");

            memory.set_accessed(Some(place));
        }

        self
    }

    /// Returns the entry block.
    pub const fn entry(&self) -> MirBlockId {
        self.entry
    }

    /// Returns blocks in deterministic construction order.
    pub fn blocks(&self) -> &[MirBlock] {
        &self.blocks
    }

    /// Iterates blocks with their unit-local identities.
    pub fn blocks_with_ids(&self) -> impl ExactSizeIterator<Item = (MirBlockId, &MirBlock)> + Clone {
        self.blocks.iter().enumerate().map(|(index, block)| {
            let slot = u32::try_from(index).unwrap_or(u32::MAX);

            (MirBlockId::from_slot(self.unit, slot), block)
        })
    }

    /// Returns operations in deterministic construction order.
    pub fn operations(&self) -> &[MirOperation] {
        &self.operations
    }

    /// Iterates operations with their unit-local identities.
    pub fn operations_with_ids(&self) -> impl ExactSizeIterator<Item = (MirOperationId, &MirOperation)> {
        self.operations.iter().enumerate().map(|(index, operation)| {
            let slot = u32::try_from(index).unwrap_or(u32::MAX);

            (MirOperationId::from_slot(self.unit, slot), operation)
        })
    }

    /// Returns the values of the pointers that lowering makes to reach places. The borrows that compute them aren't
    /// borrows of the program.
    pub fn address_values(&self) -> HashSet<MirValueId> {
        self.operations
            .iter()
            .filter_map(|operation| match operation.kind() {
                MirOperationKind::Store { destination, value: MirOperand::Value(value), .. }
                    if destination.projections().is_empty()
                        && self
                            .storage(destination.storage())
                            .is_some_and(|storage| storage.addresses().is_some()) =>
                {
                    Some(*value)
                }
                _ => None,
            })
            .collect()
    }

    /// Returns storage allocations in deterministic construction order.
    pub fn storages(&self) -> &[MirStorage] {
        &self.storages
    }

    /// Iterates storage allocations with their unit-local identities.
    pub fn storages_with_ids(&self) -> impl ExactSizeIterator<Item = (MirStorageId, &MirStorage)> {
        self.storages.iter().enumerate().map(|(index, storage)| {
            let slot = u32::try_from(index).unwrap_or(u32::MAX);

            (MirStorageId::from_slot(self.unit, slot), storage)
        })
    }

    /// Returns values in deterministic construction order.
    pub fn values(&self) -> &[MirValue] {
        &self.values
    }

    /// Resolves a block owned by this unit.
    pub fn block(&self, id: MirBlockId) -> Option<&MirBlock> {
        self.local_index(id.unit(), id.to_index())
            .and_then(|index| self.blocks.get(index))
    }

    /// Resolves an operation owned by this unit.
    pub fn operation(&self, id: MirOperationId) -> Option<&MirOperation> {
        self.local_index(id.unit(), id.to_index())
            .and_then(|index| self.operations.get(index))
    }

    /// Resolves a storage allocation owned by this unit.
    pub fn storage(&self, id: MirStorageId) -> Option<&MirStorage> {
        self.local_index(id.unit(), id.to_index())
            .and_then(|index| self.storages.get(index))
    }

    /// Resolves a value owned by this unit.
    pub fn value(&self, id: MirValueId) -> Option<&MirValue> {
        self.local_index(id.unit(), id.to_index())
            .and_then(|index| self.values.get(index))
    }

    /// Resolves the semantic type carried by an operand owned by this unit.
    pub fn operand_type(&self, operand: &crate::MirOperand) -> Option<bray_symbols::TypeId> {
        resolve_operand_type(self.unit, &self.values, operand)
    }

    fn local_index(&self, unit: MirUnitId, index: Option<usize>) -> Option<usize> {
        (unit == self.unit).then_some(index).flatten()
    }
}

pub(super) fn resolve_operand_type(
    unit: MirUnitId,
    values: &[MirValue],
    operand: &crate::MirOperand,
) -> Option<bray_symbols::TypeId> {
    match operand {
        crate::MirOperand::Value(value) => (value.unit() == unit)
            .then_some(*value)
            .and_then(|value| value.to_index())
            .and_then(|index| values.get(index))
            .map(MirValue::ty),
        crate::MirOperand::Copy(place) | crate::MirOperand::Move(place) => Some(place.ty()),
        crate::MirOperand::Constant { ty, .. }
        | crate::MirOperand::ConstantTerm { ty, .. }
        | crate::MirOperand::Immediate { ty, .. } => Some(*ty),
    }
}
