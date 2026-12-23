//! The declarations behind the calls of a body.

use std::collections::HashMap;
use std::sync::Arc;

use bray_ir::{
    MirAsyncOperation, MirCall, MirCallArgument, MirCallTarget, MirFrameInitializer, MirOperand, MirOperationKind,
    MirUnit, MirValueOrigin,
};
use bray_symbols::{
    CallableDefinitionId, CallableInstanceData, CallableSymbolId, ConstantTermId, SelfTypeContext, SemanticValueStore,
    SemanticValueStoreError, TraitApplicationData, TypeData, TypeId,
};

use super::super::Compilation;
use super::super::operation::trait_declaration;
use super::declared_inputs::indirect_callee;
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

    /// Returns the declarations of the methods that a body reads from the tables of trait views, by the called value. The
    /// type of such a value doesn't tell a consumed receiver from a borrowed one.
    pub(super) fn viewed_methods(
        &self,
        mir: &MirUnit,
        cancellation: &CancellationToken,
    ) -> Result<HashMap<MirOperand, CallableSymbolId>, FactQueryError> {
        let mut methods = HashMap::new();

        for operation in mir.operations() {
            if let Some(callee) = indirect_callee(operation.kind())
                && let Some(call) = called(operation.kind())
                && let Some(method) = self.called_declaration(mir, call, cancellation)?
            {
                methods.insert(callee.clone(), method.instance.definition().callable_symbol());
            }
        }

        Ok(methods)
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

    /// Returns the receivers of the calls whose method comes from a trait view, with the type of a borrow of that view
    /// that is as exclusive as the receiver, or of the view itself when the method consumes the value.
    pub(super) fn viewed_receivers(&self, mir: &MirUnit) -> Result<HashMap<MirOperand, TypeId>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut receivers = HashMap::new();

        for operation in mir.operations() {
            let Some(MirCallArgument::Receiver { value: receiver, .. }) =
                called(operation.kind()).and_then(|call| call.arguments().first())
            else {
                continue;
            };

            let Some(MirOperationKind::PatternProjection { subject, .. }) =
                produced_by(mir, stored_in(mir, receiver).unwrap_or(receiver))
            else {
                continue;
            };

            let Some(MirOperationKind::TraitViewMethod { operand, .. }) = produced_by(mir, subject) else {
                continue;
            };

            let type_of = |operand| mir.operand_type(operand).expect("a trait view has a type");
            let view = type_of(operand);

            let viewed = match (values.type_data(type_of(receiver)), values.type_data(view)) {
                (TypeData::Borrow { kind, .. }, TypeData::Borrow { target, .. }) => values
                    .intern_type(TypeData::Borrow { kind: *kind, target: *target })
                    .map_err(FactQueryError::SemanticValueStore)?,
                (_, TypeData::TraitView(_)) => view,
                types => {
                    panic!("a method of a trait view gets a borrow of the value or takes it out of its box: {types:?}")
                }
            };

            receivers.insert(receiver.clone(), viewed);
        }

        Ok(receivers)
    }
}

/// Returns the value that the body keeps in the whole storage which an operand names. Lowering keeps the receiver of an
/// async call in such a storage until the frame takes it.
fn stored_in<'mir>(mir: &'mir MirUnit, operand: &MirOperand) -> Option<&'mir MirOperand> {
    let (MirOperand::Copy(place) | MirOperand::Move(place)) = operand else {
        return None;
    };

    mir.operations().iter().find_map(|operation| match operation.kind() {
        MirOperationKind::Store { destination, value, .. } if destination == place => Some(value),
        _ => None,
    })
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

/// Returns the calls of a body whose target has a declaration, with that declaration.
pub(super) fn declared_calls(mir: &MirUnit) -> impl Iterator<Item = (&MirCall, CallableSymbolId)> {
    mir.operations().iter().filter_map(|operation| {
        let call = called(operation.kind())?;

        Some((call, declared_callee(call)?))
    })
}

/// Returns the call that an operation makes, now or once the future that it creates runs.
pub(super) fn called(operation: &MirOperationKind) -> Option<&MirCall> {
    match operation {
        MirOperationKind::Call(call)
        | MirOperationKind::Async(MirAsyncOperation::CreateFrame {
            initializer: MirFrameInitializer::Callable(call),
            ..
        }) => Some(call),
        _ => None,
    }
}

/// Returns the declaration that an operation relies on, when it runs a callable that has one: a call, or an operation
/// that replaces a call.
pub(super) fn declared_operation(operation: &MirOperationKind) -> Option<CallableSymbolId> {
    match operation {
        MirOperationKind::Memory(memory) => memory
            .contract()
            .map(|contract| contract.callable().definition().callable_symbol()),
        operation => declared_callee(called(operation)?),
    }
}

/// Returns the declaration that a call relies on, when its target has one.
pub(super) fn declared_callee(call: &MirCall) -> Option<CallableSymbolId> {
    match call.target() {
        MirCallTarget::Direct(reference) => Some(reference.instance().definition().callable_symbol()),
        _ => None,
    }
}
