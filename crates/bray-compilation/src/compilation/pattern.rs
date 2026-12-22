use std::collections::BTreeSet;

use bray_bound_tree::{
    AnyBoundNodeId, BoundExpression, BoundExpressionId, BoundPatternId, BoundPatternTarget, BoundReferenceTarget,
    BoundUnit, BoundWalkControl, BoundWalkEvent, BoundWalkOutcome, CheckedExpressionTypes, CheckedPatterns,
    CheckedSemanticSelections, walk_bound_unit_view,
};
use bray_checker::{
    CheckerOutcome, CheckerUnitView, ConstantEvaluationInput, ConstantEvaluator, ConstantReferenceResolution,
    DefaultConstantEvaluator, DefaultPatternChecker, GuardConstantEvidence, PatternCheckInput, PatternChecker,
    PatternConstantEvidence,
};
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{
    AnyLocalSymbolId, AnySymbolId, ConstantTermData, ConstantTermId, ConstantValueId, ConstantValueKind,
    LocalConstantSymbolId, TypeId,
};

use super::Compilation;
use super::checker::CompilationCheckerContext;
use super::constant::{CompilationConstantCallResolver, collect_constant_references_from};
use crate::compilation::{SemanticDataKind, SemanticQueryContext, SemanticQueryFailure, SemanticQueryViolation};
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    pub(super) fn add_constant_pattern_evidence(
        &self,
        request: CheckerUnitView<'_, CompilationCheckerContext<'_>>,
        types: &CheckedExpressionTypes,
        selections: &CheckedSemanticSelections,
        input: PatternCheckInput,
        cancellation: &CancellationToken,
    ) -> Result<(PatternCheckInput, DiagnosticBag), FactQueryError> {
        let sites = collect_constant_sites(request)?;
        let mut constants = Vec::new();
        let mut diagnostics = DiagnosticBag::new();

        for (pattern, target) in sites.patterns {
            cancellation.check()?;

            let constant = match target {
                BoundPatternTarget::Surface(symbol) => {
                    self.surface_pattern_constant(symbol, cancellation, &mut diagnostics)?
                }
                BoundPatternTarget::Local(AnyLocalSymbolId::Constant(constant)) => {
                    self.block_pattern_constant(request.unit(), constant, cancellation, &mut diagnostics)?
                }
                BoundPatternTarget::Local(_) => None,
            };

            if let Some((ty, term)) = constant {
                constants.push(PatternConstantEvidence::new(pattern, ty, term));
            }
        }

        let input = input.with_constant_patterns(constants);

        if sites.guards.is_empty() {
            return Ok((input, diagnostics));
        }

        let patterns = super::checker::checker_result(DefaultPatternChecker.check_patterns(request, types, &input))?;
        let mut guards = Vec::new();

        for guard in sites.guards {
            cancellation.check()?;

            if let Some(value) =
                self.evaluate_closed_guard(request, types, selections, guard, patterns.value(), cancellation)?
            {
                guards.push(GuardConstantEvidence::new(guard, value));
            }
        }

        Ok((input.with_constant_guards(guards), diagnostics))
    }

    fn surface_pattern_constant(
        &self,
        symbol: AnySymbolId,
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<(TypeId, ConstantTermId)>, FactQueryError> {
        let Some((ty, resolution)) = self.resolve_surface_constant(symbol, cancellation, diagnostics)? else {
            return Ok(None);
        };

        Ok(self.pattern_constant_term(resolution)?.map(|term| (ty, term)))
    }

    fn block_pattern_constant(
        &self,
        unit: &BoundUnit,
        constant: LocalConstantSymbolId,
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<(TypeId, ConstantTermId)>, FactQueryError> {
        let resolution = self.block_constant_reference(unit, constant, cancellation, diagnostics)?;

        let Some(term) = self.pattern_constant_term(resolution)? else {
            return Ok(None);
        };

        Ok(Some((self.block_constant_type(unit, constant, cancellation)?, term)))
    }

    fn pattern_constant_term(
        &self,
        resolution: ConstantReferenceResolution,
    ) -> Result<Option<ConstantTermId>, FactQueryError> {
        match resolution {
            ConstantReferenceResolution::Value(value) => self.constant_value_term(value).map(Some),
            ConstantReferenceResolution::Evaluated(result) => self.constant_value_term(result.value()).map(Some),
            ConstantReferenceResolution::Term(term) => Ok(Some(term)),
            ConstantReferenceResolution::Cycle { .. } | ConstantReferenceResolution::Invalid => Ok(None),
        }
    }

    fn constant_value_term(&self, value: ConstantValueId) -> Result<ConstantTermId, FactQueryError> {
        self.semantic_value_store()?
            .intern_constant_term(ConstantTermData::Value(value))
            .map_err(FactQueryError::SemanticValueStore)
    }

    fn evaluate_closed_guard(
        &self,
        request: CheckerUnitView<'_, CompilationCheckerContext<'_>>,
        types: &CheckedExpressionTypes,
        selections: &CheckedSemanticSelections,
        expression: BoundExpressionId,
        patterns: &CheckedPatterns,
        cancellation: &CancellationToken,
    ) -> Result<Option<ConstantValueId>, FactQueryError> {
        let mut dependency_diagnostics = DiagnosticBag::new();

        let references =
            collect_constant_references_from(request.unit(), selections, expression, |reference, target, instance| {
                if let Some(instance) = instance {
                    return self.resolve_constant_term_reference(
                        instance,
                        None,
                        Default::default(),
                        cancellation,
                        &mut dependency_diagnostics,
                    );
                }

                let symbol = match target {
                    BoundReferenceTarget::Surface(symbol) => symbol,
                    BoundReferenceTarget::Local(AnyLocalSymbolId::Constant(constant)) => {
                        return self.block_constant_reference(
                            request.unit(),
                            constant,
                            cancellation,
                            &mut dependency_diagnostics,
                        );
                    }
                    BoundReferenceTarget::Entry(_) => panic!("a constant reference names a declaration, not `old`"),
                    BoundReferenceTarget::Local(local) => {
                        return Err(SemanticQueryFailure::contract(
                            SemanticQueryContext::LocalReference {
                                unit: request.unit().key().clone(),
                                expression: reference,
                                local,
                            },
                            SemanticQueryViolation::Unsupported(SemanticDataKind::ConstantTerm),
                        )
                        .into());
                    }
                };

                if let AnySymbolId::GenericConstParameter(parameter) = symbol {
                    let term = self
                        .semantic_value_store()?
                        .intern_constant_term(ConstantTermData::Parameter(parameter))
                        .map_err(FactQueryError::SemanticValueStore)?;

                    return Ok(ConstantReferenceResolution::Term(term));
                }

                let Some((_, resolution)) =
                    self.resolve_surface_constant(symbol, cancellation, &mut dependency_diagnostics)?
                else {
                    return Ok(ConstantReferenceResolution::Invalid);
                };

                Ok(resolution)
            })?;

        if dependency_diagnostics.has_errors() {
            return Ok(None);
        }

        let resolver = CompilationConstantCallResolver::new(self, cancellation);

        let input = ConstantEvaluationInput::new(types, selections)
            .with_root(expression)
            .with_patterns(patterns)
            .with_references(references)
            .with_call_resolver(&resolver);

        let result = match DefaultConstantEvaluator.evaluate_constant(request, &input) {
            CheckerOutcome::Complete(result) => result,
            CheckerOutcome::Cancelled => return Err(FactQueryError::Cancelled),
            CheckerOutcome::UpstreamFailure(error) => return Err(error),
        };

        if result.diagnostics().has_errors() {
            return Ok(None);
        }

        let value = *result.value();

        let data = self.semantic_value_store()?.constant_value_data(value);

        Ok((!matches!(data.kind(), ConstantValueKind::Error)).then_some(value))
    }
}

struct ConstantPatternSites {
    patterns: Vec<(BoundPatternId, BoundPatternTarget)>,
    guards: BTreeSet<BoundExpressionId>,
}

fn collect_constant_sites(
    request: CheckerUnitView<'_, CompilationCheckerContext<'_>>,
) -> Result<ConstantPatternSites, FactQueryError> {
    let mut patterns = Vec::new();
    let mut guards = BTreeSet::new();
    let mut missing_node = None;

    let outcome = walk_bound_unit_view(request.view(), request.unit().root(), |event| {
        let BoundWalkEvent::Enter(node) = event else {
            return BoundWalkControl::Continue;
        };

        match node {
            AnyBoundNodeId::Pattern(pattern) => {
                let Some(bound) = request.view().pattern(pattern) else {
                    missing_node = Some(AnyBoundNodeId::Pattern(pattern));

                    return BoundWalkControl::Stop;
                };

                if let Some(target) = bound.target()
                    && target.is_constant()
                {
                    patterns.push((pattern, target));
                }
            }
            AnyBoundNodeId::Expression(expression) => {
                let Some(BoundExpression::Match(matched)) = request.view().expression(expression) else {
                    return BoundWalkControl::Continue;
                };

                guards.extend(matched.arms().iter().filter_map(|arm| arm.guard()));
            }
            AnyBoundNodeId::Block(_) | AnyBoundNodeId::CallableBody(_) => {}
        }

        BoundWalkControl::Continue
    });

    match outcome {
        BoundWalkOutcome::Completed => Ok(ConstantPatternSites { patterns, guards }),
        BoundWalkOutcome::MissingNode(node) => Err(SemanticQueryFailure::contract(
            SemanticQueryContext::Unit(request.unit().key().clone()),
            SemanticQueryViolation::MissingBoundNode(node),
        )
        .into()),
        BoundWalkOutcome::Stopped => Err(SemanticQueryFailure::contract(
            SemanticQueryContext::Unit(request.unit().key().clone()),
            missing_node.map_or(
                SemanticQueryViolation::UnexpectedWalkOutcome(BoundWalkOutcome::Stopped),
                SemanticQueryViolation::MissingBoundNode,
            ),
        )
        .into()),
    }
}
