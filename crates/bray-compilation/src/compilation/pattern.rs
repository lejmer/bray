use std::collections::BTreeSet;

use bray_bound_tree::{
    AnyBoundNodeId, BoundExpression, BoundExpressionId, BoundPatternId, BoundPatternTarget, BoundUnit, BoundUnitKey,
    BoundWalkControl, BoundWalkEvent, BoundWalkOutcome, CheckedExpressionTypes, CheckedSemanticSelections,
    walk_bound_unit_view,
};
use bray_checker::{
    CheckerUnitView, ConstantChecker, ConstantForm, ConstantReferenceResolution, ConstantTermInput,
    DefaultConstantChecker, GuardConstantEvidence, PatternCheckInput, PatternConstantEvidence, evaluate_constant_term,
};
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{
    AnyLocalSymbolId, AnySymbolId, ConstantTermData, ConstantTermId, ConstantValueId, LocalConstantSymbolId, TypeId,
};

use super::Compilation;
use super::checker::CompilationCheckerContext;
use super::constant::{CompilationConstantCallResolver, CompilationConstantTemplateResolver};
use crate::compilation::{SemanticQueryContext, SemanticQueryFailure, SemanticQueryViolation};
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
                    self.surface_pattern_constant((request.unit().key(), symbol), cancellation, &mut diagnostics)?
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

        let mut guards = Vec::new();

        for guard in sites.guards {
            cancellation.check()?;

            if let Some(value) = self.evaluate_closed_guard(request, types, selections, guard, cancellation)? {
                guards.push(GuardConstantEvidence::new(guard, value));
            }
        }

        Ok((input.with_constant_guards(guards), diagnostics))
    }

    fn surface_pattern_constant(
        &self,
        reference: (&BoundUnitKey, AnySymbolId),
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<(TypeId, ConstantTermId)>, FactQueryError> {
        let Some((ty, resolution)) = self.resolve_surface_constant(reference, cancellation, diagnostics)? else {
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
        cancellation: &CancellationToken,
    ) -> Result<Option<ConstantValueId>, FactQueryError> {
        let (references, reference_diagnostics) =
            match self.symbolic_references(request.unit(), selections, expression, cancellation) {
                Ok(references) => references,
                // The constant that needs its own value has the error.
                Err(FactQueryError::Cycle(_)) => return Ok(None),
                Err(error) => return Err(error),
            };

        if reference_diagnostics.has_errors() {
            return Ok(None);
        }

        let resolver = CompilationConstantCallResolver::new(self, cancellation);

        let input = ConstantTermInput::new(types, selections)
            .with_root(expression)
            .with_references(references)
            .with_call_resolver(&resolver);

        let term = super::checker::checker_result(DefaultConstantChecker.check_constant_term(request, &input))?;
        let values = self.semantic_value_store()?;

        // A guard that no term expresses gives no evidence, like one that reads the matched value.
        let ConstantForm::Term(term) = *term.value() else {
            return Ok(None);
        };

        if !values.constant_term_is_closed(term) {
            return Ok(None);
        }

        let resolver = CompilationConstantTemplateResolver::new(self, cancellation);
        let boolean = self.target_property_type(bray_target::TargetPropertyKind::ScalarBool)?;

        let evaluated =
            super::checker::checker_result(evaluate_constant_term(request.context(), term, boolean, &resolver, None))?;

        Ok(evaluated
            .value()
            .as_ref()
            .filter(|_| !evaluated.diagnostics().has_errors())
            .map(|evaluated| evaluated.value()))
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
