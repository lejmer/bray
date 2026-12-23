//! The declarations behind the calls of a body.

use std::sync::Arc;

use bray_ir::{MirCall, MirCallTarget, MirOperand, MirOperationKind, MirUnit, MirValueOrigin};
use bray_symbols::{
    CallableDefinitionId, CallableInstanceData, ConstantTermId, SelfTypeContext, SemanticValueStore,
    SemanticValueStoreError, TraitApplicationData, TypeData, TypeId,
};

use super::super::Compilation;
use super::super::operation::trait_declaration;
use crate::fact::{CancellationToken, FactQueryError};

/// The declaration that a call relies on.
pub(super) struct CalledDeclaration {
    pub(super) instance: CallableInstanceData,
    /// The type that `Self` stands for in the declaration, for a member of a trait.
    receiver: Option<(SelfTypeContext, TypeId)>,
}

impl CalledDeclaration {
    /// Writes conditions of the declaration for the type of the call's receiver.
    pub(super) fn for_its_receiver(
        &self,
        values: &SemanticValueStore,
        conditions: &Arc<[ConstantTermId]>,
    ) -> Result<Arc<[ConstantTermId]>, SemanticValueStoreError> {
        if self.receiver.is_none() {
            return Ok(Arc::clone(conditions));
        }

        conditions
            .iter()
            .map(|condition| self.condition_for_its_receiver(values, *condition))
            .collect()
    }

    /// Writes a condition of the declaration for the type of the call's receiver.
    pub(super) fn condition_for_its_receiver(
        &self,
        values: &SemanticValueStore,
        condition: ConstantTermId,
    ) -> Result<ConstantTermId, SemanticValueStoreError> {
        match self.receiver {
            Some((context, receiver)) => {
                values.substitute_contextual_self_in_constant_term(condition, context, receiver)
            }
            None => Ok(condition),
        }
    }
}

impl Compilation {
    /// Returns the declaration that a call relies on, also for a method that it reads from the table of a trait view. A
    /// call of any other function value has only the type of that value.
    pub(super) fn called_declaration(
        &self,
        mir: &MirUnit,
        call: &MirCall,
        cancellation: &CancellationToken,
    ) -> Result<Option<CalledDeclaration>, FactQueryError> {
        let constants = self.semantic_value_store()?;

        let callee = match call.target() {
            MirCallTarget::Direct(callee) => {
                let receiver = call.trait_dispatch().map(|dispatch| {
                    let application = constants.trait_application_data(dispatch.trait_application());

                    (SelfTypeContext::Trait(application.definition()), dispatch.subject())
                });

                return Ok(Some(CalledDeclaration { instance: callee.instance(), receiver }));
            }
            MirCallTarget::Indirect { callee, .. } => callee,
            _ => return Ok(None),
        };

        let Some((view, slot)) = self.view_slot(mir, callee)? else {
            return Ok(None);
        };

        let application = view_application(constants, view);
        let context = self.binding_context(cancellation)?;

        // The slots of the default values follow those of the members.
        let Some(member) = trait_declaration(&context, application.definition())?
            .callable_members()
            .get(slot)
        else {
            return Ok(None);
        };

        // A view leaves out generic methods, so the arguments of the trait are all there are.
        let definition = CallableDefinitionId::try_new((*member).into()).expect("a method is callable");

        Ok(Some(CalledDeclaration {
            instance: CallableInstanceData::new(definition, application.substitution()),
            receiver: Some((SelfTypeContext::Trait(application.definition()), view)),
        }))
    }

    /// Returns the trait view whose table a called function value comes from, and the position in that table.
    pub(super) fn view_slot(
        &self,
        mir: &MirUnit,
        callee: &MirOperand,
    ) -> Result<Option<(TypeId, usize)>, FactQueryError> {
        let Some(MirOperationKind::PatternProjection { subject, .. }) = produced_by(mir, callee) else {
            return Ok(None);
        };

        let Some(MirOperationKind::TraitViewMethod { operand, slot }) = produced_by(mir, subject) else {
            return Ok(None);
        };

        let view = mir.operand_type(operand).expect("a trait view has a type");
        let slot = usize::try_from(slot.raw()).expect("a table slot fits in memory");

        Ok(Some((self.semantic_value_store()?.unborrowed_type(view), slot)))
    }
}

/// Returns the applied trait of a trait view.
pub(super) fn view_application(values: &SemanticValueStore, view: TypeId) -> &TraitApplicationData {
    let TypeData::TraitView(application) = values.type_data(view) else {
        panic!("a table slot belongs to a trait view");
    };

    values.trait_application_data(*application)
}

fn produced_by<'mir>(mir: &'mir MirUnit, operand: &MirOperand) -> Option<&'mir MirOperationKind> {
    let MirOperand::Value(value) = operand else {
        return None;
    };

    let value = mir.value(*value).expect("an operand names a value of its body");

    let MirValueOrigin::Operation(operation) = value.origin() else {
        return None;
    };

    Some(
        mir.operation(operation)
            .expect("a value comes from an operation of its body")
            .kind(),
    )
}
