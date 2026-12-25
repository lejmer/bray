use super::LoweringError;
use super::lowerer::Lowerer;
use bray_bound_tree::BoundExpressionId;
use bray_ir::{MirBlockId, MirOperationKind, MirSourceAnchor};
use bray_symbols::TypeId;

impl Lowerer<'_> {
    pub(super) fn admit_scoped_exit(
        &mut self,
        expression: BoundExpressionId,
        block: MirBlockId,
        source: &MirSourceAnchor,
    ) -> Result<MirBlockId, LoweringError> {
        let entered = self.new_guard(block, source)?;
        let admitted = self.new_guard(block, source)?;

        self.track_scope_admission(expression, source, Self::retained_place(&admitted));

        self.scoped_guards.insert(
            expression,
            super::scoped::ScopedCleanup { entered, admitted: Self::retained_place(&admitted) },
        );

        let owner = self.scoped_exit_owner(expression);
        let block = self.admit_outgoing(block, source, owner)?;

        self.set_guard(block, source, &admitted, true)?;

        Ok(block)
    }

    pub(super) fn discharge_scoped_exit(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        expression: BoundExpressionId,
        value: Option<(bray_ir::MirValueId, TypeId)>,
    ) -> Result<(MirBlockId, Option<(bray_ir::MirValueId, TypeId)>), LoweringError> {
        let guard = Self::retained_place(
            &self
                .scoped_guards
                .get(&expression)
                .expect("scoped cleanup retains its admission guard")
                .admitted,
        );

        let owner = self.scoped_exit_owner(expression);

        self.guarded_region(block, source, &guard, value, |lowerer, block| {
            lowerer.set_guard(block, source, &guard, false)?;
            lowerer.discharge_outgoing(block, source, owner)?;

            Ok(block)
        })
    }

    fn scoped_exit_owner(&self, expression: BoundExpressionId) -> bray_ir::MirOutgoingOwner {
        let Some(bray_bound_tree::SemanticSelection::ScopedUse(scoped)) =
            self.input.semantic_selections().expression(expression)
        else {
            panic!("scoped admission retains its selected exit");
        };

        let ty = self.input.semantic_values().type_data(scoped.exit().1.callable_type());

        let bray_symbols::TypeData::Callable(ty) = ty else {
            panic!("selected exit has its callable type");
        };

        bray_ir::MirOutgoingOwner::Invocation {
            selection: bray_ir::MirCallableSelection::new(
                bray_ir::MirCallableReference::new(scoped.exit().0, ty.abi()),
                None,
                None,
                [],
            ),
            result: scoped.exit_result(),
        }
    }

    pub(in crate::lowering) fn requires_outgoing_admission(&self, ty: TypeId) -> bool {
        self.input
            .cleanup_type(ty)
            .is_none_or(|shape| shape.cleanup() != bray_bound_tree::AsyncStorageCleanupRequirement::None)
    }

    /// Returns the owner that `admit_outgoing_owner` admits for a value of `ty`, if it admits one.
    pub(in crate::lowering) fn admitted_owner(&self, ty: TypeId) -> Option<bray_ir::MirOutgoingOwner> {
        self.requires_outgoing_admission(ty)
            .then_some(bray_ir::MirOutgoingOwner::Value(ty))
    }

    pub(in crate::lowering) fn admit_outgoing_owner(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        ty: TypeId,
    ) -> Result<MirBlockId, LoweringError> {
        match self.admitted_owner(ty) {
            Some(owner) => self.admit_outgoing(block, source, owner),
            None => Ok(block),
        }
    }

    pub(in crate::lowering) fn admit_outgoing(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        owner: bray_ir::MirOutgoingOwner,
    ) -> Result<MirBlockId, LoweringError> {
        self.admit_outgoing_after(block, source, owner, &[])
    }

    /// Admits `owner` and discharges the `admitted` owners again when the admission is refused.
    fn admit_outgoing_after(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        owner: bray_ir::MirOutgoingOwner,
        admitted: &[bray_ir::MirOutgoingOwner],
    ) -> Result<MirBlockId, LoweringError> {
        self.builder.push_operation(
            block,
            Self::retained_source(source),
            MirOperationKind::AdmitOutgoing {
                owner,
                runtime: self.runtime_reference(bray_runtime_interface::RuntimeAbiRole::OutgoingAdmission),
            },
            None,
        )?;

        let unit = self.representation_type(bray_compiler_known::RepresentationRole::Unit)?;

        let (block, _) = self.finish_typed_call_panic_check(
            block,
            source,
            &self.unit_operand(unit),
            unit,
            admitted,
            crate::lowering::expression::CallOutcome::Runtime,
        )?;

        Ok(block)
    }

    pub(in crate::lowering) fn discharge_outgoing_owner(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        ty: TypeId,
    ) -> Result<(), LoweringError> {
        match self.admitted_owner(ty) {
            Some(owner) => self.discharge_outgoing(block, source, owner),
            None => Ok(()),
        }
    }

    pub(in crate::lowering) fn discharge_outgoing(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        owner: bray_ir::MirOutgoingOwner,
    ) -> Result<(), LoweringError> {
        self.builder.push_operation(
            block,
            Self::retained_source(source),
            MirOperationKind::DischargeOutgoing {
                owner,
                runtime: self.runtime_reference(bray_runtime_interface::RuntimeAbiRole::OutgoingDischarge),
            },
            None,
        )?;

        Ok(())
    }

    /// Secures the cleanup of the values that the caller of a body with a foreign ABI passes, before the body owns them.
    pub(super) fn admit_foreign_parameters(
        &mut self,
        mut block: MirBlockId,
        source: &MirSourceAnchor,
    ) -> Result<MirBlockId, LoweringError> {
        if !self.input.has_foreign_abi() {
            return Ok(block);
        }

        let plan = self.input.storage_plan();

        let parameters = plan
            .identity_entries()
            .filter(|(id, identity)| {
                identity.is_invocation_owned(plan.kind())
                    && super::lowerer::is_parameter_identity(identity)
                    && self.input.owner_cleanup_phases(*id).is_some()
            })
            .map(|(id, _)| plan.root_access(id).expect("an owned parameter has a root access"))
            .collect::<Vec<_>>();

        let mut admitted = Vec::with_capacity(parameters.len());
        let mut places = Vec::with_capacity(parameters.len());

        for access in parameters {
            let place = self.place_for_access(access, false)?;
            let owner = bray_ir::MirOutgoingOwner::Contents(place.ty());

            block = self.admit_outgoing_after(block, source, owner.clone(), &admitted)?;

            admitted.push(owner);
            places.push(place);
        }

        for place in places {
            self.discharge_outgoing(
                block,
                source,
                bray_ir::MirOutgoingOwner::Unused(bray_ir::MirOperand::Copy(place)),
            )?;
        }

        Ok(block)
    }

    /// Discharges the result of a body with a foreign ABI. Its caller owns the value from here on.
    pub(super) fn discharge_foreign_result(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        value: Option<bray_ir::MirOperand>,
    ) -> Result<Option<bray_ir::MirOperand>, LoweringError> {
        if !self.input.has_foreign_abi() {
            return Ok(value);
        }

        let Some(value) = value else {
            return Ok(None);
        };

        let ty = self.builder.operand_type(&value);

        if !self.requires_outgoing_admission(ty) {
            return Ok(Some(value));
        }

        let place = self.materialize_synthetic_place(block, Self::retained_source(source), value, ty)?;

        self.discharge_outgoing(
            block,
            source,
            bray_ir::MirOutgoingOwner::Held(bray_ir::MirOperand::Copy(Self::retained_place(&place))),
        )?;

        Ok(Some(bray_ir::MirOperand::Move(place)))
    }

    /// Calls a function with a foreign ABI. It takes its arguments without their capacity, and the capacity of its result
    /// is there before the call.
    pub(super) fn lower_foreign_call(
        &mut self,
        expression: BoundExpressionId,
        mut block: MirBlockId,
        source: MirSourceAnchor,
        call: bray_ir::MirCall,
        result_type: TypeId,
    ) -> Result<(MirBlockId, bray_ir::MirOperand), LoweringError> {
        let result = self
            .requires_outgoing_admission(result_type)
            .then_some(bray_ir::MirOutgoingOwner::Contents(result_type));

        if let Some(owner) = &result {
            block = self.admit_outgoing(block, &source, owner.clone())?;
        }

        for argument in call.arguments() {
            if let bray_ir::MirOperand::Move(place) = argument.value()
                && self.requires_outgoing_admission(place.ty())
            {
                let value = bray_ir::MirOperand::Copy(Self::retained_place(place));

                self.discharge_outgoing(block, &source, bray_ir::MirOutgoingOwner::Held(value))?;
            }
        }

        let checked = call.may_propagate_panic();

        let mut value = self.push_typed_value_operation(
            expression,
            block,
            Self::retained_source(&source),
            MirOperationKind::Call(Box::new(call)),
            result_type,
        )?;

        if checked {
            (block, value) = self.finish_typed_call_panic_check(
                block,
                &source,
                &value,
                result_type,
                result.as_slice(),
                crate::lowering::expression::CallOutcome::Selected,
            )?;
        }

        if result.is_none() {
            return Ok((block, value));
        }

        let place = self.materialize_synthetic_place(block, Self::retained_source(&source), value, result_type)?;
        let value = bray_ir::MirOperand::Copy(Self::retained_place(&place));

        self.discharge_outgoing(block, &source, bray_ir::MirOutgoingOwner::Unused(value))?;

        Ok((block, bray_ir::MirOperand::Move(place)))
    }
}
