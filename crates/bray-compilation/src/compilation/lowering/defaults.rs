//! What a body knows about the default values that it evaluates for omitted arguments and fields.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use bray_binder::BindingQueryContext;
use bray_bound_tree::{BoundUnitKey, BoundUnitKind};
use bray_ir::{
    MirCall, MirCallTarget, MirDefaultOwner, MirOperand, MirOperationId, MirOperationKind, MirUnit, MirValueOrigin,
};
use bray_symbols::{
    AnySymbolId, BorrowKind, CallFacts, CallableConstness, CallableSymbolId, GenericSubstitutionId, TypeData, TypeId,
};

use super::super::Compilation;
use super::super::operation::{trait_declaration, view_member};
use super::borrows::TypeContents;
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

    /// Returns, for the type of each argument that a default value of a body looks at and the type of the default's
    /// result, whether the result can borrow the argument's storage.
    ///
    /// An argument that is itself a borrow usually hands that borrow on, so only a result with a place for a borrow of the
    /// borrow can. For a result that is a borrow, any other argument can lend only itself and the values it holds as parts.
    pub(super) fn default_borrows(&self, mir: &MirUnit) -> Result<HashMap<(TypeId, TypeId), bool>, FactQueryError> {
        let values = self.semantic_value_store()?;

        let target = |ty| match values.type_data(ty) {
            TypeData::Borrow { target, .. } => Some(*target),
            _ => None,
        };

        let mut borrows = HashMap::new();

        for operation in mir.operations() {
            let MirOperationKind::Call(call) = operation.kind() else {
                continue;
            };

            if !matches!(call.target(), MirCallTarget::DefaultValue { .. } | MirCallTarget::Predicate(_)) {
                continue;
            }

            let result = call.result().ty();

            for argument in call.arguments() {
                let Some(argument) = mir.operand_type(argument.value()).and_then(target) else {
                    continue;
                };

                if let Entry::Vacant(entry) = borrows.entry((argument, result)) {
                    entry.insert(match (target(argument), target(result)) {
                        (Some(_), Some(result)) => argument == result,
                        (None, Some(result)) => self.may_contain(argument, &mut TypeContents::part(result))?,
                        // A part of a type that the body doesn't know can hide such a place.
                        (Some(_), None) => {
                            self.may_contain(result, &mut TypeContents::place(BorrowKind::Shared, argument))?
                                || self.may_contain(result, &mut TypeContents::unknown_parts())?
                        }
                        (None, None) => true,
                    });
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

        let produced_by = |operand: &MirOperand| {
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
        };

        let Some(MirOperationKind::PatternProjection { subject, .. }) = produced_by(callee) else {
            return Ok(None);
        };

        let Some(MirOperationKind::TraitViewMethod { operand, slot }) = produced_by(subject) else {
            return Ok(None);
        };

        let view = mir.operand_type(operand).expect("a trait view has a type");

        let TypeData::TraitView(application) = constants.type_data(constants.unborrowed_type(view)) else {
            panic!("a table slot belongs to a trait view");
        };

        let application = constants.trait_application_data(*application);
        let context = self.binding_context(cancellation)?;
        let members = trait_declaration(&context, application.definition())?.callable_members();

        let slot = usize::try_from(slot.raw()).expect("a table slot fits in memory");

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
