use bray_bound_tree::BoundUnitIdentity;
use bray_mir_construction::MirConstructionCapability;
use bray_runtime_interface::ExecutableHostContract;
use bray_symbols::TypeId;

use crate::{
    MirBlock, MirBlockId, MirBlockKind, MirFrameDescriptor, MirHelperReference, MirOperation, MirOperationCommit,
    MirOperationId, MirOperationKind, MirPlace, MirScopeEnd, MirSourceAnchor, MirSourceOrigin, MirStorage,
    MirStorageId, MirStorageKind, MirTargetContract, MirTerminator, MirTerminatorKind, MirUnit, MirUnitId, MirUnitKey,
    MirUnitKind, MirValue, MirValueId, MirValueOrigin,
};

use super::MirCapacityError;

#[derive(Debug)]
pub(super) struct MirBlockBuilder {
    source: MirSourceAnchor,
    kind: MirBlockKind,
    parameters: Vec<MirValueId>,
    operations: Vec<MirOperationId>,
    terminator: Option<MirTerminator>,
}

/// Builder for one immutable MIR unit.
#[derive(Debug)]
pub struct MirUnitBuilder {
    key: MirUnitKey,
    unit: MirUnitId,
    source: MirSourceOrigin,
    allow_foreign_sources: bool,
    target: MirTargetContract,
    kind: MirUnitKind,
    frame_descriptor: Option<MirFrameDescriptor>,
    cleanup_continuation: Option<crate::MirCleanupContinuation>,
    cleanup_candidates: Vec<MirOperationId>,
    asserted_checks: Vec<MirBlockId>,
    scope_ends: Vec<MirScopeEnd>,
    blocks: Vec<MirBlockBuilder>,
    operations: Vec<MirOperation>,
    removed_operations: Vec<MirOperationId>,
    storages: Vec<MirStorage>,
    values: Vec<MirValue>,
}

impl MirUnitBuilder {
    pub(in crate::unit) fn retain_checked_sources(&mut self) {
        self.allow_foreign_sources = true;
    }

    /// Starts a unit without blocks that accepts only source anchors of its own.
    fn empty(
        key: MirUnitKey,
        unit: MirUnitId,
        source: MirSourceOrigin,
        target: MirTargetContract,
        kind: MirUnitKind,
    ) -> Self {
        Self {
            key,
            unit,
            source,
            allow_foreign_sources: false,
            target,
            kind,
            frame_descriptor: None,
            cleanup_continuation: None,
            cleanup_candidates: Vec::new(),
            asserted_checks: Vec::new(),
            scope_ends: Vec::new(),
            blocks: Vec::new(),
            operations: Vec::new(),
            removed_operations: Vec::new(),
            storages: Vec::new(),
            values: Vec::new(),
        }
    }

    pub(super) fn for_reconstruction(unit: &MirUnit) -> Self {
        // Reconstructed bodies may carry source anchors from checked inlined callees.
        // The reconstructed unit keeps its caller's semantic identity and target contract.
        let mut builder = Self::empty(
            unit.key.clone(),
            unit.unit,
            unit.source.clone(),
            unit.target.clone(),
            unit.kind.clone(),
        );

        builder.retain_checked_sources();

        builder
    }

    /// Opens a checked unit for expansion at established control-flow boundaries.
    /// Existing identities remain stable until `finish` compacts removed effect operations.
    pub fn for_expansion(_capability: MirConstructionCapability, unit: &MirUnit) -> Self {
        let mut builder = Self::for_reconstruction(unit);

        // Expansion owns the node tables while immutable paths and descriptors remain shared.
        builder.cleanup_continuation = unit.cleanup_continuation().cloned();
        builder.storages = unit.storages().to_vec();
        builder.values = unit.values().to_vec();
        builder.operations = unit.operations().to_vec();

        // The expansion owner installs its completed descriptor once after adding states.
        builder.blocks = unit
            .blocks()
            .iter()
            .map(|block| MirBlockBuilder {
                source: block.source().clone(),
                kind: block.kind(),
                parameters: block.parameters().to_vec(),
                operations: block.operations().to_vec(),
                terminator: Some(block.terminator().clone()),
            })
            .collect();

        builder
    }

    /// Returns blocks already allocated, including blocks introduced by expansion.
    pub fn block_count(&self) -> usize {
        self.blocks.len()
    }

    /// Returns the number of allocated SSA definitions before appending a checked region.
    pub fn value_count(&self) -> usize {
        self.values.len()
    }

    /// Returns the established type of storage in this builder.
    pub fn storage_type(&self, storage: MirStorageId) -> TypeId {
        assert_eq!(storage.unit(), self.unit, "storage belongs to this MIR builder");

        self.storages[storage.to_index().expect("allocated storage has a local slot")].ty()
    }

    /// Returns the last operation of a block, when present.
    pub fn last_operation(&self, block: MirBlockId) -> Option<&MirOperation> {
        let operation = self.blocks[self.block_index(block)].operations.last()?;

        self.operations.get(operation.to_index().expect("operation has a local slot"))
    }

    /// Opens a closed block by removing its last effect and its continuation.
    /// The effect must have no result. The caller replaces both before finishing the unit.
    pub fn take_last_effect(&mut self, block: MirBlockId) -> (MirOperation, MirTerminator) {
        let index = self.block_index(block);
        let block = &mut self.blocks[index];

        let operation = block.operations.pop().expect("expanded block has an effect");

        let terminal = block.terminator.take().expect("expanded effect has a continuation");

        let effect = &self.operations[operation.to_index().expect("effect has a local slot")];

        assert!(effect.result().is_none(), "effect expansion cannot remove an SSA definition");

        self.removed_operations.push(operation);

        // The expansion consumes the effect while the original table awaits one final compaction.
        (effect.clone(), terminal)
    }

    /// Returns the effects of a block in order.
    pub(super) fn block_operations(&self, block: MirBlockId) -> &[MirOperationId] {
        &self.blocks[self.block_index(block)].operations
    }

    /// Replaces the order of a block's effects. Every listed effect belongs to the builder and to no other block.
    pub(super) fn set_block_operations(&mut self, block: MirBlockId, operations: Vec<MirOperationId>) {
        let index = self.block_index(block);

        self.blocks[index].operations = operations;
    }

    /// Removes an effect that no block lists anymore. The effect must have no result.
    pub(super) fn remove_operation(&mut self, operation: MirOperationId) {
        let effect = &self.operations[operation.to_index().expect("removed effect has a local slot")];

        assert!(effect.result().is_none(), "effect removal cannot remove an SSA definition");

        self.removed_operations.push(operation);
    }

    /// Opens a closed block by removing its terminator. The caller sets a new one before finishing the unit.
    pub(super) fn take_terminator(&mut self, block: MirBlockId) -> MirTerminator {
        let index = self.block_index(block);

        self.blocks[index].terminator.take().expect("an opened block has a terminator")
    }

    /// Returns the target contract retained by the body under construction.
    pub const fn target(&self) -> &MirTargetContract {
        &self.target
    }

    /// Starts construction of a compiler-provided body with ordinary synchronous calling semantics.
    pub fn for_compiler_provided_callable(
        _capability: MirConstructionCapability,
        unit: MirUnitId,
        definition: bray_symbols::CallableDefinitionId,
        target: MirTargetContract,
    ) -> Self {
        Self::empty(
            MirUnitKey::CompilerProvidedCallable(definition),
            unit,
            MirSourceOrigin::CompilerProvidedCallable(definition),
            target,
            MirUnitKind::Synchronous,
        )
    }

    /// Starts MIR reconstruction for one checked executable template from a dependency.
    pub fn for_imported_executable(
        _capability: MirConstructionCapability,
        unit: MirUnitId,
        key: crate::MirImportedExecutableKey,
        kind: MirUnitKind,
        target: MirTargetContract,
    ) -> Self {
        Self::empty(
            MirUnitKey::ImportedExecutable(key),
            unit,
            MirSourceOrigin::ImportedExecutable(key),
            target,
            kind,
        )
    }

    /// Starts MIR construction for one checked bound unit.
    pub fn for_bound(
        _capability: MirConstructionCapability,
        identity: BoundUnitIdentity<'_>,
        kind: MirUnitKind,
        target: MirTargetContract,
    ) -> Self {
        let source = identity.key().source();

        // The stable key is Arc-backed and must outlive the borrowed bound-unit view.
        let key = identity.key().clone();

        Self::empty(
            MirUnitKey::Bound(key),
            MirUnitId::new(identity.unit().raw()),
            MirSourceOrigin::Source(source),
            target,
            kind,
        )
    }

    /// Starts MIR construction for one compiler-generated executable host.
    pub fn for_executable_host(
        _capability: MirConstructionCapability,
        unit: MirUnitId,
        host: ExecutableHostContract,
        target: MirTargetContract,
    ) -> Self {
        // Product identities are Arc-backed and the generated unit owns its provenance.
        let product = host.product().clone();

        Self::empty(
            MirUnitKey::ExecutableHost(product.clone()),
            unit,
            MirSourceOrigin::ExecutableHost(product),
            target,
            MirUnitKind::ExecutableHost(host),
        )
    }

    /// Starts a generated helper definition with its selected execution representation.
    pub fn for_generated_helper(
        _capability: MirConstructionCapability,
        unit: MirUnitId,
        key: MirUnitKey,
        reference: MirHelperReference,
        kind: MirUnitKind,
        target: MirTargetContract,
    ) -> Self {
        Self::empty(key, unit, MirSourceOrigin::GeneratedHelper(reference), target, kind)
    }

    /// Attaches the hidden descriptor for this unit's protected async frame.
    pub fn set_frame_descriptor(&mut self, descriptor: MirFrameDescriptor) {
        assert!(self.frame_descriptor.is_none(), "MIR unit already has a frame descriptor");

        match &self.kind {
            MirUnitKind::ProtectedAsyncFrame(frame) if *frame == descriptor.frame() => {}
            MirUnitKind::ProtectedAsyncFrame(_) => {
                panic!("MIR frame descriptor has the wrong frame")
            }
            MirUnitKind::Synchronous | MirUnitKind::ExecutableHost(_) => {
                panic!("MIR unit cannot carry a frame descriptor")
            }
        }

        self.frame_descriptor = Some(descriptor);
    }

    /// Adds one block in deterministic construction order.
    pub fn push_block(&mut self, source: MirSourceAnchor, kind: MirBlockKind) -> Result<MirBlockId, MirCapacityError> {
        self.assert_source(&source);

        let id = MirBlockId::from_slot(self.unit, compact_slot(self.blocks.len())?);

        self.blocks.push(MirBlockBuilder {
            source,
            kind,
            parameters: Vec::new(),
            operations: Vec::new(),
            terminator: None,
        });

        Ok(id)
    }

    /// Returns the category of a block already allocated by this builder.
    pub fn block_kind(&self, block: MirBlockId) -> MirBlockKind {
        self.blocks[self.block_index(block)].kind
    }

    /// Resolves the type of an operand while its unit is still being built.
    pub fn operand_type(&self, operand: &crate::MirOperand) -> TypeId {
        super::model::resolve_operand_type(self.unit, &self.values, operand)
            .expect("MIR operand must reference a value owned by this unit")
    }

    /// Adds one incoming block value in parameter order.
    pub fn push_block_parameter(
        &mut self,
        block: MirBlockId,
        source: MirSourceAnchor,
        ty: TypeId,
    ) -> Result<MirValueId, MirCapacityError> {
        self.assert_source(&source);

        let block_index = self.block_index(block);
        let value = MirValueId::from_slot(self.unit, compact_slot(self.values.len())?);

        self.values
            .push(MirValue::new(source, ty, MirValueOrigin::BlockParameter(block)));

        self.blocks[block_index].parameters.push(value);

        Ok(value)
    }

    /// Adds one typed storage allocation in deterministic construction order.
    pub fn push_storage(
        &mut self,
        source: MirSourceAnchor,
        kind: MirStorageKind,
        ty: TypeId,
    ) -> Result<MirStorageId, MirCapacityError> {
        self.assert_source(&source);

        let id = MirStorageId::from_slot(self.unit, compact_slot(self.storages.len())?);

        self.storages.push(MirStorage::new(source, kind, ty, None));

        Ok(id)
    }

    /// Adds a temporary that holds a pointer to `addressed`, a place rooted in an earlier storage.
    pub fn push_address_storage(
        &mut self,
        source: MirSourceAnchor,
        ty: TypeId,
        addressed: MirPlace,
    ) -> Result<MirStorageId, MirCapacityError> {
        self.assert_source(&source);

        let id = MirStorageId::from_slot(self.unit, compact_slot(self.storages.len())?);

        assert!(
            addressed.storage().slot() < id.slot(),
            "pointer {id:?} addresses {addressed:?}, which is rooted in a later storage"
        );

        self.storages
            .push(MirStorage::new(source, MirStorageKind::Temporary, ty, Some(addressed)));

        Ok(id)
    }

    /// Forgets which places pointers address, once the body check has read them.
    pub(crate) fn forget_addresses(&mut self) {
        for storage in &mut self.storages {
            storage.forget_address();
        }

        for operation in &mut self.operations {
            if let crate::MirOperationKind::Memory(memory) = &mut operation.kind {
                memory.set_accessed(None);
            }
        }
    }

    /// Returns the place that a pointer storage addresses.
    pub fn addressed_place(&self, storage: MirStorageId) -> Option<&MirPlace> {
        self.storages[storage.to_index().expect("allocated storage has a local slot")].addresses()
    }

    /// Adds one operation and its optional result value to a block.
    pub fn push_operation(
        &mut self,
        block: MirBlockId,
        source: MirSourceAnchor,
        kind: MirOperationKind,
        result_type: Option<TypeId>,
    ) -> Result<MirOperationCommit, MirCapacityError> {
        self.assert_source(&source);

        let block_index = self.block_index(block);
        let operation = MirOperationId::from_slot(self.unit, compact_slot(self.operations.len())?);

        let result = match result_type {
            Some(ty) => {
                let value = MirValueId::from_slot(self.unit, compact_slot(self.values.len())?);

                // The result and operation independently retain the same source provenance.
                self.values
                    .push(MirValue::new(source.clone(), ty, MirValueOrigin::Operation(operation)));

                Some(value)
            }
            None => None,
        };

        self.operations.push(MirOperation::new(source, kind, result));

        self.blocks[block_index].operations.push(operation);

        Ok(MirOperationCommit::new(operation, result))
    }

    /// Makes the block's last structural operation borrow the enclosing collection.
    /// Source invocations retain their separate failure channel and return false.
    pub fn borrow_cleanup_collection(&mut self, block: MirBlockId, collection: &crate::MirCleanupCollection) -> bool {
        let Some(id) = self.blocks[self.block_index(block)].operations.last() else {
            return false;
        };

        self.operations[usize::try_from(id.slot()).expect("operation slot fits usize")]
            .kind
            .borrow_cleanup_collection(collection)
    }

    /// Sets the single terminator for one block.
    pub fn set_terminator(&mut self, block: MirBlockId, source: MirSourceAnchor, kind: MirTerminatorKind) {
        self.assert_source(&source);

        let block_index = self.block_index(block);

        assert!(
            self.blocks[block_index].terminator.is_none(),
            "MIR block already has a terminator"
        );

        self.blocks[block_index].terminator = Some(MirTerminator::new(source, kind));
    }

    /// Visits already terminated blocks while the unit is still being built.
    pub fn terminated_blocks(&self) -> impl Iterator<Item = (MirBlockId, &MirTerminator)> {
        self.blocks.iter().enumerate().filter_map(|(index, block)| {
            let terminal = block.terminator.as_ref()?;

            // push_block already checked that every retained block index fits its ID.
            let slot = u32::try_from(index).unwrap_or_else(|_| unreachable!("validated block index"));

            Some((MirBlockId::from_slot(self.unit, slot), terminal))
        })
    }

    /// Rewrites explicit edges once their construction-time block arguments are complete.
    /// The caller preserves argument arity, types and control-flow contracts.
    pub fn try_for_each_edge_mut<E>(
        &mut self,
        mut visit: impl FnMut(MirBlockId, &mut crate::MirEdge) -> Result<(), E>,
    ) -> Result<(), E> {
        for (index, block) in self.blocks.iter_mut().enumerate() {
            let slot = u32::try_from(index).expect("allocated block index fits its identity");
            let owner = MirBlockId::from_slot(self.unit, slot);

            if let Some(terminator) = &mut block.terminator {
                terminator.kind.try_for_each_edge_mut(|edge| visit(owner, edge))?;
            }
        }

        Ok(())
    }

    /// Returns whether any completed block transfers control to the target block.
    pub fn has_incoming_edge(&self, target: MirBlockId) -> bool {
        self.block_index(target);

        self.blocks.iter().any(|block| {
            block.terminator.as_ref().is_some_and(|terminator| {
                let mut reaches_target = false;

                terminator.kind().for_each_successor(|successor| {
                    reaches_target |= successor == target;
                });

                reaches_target
            })
        })
    }

    /// Returns whether control flow can reach the target, including pending successors.
    pub fn is_reachable<I>(
        &self,
        entry: MirBlockId,
        target: MirBlockId,
        mut additional_successors: impl FnMut(MirBlockId) -> I,
    ) -> bool
    where
        I: IntoIterator<Item = MirBlockId>,
    {
        let entry_index = self.block_index(entry);
        let target_index = self.block_index(target);
        let mut visited = vec![false; self.blocks.len()];
        let mut pending = vec![entry_index];

        while let Some(index) = pending.pop() {
            if visited[index] {
                continue;
            }

            if index == target_index {
                return true;
            }

            visited[index] = true;

            let block = MirBlockId::from_slot(self.unit, u32::try_from(index).expect("validated block index"));

            if let Some(terminator) = self.blocks[index].terminator.as_ref() {
                terminator
                    .kind()
                    .for_each_successor(|successor| pending.push(self.block_index(successor)));
            }

            pending.extend(
                additional_successors(block)
                    .into_iter()
                    .map(|successor| self.block_index(successor)),
            );
        }

        false
    }

    /// Redirects established storage roots into caller-owned places without changing operations.
    pub fn substitute_places(&mut self, replacements: &std::collections::BTreeMap<MirStorageId, crate::MirPlace>) {
        for operation in &mut self.operations {
            let mut kind = operation.kind().clone();

            kind.substitute_places(replacements);
            *operation = MirOperation::new(operation.source().clone(), kind, operation.result());
        }

        for block in &mut self.blocks {
            if let Some(terminal) = &mut block.terminator {
                let mut kind = terminal.kind().clone();

                kind.substitute_places(replacements);
                *terminal = MirTerminator::new(terminal.source().clone(), kind);
            }
        }
    }

    /// Materializes crossing values only in the selected continuation block.
    pub fn substitute_block_values(
        &mut self,
        block: MirBlockId,
        replacements: &std::collections::BTreeMap<MirValueId, crate::MirOperand>,
    ) {
        let index = self.block_index(block);

        for id in &self.blocks[index].operations {
            let operation = &mut self.operations[id.to_index().expect("allocated operation has its slot")];

            let mut kind = operation.kind().clone();

            kind.substitute_values(replacements);
            *operation = MirOperation::new(operation.source().clone(), kind, operation.result());
        }

        if let Some(terminal) = &mut self.blocks[index].terminator {
            let mut kind = terminal.kind().clone();

            kind.substitute_values(replacements);
            *terminal = MirTerminator::new(terminal.source().clone(), kind);
        }
    }

    /// Sets the cleanup of the receiver that this body hands to its owner, if any.
    pub fn set_cleanup_continuation(&mut self, continuation: Option<crate::MirCleanupContinuation>) {
        self.cleanup_continuation = continuation;
    }

    /// Marks the last effect of a block as a cleanup candidate: the cleanup of an owner whose scope ends there, or of
    /// a value that an assignment replaces, which cleanup elaboration replaces with the ends the body check decides.
    pub fn mark_cleanup_candidate(&mut self, block: MirBlockId) {
        let operation = *self.blocks[self.block_index(block)]
            .operations
            .last()
            .expect("a cleanup candidate is the last effect of its block");

        let index = operation.to_index().expect("operation slot fits usize");

        assert!(
            matches!(&self.operations[index].kind, MirOperationKind::Cleanup { .. }),
            "a cleanup candidate is a cleanup: {:?}",
            self.operations[index].kind
        );

        self.cleanup_candidates.push(operation);
    }

    /// Marks the branch that ends a block as an asserted check: its condition must hold for the body to go on, and where
    /// it fails, the body panics. The body check removes the checks whose result it proves.
    pub fn mark_asserted_check(&mut self, block: MirBlockId) {
        let index = self.block_index(block);

        assert!(
            self.blocks[index]
                .terminator
                .as_ref()
                .is_some_and(|terminator| matches!(terminator.kind(), MirTerminatorKind::Branch { .. })),
            "an asserted check is the branch that ends its block"
        );

        self.asserted_checks.push(block);
    }

    /// Returns how many operations a block has so far.
    pub fn operation_count(&self, block: MirBlockId) -> usize {
        self.block_operations(block).len()
    }

    /// Records where control leaves the lexical scopes of the body. The operations in front of each point stay.
    pub fn set_scope_ends(&mut self, mut ends: Vec<MirScopeEnd>) {
        assert!(
            ends.iter().all(|end| end.position() <= self.operation_count(end.block())),
            "a scope ends inside its block"
        );

        ends.sort_by_key(|end| (end.block(), end.position()));

        self.scope_ends = ends;
    }

    /// Completes the MIR unit after its producers have established their contracts.
    pub fn finish(mut self, entry: MirBlockId) -> MirUnit {
        self.compact_removed_effects();

        assert_eq!(entry.unit(), self.unit, "MIR entry block belongs to another unit");

        assert_eq!(
            self.block_kind(entry),
            MirBlockKind::Ordinary,
            "MIR entry block must be ordinary"
        );

        let blocks = self
            .blocks
            .into_iter()
            .enumerate()
            .map(|(index, block)| {
                compact_slot(index).expect("MIR block identity capacity was checked at insertion");

                let terminator = block.terminator.expect("MIR blocks must be terminated before finishing");

                MirBlock::new(block.source, block.kind, block.parameters, block.operations, terminator)
            })
            .collect::<Vec<_>>();

        MirUnit {
            key: self.key,
            unit: self.unit,
            source: self.source,
            target: self.target,
            kind: self.kind,
            frame_descriptor: self.frame_descriptor,
            cleanup_continuation: self.cleanup_continuation,
            cleanup_candidates: {
                self.cleanup_candidates.sort_unstable();

                self.cleanup_candidates.into()
            },
            asserted_checks: {
                self.asserted_checks.sort_unstable();

                self.asserted_checks.into()
            },
            scope_ends: self.scope_ends.into(),
            entry,
            blocks: blocks.into(),
            operations: self.operations.into(),
            storages: self.storages.into(),
            values: self.values.into(),
        }
    }

    fn compact_removed_effects(&mut self) {
        if self.removed_operations.is_empty() {
            return;
        }

        let mut removed = vec![false; self.operations.len()];

        for operation in &self.removed_operations {
            removed[operation.to_index().expect("removed effect has a local slot")] = true;
        }

        let mut next = 0_u32;

        let mappings = removed
            .iter()
            .map(|removed| {
                if *removed {
                    None
                } else {
                    let id = MirOperationId::from_slot(self.unit, next);

                    next = next.checked_add(1).expect("existing operation table fits compact identities");

                    Some(id)
                }
            })
            .collect::<Vec<_>>();

        let mut index = 0;

        self.operations.retain(|_| {
            let keep = !removed[index];

            index += 1;

            keep
        });

        for block in &mut self.blocks {
            for operation in &mut block.operations {
                *operation = mappings[operation.to_index().expect("block effect has a local slot")]
                    .expect("removed effect no longer belongs to a block");
            }
        }

        for candidate in &mut self.cleanup_candidates {
            *candidate = mappings[candidate.to_index().expect("cleanup candidate has a local slot")]
                .expect("a cleanup candidate stays in its block");
        }

        for value in &mut self.values {
            if let MirValueOrigin::Operation(operation) = value.origin() {
                let mapped = mappings[operation.to_index().expect("value producer has a local slot")]
                    .expect("effect removal preserves all value producers");

                // Compaction preserves the value's independently owned immutable provenance.
                *value = MirValue::new(value.source().clone(), value.ty(), MirValueOrigin::Operation(mapped));
            }
        }
    }

    fn assert_source(&self, source: &MirSourceAnchor) {
        assert!(
            self.allow_foreign_sources || source.belongs_to(&self.source),
            "MIR source anchor belongs to another unit"
        );
    }

    fn block_index(&self, block: MirBlockId) -> usize {
        assert_eq!(block.unit(), self.unit, "MIR block belongs to another unit");

        let index = block.to_index().expect("MIR block has no valid slot");

        assert!(index < self.blocks.len(), "MIR block was not allocated");

        index
    }
}

fn compact_slot(index: usize) -> Result<u32, MirCapacityError> {
    crate::id::compact_slot(index).ok_or(MirCapacityError::IdentityCapacityExceeded)
}

#[cfg(test)]
mod tests {
    use bray_bound_tree::{BoundNodeOrigin, BoundSourceAnchor, CheckedMemoryOperationKind};
    use bray_diagnostics::DiagnosticMirValidationRule;
    use bray_runtime_interface::{ProtectedAsyncFrameId, ProtectedFrameAbiVersions, RuntimeAbiRole, RuntimeAbiVersion};
    use bray_source::SourceVersion;
    use bray_symbols::BorrowKind;
    use bray_testing::test_bound_unit;

    use super::MirUnitBuilder;
    use crate::{
        MirAggregate, MirAggregateKind, MirAsyncOperation, MirBlockKind, MirCleanupEdge, MirCleanupPhase, MirEdge,
        MirFrameDescriptor, MirFrameState, MirFrameStateId, MirImmediateValue, MirMemoryOperation, MirOperand,
        MirOperationKind, MirPlace, MirProjection, MirProjectionKind, MirRuntimeReference, MirSourceAnchor,
        MirStorageKind, MirTerminatorKind, MirUnitKind, MirValidationError,
    };

    #[test]
    fn compiler_provided_bodies_reject_other_declarations_and_source_anchors() {
        let definition = |ordinal| {
            bray_symbols::CallableDefinitionId::try_new(
                bray_symbols::FunctionSymbolId::from_symbol_id(bray_symbols::SymbolId::new(ordinal)).into(),
            )
            .expect("fixture callable definition id must be valid")
        };

        let owner = definition(3);
        let source = MirSourceAnchor::CompilerProvidedCallable(owner);

        let mut builder = MirUnitBuilder::for_compiler_provided_callable(
            bray_mir_construction::MirConstructionCapability::obtain(),
            crate::MirUnitId::new(9),
            owner,
            crate::test_support::test_target(),
        );

        let bound = test_bound_unit(4);

        for foreign in [
            MirSourceAnchor::CompilerProvidedCallable(definition(4)),
            MirSourceAnchor::from(bound.key().source()),
        ] {
            assert!(
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    builder.push_block(foreign, MirBlockKind::Ordinary)
                }))
                .is_err()
            );
        }

        let entry = builder
            .push_block(source.clone(), MirBlockKind::Ordinary)
            .expect("fixture block must fit its identity space");

        builder.set_terminator(entry, source, MirTerminatorKind::Return { value: None, report: None });

        let unit = builder.finish(entry);

        assert_eq!(unit.key(), &crate::MirUnitKey::CompilerProvidedCallable(owner));

        assert_eq!(unit.source(), &crate::MirSourceOrigin::CompilerProvidedCallable(owner));
    }

    #[test]
    fn builders_publish_typed_storage_values_operations_and_edges() {
        let bound = test_bound_unit(4);
        let source = MirSourceAnchor::from(bound.key().source());
        let ty = crate::test_support::test_type();

        let mut builder = unit_builder(&bound, MirUnitKind::Synchronous);

        let entry = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);
        let continuation = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);
        let parameter = push_parameter(&mut builder, continuation, source.clone(), ty);
        let storage = push_storage(&mut builder, source.clone(), ty);
        let place = MirPlace::new(storage, [], ty);

        let operation = match builder.push_operation(
            entry,
            source.clone(),
            MirOperationKind::Borrow { kind: BorrowKind::Shared, place },
            Some(ty),
        ) {
            Ok(operation) => operation,
            Err(error) => panic!("test MIR operation must be valid: {error:?}"),
        };

        let Some(result) = operation.result() else {
            panic!("borrow operation must produce a value");
        };

        set_terminator(
            &mut builder,
            entry,
            source.clone(),
            MirTerminatorKind::Goto(MirEdge::new(continuation, [MirOperand::Value(result)])),
        );

        set_terminator(
            &mut builder,
            continuation,
            source,
            MirTerminatorKind::Return {
                value: Some(MirOperand::Value(parameter)),
                report: None,
            },
        );

        let unit = finish(builder, entry);

        assert_eq!(unit.blocks().len(), 2);
        assert_eq!(unit.operations().len(), 1);
        assert_eq!(unit.storages().len(), 1);
        assert_eq!(unit.values().len(), 2);

        assert_eq!(
            unit.operation(operation.operation()).and_then(|item| item.result()),
            Some(result)
        );
    }

    #[test]
    fn builder_lookups_distinguish_foreign_and_missing_values() {
        let bound = test_bound_unit(96);
        let source = MirSourceAnchor::from(bound.key().source());
        let ty = crate::test_support::test_type();
        let mut builder = unit_builder(&bound, MirUnitKind::Synchronous);

        let entry = builder
            .push_block(source.clone(), MirBlockKind::Ordinary)
            .expect("fixture block must fit its identity space");

        let value = builder
            .push_block_parameter(entry, source, ty)
            .expect("fixture block parameter must fit its identity space");

        assert_eq!(builder.block_kind(entry), MirBlockKind::Ordinary);
        assert_eq!(builder.operand_type(&MirOperand::Value(value)), ty);

        let foreign = crate::MirValueId::from_slot(crate::MirUnitId::new(97), 0);
        let missing = crate::MirValueId::from_slot(entry.unit(), 10);

        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                builder.operand_type(&MirOperand::Value(foreign))
            }))
            .is_err()
        );

        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                builder.operand_type(&MirOperand::Value(missing))
            }))
            .is_err()
        );

        for operand in [
            MirOperand::Immediate { value: MirImmediateValue::Unit, ty },
            MirOperand::Copy(MirPlace::new(crate::MirStorageId::from_slot(entry.unit(), 0), [], ty)),
        ] {
            assert_eq!(builder.operand_type(&operand), ty);
        }
    }

    #[test]
    fn builders_report_completed_incoming_edges() {
        let bound = test_bound_unit(28);
        let source = MirSourceAnchor::from(bound.key().source());

        let mut builder = unit_builder(&bound, MirUnitKind::Synchronous);

        let entry = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);
        let join = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);

        assert!(!builder.has_incoming_edge(join));

        set_terminator(&mut builder, entry, source, MirTerminatorKind::Goto(MirEdge::new(join, [])));

        assert!(builder.has_incoming_edge(join));
    }

    #[test]
    fn builders_distinguish_reachable_edges_from_unreachable_predecessors() {
        let bound = test_bound_unit(29);
        let source = MirSourceAnchor::from(bound.key().source());

        let mut builder = unit_builder(&bound, MirUnitKind::Synchronous);

        let entry = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);
        let disconnected = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);
        let join = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);

        set_terminator(
            &mut builder,
            entry,
            source.clone(),
            MirTerminatorKind::Return { value: None, report: None },
        );

        set_terminator(
            &mut builder,
            disconnected,
            source,
            MirTerminatorKind::Goto(MirEdge::new(join, [])),
        );

        assert!(builder.has_incoming_edge(join));
        assert!(!builder.is_reachable(entry, join, |_| std::iter::empty()));
        assert!(builder.is_reachable(disconnected, join, |_| std::iter::empty()));
    }

    #[test]
    fn builders_include_pending_successors_in_reachability() {
        let bound = test_bound_unit(30);
        let source = MirSourceAnchor::from(bound.key().source());
        let mut builder = unit_builder(&bound, MirUnitKind::Synchronous);

        let entry = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);
        let dispatcher = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);
        let join = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);

        set_terminator(
            &mut builder,
            entry,
            source,
            MirTerminatorKind::Goto(MirEdge::new(dispatcher, [])),
        );

        assert!(!builder.is_reachable(entry, join, |_| std::iter::empty()));

        assert!(builder.is_reachable(entry, join, |block| { (block == dispatcher).then_some(join) }));
    }

    #[test]
    fn builders_enforce_two_phase_cleanup_order() {
        let bound = test_bound_unit(5);
        let source = MirSourceAnchor::from(bound.key().source());

        let mut builder = unit_builder(&bound, MirUnitKind::Synchronous);

        let entry = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);
        let cancellation = push_block(&mut builder, source.clone(), MirBlockKind::CleanupBroadcast);

        let lifecycle = push_block(&mut builder, source.clone(), MirBlockKind::LifecycleResolution);

        set_terminator(
            &mut builder,
            entry,
            source.clone(),
            MirTerminatorKind::BeginCleanup(MirCleanupEdge::new(
                MirCleanupPhase::TaskCancellation,
                MirEdge::new(cancellation, []),
            )),
        );

        set_terminator(
            &mut builder,
            cancellation,
            source.clone(),
            MirTerminatorKind::ContinueCleanup(MirCleanupEdge::new(
                MirCleanupPhase::LifecycleResolution,
                MirEdge::new(lifecycle, []),
            )),
        );

        set_terminator(
            &mut builder,
            lifecycle,
            source,
            MirTerminatorKind::Return { value: None, report: None },
        );

        let unit = finish(builder, entry);

        assert_eq!(
            unit.block(cancellation).map(|block| block.kind()),
            Some(MirBlockKind::CleanupBroadcast)
        );

        assert_eq!(
            unit.block(lifecycle).map(|block| block.kind()),
            Some(MirBlockKind::LifecycleResolution)
        );
    }

    #[test]
    fn builders_reject_lifecycle_cleanup_before_task_cancellation() {
        let bound = test_bound_unit(8);
        let source = MirSourceAnchor::from(bound.key().source());

        let mut builder = unit_builder(&bound, MirUnitKind::Synchronous);

        let entry = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);

        let lifecycle = push_block(&mut builder, source.clone(), MirBlockKind::LifecycleResolution);

        set_terminator(
            &mut builder,
            entry,
            source.clone(),
            MirTerminatorKind::BeginCleanup(MirCleanupEdge::new(
                MirCleanupPhase::LifecycleResolution,
                MirEdge::new(lifecycle, []),
            )),
        );

        set_terminator(
            &mut builder,
            lifecycle,
            source,
            MirTerminatorKind::Return { value: None, report: None },
        );

        assert_eq!(
            builder.finish(entry).validate().map_err(MirValidationError::rule),
            Err(DiagnosticMirValidationRule::CleanupStartPhase)
        );
    }

    #[test]
    fn ordinary_edges_cannot_enter_cleanup_blocks() {
        let bound = test_bound_unit(10);
        let source = MirSourceAnchor::from(bound.key().source());

        let mut builder = unit_builder(&bound, MirUnitKind::Synchronous);

        let entry = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);

        let lifecycle = push_block(&mut builder, source.clone(), MirBlockKind::LifecycleResolution);

        set_terminator(
            &mut builder,
            entry,
            source.clone(),
            MirTerminatorKind::Goto(MirEdge::new(lifecycle, [])),
        );

        set_terminator(
            &mut builder,
            lifecycle,
            source,
            MirTerminatorKind::Return { value: None, report: None },
        );

        assert_eq!(
            builder
                .finish(entry)
                .validate()
                .expect_err("fixture must break one rule")
                .to_string(),
            "edge_block_kind at the terminator of block 0, concerning block 1"
        );
    }

    #[test]
    fn values_cross_blocks_only_through_block_arguments() {
        let bound = test_bound_unit(11);
        let source = MirSourceAnchor::from(bound.key().source());
        let ty = crate::test_support::test_type();

        let mut builder = unit_builder(&bound, MirUnitKind::Synchronous);

        let entry = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);
        let other = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);
        let foreign = push_parameter(&mut builder, other, source.clone(), ty);

        set_terminator(
            &mut builder,
            entry,
            source.clone(),
            MirTerminatorKind::Return {
                value: Some(MirOperand::Value(foreign)),
                report: None,
            },
        );

        set_terminator(
            &mut builder,
            other,
            source,
            MirTerminatorKind::Return { value: None, report: None },
        );

        assert_eq!(
            builder
                .finish(entry)
                .validate()
                .expect_err("fixture must break one rule")
                .to_string(),
            "value_outside_block at the terminator of block 0, concerning value 0"
        );
    }

    #[test]
    fn builders_reject_value_operations_without_results() {
        let bound = test_bound_unit(9);
        let source = MirSourceAnchor::from(bound.key().source());
        let ty = crate::test_support::test_type();

        let mut builder = unit_builder(&bound, MirUnitKind::Synchronous);

        let entry = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);
        let storage = push_storage(&mut builder, source.clone(), ty);
        let place = MirPlace::new(storage, [], ty);

        let _operation = match builder.push_operation(
            entry,
            source.clone(),
            MirOperationKind::Borrow { kind: BorrowKind::Shared, place },
            None,
        ) {
            Ok(operation) => operation.operation(),
            Err(error) => panic!("test MIR operation must commit before validation: {error:?}"),
        };

        set_terminator(
            &mut builder,
            entry,
            source,
            MirTerminatorKind::Return { value: None, report: None },
        );

        assert_eq!(
            builder
                .finish(entry)
                .validate()
                .expect_err("fixture must break one rule")
                .to_string(),
            "operation_result_missing at operation 0"
        );
    }

    #[test]
    fn repeated_arrays_require_one_value_operand_and_no_count_operand() {
        let bound = test_bound_unit(12);
        let source = MirSourceAnchor::from(bound.key().source());
        let ty = crate::test_support::test_type();

        let operand = MirOperand::Immediate { value: MirImmediateValue::Unit, ty };

        for count in 0..=2 {
            let mut builder = unit_builder(&bound, MirUnitKind::Synchronous);
            let entry = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);

            let _operation = match builder.push_operation(
                entry,
                source.clone(),
                MirOperationKind::Aggregate(MirAggregate::new(
                    MirAggregateKind::RepeatedArray,
                    std::iter::repeat_n(operand.clone(), count),
                )),
                Some(ty),
            ) {
                Ok(operation) => operation.operation(),
                Err(error) => panic!("test MIR operation must commit before validation: {error:?}"),
            };

            set_terminator(
                &mut builder,
                entry,
                source.clone(),
                MirTerminatorKind::Return { value: None, report: None },
            );

            if count == 1 {
                assert_eq!(builder.finish(entry).validate(), Ok(()));
            } else {
                assert_eq!(
                    builder.finish(entry).validate().map_err(MirValidationError::rule),
                    Err(DiagnosticMirValidationRule::AggregateArity)
                );
            }
        }
    }

    #[test]
    fn builders_reject_invalid_memory_operation_shapes() {
        let bound = test_bound_unit(14);
        let source = MirSourceAnchor::from(bound.key().source());
        let ty = crate::test_support::test_type();

        let operand = MirOperand::Immediate { value: MirImmediateValue::Unit, ty };

        let mut builder = unit_builder(&bound, MirUnitKind::Synchronous);
        let entry = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);

        let _operation = match builder.push_operation(
            entry,
            source.clone(),
            MirOperationKind::Memory(Box::new(MirMemoryOperation::new(
                CheckedMemoryOperationKind::Write { pointee: ty },
                [operand],
                [ty],
                None,
            ))),
            None,
        ) {
            Ok(operation) => operation.operation(),
            Err(error) => panic!("test MIR operation must commit before validation: {error:?}"),
        };

        set_terminator(
            &mut builder,
            entry,
            source,
            MirTerminatorKind::Return { value: None, report: None },
        );

        assert_eq!(
            builder.finish(entry).validate().map_err(MirValidationError::rule),
            Err(DiagnosticMirValidationRule::MemoryOperandCount)
        );
    }

    #[test]
    fn builders_reject_memory_operand_type_mismatches() {
        let bound = test_bound_unit(15);
        let source = MirSourceAnchor::from(bound.key().source());
        let ty = crate::test_support::test_type();
        let other = crate::test_support::test_other_type();

        let operand = MirOperand::Immediate { value: MirImmediateValue::Unit, ty };

        let mut builder = unit_builder(&bound, MirUnitKind::Synchronous);
        let entry = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);

        let _operation = match builder.push_operation(
            entry,
            source.clone(),
            MirOperationKind::Memory(Box::new(MirMemoryOperation::new(
                CheckedMemoryOperationKind::IsNull { pointee: ty },
                [operand],
                [other],
                Some(ty),
            ))),
            Some(ty),
        ) {
            Ok(operation) => operation.operation(),
            Err(error) => panic!("test MIR operation must commit before validation: {error:?}"),
        };

        set_terminator(
            &mut builder,
            entry,
            source,
            MirTerminatorKind::Return { value: None, report: None },
        );

        assert_eq!(
            builder
                .finish(entry)
                .validate()
                .expect_err("fixture must break one rule")
                .to_string(),
            "memory_operand_type at operation 0, concerning operand 0"
        );
    }

    #[test]
    fn builders_reject_operation_illegal_atomic_orders() {
        let bound = test_bound_unit(16);
        let source = MirSourceAnchor::from(bound.key().source());
        let ty = crate::test_support::test_type();

        let operand = MirOperand::Immediate { value: MirImmediateValue::Unit, ty };

        let mut builder = unit_builder(&bound, MirUnitKind::Synchronous);
        let entry = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);

        let _operation = match builder.push_operation(
            entry,
            source.clone(),
            MirOperationKind::Memory(Box::new(MirMemoryOperation::new(
                CheckedMemoryOperationKind::AtomicLoad {
                    value: ty,
                    order: bray_bound_tree::MemoryOrder::Release,
                },
                [operand],
                [ty],
                Some(ty),
            ))),
            Some(ty),
        ) {
            Ok(operation) => operation.operation(),
            Err(error) => panic!("test MIR operation must commit before validation: {error:?}"),
        };

        set_terminator(
            &mut builder,
            entry,
            source,
            MirTerminatorKind::Return { value: None, report: None },
        );

        assert_eq!(
            builder.finish(entry).validate().map_err(MirValidationError::rule),
            Err(DiagnosticMirValidationRule::MemoryAtomicOrdering)
        );
    }

    #[test]
    fn builders_reject_incoherent_projected_place_types() {
        let bound = test_bound_unit(13);
        let source = MirSourceAnchor::from(bound.key().source());
        let storage_type = crate::test_support::test_type();
        let projected_type = crate::test_support::test_other_type();

        let mut builder = unit_builder(&bound, MirUnitKind::Synchronous);
        let entry = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);
        let storage = push_storage(&mut builder, source.clone(), storage_type);

        let projection = MirProjection::new(MirProjectionKind::TupleField(0), storage_type, projected_type);

        let place = MirPlace::new(storage, [projection], storage_type);

        match builder.push_operation(
            entry,
            source.clone(),
            MirOperationKind::Borrow { kind: BorrowKind::Shared, place },
            Some(storage_type),
        ) {
            Ok(_) => {}
            Err(error) => panic!("test MIR operation must commit before validation: {error:?}"),
        }

        set_terminator(
            &mut builder,
            entry,
            source,
            MirTerminatorKind::Return { value: None, report: None },
        );

        assert_eq!(
            builder
                .finish(entry)
                .validate()
                .expect_err("fixture must break one rule")
                .to_string(),
            "place_type at operation 0, concerning storage 0"
        );
    }

    #[test]
    fn checked_cleanup_outcomes_require_a_local_cancellation_edge_a_fallible_operation_and_its_own_returned_input() {
        for (fallible, cancellation_kind, returns, expected) in [
            (true, MirBlockKind::Ordinary, false, None),
            (
                false,
                MirBlockKind::Ordinary,
                false,
                Some(DiagnosticMirValidationRule::CallOutcomeWithoutFallibleOperation),
            ),
            (
                true,
                MirBlockKind::LifecycleResolution,
                false,
                Some(DiagnosticMirValidationRule::EdgeBlockKind),
            ),
            (
                true,
                MirBlockKind::Ordinary,
                true,
                Some(DiagnosticMirValidationRule::CallFailureReturnedInput),
            ),
        ] {
            let bound = test_bound_unit(6);
            let source = MirSourceAnchor::from(bound.key().source());
            let ty = crate::test_support::test_type();
            let mut builder = unit_builder(&bound, MirUnitKind::Synchronous);
            let entry = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);
            let completed = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);
            let panicked = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);
            let cancelled = push_block(&mut builder, source.clone(), cancellation_kind);
            let storage = push_storage(&mut builder, source.clone(), ty);
            let place = MirPlace::new(storage, [], ty);
            let report_storage = push_storage(&mut builder, source.clone(), ty);
            let report = MirPlace::new(report_storage, [], ty);

            let operation = if fallible {
                MirOperationKind::Destroy { collection: None, place, abandoned: None }
            } else {
                MirOperationKind::Store {
                    kind: crate::MirStoreKind::Initialize,
                    destination: place,
                    value: MirOperand::Immediate { value: MirImmediateValue::Unit, ty },
                }
            };

            builder
                .push_operation(entry, source.clone(), operation, None)
                .expect("fixture operation must fit its identity space");

            set_terminator(
                &mut builder,
                entry,
                source.clone(),
                MirTerminatorKind::CheckCallOutcome {
                    completed: MirEdge::new(completed, []),
                    panicked: crate::MirCallReportEdge::new(MirEdge::new(panicked, []), report.clone()),
                    cancelled: crate::MirCallReportEdge::new(MirEdge::new(cancelled, []), report),
                    reported: None,
                    returned_input: returns.then_some(storage),
                },
            );

            for block in [completed, panicked, cancelled] {
                set_terminator(
                    &mut builder,
                    block,
                    source.clone(),
                    MirTerminatorKind::Return { value: None, report: None },
                );
            }

            let unit = builder.finish(entry);

            if let Some(expected) = expected {
                assert_eq!(unit.validate().map_err(MirValidationError::rule), Err(expected));
            } else {
                let mut successors = Vec::new();

                unit.block(entry)
                    .expect("fixture MIR block must exist")
                    .terminator()
                    .kind()
                    .for_each_successor(|block| successors.push(block));

                assert_eq!(successors, [completed, panicked, cancelled]);
            }
        }
    }

    #[test]
    fn builders_reject_missing_terminators_and_foreign_sources() {
        let bound = test_bound_unit(6);
        let source = bound.key().source();

        let mut builder = unit_builder(&bound, MirUnitKind::Synchronous);

        let entry = push_block(&mut builder, MirSourceAnchor::from(source), MirBlockKind::Ordinary);

        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| { builder.finish(entry) })).is_err());

        let mut builder = unit_builder(&bound, MirUnitKind::Synchronous);

        let foreign = BoundSourceAnchor::new(source.syntax(), SourceVersion::new(source.source_version().raw() + 1));

        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                builder.push_block(
                    MirSourceAnchor::source(BoundNodeOrigin::source(foreign)),
                    MirBlockKind::Ordinary,
                )
            }))
            .is_err()
        );
    }

    #[test]
    fn protected_frames_require_matching_descriptors_and_runtime_roles() {
        let bound = test_bound_unit(7);
        let source = MirSourceAnchor::from(bound.key().source());
        let frame = ProtectedAsyncFrameId::new([7; 32]);
        let ty = crate::test_support::test_type();

        let mut builder = unit_builder(&bound, MirUnitKind::ProtectedAsyncFrame(frame));

        let entry = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);

        let storage = match builder.push_storage(source.clone(), MirStorageKind::ChildTask, ty) {
            Ok(storage) => storage,
            Err(error) => panic!("test task storage must be valid: {error:?}"),
        };

        let task = MirPlace::new(storage, [], ty);

        let runtime = MirRuntimeReference::new(RuntimeAbiRole::TaskStart, RuntimeAbiVersion::new(1, 0));

        let operation = MirAsyncOperation::RequestTaskCancellation { task, runtime };

        match builder.push_operation(entry, source.clone(), MirOperationKind::Async(operation), None) {
            Ok(_) => {}
            Err(error) => panic!("test MIR operation must commit before validation: {error:?}"),
        }

        set_terminator(
            &mut builder,
            entry,
            source,
            MirTerminatorKind::Return { value: None, report: None },
        );

        let descriptor = frame_descriptor(frame, entry, ty);

        builder.set_frame_descriptor(descriptor);

        assert_eq!(
            builder
                .finish(entry)
                .validate()
                .expect_err("fixture must break one rule")
                .to_string(),
            "runtime_role_mismatch at operation 0, concerning runtime role task_start"
        );
    }

    #[test]
    fn host_operations_require_an_executable_host_unit() {
        let bound = test_bound_unit(16);
        let source = MirSourceAnchor::from(bound.key().source());

        let mut builder = unit_builder(&bound, MirUnitKind::Synchronous);

        let entry = push_block(&mut builder, source.clone(), MirBlockKind::Ordinary);

        builder
            .push_operation(
                entry,
                source.clone(),
                MirOperationKind::Host(crate::MirHostOperation::BeginProductEntry),
                None,
            )
            .expect("fixture operation must fit its identity space");

        set_terminator(
            &mut builder,
            entry,
            source,
            MirTerminatorKind::Return { value: None, report: None },
        );

        assert_eq!(
            builder
                .finish(entry)
                .validate()
                .expect_err("fixture must break one rule")
                .to_string(),
            "host_operation_outside_host at operation 0"
        );
    }

    #[test]
    fn mir_units_are_safe_to_share_between_workers() {
        fn assert_send_sync<T: Send + Sync>() {}

        assert_send_sync::<crate::MirUnit>();
        assert_send_sync::<crate::MirBlockId>();
        assert_send_sync::<crate::MirOperationId>();
        assert_send_sync::<crate::MirStorageId>();
        assert_send_sync::<crate::MirValueId>();
    }

    fn unit_builder(bound: &bray_bound_tree::BoundUnit, kind: MirUnitKind) -> MirUnitBuilder {
        MirUnitBuilder::for_bound(
            bray_mir_construction::MirConstructionCapability::obtain(),
            bound.identity(),
            kind,
            crate::test_support::test_target(),
        )
    }

    fn push_block(builder: &mut MirUnitBuilder, source: MirSourceAnchor, kind: MirBlockKind) -> crate::MirBlockId {
        match builder.push_block(source, kind) {
            Ok(block) => block,
            Err(error) => panic!("test MIR block must be valid: {error:?}"),
        }
    }

    fn push_parameter(
        builder: &mut MirUnitBuilder,
        block: crate::MirBlockId,
        source: MirSourceAnchor,
        ty: bray_symbols::TypeId,
    ) -> crate::MirValueId {
        match builder.push_block_parameter(block, source, ty) {
            Ok(value) => value,
            Err(error) => panic!("test block parameter must be valid: {error:?}"),
        }
    }

    fn push_storage(
        builder: &mut MirUnitBuilder,
        source: MirSourceAnchor,
        ty: bray_symbols::TypeId,
    ) -> crate::MirStorageId {
        match builder.push_storage(source, MirStorageKind::Temporary, ty) {
            Ok(storage) => storage,
            Err(error) => panic!("test MIR storage must be valid: {error:?}"),
        }
    }

    fn set_terminator(
        builder: &mut MirUnitBuilder,
        block: crate::MirBlockId,
        source: MirSourceAnchor,
        terminator: MirTerminatorKind,
    ) {
        builder.set_terminator(block, source, terminator);
    }

    fn finish(builder: MirUnitBuilder, entry: crate::MirBlockId) -> crate::MirUnit {
        builder.finish(entry)
    }

    fn frame_descriptor(
        frame: ProtectedAsyncFrameId,
        entry: crate::MirBlockId,
        result_type: bray_symbols::TypeId,
    ) -> MirFrameDescriptor {
        let state = MirFrameState::new(MirFrameStateId::new(0), entry, crate::MirFrameRetention::new(entry, []));

        let abi = RuntimeAbiVersion::new(1, 0);

        match MirFrameDescriptor::new(frame, abi, ProtectedFrameAbiVersions::uniform(abi), result_type, None, [state]) {
            Ok(descriptor) => descriptor,
            Err(error) => panic!("test frame descriptor must be valid: {error:?}"),
        }
    }
}
