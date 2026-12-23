//! What the body check knows about the bodies of `const` functions, about default values and about statics.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::{BoundUnitKey, BoundUnitKind};
use bray_checker::body::{
    BodyClauses, BodyTypes, CalledBody, ConstantCallee, ContainedParts, KnownCallees, Obligations, Postcondition,
    SelectedResult, TypeRequirements, ViewedTypes, called_constants, declared_facts, default_result,
    gets_trusted_evidence, selection_facts, value_facts,
};
use bray_checker::{CheckerRequestContext, ConstantCallTarget, TypeNormalizer};
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_ir::{MirOperationKind, MirStorageId, MirStorageKind, MirUnit};
use bray_lowering::{EndCalls, LoweredUnit};
use bray_symbols::{
    AnySymbolId, CallFacts, CallImplementation, CallableContractClauseKind, CallableDefinitionId, CallableInstanceData,
    CallableSymbolId, CheckedConstraintKind, ConstantTermId, ImplementationRequirementKey, PredicateDefinitionSymbolId,
    PredicateInstanceData, PredicateSignatureTemplateQuery, SelfTypeContext, StaticStorageDuration, StaticSymbolId,
    SymbolKind, SymbolQueryRequest, TargetInput, TargetInputs,
};
use bray_target::TargetPropertyKind;

use super::super::Compilation;
use super::super::implementation::presents_optional_trait_result;
use super::borrows::TypeContents;
use super::callees::declared_callee;
use super::clauses::{postcondition, predicates};
use super::elaboration::BodyAnalysis;
use super::limited::BodyScope;
use super::promises::possible_promises;
use crate::compilation::binder::{
    binding_query_error, contract_target_inputs, imported_call_facts, imported_target_inputs,
};
use crate::compilation::trait_refinement::applied_refined_trait_application;
use crate::fact::{CancellationToken, CompilationFactKey, FactQueryError, PublishedUnitResult};

/// The lowered body of a `const` function, of a default value or of a static's initializer, with what those who get its
/// result know about it.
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

    /// Whether those who get the result of a unit know its body: it is a declared `const` function, a default value or the
    /// initializer of a static.
    pub(super) fn is_visible_body(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        match self.body_callable(key)? {
            Some(callable) => self.declares_constant_callable(definition(callable), cancellation),
            None => Ok(key.kind() == BoundUnitKind::RuntimeDefault || key.is_static_initializer()),
        }
    }

    /// Returns the body of a declaration in this package that its callers know, or `None` when they don't know one.
    pub(in crate::compilation) fn declared_visible_body(
        &self,
        symbol: AnySymbolId,
        cancellation: &CancellationToken,
    ) -> Result<Option<Arc<PublishedUnitResult<Option<VisibleBody>>>>, FactQueryError> {
        let key = match symbol {
            AnySymbolId::Static(declaration) => self.static_initializer_key(declaration)?,
            _ => match CallableDefinitionId::try_new(symbol) {
                Some(callable) => self.callable_body_key(callable)?,
                None => self.declared_unit_key(symbol, BoundUnitKind::RuntimeDefault)?,
            },
        };

        match key {
            Some(key) if self.is_visible_body(&key, cancellation)? => {
                self.visible_body_with_cancellation(&key, cancellation).map(Some)
            }
            _ => Ok(None),
        }
    }

    /// Returns the properties of the target that the checked result of a declaration in this package relies on: what
    /// its users know about it, and what the body check relied on in each body that it can reach in this package.
    pub(in crate::compilation) fn exported_targets(
        &self,
        owner: AnySymbolId,
        cancellation: &CancellationToken,
    ) -> Result<TargetInputs, FactQueryError> {
        let mut targets = self
            .visible_targets(owner, cancellation)?
            .union(&self.condition_targets(owner, cancellation)?);

        let Some(callable) = CallableDefinitionId::try_new(owner) else {
            return Ok(targets);
        };

        let mut pending = vec![callable];
        let mut seen = BTreeSet::from([callable]);

        while let Some(callable) = pending.pop() {
            targets = targets.union(&self.visible_targets(callable.callable_symbol().into_any(), cancellation)?);

            let Some(key) = self.callable_body_key(callable)? else {
                continue;
            };

            let lowered = self.lowered_unit_with_cancellation(key, cancellation)?;

            let Some(LoweredUnit::Mir(mir)) = lowered.value() else {
                continue;
            };

            targets = targets.union(mir.assumed_targets());

            let callees = mir.operations().iter().filter_map(|operation| match operation.kind() {
                MirOperationKind::Call(call) => declared_callee(call)
                    .and_then(|callee| CallableDefinitionId::try_new(callee.into_any()))
                    .filter(|callee| seen.insert(*callee)),
                _ => None,
            });

            pending.extend(callees.collect::<Vec<_>>());
        }

        Ok(targets)
    }

    /// Returns the properties of the target that the condition of a predicate of this package depends on, or what one of
    /// its types or traits requires of its values.
    fn condition_targets(
        &self,
        owner: AnySymbolId,
        cancellation: &CancellationToken,
    ) -> Result<TargetInputs, FactQueryError> {
        let keys = if let Some(predicate) = PredicateDefinitionSymbolId::try_from_any(owner) {
            self.predicate_definition_key(predicate)?.into_iter().collect()
        } else if let Some(SelfTypeContext::NamedType(_) | SelfTypeContext::Trait(_)) = SelfTypeContext::try_new(owner)
        {
            self.type_requirement_keys(owner)?
        } else {
            Vec::new()
        };

        keys.into_iter().try_fold(TargetInputs::EMPTY, |targets, key| {
            Ok(targets.union(&self.unit_target_inputs(key, cancellation)?))
        })
    }

    /// Returns the properties of the target that what callers know about a declaration's body depends on.
    fn visible_targets(
        &self,
        declaration: AnySymbolId,
        cancellation: &CancellationToken,
    ) -> Result<TargetInputs, FactQueryError> {
        let body = self.declared_visible_body(declaration, cancellation)?;

        Ok(body
            .and_then(|body| body.result().value().as_ref().map(|body| body.targets.clone()))
            .unwrap_or_default())
    }

    /// Returns what is known about the body of a declaration in this package or in another one.
    pub(super) fn known_call_facts(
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

        let presents_result = match self.body_callable(key)? {
            Some(callable) => presents_optional_trait_result(&self.binding_context(cancellation)?, callable)?,
            None => false,
        };

        // A default value states no promises, so its body tells which ones it keeps.
        let promises = if key.kind() == BoundUnitKind::RuntimeDefault {
            possible_promises()
        } else {
            Vec::new()
        };

        let clauses = BodyClauses {
            constraints: &constraints,
            inputs: &inputs,
            types: &TypeRequirements::new(),
            requires: &contract.requires,
            ensures: &contract.ensures,
            presents_result,
            vouched: &[],
            completion: None,
            promises: &promises,
            compile_time: false,
        };

        let mut reads_pointer_width = false;

        let (mir, facts) =
            self.analyze_body(mir, &EndCalls::new(), key, BodyScope::default(), cancellation, |analysis| {
                let BodyAnalysis { mir, facts, terms, predicates, defaults, .. } = *analysis;

                let named = called_constants(constants, mir, &clauses, predicates.values())
                    .map_err(FactQueryError::SemanticValueStore)?;

                let statics = BTreeMap::new();

                let callees = KnownCallees::collect(
                    constants,
                    named,
                    defaults.clone(),
                    statics,
                    ViewedTypes::default(),
                    None,
                    |callee| match callee {
                        ConstantCallee::Function(..) | ConstantCallee::Default(..) | ConstantCallee::Predicate(_) => {
                            Ok(None)
                        }
                        ConstantCallee::Constant(constant) => self.declared_constant(*constant, cancellation).map(Some),
                    },
                )?;

                let context = self.checker_context_for(key, cancellation)?;

                // Nothing here asks what values require.
                let types = BodyTypes::new(
                    &context,
                    mir,
                    &clauses,
                    predicates.values(),
                    &callees,
                    BTreeSet::new(),
                    &ContainedParts::new(),
                )?;

                reads_pointer_width = types.reads_pointer_width();

                // Only a function can state what trusted evidence its result carries.
                let has_evidence = key.kind() != BoundUnitKind::CallableBody && gets_trusted_evidence(mir, &callees);

                let types = if has_evidence {
                    self.with_trusted_types(types, analysis, &clauses, &callees, cancellation)?
                } else {
                    types
                };

                let types = if promises.is_empty() {
                    types
                } else {
                    types.with_finite_steps(self.finite_steps(mir, analysis, cancellation)?)
                };

                let obligations = Obligations::new(mir, facts, terms, constants, clauses, types, &callees);
                let mut facts = obligations.call_facts(boolean).map_err(FactQueryError::SemanticValueStore)?;

                if key.kind() == BoundUnitKind::RuntimeDefault {
                    let result = default_result(mir, analysis.facts, analysis.loans);

                    facts = self
                        .with_default_properties(facts, analysis, key, &promises, &obligations, cancellation)?
                        .with_borrowed_inputs(result.lent, result.handed_on)
                        .with_statics(result.statics);
                }

                if !has_evidence {
                    return Ok(facts);
                }

                obligations
                    .result_evidence(boolean)
                    .map(|evidence| facts.with_evidence(evidence))
                    .map_err(FactQueryError::SemanticValueStore)
            })?;

        let targets = self.assumed_targets(&mir, key, reads_pointer_width, cancellation)?;

        Ok(VisibleBody { mir, facts, targets })
    }

    /// Returns the properties of the target that what is known inside a body can depend on: those that its own constants
    /// read, those behind its own contract and the contracts and default values of its calls, and the width of a pointer
    /// when its proofs use the size limit.
    pub(super) fn assumed_targets(
        &self,
        mir: &MirUnit,
        key: &BoundUnitKey,
        reads_pointer_width: bool,
        cancellation: &CancellationToken,
    ) -> Result<TargetInputs, FactQueryError> {
        let mut targets = self.unit_target_inputs(key.clone(), cancellation)?;
        let mut called = BTreeSet::new();

        called.extend(self.body_callable(key)?.map(CallableSymbolId::into_any));

        for operation in mir.operations() {
            let MirOperationKind::Call(call) = operation.kind() else {
                continue;
            };

            if let Some((provider, _)) = self.evaluated_default(mir, call, cancellation)? {
                if key.kind() != BoundUnitKind::RuntimeDefault {
                    called.insert(provider);
                }
            } else {
                called.extend(declared_callee(call).map(CallableSymbolId::into_any));
            }
        }

        for declaration in called {
            targets = targets.union(&self.declared_targets(declaration, cancellation)?);
        }

        if reads_pointer_width {
            let width = self
                .available_compiler_known_symbols()
                .provider()
                .target_property_symbol(TargetPropertyKind::PointerBits);

            targets = targets.union(&TargetInputs::new(width.map(TargetInput::Property)));
        }

        Ok(targets)
    }

    /// Returns the properties of the target that the contract of a callable, a default value, or what a type or a trait
    /// requires depends on.
    pub(super) fn declared_targets(
        &self,
        declaration: AnySymbolId,
        cancellation: &CancellationToken,
    ) -> Result<TargetInputs, FactQueryError> {
        let context = self.binding_context(cancellation)?;

        if let Some(address) = context.imported_semantic_address(declaration).map_err(binding_query_error)? {
            return imported_target_inputs(&context, address).map_err(binding_query_error);
        }

        if let Some(callable) = CallableSymbolId::try_from_any(declaration) {
            return contract_target_inputs(&context, callable).map_err(binding_query_error);
        }

        Ok(self
            .visible_targets(declaration, cancellation)?
            .union(&self.condition_targets(declaration, cancellation)?))
    }

    /// Returns the statics of a body that have one instance for each thread, so that their borrows can't leave the body.
    /// The value of a static may keep such a borrow: a thread-local static may keep one of another instance on its own
    /// thread, and the check of a product static's declaration rejects one.
    pub(super) fn thread_bound_statics(
        &self,
        mir: &MirUnit,
        key: &BoundUnitKey,
    ) -> Result<BTreeSet<StaticSymbolId>, FactQueryError> {
        let mut statics = BTreeSet::new();

        if key.is_static_initializer() {
            return Ok(statics);
        }

        for storage in mir.storages() {
            let MirStorageKind::Static(selection) = storage.kind() else {
                continue;
            };

            let declaration = selection.template().declaration();

            if self.static_instance_template(declaration)?.value().duration() == StaticStorageDuration::ExactThread {
                statics.insert(declaration);
            }
        }

        Ok(statics)
    }

    /// Returns what the initializers of a body's statics say about them.
    fn static_values(
        &self,
        mir: &MirUnit,
        cancellation: &CancellationToken,
    ) -> Result<BTreeMap<MirStorageId, CallFacts>, FactQueryError> {
        let constants = self.semantic_value_store()?;
        let mut statics = BTreeMap::new();

        for (id, storage) in mir.storages_with_ids() {
            let MirStorageKind::Static(selection) = storage.kind() else {
                continue;
            };

            let declaration = selection.template().declaration();

            let Some(facts) = self.known_call_facts(declaration.into(), cancellation)? else {
                continue;
            };

            let facts = facts
                .map_conditions(|condition| constants.substitute_constant_term(condition, selection.substitution()))
                .map_err(FactQueryError::SemanticValueStore)?;

            statics.insert(id, facts);
        }

        Ok(statics)
    }

    /// Returns what is known about the `const` functions, the default values and the statics that the proofs of a body
    /// speak of. The proofs also speak of the functions in `named`.
    pub(super) fn known_callees(
        &self,
        analysis: &BodyAnalysis<'_>,
        clauses: &BodyClauses<'_>,
        named: &[ConstantCallee],
        cancellation: &CancellationToken,
    ) -> Result<KnownCallees, FactQueryError> {
        let constants = self.semantic_value_store()?;

        let mut called = called_constants(constants, analysis.mir, clauses, analysis.predicates.values())
            .map_err(FactQueryError::SemanticValueStore)?;

        called.extend(named.iter().copied());

        let own = analysis.own.map(CallableSymbolId::into_any);

        let statics = self.static_values(analysis.mir, cancellation)?;

        let constraints = if called.is_empty() && analysis.defaults.is_empty() && statics.is_empty() {
            Vec::new()
        } else {
            let context = self.checker_context_for(analysis.context.key(), cancellation)?;

            let mut known =
                bray_checker::active_constraint_evidence(&context, analysis.context, &mut DiagnosticBag::new())?;

            known.extend(analysis.scope.guards());

            known
        };

        let defaults = analysis.defaults.clone();

        let viewed = ViewedTypes::of(constants, analysis.mir);

        KnownCallees::collect(constants, called, defaults, statics, viewed, own, |callee| match callee {
            ConstantCallee::Function(callable, implementation) => {
                self.called_constant(*callable, *implementation, &constraints, cancellation)
            }
            ConstantCallee::Default(provider, substitution, implementation) => {
                let target = ConstantCallTarget::Default(*provider, *substitution);

                Ok(self
                    .known_call_facts(provider.symbol(), cancellation)?
                    .map(|facts| self.called_facts(facts, &target, *implementation, cancellation))
                    .transpose()?
                    .map(|facts| CalledBody {
                        body: provider.symbol(),
                        constant_type: None,
                        facts,
                        is_selection: false,
                    }))
            }
            ConstantCallee::Constant(constant) => self.named_constant(*constant, &constraints, cancellation).map(Some),
            ConstantCallee::Predicate(predicate) => self.named_predicate(*predicate, &constraints, cancellation),
        })
    }

    /// Returns the condition that a trait's predicate on a type stands for, or `None` when the type doesn't tell yet.
    /// `constraints` hold in the body that the proof is about.
    pub(in crate::compilation) fn named_predicate(
        &self,
        predicate: PredicateInstanceData,
        constraints: &[CheckedConstraintKind],
        cancellation: &CancellationToken,
    ) -> Result<Option<CalledBody>, FactQueryError> {
        let Some((definition, condition)) = self.predicate_meaning(predicate, constraints, cancellation)? else {
            return Ok(None);
        };

        let signature = self
            .binding_context(cancellation)?
            .resolve_symbol_query(SymbolQueryRequest::<PredicateSignatureTemplateQuery>::new(definition))
            .map_err(binding_query_error)?;

        let facts = value_facts(self.semantic_value_store()?, condition, signature.value().parameters().len())
            .map_err(FactQueryError::SemanticValueStore)?;

        Ok(Some(CalledBody {
            body: definition.into_any(),
            constant_type: None,
            facts,
            is_selection: false,
        }))
    }

    /// Returns what a call says about the body behind it, for the generic arguments and the implementation of the call.
    fn called_facts(
        &self,
        facts: CallFacts,
        target: &ConstantCallTarget,
        implementation: Option<CallImplementation>,
        cancellation: &CancellationToken,
    ) -> Result<CallFacts, FactQueryError> {
        let constants = self.semantic_value_store()?;

        let contextual_self = match implementation {
            Some(CallImplementation::Required(requirement)) => {
                let application = constants.trait_application_data(requirement.trait_application());

                Some((SelfTypeContext::Trait(application.definition()), requirement.subject()))
            }
            _ => {
                let selected = implementation.and_then(CallImplementation::selected);

                self.constant_invocation_self_context(target, selected, cancellation)?
            }
        };

        facts
            .map_conditions(|condition| {
                let condition = constants.substitute_constant_term(condition, target.substitution())?;

                match contextual_self {
                    Some((context, subject)) => {
                        constants.substitute_contextual_self_in_constant_term(condition, context, subject)
                    }
                    None => Ok(condition),
                }
            })
            .map_err(FactQueryError::SemanticValueStore)
    }

    /// Returns what holds after a call to a `const` function, for the arguments of its generic parameters. `constraints`
    /// hold in the body that the proof is about.
    fn called_constant(
        &self,
        callable: CallableInstanceData,
        implementation: Option<CallImplementation>,
        constraints: &[CheckedConstraintKind],
        cancellation: &CancellationToken,
    ) -> Result<Option<CalledBody>, FactQueryError> {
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

        let target = ConstantCallTarget::Declaration(callable);

        let facts = facts
            .map(|facts| self.called_facts(facts, &target, implementation, cancellation))
            .transpose()?;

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
        constraints: &[CheckedConstraintKind],
        cancellation: &CancellationToken,
    ) -> Result<Option<CalledBody>, FactQueryError> {
        let constants = self.semantic_value_store()?;
        let context = self.checker_context(cancellation)?;
        let mut normalizer = TypeNormalizer::new(&context, None);

        let requirement = ImplementationRequirementKey::new(
            normalizer.normalize_type(requirement.subject())?,
            normalizer.normalize_trait_application(requirement.trait_application())?,
        );

        let binding_context = self.binding_context(cancellation)?;

        // The implementation of the refined trait provides the members that a refinement restates. Inside generic code,
        // the caller chooses the implementation.
        let refined = applied_refined_trait_application(&binding_context, requirement.trait_application())
            .map_err(binding_query_error)?;

        let requirement = match refined {
            Some(_)
                if constraints.contains(&CheckedConstraintKind::TraitSatisfaction {
                    subject: requirement.subject(),
                    application: requirement.trait_application(),
                }) =>
            {
                return Ok(None);
            }
            Some(application) => ImplementationRequirementKey::new(requirement.subject(), application),
            None => requirement,
        };

        let Some(implementation) = self.selected_implementation(requirement, constraints, cancellation)? else {
            return Ok(None);
        };

        let named = callable.definition().callable_symbol();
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

        // A function that declares `T` presents it as the `T?` of the trait.
        let presents = |callable| presents_optional_trait_result(&binding_context, callable);

        let compared = match (presents(named)?, presents(function.definition().callable_symbol())?) {
            (false, true) => SelectedResult::Presented,
            (true, false) => SelectedResult::Unwrapped,
            _ => SelectedResult::Same,
        };

        let facts = selection_facts(
            constants,
            (function, implementation),
            contract.inputs().len(),
            (contract.result(), compared),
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
            types: &TypeRequirements::new(),
            requires: &contract.requires,
            ensures: &contract.ensures,
            presents_result: false,
            vouched: &[],
            completion: None,
            promises: &[],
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

    /// Returns the conditions that a declaration states, whether they are proven or checked at run time.
    fn declared_contract(
        &self,
        callable: CallableSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<DeclaredContract, FactQueryError> {
        let clauses = self.predicate_clauses(callable, cancellation)?;

        Ok(DeclaredContract {
            requires: predicates(&clauses, CallableContractClauseKind::Requires)
                .filter_map(|(_, predicate)| predicate.condition())
                .collect(),
            ensures: predicates(&clauses, CallableContractClauseKind::Ensures)
                .filter(|(_, predicate)| predicate.condition().is_some())
                .map(|(_, predicate)| postcondition(&predicate))
                .collect(),
        })
    }
}

/// The conditions over values that a declaration states.
#[derive(Default)]
struct DeclaredContract {
    requires: Vec<ConstantTermId>,
    ensures: Vec<Postcondition>,
}

pub(super) fn definition(callable: CallableSymbolId) -> CallableDefinitionId {
    CallableDefinitionId::try_new(callable.into_any()).expect("a declared callable has a definition")
}
