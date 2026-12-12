use bray_compiler_known::RepresentationRole;
use bray_ir::{
    MirBlockId, MirEdge, MirImmediateValue, MirOperand, MirOperationKind, MirPlace, MirSourceAnchor, MirStorageKind,
    MirStoreKind, MirTerminatorKind, MirValueId,
};
use bray_symbols::TypeId;

use super::LoweringError;
use super::lowerer::Lowerer;

impl Lowerer<'_> {
    /// Creates a boolean that says whether a step of a scoped use still has to run its counterpart. It starts clear.
    pub(super) fn new_guard(&mut self, block: MirBlockId, source: &MirSourceAnchor) -> Result<MirPlace, LoweringError> {
        let boolean = self.representation_type(RepresentationRole::ScalarBool)?;

        let storage = self
            .builder
            .push_storage(Self::retained_source(source), MirStorageKind::Local, boolean)?;

        let guard = MirPlace::new(storage, [], boolean);

        self.store_guard(block, source, &guard, MirStoreKind::Initialize, false)?;

        Ok(guard)
    }

    pub(super) fn set_guard(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        guard: &MirPlace,
        value: bool,
    ) -> Result<(), LoweringError> {
        self.store_guard(block, source, guard, MirStoreKind::Assign, value)
    }

    fn store_guard(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        guard: &MirPlace,
        kind: MirStoreKind,
        value: bool,
    ) -> Result<(), LoweringError> {
        self.builder.push_operation(
            block,
            Self::retained_source(source),
            MirOperationKind::Store {
                kind,
                destination: Self::retained_place(guard),
                value: MirOperand::Immediate {
                    value: MirImmediateValue::Boolean(value),
                    ty: guard.ty(),
                },
            },
            None,
        )?;

        Ok(())
    }

    /// Runs `body` where the guard is set, and returns the block that follows with the value the exit carries.
    pub(super) fn guarded_region(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        guard: &MirPlace,
        value: Option<(MirValueId, TypeId)>,
        body: impl FnOnce(&mut Self, MirBlockId) -> Result<MirBlockId, LoweringError>,
    ) -> Result<(MirBlockId, Option<(MirValueId, TypeId)>), LoweringError> {
        let kind = self.builder.block_kind(block);
        let perform = self.builder.push_block(Self::retained_source(source), kind)?;
        let continuation = self.builder.push_block(Self::retained_source(source), kind)?;

        let forwarded = value.map(|(value, ty)| (MirOperand::Value(value), ty));
        let perform_value = self.cleanup_parameter(perform, source, forwarded.as_ref())?;
        let continuation_value = self.cleanup_parameter(continuation, source, forwarded.as_ref())?;

        self.builder.set_terminator(
            block,
            Self::retained_source(source),
            MirTerminatorKind::Branch {
                condition: MirOperand::Copy(Self::retained_place(guard)),
                then_edge: MirEdge::new(perform, value.map(|(value, _)| MirOperand::Value(value))),
                else_edge: MirEdge::new(continuation, value.map(|(value, _)| MirOperand::Value(value))),
            },
        );

        let performed = body(self, perform)?;

        self.builder.set_terminator(
            performed,
            Self::retained_source(source),
            MirTerminatorKind::Goto(MirEdge::new(continuation, perform_value.map(MirOperand::Value))),
        );

        Ok((continuation, continuation_value.zip(value.map(|(_, ty)| ty))))
    }
}
