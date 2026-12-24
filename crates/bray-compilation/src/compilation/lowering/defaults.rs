//! What a body knows about the default values that it evaluates for omitted arguments and fields.

use std::collections::{BTreeMap, BTreeSet};

use bray_binder::BindingQueryContext;
use bray_bound_tree::{BoundUnitKey, BoundUnitKind};
use bray_checker::flow::{DefaultBorrow, is_behind_reference};
use bray_checker::{ArgumentChange, argument_change_diagnostics, type_is_copyable};
use bray_diagnostics::DiagnosticBag;
use bray_ir::{
    MirCall, MirCallTarget, MirDefaultOwner, MirOperationId, MirOperationKind, MirPlaceEffect, MirProjection,
    MirSourceAnchor, MirStorageId, MirStorageKind, MirUnit,
};
use bray_symbols::{
    AccessClauses, AnySymbolId, BorrowKind, CallFacts, CallableConstness, CallableSymbolId, GenericSubstitutionId,
    TypeData, TypeId,
};

use super::super::Compilation;
use super::super::operation::view_member;
use super::super::trait_refinement::viewed_trait;
use super::borrows::TypeContents;
use super::callees::view_application;
use crate::compilation::binder::binding_query_error;
use crate::compilation::checker::checker_result;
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
                        .with_capacity_need(
                            self.holds_owner_with_capacity(call.result().completion_type(), cancellation)?,
                        )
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

            let named = AccessClauses::new(Some(facts.outside_borrows().into()), None, [], []);

            let named = constants
                .substitute_value(&named, substitution)
                .map_err(FactQueryError::SemanticValueStore)?;

            let named = self.normalized_clauses(&named, cancellation)?;

            defaults.insert(id, facts.with_outside_borrows(named.borrows().unwrap_or_default()));
        }

        Ok(defaults)
    }

    /// Returns the errors for the places in a default value that can change an argument which the callable takes by value.
    /// The parameter itself exists only inside the body, so a default has no authority to change it.
    pub(super) fn default_argument_change_errors(
        &self,
        mir: &MirUnit,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        if key.kind() != BoundUnitKind::RuntimeDefault {
            return Ok(DiagnosticBag::new());
        }

        let mut open = TypeContents::open_storage();
        let mut changes = Vec::new();

        for (source, storage, effect) in argument_effects(mir) {
            let ty = mir.storage(storage).expect("a place belongs to its body").ty();

            let can_change = match effect {
                MirPlaceEffect::Initialize
                | MirPlaceEffect::Assign
                | MirPlaceEffect::Update
                | MirPlaceEffect::Borrow(BorrowKind::Mutable) => true,
                MirPlaceEffect::Read | MirPlaceEffect::Measure | MirPlaceEffect::Move | MirPlaceEffect::End => false,
                // A value with such storage can't be copied, also when only a constraint says that this one can be.
                MirPlaceEffect::Borrow(BorrowKind::Shared) => {
                    self.may_contain(ty, &mut open)?
                        && !checker_result(
                            self.check_unit(key, cancellation, |request| Ok(type_is_copyable(request, ty)))?,
                        )?
                        .value()
                }
            };

            if can_change {
                changes.push(ArgumentChange { source, ty });
            }
        }

        if changes.is_empty() {
            return Ok(DiagnosticBag::new());
        }

        self.check_unit(key, cancellation, |request| argument_change_diagnostics(request, &changes))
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
    /// the parameters of the declarations that its calls follow come after those of the members, in declaration order.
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

        let context = self.binding_context(cancellation)?;
        let viewed = viewed_trait(&context, view_application(constants, view))?;

        let Some(mut position) = slot.checked_sub(viewed.methods.len()) else {
            // The slot of a member.
            return Ok(None);
        };

        for method in &viewed.methods {
            let parameters = view_member(&context, method.followed)?.parameters();

            let Some(parameter) = parameters.get(position) else {
                position -= parameters.len();

                continue;
            };

            let provider = context
                .callable_parameter_default_provider(*parameter)
                .map_err(binding_query_error)?
                .expect("a default slot of a trait view has a default");

            let application = constants.trait_application_data(method.application);

            return Ok(Some((provider.into(), application.substitution())));
        }

        panic!("slot {slot} belongs to the table of {view:?}");
    }
}

/// Returns how a body acts on its inputs themselves, without what lies behind a reference.
fn argument_effects(mir: &MirUnit) -> Vec<(&MirSourceAnchor, MirStorageId, MirPlaceEffect)> {
    let mut effects = Vec::new();

    let mut add = |source, storage, projections: &[MirProjection], effect| {
        let kind = mir.storage(storage).expect("a place belongs to its body").kind();

        if matches!(kind, MirStorageKind::Parameter(_) | MirStorageKind::BorrowedParameter(_))
            && !is_behind_reference(projections)
        {
            effects.push((source, storage, effect));
        }
    };

    for operation in mir.operations() {
        operation.kind().for_each_place_effect(|storage, projections, effect| {
            add(operation.source(), storage, projections, effect)
        });
    }

    for block in mir.blocks() {
        let terminator = block.terminator();

        terminator.kind().for_each_successor_edge(|edge| {
            edge.for_each_place_effect(|storage, projections, effect| {
                add(terminator.source(), storage, projections, effect);
            });
        });
    }

    effects
}
