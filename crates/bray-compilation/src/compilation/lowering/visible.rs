//! What the body check knows about the bodies of `const` functions and about default values.

use std::collections::BTreeMap;
use std::sync::Arc;

use bray_bound_tree::{BoundUnitKey, BoundUnitKind};
use bray_checker::ConstantCallTarget;
use bray_checker::body::{
    BodyClauses, BodyTypes, CallFacts, CalledBody, ConstantCallee, KnownCallees, Obligations, called_constants,
};
use bray_diagnostics::DiagnosticResult;
use bray_ir::{MirCallTarget, MirDefaultOwner, MirOperationId, MirOperationKind, MirUnit};
use bray_symbols::{
    AnySymbolId, CallableContractClauseKind, CallableDefinitionId, CallableSymbolId, ConstantTermId, SymbolKind,
    TypeData, TypeId,
};

use super::super::Compilation;
use super::borrows::TypeContents;
use super::clauses::{observed_condition, predicates};
use super::elaboration::BodyAnalysis;
use crate::fact::{CancellationToken, CompilationFactKey, FactQueryError, PublishedUnitResult};

/// The lowered body of a `const` function or of a default value, with what its callers know about it.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(in crate::compilation) struct VisibleBody {
    /// The body before the body check.
    pub(super) mir: MirUnit,
    facts: CallFacts,
}

impl Compilation {
    /// Returns a body that its callers know before the body check, unless it has errors already.
    pub(super) fn visible_body_with_cancellation(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Arc<PublishedUnitResult<Option<VisibleBody>>>, FactQueryError> {
        self.unit_query(
            &self.state.visible_bodies,
            CompilationFactKey::VisibleBody(key.clone()),
            key.clone(),
            cancellation,
            |cancellation| {
                let (mir, diagnostics) = match self.unchecked_mir(key, cancellation)? {
                    Ok(lowered) => lowered,
                    Err(diagnostics) => return Ok((DiagnosticResult::new(None, diagnostics), Box::new([]))),
                };

                let body = self.visible_body(mir, key, cancellation)?;

                Ok((DiagnosticResult::new(Some(body), diagnostics), Box::new([])))
            },
        )
    }

    /// Whether the callers of a unit know its body: it is a declared `const` function or a default value.
    pub(super) fn is_visible_body(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        match self.body_callable(key)? {
            Some(callable) => self.declares_constant_callable(definition(callable), cancellation),
            None => Ok(key.kind() == BoundUnitKind::RuntimeDefault),
        }
    }

    /// Finds what callers know about a body. What it says about the `const` functions that it calls only names them, so
    /// recursive functions don't wait for each other.
    fn visible_body(
        &self,
        mir: MirUnit,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<VisibleBody, FactQueryError> {
        let constants = self.semantic_value_store()?;
        let constraints = self.constraint_conditions(key, cancellation)?;
        let boolean = self.target_property_type(bray_target::TargetPropertyKind::ScalarBool)?;

        let (contract, inputs) = match self.body_callable(key)? {
            Some(callable) => (
                self.declared_contract(callable, cancellation)?,
                self.declared_inputs(callable, cancellation)?.0,
            ),
            None => (DeclaredContract::default(), self.default_inputs(key, cancellation)?),
        };

        // A default can depend on itself through the arguments that its calls omit, so it doesn't look into them.
        let callees = KnownCallees::of_defaults(if key.kind() == BoundUnitKind::RuntimeDefault {
            BTreeMap::new()
        } else {
            self.default_values(&mir, cancellation)?
        });

        let clauses = BodyClauses {
            constraints: &constraints,
            inputs: &inputs,
            requires: &contract.requires,
            ensures: &contract.ensures,
            completion: None,
            compile_time: false,
        };

        let (mir, facts) = self.analyze_body(mir, key, cancellation, |analysis| {
            let BodyAnalysis { mir, facts, terms, predicates, .. } = *analysis;

            let types = self.check_unit(key, cancellation, |request| {
                BodyTypes::new(request, mir, &clauses, predicates.values(), &callees)
            })?;

            Obligations::new(mir, facts, terms, constants, clauses, types, &callees)
                .call_facts(boolean)
                .map_err(FactQueryError::SemanticValueStore)
        })?;

        Ok(VisibleBody { mir, facts })
    }

    /// Returns the types of what a default value can read: the receiver and the parameters before its own.
    fn default_inputs(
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

    /// Returns what is known about the value of each argument and field that a body leaves to a default.
    fn default_values(
        &self,
        mir: &MirUnit,
        cancellation: &CancellationToken,
    ) -> Result<BTreeMap<MirOperationId, CallFacts>, FactQueryError> {
        let constants = self.semantic_value_store()?;
        let mut defaults = BTreeMap::new();

        for (id, operation) in mir.operations_with_ids() {
            let MirOperationKind::Call(call) = operation.kind() else {
                continue;
            };

            let MirCallTarget::DefaultValue { owner, provider } = call.target() else {
                continue;
            };

            let Some(key) = self.declared_unit_key(provider.symbol(), BoundUnitKind::RuntimeDefault)? else {
                continue;
            };

            let body = self.visible_body_with_cancellation(&key, cancellation)?;

            let Some(body) = body.result().value() else {
                continue;
            };

            let substitution = match owner {
                MirDefaultOwner::Callable(selection) => selection.reference().instance().substitution(),
                MirDefaultOwner::Type { ty, .. } => match constants.type_data(*ty) {
                    TypeData::Named { substitution, .. } => *substitution,
                    other => panic!("only a named type has fields with defaults: {other:?}"),
                },
            };

            let facts = body
                .facts
                .clone()
                .map_conditions(|condition| constants.substitute_constant_term(condition, substitution))
                .map_err(FactQueryError::SemanticValueStore)?;

            defaults.insert(id, facts);
        }

        Ok(defaults)
    }

    /// Returns what is known about the `const` functions and the default values that the proofs of a body speak of.
    pub(super) fn known_callees(
        &self,
        analysis: &BodyAnalysis<'_>,
        clauses: &BodyClauses<'_>,
        cancellation: &CancellationToken,
    ) -> Result<KnownCallees, FactQueryError> {
        let constants = self.semantic_value_store()?;

        let called = called_constants(constants, analysis.mir, clauses, analysis.predicates.values())
            .map_err(FactQueryError::SemanticValueStore)?;

        let defaults = self.default_values(analysis.mir, cancellation)?;

        KnownCallees::collect(constants, called, defaults, analysis.own.map(definition), |callee| {
            self.called_constant(callee, cancellation)
        })
    }

    /// Returns what holds after a call to a `const` function, for the arguments of its generic parameters.
    fn called_constant(
        &self,
        callee: &ConstantCallee,
        cancellation: &CancellationToken,
    ) -> Result<Option<CalledBody>, FactQueryError> {
        let constants = self.semantic_value_store()?;

        let (callable, implementation) = *callee;

        let body = callable.definition();

        // An implementation can replace the default body of a trait member, so only the declaration is known without one.
        let is_known = implementation.is_some() || body.symbol().kind() != SymbolKind::TraitCallableMember;

        let key = if is_known {
            self.callable_body_key(body)?
        } else {
            None
        };

        let facts = match key {
            Some(key) => self
                .visible_body_with_cancellation(&key, cancellation)?
                .result()
                .value()
                .as_ref()
                .map(|body| body.facts.clone()),
            None => self.declared_call_facts(body.callable_symbol(), cancellation)?,
        };

        let Some(facts) = facts else {
            return Ok(None);
        };

        let implementation = implementation
            .map(|implementation| constants.intern_implementation_instance(implementation))
            .transpose()
            .map_err(FactQueryError::SemanticValueStore)?;

        let target = ConstantCallTarget::Declaration(callable);
        let contextual_self = self.constant_invocation_self_context(&target, implementation, cancellation)?;

        let facts = facts
            .map_conditions(|condition| {
                let condition = constants.substitute_constant_term(condition, callable.substitution())?;

                match contextual_self {
                    Some((context, subject)) => {
                        constants.substitute_contextual_self_in_constant_term(condition, context, subject)
                    }
                    None => Ok(condition),
                }
            })
            .map_err(FactQueryError::SemanticValueStore)?;

        Ok(Some(CalledBody { body, facts }))
    }

    /// Returns what the declaration of a `const` function says whose body isn't known, or `None` when it promises
    /// nothing.
    fn declared_call_facts(
        &self,
        callable: CallableSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<Option<CallFacts>, FactQueryError> {
        let contract = self.declared_contract(callable, cancellation)?;

        if contract.ensures.is_empty() {
            return Ok(None);
        }

        let inputs = self.declared_inputs(callable, cancellation)?.0;
        let mut types = TypeContents::mutable_borrows();
        let mut changes_inputs = false;

        for input in &inputs {
            changes_inputs |= self.may_contain(*input, &mut types)?;
        }

        let clauses = BodyClauses {
            constraints: &[],
            inputs: &inputs,
            requires: &contract.requires,
            ensures: &contract.ensures,
            completion: None,
            compile_time: false,
        };

        CallFacts::declared(
            self.semantic_value_store()?,
            self.target_property_type(bray_target::TargetPropertyKind::ScalarBool)?,
            &clauses,
            changes_inputs,
        )
        .map(Some)
        .map_err(FactQueryError::SemanticValueStore)
    }

    /// Returns the conditions over values that a declaration states, whether they are proven or checked at run time.
    fn declared_contract(
        &self,
        callable: CallableSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<DeclaredContract, FactQueryError> {
        let clauses = self.predicate_clauses(callable, cancellation)?;

        let stated = |kind| predicates(&clauses, kind).filter_map(|(_, predicate)| observed_condition(&predicate));

        Ok(DeclaredContract {
            requires: stated(CallableContractClauseKind::Requires).collect(),
            ensures: stated(CallableContractClauseKind::Ensures).map(Some).collect(),
        })
    }
}

/// The conditions over values that a declaration states.
#[derive(Default)]
struct DeclaredContract {
    requires: Vec<ConstantTermId>,
    ensures: Vec<Option<ConstantTermId>>,
}

fn definition(callable: CallableSymbolId) -> CallableDefinitionId {
    CallableDefinitionId::try_new(callable.into_any()).expect("a declared callable has a definition")
}
