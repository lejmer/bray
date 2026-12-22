//! What a body knows about the default values that it evaluates for omitted arguments and fields.

use std::collections::{BTreeMap, BTreeSet};

use bray_binder::BindingQueryContext;
use bray_bound_tree::{BoundUnitKey, BoundUnitKind};
use bray_checker::body::DefaultBorrow;
use bray_ir::{MirCall, MirCallTarget, MirDefaultOwner, MirOperationId, MirOperationKind, MirUnit};
use bray_symbols::{
    AnySymbolId, CallFacts, CallableConstness, CallableSymbolId, GenericSubstitutionId, TypeData, TypeId,
};

use super::super::Compilation;
use super::super::operation::{trait_declaration, view_member};
use super::borrows::TypeContents;
use super::callees::view_application;
use crate::compilation::binder::binding_query_error;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Returns the types of what a default value can read: the receiver and the parameters before its own.
    pub(super) fn default_inputs(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Vec<TypeId>, FactQueryError> {
        let symbols = self.symbol_graph()?;

        let provider = symbols
            .symbol_for_key(key.declared_owner())
            .expect("a default value has a declaration");

        let Some(AnySymbolId::CallableParameter(parameter)) = symbols.containing_symbol(provider) else {
            return Ok(Vec::new());
        };

        let callable = symbols
            .containing_symbol(parameter.into())
            .and_then(CallableSymbolId::try_from_any)
            .expect("a parameter belongs to a callable");

        let (parameters, receiver) = symbols
            .callable_parameters_and_receiver(callable)
            .expect("a callable has parameters");

        let before = parameters.iter().take_while(|other| **other != parameter).count();
        let mut inputs = self.declared_inputs(callable, cancellation)?.0;

        inputs.truncate(before + usize::from(receiver.is_some()));

        Ok(inputs)
    }

    /// Returns what is known about the value of each argument and field that a body leaves to a default. A default value
    /// can depend on itself through the arguments that its calls omit, so its body doesn't look into the defaults that
    /// lead back to it.
    pub(super) fn default_values(
        &self,
        mir: &MirUnit,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<BTreeMap<MirOperationId, CallFacts>, FactQueryError> {
        let constants = self.semantic_value_store()?;
        let mut defaults = BTreeMap::new();

        let own = if key.kind() == BoundUnitKind::RuntimeDefault {
            self.symbol_graph()?.symbol_for_key(key.declared_owner())
        } else {
            None
        };

        for (id, operation) in mir.operations_with_ids() {
            let MirOperationKind::Call(call) = operation.kind() else {
                continue;
            };

            let Some((provider, substitution)) = self.evaluated_default(mir, call, cancellation)? else {
                continue;
            };

            if let Some(own) = own
                && self.default_leads_to(provider, own, cancellation)?
            {
                // Its body says nothing about its value then. The default of a `const` function's parameter still keeps
                // what `const` promises, and the recursion check reports a cycle that doesn't end.
                if let Some(called) = self.declared_unit_key(provider, BoundUnitKind::RuntimeDefault)?
                    && self.unit_requires_constant_evaluation(&called, cancellation)?
                {
                    let inputs = self.default_inputs(&called, cancellation)?.len();

                    let facts = CallFacts::new([], inputs, true)
                        .with_properties(CallableConstness::Constant.execution_properties().iter().copied())
                        .with_constness(true);

                    defaults.insert(id, facts);
                }

                continue;
            }

            let Some(facts) = self.known_call_facts(provider, cancellation)? else {
                continue;
            };

            let facts = facts
                .map_conditions(|condition| constants.substitute_constant_term(condition, substitution))
                .map_err(FactQueryError::SemanticValueStore)?;

            defaults.insert(id, facts);
        }

        Ok(defaults)
    }

    /// Returns the inputs of a callable that can borrow from an earlier input, because the default of their parameter
    /// does. The caller hands both over, so the callable has to leave the earlier one alone while the borrow is in use.
    pub(super) fn default_borrows(
        &self,
        callable: CallableSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<Vec<DefaultBorrow>, FactQueryError> {
        let context = self.binding_context(cancellation)?;

        let (signature, contract) = self.signature_and_contract(callable, cancellation)?;

        let mut mutable = TypeContents::mutable_borrows();
        let mut inputs = None;
        let mut borrows = Vec::new();

        // A call through a trait gets the defaults of the trait.
        for declaration in [&signature, &contract] {
            let first = u32::from(declaration.value().receiver().is_some());

            for (parameter, holder) in declaration.value().parameters().iter().zip(first..) {
                let Some(provider) = context
                    .callable_parameter_default_provider(*parameter)
                    .map_err(binding_query_error)?
                else {
                    continue;
                };

                // A default with errors has no facts, and its errors are reported where it is checked.
                let Some(facts) = self.known_call_facts(provider.into(), cancellation)? else {
                    continue;
                };

                let types = match &inputs {
                    Some(types) => types,
                    None => inputs.insert(self.declared_inputs(callable, cancellation)?.0),
                };

                for (lender, ty) in (0..holder).zip(types) {
                    // What a shared borrow leads to stays as it is, whatever the callable does with the borrow.
                    let is_borrowed =
                        facts.lends(lender) || facts.hands_on(lender) && self.may_contain(*ty, &mut mutable)?;

                    let borrow = DefaultBorrow { holder, lender };

                    if is_borrowed && !borrows.contains(&borrow) {
                        borrows.push(borrow);
                    }
                }
            }
        }

        Ok(borrows)
    }

    /// Whether a default value is another one, or its body leaves an argument to a default that leads to it. A default of
    /// another package can't lead back to this one.
    fn default_leads_to(
        &self,
        provider: AnySymbolId,
        target: AnySymbolId,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let context = self.binding_context(cancellation)?;
        let mut seen = BTreeSet::new();
        let mut pending = vec![provider];

        while let Some(provider) = pending.pop() {
            if provider == target {
                return Ok(true);
            }

            if !seen.insert(provider)
                || context
                    .imported_semantic_address(provider)
                    .map_err(binding_query_error)?
                    .is_some()
            {
                continue;
            }

            let Some(key) = self.declared_unit_key(provider, BoundUnitKind::RuntimeDefault)? else {
                continue;
            };

            // A body with errors has no visible body, so no default leads back through it. Its errors are reported where
            // it is checked.
            // rust-style: allow(discarded-failure-cause, reason = "a default body with errors reads no other defaults")
            let Ok((mir, _)) = self.unchecked_mir(&key, cancellation)? else {
                continue;
            };

            for operation in mir.operations() {
                if let MirOperationKind::Call(call) = operation.kind()
                    && let Some((provider, _)) = self.evaluated_default(&mir, call, cancellation)?
                {
                    pending.push(provider);
                }
            }
        }

        Ok(false)
    }

    /// Returns the default value that a call evaluates for an omitted argument or field, with the substitution of the
    /// declaration that owns it. A call through a trait view reads the default from the view's table, where the slots of
    /// the members' parameters follow those of the members, in declaration order.
    pub(super) fn evaluated_default(
        &self,
        mir: &MirUnit,
        call: &MirCall,
        cancellation: &CancellationToken,
    ) -> Result<Option<(AnySymbolId, GenericSubstitutionId)>, FactQueryError> {
        let constants = self.semantic_value_store()?;

        let callee = match call.target() {
            MirCallTarget::DefaultValue { owner, provider } => {
                let substitution = match owner {
                    MirDefaultOwner::Callable(selection) => selection.reference().instance().substitution(),
                    MirDefaultOwner::Type { ty, .. } => match constants.type_data(*ty) {
                        TypeData::Named { substitution, .. } => *substitution,
                        other => panic!("only a named type has fields with defaults: {other:?}"),
                    },
                };

                return Ok(Some((provider.symbol(), substitution)));
            }
            MirCallTarget::Indirect { callee, .. } => callee,
            _ => return Ok(None),
        };

        let Some((view, slot)) = self.view_slot(mir, callee)? else {
            return Ok(None);
        };

        let application = view_application(constants, view);

        let context = self.binding_context(cancellation)?;
        let members = trait_declaration(&context, application.definition())?.callable_members();

        let Some(mut position) = slot.checked_sub(members.len()) else {
            // The slot of a member.
            return Ok(None);
        };

        for member in members {
            let parameters = view_member(&context, *member)?.parameters();

            let Some(parameter) = parameters.get(position) else {
                position -= parameters.len();

                continue;
            };

            let provider = context
                .callable_parameter_default_provider(*parameter)
                .map_err(binding_query_error)?
                .expect("a default slot of a trait view has a default");

            return Ok(Some((provider.into(), application.substitution())));
        }

        panic!("slot {slot} belongs to the table of {application:?}");
    }
}
