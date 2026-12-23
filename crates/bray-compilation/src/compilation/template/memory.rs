use bray_binder::BindingQueryContext;
use bray_bound_tree::{CheckedTemplateNodeId, CheckedTemplateOperation, StorageIdentityId};
use bray_symbols::{BorrowKind, TypeData, TypeId};

use super::build::SourceTemplateBuilder;
use super::state::StateOwner;
use crate::fact::FactQueryError;

impl SourceTemplateBuilder<'_, '_, '_> {
    /// Returns the memory as the code up to here left it.
    pub(super) fn memory(&mut self) -> CheckedTemplateNodeId {
        self.current_state(StateOwner::Memory)
            .expect("only a template that runs code uses memory")
    }

    /// Adds a variable to the memory and returns a mutable borrow of it.
    pub(super) fn new_place(&mut self, value: CheckedTemplateNodeId) -> Result<CheckedTemplateNodeId, FactQueryError> {
        let cell = self.cells;
        let ty = self.mutable_borrow(self.node_type(value))?;

        self.cells += 1;

        let place = self.push_node(CheckedTemplateOperation::Cell { cell }, ty);

        self.store(place, value);

        Ok(place)
    }

    pub(super) fn load(&mut self, place: CheckedTemplateNodeId) -> CheckedTemplateNodeId {
        let memory = self.memory();

        let ty = self
            .mutable_target(self.node_type(place))
            .expect("a place has the type of a mutable borrow");

        self.push_node(CheckedTemplateOperation::Load { memory, place }, ty)
    }

    /// Replaces the value at a place. It returns the memory after that.
    pub(super) fn store(
        &mut self,
        place: CheckedTemplateNodeId,
        value: CheckedTemplateNodeId,
    ) -> CheckedTemplateNodeId {
        let memory = self.memory();
        let ty = self.node_type(memory);
        let memory = self.push_node(CheckedTemplateOperation::Store { memory, place, value }, ty);

        self.assign_state(StateOwner::Memory, memory);

        memory
    }

    /// Starts a variable of the code. It gets a place in memory when a mutable borrow names it.
    pub(super) fn introduce_variable(
        &mut self,
        root: StorageIdentityId,
        value: CheckedTemplateNodeId,
    ) -> Result<(), FactQueryError> {
        if self.kind.runs_code() && self.borrowed.contains(&root) {
            let place = self.new_place(value)?;

            assert!(
                self.places.insert(root, place).is_none(),
                "a variable starts at one point of the code"
            );
        } else {
            let value = self.materialize(value);

            self.introduce_state(root, value);
        }

        Ok(())
    }

    /// Lets a call use and change the memory when one of its arguments can lead there.
    pub(super) fn called(
        &mut self,
        operation: CheckedTemplateOperation,
        result: TypeId,
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        let (CheckedTemplateOperation::Call { arguments, .. } | CheckedTemplateOperation::CallValue { arguments, .. }) =
            &operation
        else {
            return Ok(operation);
        };

        if !self.kind.runs_code() {
            return Ok(operation);
        }

        let mut uses_memory = false;

        for argument in arguments.iter() {
            uses_memory = uses_memory || self.may_lead_to_memory(self.node_type(*argument))?;
        }

        if !uses_memory {
            return Ok(operation);
        }

        let memory = self.memory();
        let unit = self.node_type(memory);
        let call = self.push_node(operation.with_memory(Some(memory)), result);
        let after = self.push_node(CheckedTemplateOperation::StateAfter { operation: call, ordinal: 0 }, unit);

        self.assign_state(StateOwner::Memory, after);

        Ok(CheckedTemplateOperation::Sequence { before: call, value: call })
    }

    /// Returns whether a value of a type can have a mutable borrow in it, or behind a shared borrow.
    fn may_lead_to_memory(&self, mut ty: TypeId) -> Result<bool, FactQueryError> {
        while let TypeData::Borrow { kind, target } = *self.context.semantic_values().type_data(ty) {
            if kind == BorrowKind::Mutable {
                return Ok(true);
            }

            ty = target;
        }

        self.context.compilation().may_contain_borrow(ty)
    }
}
