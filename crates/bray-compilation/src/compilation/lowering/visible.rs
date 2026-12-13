//! What the body check knows about the bodies of `const` functions and about default values.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bray_bound_tree::{BoundUnitKey, BoundUnitKind};
use bray_checker::body::{
    BodyClauses, BodyTypes, CalledBody, ConstantCallee, KnownCallees, Obligations, called_constants, declared_facts,
    selection_facts,
};
use bray_checker::{CheckerRequestContext, ConstantCallTarget, TypeNormalizer};
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_ir::{MirCallTarget, MirDefaultOwner, MirOperationId, MirOperationKind, MirUnit};
use bray_symbols::{
    AnySymbolId, CallFacts, CallImplementation, CallableContractClauseKind, CallableDefinitionId, CallableInstanceData,
    CallableSymbolId, ConstantTermId, ImplementationRequirementKey, SelfTypeContext, SymbolKind, TargetDependency,
    TargetInput, TargetInputs, TraitApplicationId, TypeData, TypeId,
};
use bray_target::TargetPropertyKind;

use super::super::Compilation;
use super::borrows::{TypeContents, declared_callee};
use super::clauses::{observed_condition, predicates};
use super::elaboration::BodyAnalysis;
use crate::compilation::binder::{
    binding_query_error, contract_target_inputs, imported_call_facts, imported_target_dependencies,
};
use crate::fact::{CancellationToken, CompilationFactKey, FactQueryError, PublishedUnitResult};

/// The lowered body of a `const` function or of a default value, with what its callers know about it.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(in crate::compilation) struct VisibleBody {
    /// The body before the body check.
    pub(super) mir: MirUnit,
    facts: CallFacts,
    /// What the facts assume about the target.
    targets: TargetInputs,
}

impl VisibleBody {
    /// Returns what holds after a call.
    pub(in crate::compilation) const fn facts(&self) -> &CallFacts {
        &self.facts
    }

    /// Returns the properties of the target that the facts depend on.
    pub(in crate::compilation) const fn targets(&self) -> &TargetInputs {
        &self.targets
    }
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

    /// Returns the body of a declaration in this package that its callers know, or `None` when they don't know one.
    pub(in crate::compilation) fn declared_visible_body(
        &self,
        symbol: AnySymbolId,
        cancellation: &CancellationToken,
    ) -> Result<Option<Arc<PublishedUnitResult<Option<VisibleBody>>>>, FactQueryError> {
        let key = match CallableDefinitionId::try_new(symbol) {
            Some(callable) => self.callable_body_key(callable)?,
            None => self.declared_unit_key(symbol, BoundUnitKind::RuntimeDefault)?,
        };

        match key {
            Some(key) if self.is_visible_body(&key, cancellation)? => {
                self.visible_body_with_cancellation(&key, cancellation).map(Some)
            }
            _ => Ok(None),
        }
    }

    /// Returns what callers know about the body of a declaration in this package or in another one.
    fn known_call_facts(
        &self,
        symbol: AnySymbolId,
        cancellation: &CancellationToken,
    ) -> Result<Option<CallFacts>, FactQueryError> {
        let context = self.binding_context(cancellation)?;

        if let Some(address) = context.imported_semantic_address(symbol).map_err(binding_query_error)? {
            return imported_call_facts(&context, address).map_err(binding_query_error);
        }

        let body = self.declared_visible_body(symbol, cancellation)?;

        Ok(body.and_then(|body| body.result().value().as_ref().map(|body| body.facts.clone())))
    }

    /// Finds what callers know about a body. What it says about the `const` functions and the constants that it uses only
    /// names them, so recursive functions don't wait for each other.
    fn visible_body(
        &self,
        mir: MirUnit,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<VisibleBody, FactQueryError> {
        let constants = self.semantic_value_store()?;
        let constraints = self.constraint_conditions(key, cancellation)?;
        let boolean = self.target_property_type(TargetPropertyKind::ScalarBool)?;

        let (contract, inputs) = match self.body_callable(key)? {
            Some(callable) => (
                self.declared_contract(callable, cancellation)?,
                self.declared_inputs(callable, cancellation)?.0,
            ),
            None => (DeclaredContract::default(), self.default_inputs(key, cancellation)?),
        };

        // A default can depend on itself through the arguments that its calls omit, so it doesn't look into them.
        let defaults = if key.kind() == BoundUnitKind::RuntimeDefault {
            BTreeMap::new()
        } else {
            self.default_values(&mir, cancellation)?
        };

        let clauses = BodyClauses {
            constraints: &constraints,
            inputs: &inputs,
            requires: &contract.requires,
            ensures: &contract.ensures,
            completion: None,
            compile_time: false,
        };

        let mut targets = self.assumed_targets(&mir, key, cancellation)?;

        let (mir, facts) = self.analyze_body(mir, key, cancellation, |analysis| {
            let BodyAnalysis { mir, facts, terms, predicates, .. } = *analysis;

            let named = called_constants(constants, mir, &clauses, predicates.values())
                .map_err(FactQueryError::SemanticValueStore)?;

            let callees = KnownCallees::collect(constants, named, defaults, None, |callee| match callee {
                ConstantCallee::Function(..) => Ok(None),
                ConstantCallee::Constant(constant) => self.declared_constant(*constant, cancellation).map(Some),
            })?;

            let types = self.check_unit(key, cancellation, |request| {
                BodyTypes::new(request, mir, &clauses, predicates.values(), &callees)
            })?;

            if types.reads_pointer_width() {
                let width = self
                    .available_compiler_known_symbols()
                    .provider()
                    .target_property_symbol(TargetPropertyKind::PointerBits);

                targets = targets.union(&TargetInputs::new(width.map(TargetInput::Property)));
            }

            Obligations::new(mir, facts, terms, constants, clauses, types, &callees)
                .call_facts(boolean)
                .map_err(FactQueryError::SemanticValueStore)
        })?;

        Ok(VisibleBody { mir, facts, targets })
    }

    /// Returns the properties of the target that what is known inside a body can depend on: those that its own constants
    /// read, and those behind the contracts and the default values of its calls.
    fn assumed_targets(
        &self,
        mir: &MirUnit,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<TargetInputs, FactQueryError> {
        let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;
        let semantics = self.expression_semantics_with_cancellation(key.clone(), cancellation)?;

        let mut targets =
            self.constant_target_inputs(bound.result().value(), semantics.result().value(), cancellation)?;

        let called = mir.operations().iter().filter_map(|operation| match operation.kind() {
            MirOperationKind::Call(call) => match call.target() {
                MirCallTarget::DefaultValue { provider, .. } if key.kind() != BoundUnitKind::RuntimeDefault => {
                    Some(provider.symbol())
                }
                _ => declared_callee(call).map(CallableSymbolId::into_any),
            },
            _ => None,
        });

        let own = self.body_callable(key)?.map(CallableSymbolId::into_any);

        for declaration in own.into_iter().chain(called).collect::<BTreeSet<_>>() {
            targets = targets.union(&self.declared_targets(declaration, cancellation)?);
        }

        Ok(targets)
    }

    /// Returns the properties of the target that the contract of a callable or a default value depends on.
    fn declared_targets(
        &self,
        declaration: AnySymbolId,
        cancellation: &CancellationToken,
    ) -> Result<TargetInputs, FactQueryError> {
        let context = self.binding_context(cancellation)?;

        if let Some(address) = context.imported_semantic_address(declaration).map_err(binding_query_error)? {
            let recorded = imported_target_dependencies(&context, address).map_err(binding_query_error)?;

            return Ok(TargetInputs::new(recorded.iter().map(TargetDependency::input)));
        }

        if let Some(callable) = CallableSymbolId::try_from_any(declaration) {
            return contract_target_inputs(&context, callable).map_err(binding_query_error);
        }

        let body = self.declared_visible_body(declaration, cancellation)?;

        Ok(body
            .and_then(|body| body.result().value().as_ref().map(|body| body.targets.clone()))
            .unwrap_or_default())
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

            let Some(facts) = self.known_call_facts(provider.symbol(), cancellation)? else {
                continue;
            };

            let substitution = match owner {
                MirDefaultOwner::Callable(selection) => selection.reference().instance().substitution(),
                MirDefaultOwner::Type { ty, .. } => match constants.type_data(*ty) {
                    TypeData::Named { substitution, .. } => *substitution,
                    other => panic!("only a named type has fields with defaults: {other:?}"),
                },
            };

            let facts = facts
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
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<KnownCallees, FactQueryError> {
        let constants = self.semantic_value_store()?;

        let called = called_constants(constants, analysis.mir, clauses, analysis.predicates.values())
            .map_err(FactQueryError::SemanticValueStore)?;

        let defaults = self.default_values(analysis.mir, cancellation)?;

        let own = analysis.own.map(CallableSymbolId::into_any);

        let constraints = if called.is_empty() && defaults.is_empty() {
            Vec::new()
        } else {
            self.check_unit(key, cancellation, |request| {
                bray_checker::active_trait_constraint_evidence(request, &mut DiagnosticBag::new())
            })?
        };

        KnownCallees::collect(constants, called, defaults, own, |callee| match callee {
            ConstantCallee::Function(callable, implementation) => {
                self.called_constant(*callable, *implementation, &constraints, cancellation)
            }
            ConstantCallee::Constant(constant) => self.named_constant(*constant, &constraints, cancellation).map(Some),
        })
    }

    /// Returns what holds after a call to a `const` function, for the arguments of its generic parameters. `constraints`
    /// hold in the body that the proof is about.
    fn called_constant(
        &self,
        callable: CallableInstanceData,
        implementation: Option<CallImplementation>,
        constraints: &[(TypeId, TraitApplicationId)],
        cancellation: &CancellationToken,
    ) -> Result<Option<CalledBody>, FactQueryError> {
        let constants = self.semantic_value_store()?;
        let body = callable.definition();

        // An implementation can replace the default body of a trait member, so only the declaration is known without one.
        let selected = implementation.and_then(CallImplementation::selected);
        let is_known = selected.is_some() || body.symbol().kind() != SymbolKind::TraitCallableMember;

        let facts = if is_known {
            self.known_call_facts(body.symbol(), cancellation)?
        } else {
            None
        };

        let facts = match facts {
            Some(facts) => Some(facts),
            None => self.declared_call_facts(body.callable_symbol(), cancellation)?,
        };

        let contextual_self = match implementation {
            Some(CallImplementation::Required(requirement)) => {
                let application = constants.trait_application_data(requirement.trait_application());

                Some((SelfTypeContext::Trait(application.definition()), requirement.subject()))
            }
            _ => {
                let target = ConstantCallTarget::Declaration(callable);

                self.constant_invocation_self_context(&target, selected, cancellation)?
            }
        };

        let facts = facts
            .map(|facts| {
                facts.map_conditions(|condition| {
                    let condition = constants.substitute_constant_term(condition, callable.substitution())?;

                    match contextual_self {
                        Some((context, subject)) => {
                            constants.substitute_contextual_self_in_constant_term(condition, context, subject)
                        }
                        None => Ok(condition),
                    }
                })
            })
            .transpose()
            .map_err(FactQueryError::SemanticValueStore)?;

        if let Some(CallImplementation::Required(requirement)) = implementation
            && let Some(selection) =
                self.selected_constant(callable, requirement, facts.as_ref(), constraints, cancellation)?
        {
            return Ok(Some(selection));
        }

        Ok(facts.map(|facts| CalledBody {
            body: body.symbol(),
            constant_type: None,
            facts,
            is_selection: false,
        }))
    }

    /// Returns that a call to a trait's function is one to the function of the implementation that a type and the trait
    /// select, or `None` when the type doesn't tell yet. `declared` has what the trait says about every implementation.
    fn selected_constant(
        &self,
        callable: CallableInstanceData,
        requirement: ImplementationRequirementKey,
        declared: Option<&CallFacts>,
        constraints: &[(TypeId, TraitApplicationId)],
        cancellation: &CancellationToken,
    ) -> Result<Option<CalledBody>, FactQueryError> {
        let constants = self.semantic_value_store()?;
        let context = self.checker_context(cancellation)?;
        let mut normalizer = TypeNormalizer::new(&context, None);

        let requirement = ImplementationRequirementKey::new(
            normalizer.normalize_type(requirement.subject())?,
            normalizer.normalize_trait_application(requirement.trait_application())?,
        );

        let Some(implementation) = self.selected_implementation(requirement, constraints, cancellation)? else {
            return Ok(None);
        };

        let callable = constants.intern_callable_instance(callable)?;

        let Some((function, ..)) = context.witness_callable(callable, requirement, &[implementation])? else {
            return Ok(None);
        };

        let contract = self.constant_call_contract(
            &ConstantCallTarget::Declaration(function),
            Some(implementation),
            &[implementation],
            cancellation,
        )?;

        // The check of the implementation reports what is wrong with its function.
        let Some(contract) = contract.value() else {
            return Ok(None);
        };

        let facts = selection_facts(
            constants,
            (function, implementation),
            contract.inputs().len(),
            contract.result(),
            declared,
        )
        .map_err(FactQueryError::SemanticValueStore)?;

        Ok(Some(CalledBody {
            body: function.definition().symbol(),
            constant_type: None,
            facts,
            is_selection: true,
        }))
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

        declared_facts(
            self.semantic_value_store()?,
            self.target_property_type(TargetPropertyKind::ScalarBool)?,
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
