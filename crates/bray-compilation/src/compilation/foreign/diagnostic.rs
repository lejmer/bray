use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticKind, DiagnosticLabelKind, DiagnosticRelatedLocation,
    DiagnosticRelatedLocationKind, DiagnosticType,
};
use bray_source::SourceSpan;
use bray_symbols::TypeExpressionTemplate;
use bray_syntax::SyntaxKind;

use super::super::Compilation;
use crate::fact::FactQueryError;

pub(super) fn source_diagnostic(anchor: bray_declarations::SyntaxAnchor, kind: DiagnosticKind) -> Diagnostic {
    crate::compilation::diagnostics::labeled_source_diagnostic(
        anchor,
        kind,
        DiagnosticLabelKind::InvalidForeignBoundary,
    )
}

pub(super) fn missing_directive(anchor: bray_declarations::SyntaxAnchor, expected: SyntaxKind) -> Diagnostic {
    source_diagnostic(anchor, DiagnosticKind::CheckingMissingForeignCallableDirective)
        .with_arg(DiagnosticArg::expected_syntax_kind(expected))
}

pub(super) fn duplicate_native_symbol(
    anchor: bray_declarations::SyntaxAnchor,
    symbol: &bray_symbols::NativeSymbolIdentity,
    previous: &[bray_declarations::SyntaxAnchor],
) -> Diagnostic {
    let mut diagnostic = source_diagnostic(anchor, DiagnosticKind::CheckingDuplicateNativeSymbol)
        .with_arg(DiagnosticArg::declaration_name(bray_diagnostics::DiagnosticName::of(symbol)));

    for previous in previous {
        diagnostic = diagnostic.with_related_location(DiagnosticRelatedLocation::new(
            DiagnosticRelatedLocationKind::FirstDeclaration,
            SourceSpan::new(previous.source_id(), previous.range()),
        ));
    }

    diagnostic
}

pub(in crate::compilation) fn template_diagnostic_type(
    compilation: &Compilation,
    template: &TypeExpressionTemplate,
    cancellation: &crate::fact::CancellationToken,
) -> Result<DiagnosticType, FactQueryError> {
    template_diagnostic_type_at_depth(compilation, template, cancellation, 0)
}

fn template_diagnostic_type_at_depth(
    compilation: &Compilation,
    template: &TypeExpressionTemplate,
    cancellation: &crate::fact::CancellationToken,
    depth: usize,
) -> Result<DiagnosticType, FactQueryError> {
    if depth >= DiagnosticType::NESTING_LIMIT {
        return Ok(DiagnosticType::Unknown);
    }

    let diagnostic = match template {
        TypeExpressionTemplate::Resolved(ty) | TypeExpressionTemplate::InherentTypeMember { ty, .. } => {
            let context = compilation.checker_context(cancellation)?;

            bray_checker::diagnostic_type(&context, *ty).map_err(FactQueryError::from)?
        }
        TypeExpressionTemplate::Named { .. } => DiagnosticType::Unknown,
        TypeExpressionTemplate::CallableContract { target, .. } => {
            template_diagnostic_type_at_depth(compilation, target, cancellation, depth + 1)?
        }
        TypeExpressionTemplate::TypeValuedMemberProjection { .. } => DiagnosticType::TypeValuedMember,
        TypeExpressionTemplate::Tuple(elements) => {
            DiagnosticType::Tuple(u64::try_from(elements.len()).unwrap_or(u64::MAX))
        }
        TypeExpressionTemplate::Array { .. } | TypeExpressionTemplate::FlexibleArray(_) => DiagnosticType::Array,
        TypeExpressionTemplate::Slice(_) => DiagnosticType::Slice,
        TypeExpressionTemplate::Nullable(_) => DiagnosticType::Nullable,
        TypeExpressionTemplate::Borrow { kind, target } => DiagnosticType::Borrow {
            kind: bray_checker::diagnostic_borrow_kind(*kind),
            target: Box::new(template_diagnostic_type_at_depth(compilation, target, cancellation, depth + 1)?),
        },
        TypeExpressionTemplate::TraitView(_) => DiagnosticType::TraitView,
        TypeExpressionTemplate::OwnedIndirection { .. } => DiagnosticType::OwnedIndirection,
        TypeExpressionTemplate::Callable(callable) => DiagnosticType::Callable {
            parameters: callable
                .parameters()
                .iter()
                .map(|parameter| {
                    Ok(bray_symbols::diagnostic_callable_parameter(
                        parameter.name(),
                        parameter.position(),
                        parameter.mode(),
                        template_diagnostic_type_at_depth(compilation, parameter.ty(), cancellation, depth + 1)?,
                    ))
                })
                .collect::<Result<_, FactQueryError>>()?,
            variadic: callable.is_variadic(),
            result: Box::new(template_diagnostic_type_at_depth(
                compilation,
                callable.result(),
                cancellation,
                depth + 1,
            )?),
            constness: bray_symbols::diagnostic_callable_constness(callable.constness()),
            execution: bray_symbols::diagnostic_callable_execution(callable.execution()),
            trust: bray_symbols::diagnostic_callable_trust(callable.trust()),
            abi: bray_symbols::diagnostic_callable_abi(callable.abi()),
        },
    };

    Ok(diagnostic)
}
