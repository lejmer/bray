use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::{BoundExpression, BoundNodeOrigin, BoundUnitKey, BoundUnitKind};
use bray_checker::flow::{
    BodyClauses, EndedRequirement, Postcondition, PredicateCondition, TypeRequirement, TypeRequirements,
    UnprovenPostcondition, WriteSet, changed_input_diagnostic, ended_requirement_diagnostics,
    unfollowed_requirement_diagnostics, unproven_postcondition_diagnostics,
};
use bray_checker::{compares_nullable_values, contract_argument_names};
use bray_compiler_known::ImplementationHook;
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{DiagnosticBag, DiagnosticName, DiagnosticOwnedInputChange};
use bray_ir::{MirCall, MirCallTarget, MirOperationKind, MirPredicateReference, MirUnit};
use bray_source::SourceSpan;
use bray_symbols::{
    AnySymbolId, CallableContractClause, CallableContractClauseKind, CallableContractTemplate,
    CallableContractTemplateQuery, CallableInstanceData, CallablePredicateContractsQuery, CallableSymbolId,
    ConstantBinaryOperation, ConstantTermData, ConstantTermId, ConstantUnaryOperation, GenericOwnerId,
    PredicateDefinitionState, PredicateDefinitionSymbolId, PredicateDomain, PredicateInstanceData,
    PredicateSemanticSummary, PredicateSymbolId, SymbolOrdinal, SymbolQueryRequest, TypeData, TypeId,
};

use super::super::Compilation;
use super::super::implementation::presents_optional_trait_result;
use super::conditions::CompletionPremises;
use super::limited::BodyScope;
use super::promises::OwnPromises;
use crate::compilation::binder::{
    binding_query_error, callable_clause_conditions, callable_postcondition_sources, static_group_predicate_clauses,
};
use crate::compilation::substitution::identity_substitution;
use crate::compilation::template::parameter_names;
use crate::fact::{CancellationToken, FactQueryError};

/// What the declaration or the lambda of a body states about it.
#[derive(Default)]
pub(super) struct OwnClauses {
    /// The conditions over constants that the generic declarations around the body require.
    pub(super) constraints: Vec<ConstantTermId>,
    pub(super) inputs: Vec<TypeId>,
    /// What the types of the body's values require of them.
    pub(super) types: TypeRequirements,
    pub(super) requires: Vec<ConstantTermId>,
    pub(super) ensures: Vec<Postcondition>,
    /// Whether the body returns the `T?` of a trait member where its declaration says `T`.
    pub(super) presents_result: bool,
    /// The trusted promises that the author of a trusted declaration vouches for.
    pub(super) vouched: Vec<ConstantTermId>,
    /// What the body follows, when it is itself a postcondition.
    pub(super) completion: Option<CompletionPremises>,
    /// Whether there is any postcondition, also one that isn't for the body to prove.
    pub(super) has_postconditions: bool,
    pub(super) promises: OwnPromises,
    /// The group with a static guard whose promises the body is checked against too.
    pub(super) group: Option<SyntaxAnchor>,
}

impl OwnClauses {
    /// Whether the body has to prove something about the points where it completes, or about how it runs.
    /// Returns the types and the traits whose requirements the body proves or relies on.
    pub(super) fn requiring_declarations(&self) -> BTreeSet<AnySymbolId> {
        self.types.values().flat_map(TypeRequirement::declarations).collect()
    }

    pub(super) fn needs_proofs(&self) -> bool {
        !(self.ensures.is_empty() && self.promises.promises.is_empty())
    }

    pub(super) fn as_body_clauses(&self, compile_time: bool) -> BodyClauses<'_> {
        BodyClauses {
            constraints: &self.constraints,
            inputs: &self.inputs,
            types: &self.types,
            requires: &self.requires,
            ensures: &self.ensures,
            presents_result: self.presents_result,
            vouched: &self.vouched,
            completion: self.completion.as_ref().map(CompletionPremises::as_clauses),
            promises: &self.promises.promises,
            compile_time,
        }
    }
}

impl Compilation {
    /// Returns what the declaration or the lambda of a body states about it, without the types of its inputs.
    pub(super) fn own_clauses(
        &self,
        key: &BoundUnitKey,
        writes: Option<&WriteSet>,
        scope: BodyScope<'_>,
        cancellation: &CancellationToken,
    ) -> Result<OwnClauses, FactQueryError> {
        let mut own = OwnClauses {
            promises: self.own_promises(key, writes, scope, cancellation)?,
            group: scope.guard.and_then(|guard| guard.chain.last().copied()),
            ..OwnClauses::default()
        };

        let is_trusted = self.is_trusted_body(key)?;

        if key.kind() == BoundUnitKind::AnonymousCallable {
            let phases = self.scoped_lambda_behaviors(key, scope.guards(), cancellation)?;
            let guarantees = phases.body().predicate_guarantees();

            own.requires = phases
                .invocation()
                .predicate_requirements()
                .iter()
                .filter_map(|predicate| predicate.condition())
                .collect();

            (own.ensures, own.vouched) = self.own_and_vouched(guarantees.iter().copied(), is_trusted)?;
            own.has_postconditions = !guarantees.is_empty();
        } else if let Some(callable) = self.body_callable(key)? {
            let clauses = self.own_predicate_clauses(callable, own.group, cancellation)?;

            own.requires = predicates(&clauses, CallableContractClauseKind::Requires)
                .filter_map(|(_, predicate)| predicate.condition())
                .collect();

            let promises = predicates(&clauses, CallableContractClauseKind::Ensures).map(|(_, predicate)| predicate);

            (own.ensures, own.vouched) = self.own_and_vouched(promises.clone(), is_trusted)?;
            own.has_postconditions = promises.count() > 0;
            own.presents_result = presents_optional_trait_result(&self.binding_context(cancellation)?, callable)?;
        } else if key.kind() == BoundUnitKind::ContractClause {
            return self.clause_premises(key, cancellation);
        }

        Ok(own)
    }

    /// Returns `same_thread_execution()` where it holds for the whole body without a requirement: synchronous code never
    /// changes thread, and code that runs on the main thread stays there.
    pub(super) fn known_thread(
        &self,
        key: &BoundUnitKey,
        requires: &[ConstantTermId],
        cancellation: &CancellationToken,
    ) -> Result<Option<ConstantTermId>, FactQueryError> {
        let same_thread = self.execution_predicate_term(ImplementationHook::SameThreadExecution)?;

        let holds = !requires.contains(&same_thread)
            && (!self.can_wait(key, cancellation)?
                || requires.contains(&self.execution_predicate_term(ImplementationHook::MainThreadExecution)?));

        Ok(holds.then_some(same_thread))
    }

    /// Returns the condition that applies a built-in execution predicate, such as `same_thread_execution()`.
    pub(in crate::compilation) fn execution_predicate_term(
        &self,
        hook: ImplementationHook,
    ) -> Result<ConstantTermId, FactQueryError> {
        let values = self.semantic_value_store()?;

        let predicate = self
            .available_compiler_known_symbols()
            .implementation_symbols::<PredicateSymbolId>(hook)
            .next()
            .unwrap_or_else(|| panic!("the built-in {hook:?} predicate is declared"));

        let owner = GenericOwnerId::try_new(PredicateDefinitionSymbolId::Predicate(predicate).into_any())
            .expect("a predicate is a generic owner");

        let substitution = identity_substitution(values, owner, &[])?;

        values
            .intern_constant_term(ConstantTermData::PredicateCall {
                predicate: PredicateInstanceData::new(PredicateDefinitionSymbolId::Predicate(predicate), substitution),
                arguments: Arc::from([]),
            })
            .map_err(FactQueryError::SemanticValueStore)
    }

    /// Adds the types of the inputs of a body, from a receiver on.
    pub(super) fn with_input_types(
        &self,
        mut own: OwnClauses,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<OwnClauses, FactQueryError> {
        // A clause already has the inputs of its declaration.
        if key.kind() != BoundUnitKind::ContractClause {
            own.inputs = self.input_types(key, cancellation)?;
        }

        Ok(own)
    }

    /// Returns the errors for what the declaration of a body promises and the body doesn't establish.
    pub(super) fn postcondition_errors(
        &self,
        key: &BoundUnitKey,
        own: &OwnClauses,
        unproven: &[UnprovenPostcondition],
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let sources = self.promise_sources(key, own, cancellation)?;
        let clauses = own.ensures.iter().copied().zip(sources).collect::<Vec<_>>();
        let names = self.input_names(key, cancellation)?;

        self.check_unit(key, cancellation, |request| {
            unproven_postcondition_diagnostics(request, unproven, &names, &clauses)
        })
    }

    /// Returns an error for each place where a postcondition of a body mentions an input that the body changes or moves.
    /// Callers put their argument in its place, so the postcondition would describe a value that no longer exists.
    pub(super) fn changed_input_errors(
        &self,
        key: &BoundUnitKey,
        changes: &std::collections::BTreeMap<u32, DiagnosticOwnedInputChange>,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let names = self.input_names(key, cancellation)?;
        let mut diagnostics = DiagnosticBag::new();

        for clause in callable_postcondition_sources(self.execution_declaration_node(key.source())?) {
            for (input, mention) in self.postcondition_mentions(key, clause, cancellation)? {
                if let Some(change) = u32::try_from(input).ok().and_then(|input| changes.get(&input)) {
                    let name = names[input].clone().expect("an input that a clause mentions has a name");

                    diagnostics.add(changed_input_diagnostic(mention, name, *change));
                }
            }
        }

        Ok(diagnostics)
    }

    /// Returns the names of a body's inputs, from a receiver on.
    fn input_names(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Arc<[Option<DiagnosticName>]>, FactQueryError> {
        let Some(callable) = self.body_callable(key)? else {
            let ty = self.anonymous_callable_type(key, cancellation)?;

            return Ok(contract_argument_names(
                false,
                &parameter_names(self.semantic_value_store()?, ty),
            ));
        };

        let (receiver, parameters) = self.declared_condition_parameters(callable, cancellation)?;

        Ok(contract_argument_names(receiver, &parameters))
    }

    /// Returns an error for each requirement of a type's own finalizer or destructor, by its position in `requires`, that
    /// doesn't follow from what the type requires of every value.
    pub(super) fn unfollowed_requirement_errors(
        &self,
        key: &BoundUnitKey,
        own: &OwnClauses,
        unfollowed: &[usize],
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let callable = self.body_callable(key)?.expect("a finalizer or destructor is a callable");

        let sources = self.clause_sources(
            callable,
            None,
            CallableContractClauseKind::Requires,
            cancellation,
            |predicate| Ok(predicate.condition().is_some()),
        )?;

        let unfollowed = unfollowed
            .iter()
            .map(|position| (own.requires[*position], sources[*position]))
            .collect::<Vec<_>>();

        let values = self.semantic_value_store()?;

        let TypeData::Named { definition, .. } = values.type_data(values.unborrowed_type(own.inputs[0])) else {
            panic!("a finalizer or destructor belongs to a declared type");
        };

        let names = self.input_names(key, cancellation)?;

        self.check_unit(key, cancellation, |request| {
            unfollowed_requirement_diagnostics(request, definition.into_any(), &unfollowed, &names)
        })
    }

    /// Returns the errors for the trusted conditions that the declaration of a body requires and that the body ends without
    /// saying so.
    pub(super) fn ended_requirement_errors(
        &self,
        key: &BoundUnitKey,
        own: &OwnClauses,
        ended: &[EndedRequirement],
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        // The type of a lambda doesn't keep the order of its requirements.
        let sources = match self.body_callable(key)? {
            Some(callable) => self
                .clause_sources(
                    callable,
                    own.group,
                    CallableContractClauseKind::Requires,
                    cancellation,
                    |predicate| Ok(predicate.condition().is_some()),
                )?
                .into_iter()
                .map(Some)
                .collect(),
            None => vec![None; own.requires.len()],
        };

        let clauses = own.requires.iter().copied().zip(sources).collect::<Vec<_>>();
        let names = self.input_names(key, cancellation)?;

        self.check_unit(key, cancellation, |request| {
            ended_requirement_diagnostics(request, ended, &names, &clauses)
        })
    }

    /// Returns where the source states each clause of a kind that `keep` accepts, in order.
    fn clause_sources(
        &self,
        callable: CallableSymbolId,
        group: Option<SyntaxAnchor>,
        kind: CallableContractClauseKind,
        cancellation: &CancellationToken,
        keep: impl Fn(&PredicateSemanticSummary) -> Result<bool, FactQueryError>,
    ) -> Result<Vec<SourceSpan>, FactQueryError> {
        let template = self
            .binding_context(cancellation)?
            .resolve_symbol_query(SymbolQueryRequest::<CallableContractTemplateQuery>::new(callable))
            .map_err(binding_query_error)?;

        let CallableContractTemplate::Source(source) = template.value() else {
            panic!("the declaration of a checked body has source");
        };

        let clauses = self.own_predicate_clauses(callable, group, cancellation)?;

        // A clause that an implementation member takes on from its trait member has no source of its own. It points at
        // the implementation member.
        let declaration = self
            .symbol_graph()?
            .declaration_syntax_anchor(callable.into_any())
            .expect("the declaration of a checked body has source");

        let mut sources = Vec::new();

        for (clause, predicate) in predicates(&clauses, kind) {
            if !keep(&predicate)? {
                continue;
            }

            let expression = source
                .expressions()
                .iter()
                .find(|expression| expression.ordinal() == clause.ordinal());

            sources.push(source_span(
                expression.map_or(declaration, |expression| expression.expression().syntax()),
            ));
        }

        Ok(sources)
    }

    /// Returns the promises that a body has to prove, and the conditions of those that the author of a trusted declaration
    /// vouches for.
    fn own_and_vouched(
        &self,
        promises: impl Iterator<Item = PredicateSemanticSummary>,
        is_trusted: bool,
    ) -> Result<(Vec<Postcondition>, Vec<ConstantTermId>), FactQueryError> {
        let (mut own, mut vouched) = (Vec::new(), Vec::new());

        for promise in promises {
            if self.is_own_promise(&promise, is_trusted)? {
                own.push(postcondition(&promise));
            } else if promise.domain() == PredicateDomain::Trusted {
                vouched.extend(promise.condition());
            }
        }

        Ok((own, vouched))
    }

    /// Whether the body itself has to prove a promise. A check at run time establishes an asserted one, and the author of
    /// a trusted declaration vouches for its trusted promises. Nobody vouches for which storage a place names.
    fn is_own_promise(&self, promise: &PredicateSemanticSummary, is_trusted: bool) -> Result<bool, FactQueryError> {
        Ok(match promise.domain() {
            PredicateDomain::Value => promise.assertion().is_none(),
            PredicateDomain::Storage => true,
            PredicateDomain::Trusted => {
                !is_trusted
                    || match promise.condition() {
                        Some(condition) => self.names_storage(condition)?,
                        None => false,
                    }
            }
            PredicateDomain::Execution => false,
        })
    }

    /// Whether a condition says something about which storage a place names.
    fn names_storage(&self, condition: ConstantTermId) -> Result<bool, FactQueryError> {
        let values = self.semantic_value_store()?;

        let same = self
            .available_compiler_known_symbols()
            .implementation_symbols::<PredicateSymbolId>(ImplementationHook::SameStorageCondition)
            .next();

        Ok(same.is_some_and(|same| bray_checker::flow::names_storage(values, same.into(), condition)))
    }

    /// Returns where the source states each promise in `ensures`.
    fn promise_sources(
        &self,
        key: &BoundUnitKey,
        own: &OwnClauses,
        cancellation: &CancellationToken,
    ) -> Result<Vec<SourceSpan>, FactQueryError> {
        let context = self.binding_context(cancellation)?;
        let is_trusted = self.is_trusted_body(key)?;

        if let Some(callable) = self.body_callable(key)? {
            return self.clause_sources(
                callable,
                own.group,
                CallableContractClauseKind::Ensures,
                cancellation,
                |predicate| self.is_own_promise(predicate, is_trusted),
            );
        }

        // The type of a lambda doesn't keep the order of its promises.
        let boolean = self.target_property_type(bray_target::TargetPropertyKind::ScalarBool)?;
        let mut stated = Vec::new();

        for clause in callable_postcondition_sources(self.execution_declaration_node(key.source())?) {
            let clause_key = Self::callable_clause_key(key, clause);
            let bound = self.bound_unit_with_cancellation(clause_key.clone(), cancellation)?;
            let clause = self.contract_clause_entries(clause_key, cancellation)?;

            let conditions =
                callable_clause_conditions(&context, clause.result().value(), boolean).map_err(binding_query_error)?;

            for (entry, condition, domain) in conditions {
                if domain != PredicateDomain::Execution && entry.message.is_none() {
                    let expression = bound.result().value().view().expression(entry.expression);
                    let origin = expression.expect("a clause entry belongs to its clause").origin();

                    stated.push((condition, source_span(origin.source_anchor())));
                }
            }
        }

        Ok(own
            .ensures
            .iter()
            .map(|promise| {
                stated
                    .iter()
                    .find(|(condition, _)| *condition == promise.condition)
                    .map(|(_, source)| *source)
                    .expect("a promise of a lambda's type comes from its clauses")
            })
            .collect())
    }

    /// Returns the inputs that one postcondition clause of a body mentions, by position, with the places that do.
    fn postcondition_mentions(
        &self,
        owner: &BoundUnitKey,
        anchor: SyntaxAnchor,
        cancellation: &CancellationToken,
    ) -> Result<Vec<(usize, SourceSpan)>, FactQueryError> {
        let clause = Self::clause_key(owner, anchor);
        let bound = self.bound_unit_with_cancellation(clause.clone(), cancellation)?;
        let inputs = self.execution_unit_inputs(&clause, cancellation)?;

        let mentions = bound.result().value().tree().expressions().filter_map(|(_, expression)| {
            let BoundExpression::Name(name) = expression else {
                return None;
            };

            let BoundNodeOrigin::Source(origin) = name.origin() else {
                return None;
            };

            // The clause of a lambda binds its `when` guards first. They read the inputs at entry, so only mentions
            // inside the clause itself count.
            if !anchor.range().contains_range(origin.range()) {
                return None;
            }

            let input = inputs.iter().position(|input| *input == name.target())?;
            let name = origin;

            let node = name
                .find_node(|anchor| self.syntax(anchor))
                .expect("a bound source name retains its syntax");

            // A selection path such as `item.count` binds its leading name to the input.
            let token = node
                .tokens()
                .find(bray_syntax::SyntaxToken::is_present)
                .expect("a bound source name has its name token");

            Some((input, node.source().span(token.range())))
        });

        Ok(mentions.collect())
    }

    /// Whether a body belongs to a declaration or a lambda with the `trusted` modifier.
    fn is_trusted_body(&self, key: &BoundUnitKey) -> Result<bool, FactQueryError> {
        if !matches!(key.kind(), BoundUnitKind::CallableBody | BoundUnitKind::AnonymousCallable) {
            return Ok(false);
        }

        self.trusted_predicate_producer(key)
    }

    /// Returns the declaration that a body belongs to, when it is the body of a declared callable.
    pub(super) fn body_callable(&self, key: &BoundUnitKey) -> Result<Option<CallableSymbolId>, FactQueryError> {
        if key.kind() != BoundUnitKind::CallableBody {
            return Ok(None);
        }

        let owner = self
            .symbol_graph()?
            .symbol_for_key(key.declared_owner())
            .expect("callable body retains its declaration");

        Ok(Some(
            CallableSymbolId::try_from_any(owner).expect("callable body belongs to a callable"),
        ))
    }

    /// Returns what each predicate and built-in comparison that a body evaluates says to a proof.
    pub(super) fn predicate_conditions(
        &self,
        mir: &MirUnit,
        cancellation: &CancellationToken,
    ) -> Result<HashMap<MirCallTarget, PredicateCondition>, FactQueryError> {
        let mut conditions = HashMap::new();

        for operation in mir.operations() {
            if let MirOperationKind::Call(call) = operation.kind()
                && !conditions.contains_key(call.target())
                && let Some(condition) = match call.target() {
                    MirCallTarget::Predicate(predicate) => {
                        self.predicate_condition(predicate, call.arguments().len(), cancellation)?
                    }
                    MirCallTarget::Direct(callable) => self.nullable_equality(mir, callable.instance(), call)?,
                    _ => None,
                }
            {
                conditions.insert(call.target().clone(), condition);
            }
        }

        Ok(conditions)
    }

    /// Returns the condition of a call that compares two nullable values, when equal ones can replace each other.
    fn nullable_equality(
        &self,
        mir: &MirUnit,
        callable: CallableInstanceData,
        call: &MirCall,
    ) -> Result<Option<PredicateCondition>, FactQueryError> {
        let values = self.semantic_value_store()?;

        let [left, _] = call.arguments() else {
            return Ok(None);
        };

        let ty = mir
            .operand_type(left.value())
            .expect("the argument of a call belongs to its body");

        let TypeData::Borrow { target, .. } = values.type_data(ty) else {
            return Ok(None);
        };

        if !compares_nullable_values(self.available_compiler_known_symbols(), values, callable, *target) {
            return Ok(None);
        }

        let intern = |data| values.intern_constant_term(data).map_err(FactQueryError::SemanticValueStore);

        let condition = ConstantTermData::Binary {
            operation: ConstantBinaryOperation::Equal,
            left: intern(ConstantTermData::CallableArgument(SymbolOrdinal::new(0)))?,
            right: intern(ConstantTermData::CallableArgument(SymbolOrdinal::new(1)))?,
        };

        Ok(Some(PredicateCondition {
            condition: intern(condition)?,
            inputs: Arc::new([Some(0), Some(1)]),
        }))
    }

    /// Returns the condition that a predicate helper evaluates. A condition without a portable form, such as one that
    /// iterates a generator, says nothing to a proof.
    fn predicate_condition(
        &self,
        predicate: &MirPredicateReference,
        arguments: usize,
        cancellation: &CancellationToken,
    ) -> Result<Option<PredicateCondition>, FactQueryError> {
        let (callable, ordinal) = match predicate {
            MirPredicateReference::Clause { callable, ordinal } => (callable.instance(), *ordinal),
            MirPredicateReference::Condition { condition, input_types } => {
                return Ok(Some(PredicateCondition {
                    condition: *condition,
                    inputs: (0..input_types.len()).map(Some).collect(),
                }));
            }
            MirPredicateReference::Predicate(instance) => {
                let definition = self.predicate_definition_with_cancellation(instance.definition(), cancellation)?;

                let is_trusted = match definition.value() {
                    // A trait's predicate on a type keeps its name, and a proof finds out what it means there.
                    _ if instance.requirement().is_some() => {
                        self.declares_trusted_predicate(instance.definition(), cancellation)?
                    }
                    PredicateDefinitionState::OpaqueTrusted => true,
                    _ => false,
                };

                let definition = match definition.value() {
                    PredicateDefinitionState::Defined(definition) if instance.requirement().is_none() => definition,
                    // A call of a trusted predicate stands for the trusted condition, which only trust establishes.
                    PredicateDefinitionState::OpaqueTrusted
                    | PredicateDefinitionState::Defined(_)
                    | PredicateDefinitionState::Required => {
                        let store = self.semantic_value_store()?;

                        let intern =
                            |data| store.intern_constant_term(data).map_err(FactQueryError::SemanticValueStore);

                        let inputs = (0..arguments)
                            .map(|position| {
                                let position = u32::try_from(position).expect("a predicate has few arguments");

                                intern(ConstantTermData::CallableArgument(SymbolOrdinal::new(position)))
                            })
                            .collect::<Result<Vec<_>, _>>()?;

                        let call = intern(ConstantTermData::predicate_call(*instance, inputs))?;

                        let condition = if is_trusted {
                            intern(ConstantTermData::Unary {
                                operation: ConstantUnaryOperation::PredicateTrust,
                                operand: call,
                            })?
                        } else {
                            call
                        };

                        return Ok(Some(PredicateCondition {
                            condition,
                            inputs: (0..arguments).map(Some).collect(),
                        }));
                    }
                    PredicateDefinitionState::Error => return Ok(None),
                };

                let Some(condition) = definition.condition() else {
                    return Ok(None);
                };

                let condition = self
                    .semantic_value_store()?
                    .substitute_constant_term(condition, instance.substitution())
                    .map_err(FactQueryError::SemanticValueStore)?;

                return Ok(Some(PredicateCondition {
                    condition,
                    inputs: (0..arguments).map(Some).collect(),
                }));
            }
        };

        let condition = self
            .predicate_clauses(callable.definition().callable_symbol(), cancellation)?
            .iter()
            .find(|clause| clause.ordinal() == ordinal)
            .and_then(|clause| clause.predicate())
            .filter(|predicate| predicate.domain() == PredicateDomain::Value)
            .and_then(|predicate| predicate.condition());

        let template = self.declared_predicate_template(callable.definition(), ordinal, cancellation)?;

        let (Some(condition), Some(template)) = (condition, template.value()) else {
            return Ok(None);
        };

        let (mut inputs, result) = crate::compilation::template::clause_helper_positions(template);

        inputs.push(result);

        let condition = self
            .semantic_value_store()?
            .substitute_constant_term(condition, callable.substitution())
            .map_err(FactQueryError::SemanticValueStore)?;

        Ok(Some(PredicateCondition { condition, inputs: inputs.into() }))
    }

    /// Returns the contract clauses of a declaration, with the promises of the group with a static guard at `group`.
    fn own_predicate_clauses(
        &self,
        callable: CallableSymbolId,
        group: Option<SyntaxAnchor>,
        cancellation: &CancellationToken,
    ) -> Result<Vec<CallableContractClause>, FactQueryError> {
        let mut clauses = self.predicate_clauses(callable, cancellation)?.to_vec();

        // The check of the clause units reports what is wrong with a guarded promise.
        if let Some(group) = group {
            let context = self.binding_context(cancellation)?;

            let guarded = static_group_predicate_clauses(&context, callable, group).map_err(binding_query_error)?;

            clauses.extend(guarded.into_parts().0);
        }

        Ok(clauses)
    }

    pub(super) fn predicate_clauses(
        &self,
        callable: CallableSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<Arc<[CallableContractClause]>, FactQueryError> {
        let context = self.binding_context(cancellation)?;

        let clauses = context
            .resolve_symbol_query(SymbolQueryRequest::<CallablePredicateContractsQuery>::new(callable))
            .map_err(crate::compilation::binder::binding_query_error)?;

        Ok(Arc::clone(clauses.value()))
    }
}

pub(super) fn source_span(anchor: SyntaxAnchor) -> SourceSpan {
    anchor.span()
}

/// Returns the predicates of one kind among the clauses of a declaration.
pub(super) fn predicates(
    clauses: &[CallableContractClause],
    kind: CallableContractClauseKind,
) -> impl Iterator<Item = (&CallableContractClause, PredicateSemanticSummary)> + Clone {
    clauses
        .iter()
        .filter(move |clause| clause.kind() == kind)
        .filter_map(|clause| Some((clause, clause.predicate()?)))
}

pub(super) fn postcondition(promise: &PredicateSemanticSummary) -> Postcondition {
    Postcondition {
        condition: promise.condition(),
        domain: promise.domain(),
    }
}
