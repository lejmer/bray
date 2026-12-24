use bray_binder::SymbolQueryProvider;
use bray_bound_tree::BoundUnitKey;
use bray_checker::ExecutionCondition;
use bray_compiler_known::ImplementationHook;
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_source::SourceSpan;

use crate::compilation::binder::{binding_query_error, imported_target_inputs};
use crate::compilation::{
    Compilation, SemanticDataKind, SemanticQueryContext, SemanticQueryFailure, SemanticQueryViolation,
};
use crate::fact::{CancellationToken, FactQueryError};

pub(in super::super) type DomainPostcondition = (ExecutionCondition, bray_symbols::PredicateDomain, SourceSpan);

pub(in crate::compilation) fn selected_predicates(
    semantics: &bray_bound_tree::CheckedExpressionSemantics,
) -> std::collections::BTreeSet<bray_symbols::PredicateInstanceData> {
    semantics
        .selections()
        .entries()
        .iter()
        .filter_map(|entry| entry.selection().predicate())
        .collect()
}

impl Compilation {
    pub(in crate::compilation) fn execution_predicate_inputs(
        &self,
        semantics: &bray_bound_tree::CheckedExpressionSemantics,
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<
        std::collections::BTreeMap<bray_symbols::PredicateInstanceData, bray_checker::PredicateConditionInput>,
        FactQueryError,
    > {
        let mut meanings = std::collections::BTreeMap::new();

        for predicate in selected_predicates(semantics) {
            // A trait's predicate on a type keeps its name, and a proof finds out what it means there.
            if predicate.requirement().is_some() {
                let domain = if self.declares_trusted_predicate(predicate.definition(), cancellation)? {
                    bray_symbols::PredicateDomain::Trusted
                } else {
                    bray_symbols::PredicateDomain::Value
                };

                meanings.insert(predicate, bray_checker::PredicateConditionInput::new(None, domain));

                continue;
            }

            let definition = self.predicate_definition_with_cancellation(predicate.definition(), cancellation)?;

            diagnostics.add_range(definition.diagnostics().iter().cloned());

            let input = match definition.value() {
                bray_symbols::PredicateDefinitionState::Defined(definition) => {
                    let values = self.semantic_value_store()?;

                    let condition = definition
                        .condition()
                        .map(|condition| values.substitute_constant_term(condition, predicate.substitution()))
                        .transpose()?;

                    Some(bray_checker::PredicateConditionInput::new(condition, definition.domain()))
                }
                bray_symbols::PredicateDefinitionState::OpaqueTrusted => {
                    let hook = self
                        .available_compiler_known_symbols()
                        .symbol_implementation(predicate.definition().into_any());

                    let domain = match hook {
                        Some(ImplementationHook::SameStorageCondition) => bray_symbols::PredicateDomain::Storage,
                        Some(hook) if hook.is_execution_requirement() => bray_symbols::PredicateDomain::Execution,
                        _ => bray_symbols::PredicateDomain::Trusted,
                    };

                    Some(bray_checker::PredicateConditionInput::new(None, domain))
                }
                bray_symbols::PredicateDefinitionState::Required => {
                    let context = self.binding_context(cancellation)?;

                    let signature = context
                        .resolve_symbol_query(bray_symbols::SymbolQueryRequest::<
                            bray_symbols::PredicateSignatureTemplateQuery,
                        >::new(predicate.definition()))
                        .map_err(crate::compilation::binder::binding_query_error)?;

                    diagnostics.add_range(signature.diagnostics().iter().cloned());

                    Some(bray_checker::PredicateConditionInput::new(
                        None,
                        if signature.value().is_trusted() {
                            bray_symbols::PredicateDomain::Trusted
                        } else {
                            bray_symbols::PredicateDomain::Value
                        },
                    ))
                }
                bray_symbols::PredicateDefinitionState::Error => None,
            };

            if let Some(input) = input {
                meanings.insert(predicate, input);
            }
        }

        Ok(meanings)
    }

    pub(in crate::compilation) fn execution_constant_inputs(
        &self,
        bound: &bray_bound_tree::BoundUnit,
        semantics: &bray_bound_tree::CheckedExpressionSemantics,
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<std::collections::BTreeMap<bray_checker::ExecutionPlace, ExecutionCondition>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut constants = std::collections::BTreeMap::new();

        self.constant_references(bound, semantics, cancellation, diagnostics, |place, value| {
            let condition = match value {
                Some(value) => ExecutionCondition::from_constant(values, value.value()),
                None => place.named,
            };

            constants.insert(place.key, condition);
        })?;

        Ok(constants)
    }

    /// Returns the target facts that one unit reads through its constants and through the predicates it uses.
    pub(in crate::compilation) fn unit_target_inputs(
        &self,
        key: BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<bray_symbols::TargetInputs, FactQueryError> {
        let context = self.binding_context(cancellation)?;
        let mut targets = bray_symbols::TargetInputs::EMPTY;
        let mut diagnostics = DiagnosticBag::new();
        let mut seen = std::collections::BTreeSet::new();
        let mut pending = vec![key];

        while let Some(key) = pending.pop() {
            let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;
            let semantics = self.expression_semantics_with_cancellation(key, cancellation)?;
            let semantics = semantics.result().value();

            self.constant_references(bound.result().value(), semantics, cancellation, &mut diagnostics, |_, value| {
                if let Some(value) = value {
                    targets = targets.union(value.usage().targets());
                }
            })?;

            for predicate in selected_predicates(semantics) {
                let predicate = predicate.definition();

                if !seen.insert(predicate) {
                    continue;
                }

                let address = context
                    .imported_semantic_address(predicate.into_any())
                    .map_err(binding_query_error)?;

                if let Some(address) = address {
                    let recorded = imported_target_inputs(&context, address).map_err(binding_query_error)?;

                    targets = targets.union(&recorded);
                } else {
                    pending.extend(self.predicate_definition_key(predicate)?);
                }
            }
        }

        Ok(targets)
    }

    /// Resolves each constant that a unit references, with its value where it has one.
    fn constant_references(
        &self,
        bound: &bray_bound_tree::BoundUnit,
        semantics: &bray_bound_tree::CheckedExpressionSemantics,
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
        mut each: impl FnMut(ConstantPlace, Option<bray_checker::EvaluatedConstantCall>),
    ) -> Result<(), FactQueryError> {
        let mut visited = std::collections::BTreeSet::new();

        for (expression, node) in bound.tree().expressions() {
            if let Some(bray_bound_tree::SemanticSelection::Operation(bray_bound_tree::SelectedOperation::Member(
                member,
            ))) = semantics.selections().expression(expression)
                && let Some(term) = member.constant_reference()
            {
                let resolution = self.resolve_constant_term_reference(
                    term,
                    None,
                    bray_checker::ConstantEvaluationLimits::default().call_depth(),
                    cancellation,
                    diagnostics,
                )?;

                let place = bray_checker::ExecutionPlace::constant_reference(term);

                each(ConstantPlace::own(place), evaluated(resolution, diagnostics));

                continue;
            }

            let symbol = match node {
                bray_bound_tree::BoundExpression::Name(name) => match name.target() {
                    bray_bound_tree::BoundReferenceTarget::Surface(symbol) => symbol,
                    target @ bray_bound_tree::BoundReferenceTarget::Local(bray_symbols::AnyLocalSymbolId::Constant(
                        constant,
                    )) => {
                        let resolution = self.block_constant_reference(bound, constant, cancellation, diagnostics)?;

                        if let Some(value) = evaluated(resolution, diagnostics) {
                            let key = bray_checker::ExecutionPlace::from(target);

                            each(ConstantPlace::own(key), Some(value));
                        }

                        continue;
                    }
                    _ => continue,
                },
                _ => continue,
            };

            if !visited.insert(symbol) {
                continue;
            }

            let key = bray_bound_tree::BoundReferenceTarget::Surface(symbol).into();

            if let bray_symbols::AnySymbolId::GenericConstParameter(parameter) = symbol {
                let term = self.const_parameter_term(bound.key(), parameter, cancellation)?;

                // Inside a refinement, a parameter of the refined trait stands for its argument.
                each(
                    ConstantPlace {
                        key,
                        named: bray_checker::execution_condition_from_term(self.semantic_value_store()?, term, &[])?,
                    },
                    None,
                );

                continue;
            }

            if matches!(symbol, bray_symbols::AnySymbolId::TraitConstantMember(_)) {
                let term = self.constant_reference_term(bound.key(), symbol, cancellation)?;

                each(
                    ConstantPlace {
                        key,
                        named: named_place(&bray_checker::ExecutionPlace::constant_reference(term)),
                    },
                    None,
                );

                continue;
            }

            let Some((_, resolution)) =
                self.resolve_surface_constant((bound.key(), symbol), cancellation, diagnostics)?
            else {
                continue;
            };

            if let Some(value) = evaluated(resolution, diagnostics) {
                each(ConstantPlace::own(key), Some(value));
            }
        }

        Ok(())
    }

    pub(in crate::compilation) fn predicate_condition_inputs(
        &self,
        owner: &BoundUnitKey,
        anchors: &[SyntaxAnchor],
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<Vec<super::super::condition::DomainPostcondition>>, FactQueryError> {
        // A callable clause reads the parameters of its own callable type, which the owner names
        // as its own inputs in the same order.
        let callable =
            owner.kind() == bray_bound_tree::BoundUnitKind::AnonymousCallable || owner.callable_type_header().is_some();

        let references = if callable || owner.is_type_requirement() {
            self.execution_unit_inputs(owner, cancellation)?
        } else {
            Vec::new()
        };

        let values = self.semantic_value_store()?;
        let boolean = self.target_property_type(bray_target::TargetPropertyKind::ScalarBool)?;
        let mut conditions = Vec::new();
        let mut diagnostics = DiagnosticBag::new();

        for anchor in anchors {
            // A clause query owns the shared declaration identity independently of its caller.
            let key = if callable {
                Self::callable_clause_key(owner, *anchor)
            } else {
                BoundUnitKey::contract_clause(owner.declared_owner().clone(), *anchor).ok_or_else(|| {
                    SemanticQueryFailure::contract(
                        SemanticQueryContext::Source(anchor.source_id()),
                        SemanticQueryViolation::Missing(SemanticDataKind::Syntax),
                    )
                })?
            };

            let clause = self.contract_clause_entries(key, cancellation)?;
            let clause_diagnostics = clause.result().diagnostics();
            let span = super::super::failure::source_span(*anchor);

            if clause_diagnostics.has_errors() {
                conditions.push((ExecutionCondition::unknown(), bray_symbols::PredicateDomain::Value, span));
            } else {
                let clause = clause.result().value();

                // The guards of a callable clause's groups are conditions of its domain. An asserted
                // entry is certified on its own, so it carries the span of its entry.
                for entry in clause.entries.iter().filter(|entry| !entry.guard) {
                    let condition = if !references.is_empty() {
                        bray_checker::execution_condition_term(values, &entry.condition, &clause.inputs, boolean)?
                            .map(|term| bray_checker::execution_condition_from_term(values, term, &references))
                            .transpose()?
                            .unwrap_or_else(ExecutionCondition::unknown)
                    } else {
                        // The copy shares the immutable structure of the cached condition.
                        entry.condition.clone()
                    };

                    conditions.push((condition, entry.domain, entry.assertion_span().unwrap_or(span)));
                }
            }

            diagnostics.add_range(clause_diagnostics.iter().cloned());
        }

        Ok(DiagnosticResult::new(conditions, diagnostics))
    }
}

/// Where a constant's condition is stored, and what stands for it when it has no value of its own.
struct ConstantPlace {
    key: bray_checker::ExecutionPlace,
    named: ExecutionCondition,
}

impl ConstantPlace {
    /// Returns the place of a constant that is named after it.
    fn own(key: bray_checker::ExecutionPlace) -> Self {
        Self { named: named_place(&key), key }
    }
}

fn named_place(place: &bray_checker::ExecutionPlace) -> ExecutionCondition {
    ExecutionCondition::new(bray_checker::ExecutionConditionKind::Input(bray_checker::ValueName::initial(
        place,
    )))
}

/// The value of a resolved constant reference, with the target facts it read. Reports a constant that depends on what is
/// being worked out with it.
fn evaluated(
    resolution: bray_checker::ConstantReferenceResolution,
    diagnostics: &mut DiagnosticBag,
) -> Option<bray_checker::EvaluatedConstantCall> {
    match resolution {
        bray_checker::ConstantReferenceResolution::Value(value) => {
            Some(bray_checker::EvaluatedConstantCall::new(value, Default::default()))
        }
        bray_checker::ConstantReferenceResolution::Evaluated(value) => Some(value),
        bray_checker::ConstantReferenceResolution::Cycle { definition: Some(definition) } => {
            diagnostics.add(bray_checker::constant_cycle_diagnostic(definition));

            None
        }
        _ => None,
    }
}
