use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticCondition, DiagnosticKind, DiagnosticLabelKind, DiagnosticName,
    DiagnosticNamedType, DiagnosticRelatedLocation, DiagnosticRelatedLocationKind, DiagnosticSnippet, DiagnosticType,
    DiagnosticTypeArgument,
};
use bray_source::SourceSpan;
use bray_symbols::{
    AnySymbolId, ConstantExpressionOccurrence, GenericArgumentTemplate, TraitApplicationTemplate,
    TypeExpressionTemplate,
};
use bray_syntax::SyntaxKind;

use super::super::Compilation;
use crate::compilation::checker::CompilationCheckerContext;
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
    let context = compilation.checker_context(cancellation)?;

    template_type(compilation, &context, template, &mut { DiagnosticType::PART_LIMIT })
}

fn template_type(
    compilation: &Compilation,
    context: &CompilationCheckerContext<'_>,
    template: &TypeExpressionTemplate,
    budget: &mut usize,
) -> Result<DiagnosticType, FactQueryError> {
    if let TypeExpressionTemplate::Resolved(ty) | TypeExpressionTemplate::InherentTypeMember { ty, .. } = template {
        return bray_checker::diagnostic_type_within(context, *ty, budget).map_err(FactQueryError::from);
    }

    let Some(remaining) = budget.checked_sub(1) else {
        return Ok(DiagnosticType::Elided);
    };

    *budget = remaining;

    let mut part =
        |template: &TypeExpressionTemplate| template_type(compilation, context, template, budget).map(Box::new);

    let diagnostic = match template {
        TypeExpressionTemplate::Resolved(_) | TypeExpressionTemplate::InherentTypeMember { .. } => {
            unreachable!("a resolved type is described above")
        }
        TypeExpressionTemplate::Named { definition, arguments, .. } => {
            template_application(compilation, context, definition.into_any(), arguments, budget)?
                .map_or(DiagnosticType::Unknown, DiagnosticType::Named)
        }
        TypeExpressionTemplate::CallableContract { target, .. } => *part(target)?,
        TypeExpressionTemplate::TypeValuedMemberProjection { subject, application, member } => {
            let subject = part(subject)?;
            let application = template_trait_application(compilation, context, application, budget)?;
            let member = bray_checker::CheckerRequestContext::member_name(context, (*member).into())?;

            match application.zip(member) {
                Some((application, member)) => DiagnosticType::TypeValuedMember {
                    subject,
                    application,
                    member: DiagnosticName::of(member),
                },
                None => DiagnosticType::Unknown,
            }
        }
        TypeExpressionTemplate::Tuple(elements) => DiagnosticType::Tuple(
            elements
                .iter()
                .map(|element| part(element).map(|element| *element))
                .collect::<Result<_, _>>()?,
        ),
        TypeExpressionTemplate::Array { element, length } => DiagnosticType::Array {
            element: part(element)?,
            length: Box::new(template_constant(compilation, *length)),
        },
        TypeExpressionTemplate::FlexibleArray(element) => DiagnosticType::FlexibleArray(part(element)?),
        TypeExpressionTemplate::Slice(element) => DiagnosticType::Slice(part(element)?),
        TypeExpressionTemplate::Nullable(value) => DiagnosticType::Nullable(part(value)?),
        TypeExpressionTemplate::Borrow { kind, target } => DiagnosticType::Borrow {
            kind: bray_checker::diagnostic_borrow_kind(*kind),
            target: part(target)?,
        },
        TypeExpressionTemplate::TraitView(application) => {
            template_trait_application(compilation, context, application, budget)?
                .map_or(DiagnosticType::Unknown, DiagnosticType::TraitView)
        }
        TypeExpressionTemplate::OwnedIndirection { storage, target } => DiagnosticType::OwnedIndirection {
            storage: match storage.resolved_type() {
                Some(storage) if bray_checker::is_default_storage(context, storage) => None,
                _ => Some(part(storage)?),
            },
            target: part(target)?,
        },
        TypeExpressionTemplate::Callable(callable) => DiagnosticType::Callable {
            parameters: callable
                .parameters()
                .iter()
                .map(|parameter| {
                    Ok(bray_symbols::diagnostic_callable_parameter(
                        parameter.name(),
                        parameter.position(),
                        parameter.mode(),
                        *part(parameter.ty())?,
                    ))
                })
                .collect::<Result<_, FactQueryError>>()?,
            variadic: callable.is_variadic(),
            result: part(callable.result())?,
            constness: bray_symbols::diagnostic_callable_constness(callable.constness()),
            execution: bray_symbols::diagnostic_callable_execution(callable.execution()),
            trust: bray_symbols::diagnostic_callable_trust(callable.trust()),
            abi: bray_symbols::diagnostic_callable_abi(callable.abi()),
        },
    };

    Ok(diagnostic)
}

fn template_trait_application(
    compilation: &Compilation,
    context: &CompilationCheckerContext<'_>,
    application: &TraitApplicationTemplate,
    budget: &mut usize,
) -> Result<Option<DiagnosticNamedType>, FactQueryError> {
    template_application(
        compilation,
        context,
        application.definition().into(),
        application.arguments(),
        budget,
    )
}

fn template_application(
    compilation: &Compilation,
    context: &CompilationCheckerContext<'_>,
    definition: AnySymbolId,
    arguments: &[GenericArgumentTemplate],
    budget: &mut usize,
) -> Result<Option<DiagnosticNamedType>, FactQueryError> {
    let Some(path) = bray_checker::diagnostic_declaration_path(context, definition)? else {
        return Ok(None);
    };

    let arguments = arguments
        .iter()
        .map(|argument| match argument {
            GenericArgumentTemplate::Resolved(argument) => {
                bray_checker::diagnostic_generic_argument(context, *argument, budget).map_err(FactQueryError::from)
            }
            GenericArgumentTemplate::Type(template) => {
                template_type(compilation, context, template, budget).map(DiagnosticTypeArgument::Type)
            }
            GenericArgumentTemplate::Constant(occurrence) => {
                Ok(DiagnosticTypeArgument::Constant(template_constant(compilation, *occurrence)))
            }
        })
        .collect::<Result<Vec<_>, _>>()?;

    Ok(Some(DiagnosticNamedType::new(path, arguments)))
}

/// Shows a constant that has not been evaluated as its source spells it.
fn template_constant(compilation: &Compilation, occurrence: ConstantExpressionOccurrence) -> DiagnosticCondition {
    let syntax = occurrence.key().syntax();

    let source = compilation
        .source(syntax.source_id())
        .unwrap_or_else(|| panic!("constant occurrence {occurrence:?} belongs to a loaded source"));

    DiagnosticCondition::Source(DiagnosticSnippet::from_source(source, syntax.range()))
}
