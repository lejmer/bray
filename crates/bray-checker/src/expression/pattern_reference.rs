use std::collections::BTreeSet;

use bray_bound_tree::{
    AnyBoundNodeId, BoundExpression, BoundReferenceTarget, BoundUnresolvedReferenceKind,
    BoundWalkControl, BoundWalkEvent, CheckedPatterns, SemanticSelection, SemanticSelectionEntry,
    walk_bound_unit_view,
};
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticKind, DiagnosticNameKind, SeverityKind,
};
use bray_symbols::TypeData;

use crate::diagnostic::{diagnostic_id, expression_span};
use crate::{CheckerRequestContext, CheckerUnitView, ExpressionTypeEvidence};

#[derive(Default)]
pub(super) struct PreparedPatternReferences {
    pub(super) deferred: BTreeSet<bray_bound_tree::BoundExpressionId>,
    pub(super) evidence: Vec<ExpressionTypeEvidence>,
    pub(super) selections: Vec<SemanticSelectionEntry>,
    pub(super) diagnostics: DiagnosticBag,
}

pub(super) fn pattern_binding_reference_expressions<C>(
    request: CheckerUnitView<'_, C>,
) -> BTreeSet<bray_bound_tree::BoundExpressionId>
where
    C: CheckerRequestContext + ?Sized,
{
    let mut expressions = BTreeSet::new();

    let outcome = walk_bound_unit_view(request.view(), request.unit().root(), |event| {
        let BoundWalkEvent::Enter(AnyBoundNodeId::Expression(expression)) = event else {
            return BoundWalkControl::Continue;
        };

        match request.view().expression(expression) {
            Some(BoundExpression::PatternReference(_)) => {
                expressions.insert(expression);
            }
            Some(BoundExpression::Name(_))
                if expression_uses_pattern_binding(request, expression) =>
            {
                expressions.insert(expression);
            }
            Some(_) => {}
            None => {
                panic!("visited expression {expression:?} must be committed");
            }
        }

        BoundWalkControl::Continue
    });

    assert_eq!(
        outcome,
        bray_bound_tree::BoundWalkOutcome::Completed,
        "pattern binding traversal must visit a committed unit"
    );

    expressions
}

pub(super) fn prepare_pattern_binding_references<C>(
    request: CheckerUnitView<'_, C>,
    patterns: &CheckedPatterns,
    expressions: BTreeSet<bray_bound_tree::BoundExpressionId>,
) -> PreparedPatternReferences
where
    C: CheckerRequestContext + ?Sized,
{
    let error_type = request
        .semantic_values()
        .intern_type(TypeData::Error).unwrap_or_else(|error| panic!("The canonical semantic value store rejected a construction or lookup operation. in prepare_pattern_binding_references: {error:?}"));

    let mut evidence = Vec::with_capacity(expressions.len());
    let mut selections = Vec::with_capacity(expressions.len());
    let mut diagnostics = Vec::new();
    let mut deferred = BTreeSet::new();

    for expression in &expressions {
        let Some(bound) = request.view().expression(*expression) else {
            panic!(
                "bound node {:?} must belong to the committed tree and checked inputs",
                (*expression)
            );
        };

        let binding_id = pattern_binding_id(*expression, bound);

        if let Some(binding_type) = patterns.binding_type(binding_id) {
            evidence.push(ExpressionTypeEvidence::new(*expression, binding_type.ty()));

            if binding_type.is_recovered() {
                deferred.insert(*expression);
            }

            if matches!(bound, BoundExpression::PatternReference(_)) {
                selections.push(SemanticSelectionEntry::new(
                    *expression,
                    SemanticSelection::Reference(BoundReferenceTarget::Local(
                        binding_type.binding().into(),
                    )),
                ));
            }

            continue;
        }

        deferred.insert(*expression);

        let BoundExpression::PatternReference(reference) = bound else {
            evidence.push(ExpressionTypeEvidence::new(*expression, error_type));

            continue;
        };

        let Some(pattern) = patterns.pattern(reference.pattern()) else {
            panic!(
                "bound node {:?} must belong to the committed tree and checked inputs",
                reference.pattern()
            );
        };

        if pattern.target().is_none() || pattern.is_recovered() {
            evidence.push(ExpressionTypeEvidence::new(*expression, error_type));

            continue;
        }

        evidence.push(ExpressionTypeEvidence::new(*expression, error_type));

        if let Some(kind) = diagnostic_kind(
            reference.unresolved_kind(),
            reference.candidates().is_empty(),
        ) {
            let span = expression_span(request, *expression);

            let mut diagnostic =
                Diagnostic::new(diagnostic_id(diagnostics.len()), kind, SeverityKind::Error)
                    .with_primary_span(span)
                    .with_arg(DiagnosticArg::referenced_name(bray_diagnostics::DiagnosticName::new(reference.name().as_str())));

            if kind == DiagnosticKind::BindingWrongNameKind {
                diagnostic = diagnostic
                    .with_arg(DiagnosticArg::expected_name_kind(DiagnosticNameKind::Value));
            }

            diagnostics.push(diagnostic);
        }
    }

    PreparedPatternReferences {
        deferred,
        evidence,
        selections,
        diagnostics: DiagnosticBag::from(diagnostics),
    }
}

pub(super) fn resolved_pattern_binding_evidence<C>(
    request: CheckerUnitView<'_, C>,
    patterns: &CheckedPatterns,
    expressions: &BTreeSet<bray_bound_tree::BoundExpressionId>,
    dependencies: &std::collections::BTreeMap<
        bray_symbols::LocalBindingSymbolId,
        std::sync::Arc<[bray_bound_tree::BoundExpressionId]>,
    >,
) -> Vec<ExpressionTypeEvidence>
where
    C: CheckerRequestContext + ?Sized,
{
    let mut evidence = Vec::new();

    for expression in expressions {
        let Some(bound) = request.view().expression(*expression) else {
            panic!(
                "bound node {:?} must belong to the committed tree and checked inputs",
                (*expression)
            );
        };

        let binding = pattern_binding_id(*expression, bound);

        let Some(binding_type) = patterns.binding_type(binding) else {
            continue;
        };

        // Default literal types are provisional while an initializer still depends
        // on unresolved bindings. Commit evidence only after those inputs settle.
        if !binding_type.is_recovered()
            && dependencies
                .get(&binding)
                .is_none_or(|inputs| inputs.iter().all(|input| !expressions.contains(input)))
        {
            evidence.push(ExpressionTypeEvidence::new(*expression, binding_type.ty()));
        }
    }

    evidence
}

fn pattern_binding_id(
    expression: bray_bound_tree::BoundExpressionId,
    bound: &BoundExpression,
) -> bray_symbols::LocalBindingSymbolId {
    match bound {
        BoundExpression::Name(name) => {
            let BoundReferenceTarget::Local(bray_symbols::AnyLocalSymbolId::Binding(binding)) =
                name.target()
            else {
                panic!(
                    "bound node {:?} must belong to the committed tree and checked inputs",
                    expression
                );
            };

            binding
        }
        BoundExpression::PatternReference(reference) => reference.binding(),
        _ => panic!(
            "bound node {:?} must belong to the committed tree and checked inputs",
            expression
        ),
    }
}

pub(super) fn expression_uses_pattern_binding<C>(
    request: CheckerUnitView<'_, C>,
    expression: bray_bound_tree::BoundExpressionId,
) -> bool
where
    C: CheckerRequestContext + ?Sized,
{
    matches!(
        request.view().expression(expression),
        Some(BoundExpression::Name(name))
            if matches!(
                name.target(),
                BoundReferenceTarget::Local(bray_symbols::AnyLocalSymbolId::Binding(binding))
                    if request.unit().key().kind() != bray_bound_tree::BoundUnitKind::ContractClause
                        || request.unit().tree().patterns().any(|(_, pattern)| pattern.bindings().contains(&binding))
            )
    )
}

const fn diagnostic_kind(
    kind: BoundUnresolvedReferenceKind,
    has_no_candidates: bool,
) -> Option<DiagnosticKind> {
    match kind {
        BoundUnresolvedReferenceKind::NotFound => Some(DiagnosticKind::BindingUnresolvedName),
        BoundUnresolvedReferenceKind::UndeclaredDependency => None,
        BoundUnresolvedReferenceKind::WrongKind => Some(DiagnosticKind::BindingWrongNameKind),
        BoundUnresolvedReferenceKind::Ambiguous => Some(DiagnosticKind::BindingAmbiguousName),
        BoundUnresolvedReferenceKind::Inaccessible => Some(DiagnosticKind::BindingInaccessibleName),
        BoundUnresolvedReferenceKind::Malformed if has_no_candidates => None,
        BoundUnresolvedReferenceKind::Malformed => Some(DiagnosticKind::BindingMalformedName),
    }
}

pub(super) fn binding_type_dependencies<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    pending: &BTreeSet<bray_bound_tree::BoundExpressionId>,
) -> std::collections::BTreeMap<
    bray_symbols::LocalBindingSymbolId,
    std::sync::Arc<[bray_bound_tree::BoundExpressionId]>,
> {
    let mut dependencies = std::collections::BTreeMap::new();

    for (pattern, subject) in request.unit().tree().binding_subjects() {
        let mut inputs = Vec::new();

        walk_bound_unit_view(request.view(), subject, |event| {
            if let BoundWalkEvent::Enter(AnyBoundNodeId::Expression(expression)) = event
                && pending.contains(&expression)
            {
                inputs.push(expression);
            }

            BoundWalkControl::Continue
        });

        if inputs.is_empty() {
            continue;
        }

        let inputs: std::sync::Arc<[_]> = inputs.into();
        let mut patterns = vec![pattern];

        while let Some(pattern) = patterns.pop() {
            let bound = request
                .view()
                .pattern(pattern)
                .expect("committed pattern exists");

            for binding in bound
                .bindings()
                .iter()
                .copied()
                .chain(bound.entries().iter().filter_map(|entry| entry.binding()))
            {
                // Destructured bindings share their initializer's immutable dependency list.
                dependencies.insert(binding, inputs.clone());
            }

            patterns.extend(bound.children().iter().copied());
        }
    }

    dependencies
}
