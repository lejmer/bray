use crate::compilation::binder::{BindingQueryResult, CompilationBindingContext};
use bray_binder::SymbolQueryProvider;
use bray_bound_tree::BoundUnitKey;
use bray_diagnostics::{
    Diagnostic, DiagnosticId, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticNote, DiagnosticNoteKind,
    SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{
    DeclarationDirectivesQuery, DirectiveKind, StaticInstanceTemplateQuery, StaticStorageDuration, StaticSymbolId,
    SymbolQueryRequest,
};

pub(super) fn validate_static_dependency_duration(
    context: &CompilationBindingContext<'_>,
    duration: StaticStorageDuration,
    dependencies: &[StaticSymbolId],
    key: &BoundUnitKey,
) -> BindingQueryResult<Vec<Diagnostic>> {
    if duration != StaticStorageDuration::Product {
        return Ok(Vec::new());
    }

    let mut reaches_exact_thread = false;

    for dependency in dependencies {
        reaches_exact_thread |= static_duration(context, *dependency)? == StaticStorageDuration::ExactThread;
    }

    if !reaches_exact_thread {
        return Ok(Vec::new());
    }

    let syntax = key.source().syntax();
    let span = SourceSpan::new(syntax.source_id(), syntax.range());

    Ok(vec![
        Diagnostic::new(
            DiagnosticId::new(span.start().bytes()),
            DiagnosticKind::CheckingStaticDependencyOutlivesOwner,
            SeverityKind::Error,
        )
        .with_primary_span(span)
        .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::InvalidConstantExpression, span))
        .with_note(DiagnosticNote::new(DiagnosticNoteKind::MarkStaticThreadLocal)),
    ])
}

/// Returns how long the storage of a static lives, without resolving its type or its initializer.
fn static_duration(
    context: &CompilationBindingContext<'_>,
    id: StaticSymbolId,
) -> BindingQueryResult<StaticStorageDuration> {
    if context.imported_semantic_address(id.into())?.is_some() {
        let template = context.resolve_symbol_query(SymbolQueryRequest::<StaticInstanceTemplateQuery>::new(id))?;

        return Ok(template.value().duration());
    }

    let directives = context.resolve_symbol_query(SymbolQueryRequest::<DeclarationDirectivesQuery>::new(id.into()))?;

    let is_thread_local = directives
        .value()
        .directives()
        .iter()
        .any(|directive| directive.kind() == DirectiveKind::ThreadLocal);

    Ok(if is_thread_local {
        StaticStorageDuration::ExactThread
    } else {
        StaticStorageDuration::Product
    })
}
