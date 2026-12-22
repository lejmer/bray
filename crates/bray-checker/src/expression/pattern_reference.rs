use std::collections::BTreeSet;

use bray_bound_tree::{
    BoundExpression, BoundReferenceTarget, BoundUnresolvedReferenceKind, SemanticSelection, SemanticSelectionEntry,
};
use bray_diagnostics::{Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticKind, DiagnosticNameKind, SeverityKind};
use bray_symbols::TypeData;

use super::variable::VariableTypes;
use crate::diagnostic::{diagnostic_id, expression_span};
use crate::{CheckerRequestContext, CheckerUnitView, ExpressionTypeEvidence};

#[derive(Default)]
pub(super) struct PreparedPatternReferences {
    pub(super) deferred: BTreeSet<bray_bound_tree::BoundExpressionId>,
    pub(super) evidence: Vec<ExpressionTypeEvidence>,
    pub(super) selections: Vec<SemanticSelectionEntry>,
    pub(super) diagnostics: DiagnosticBag,
}

/// Returns the variable that an expression names, when it is one that a pattern of this unit introduces.
pub(super) fn pattern_binding_reference<C>(
    request: CheckerUnitView<'_, C>,
    expression: bray_bound_tree::BoundExpressionId,
) -> Option<bray_symbols::LocalBindingSymbolId>
where
    C: CheckerRequestContext + ?Sized,
{
    let bound = request
        .view()
        .expression(expression)
        .unwrap_or_else(|| panic!("expression {expression:?} must be committed"));

    let is_reference =
        matches!(bound, BoundExpression::PatternReference(_)) || expression_uses_pattern_binding(request, expression);

    is_reference.then(|| pattern_binding_id(expression, bound))
}

pub(super) fn prepare_pattern_binding_references<C>(
    request: CheckerUnitView<'_, C>,
    variables: &VariableTypes,
    expressions: &[bray_bound_tree::BoundExpressionId],
) -> PreparedPatternReferences
where
    C: CheckerRequestContext + ?Sized,
{
    let error_type = request
        .semantic_values()
        .intern_type(TypeData::Error).unwrap_or_else(|error| panic!("The canonical semantic value store rejected a construction or lookup operation. in prepare_pattern_binding_references: {error:?}"));

    let mut evidence = Vec::new();
    let mut selections = Vec::new();
    let mut diagnostics = Vec::new();
    let mut deferred = BTreeSet::new();

    for expression in expressions {
        let Some(variable) = pattern_binding_reference(request, *expression) else {
            continue;
        };

        let bound = request
            .view()
            .expression(*expression)
            .expect("a reference to a variable is committed");

        if let Some(binding_type) = variables.variable(variable) {
            evidence.push(ExpressionTypeEvidence::new(*expression, binding_type.ty()));

            if binding_type.is_recovered() {
                deferred.insert(*expression);
            }

            if matches!(bound, BoundExpression::PatternReference(_)) {
                selections.push(SemanticSelectionEntry::new(
                    *expression,
                    SemanticSelection::Reference(BoundReferenceTarget::Local(binding_type.binding().into())),
                ));
            }

            continue;
        }

        deferred.insert(*expression);

        let BoundExpression::PatternReference(reference) = bound else {
            evidence.push(ExpressionTypeEvidence::new(*expression, error_type));

            continue;
        };

        evidence.push(ExpressionTypeEvidence::new(*expression, error_type));

        if variables
            .pattern(reference.pattern())
            .is_none_or(|pattern| pattern.target().is_none() || pattern.is_recovered())
        {
            continue;
        }

        if let Some(kind) = diagnostic_kind(reference.unresolved_kind(), reference.candidates().is_empty()) {
            let span = expression_span(request, *expression);

            let mut diagnostic = Diagnostic::new(diagnostic_id(diagnostics.len()), kind, SeverityKind::Error)
                .with_primary_span(span)
                .with_arg(DiagnosticArg::referenced_name(bray_diagnostics::DiagnosticName::of(
                    &reference.name(),
                )));

            if kind == DiagnosticKind::BindingWrongNameKind {
                diagnostic = diagnostic.with_arg(DiagnosticArg::expected_name_kind(DiagnosticNameKind::Value));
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

fn pattern_binding_id(
    expression: bray_bound_tree::BoundExpressionId,
    bound: &BoundExpression,
) -> bray_symbols::LocalBindingSymbolId {
    match bound {
        BoundExpression::Name(name) => {
            let BoundReferenceTarget::Local(bray_symbols::AnyLocalSymbolId::Binding(binding)) = name.target() else {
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

const fn diagnostic_kind(kind: BoundUnresolvedReferenceKind, has_no_candidates: bool) -> Option<DiagnosticKind> {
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
