use crate::compilation::binder::{BindingQueryResult, CompilationBindingContext};
use bray_binder::BindingQueryContext;
use bray_bound_tree::BoundUnitKey;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticDependencySubjectKind, DiagnosticId, DiagnosticKind, DiagnosticLabel,
    DiagnosticLabelKind, DiagnosticNote, DiagnosticNoteKind, SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{AnySymbolId, SemanticReference, SemanticValue, StaticStorageDuration, StaticSymbolId};

pub(super) fn validate_static_dependency_duration(
    context: &CompilationBindingContext<'_>,
    duration: StaticStorageDuration,
    contract: bray_symbols::DependencyContractTemplateId,
    key: &BoundUnitKey,
) -> BindingQueryResult<Vec<Diagnostic>> {
    if duration != StaticStorageDuration::Product {
        return Ok(Vec::new());
    }

    let contract = context.semantic_values().dependency_contract_template_data(contract);

    if !contract.requirements().iter().any(requirement_reaches_exact_thread) {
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
        .with_arg(DiagnosticArg::dependency_subject_kind(
            DiagnosticDependencySubjectKind::ExactThreadStatic,
        ))
        .with_note(DiagnosticNote::new(DiagnosticNoteKind::MarkStaticThreadLocal)),
    ])
}

fn requirement_reaches_exact_thread(requirement: &bray_symbols::DependencyRequirement) -> bool {
    match requirement {
        bray_symbols::DependencyRequirement::CleanupDependencies { requirements, .. } => {
            requirements.iter().any(requirement_reaches_exact_thread)
        }
        bray_symbols::DependencyRequirement::FixedPoint { definitions, result } => definitions
            .iter()
            .flat_map(|definition| definition.iter())
            .chain(result.iter())
            .any(requirement_reaches_exact_thread),
        bray_symbols::DependencyRequirement::Variable { .. }
        | bray_symbols::DependencyRequirement::SynchronousCleanup(_)
        | bray_symbols::DependencyRequirement::SynchronousInputCleanup { .. }
        | bray_symbols::DependencyRequirement::FinalizerBodyCleanup(_)
        | bray_symbols::DependencyRequirement::DefaultCleanup { .. } => false,
        bray_symbols::DependencyRequirement::ResultCall { inputs, .. } => inputs.iter().any(|input| {
            input
                .values()
                .iter()
                .chain(input.storage())
                .any(requirement_reaches_exact_thread)
        }),
        bray_symbols::DependencyRequirement::Direct { subject, .. } => {
            subject.subject_root().static_duration() == Some(StaticStorageDuration::ExactThread)
        }
        bray_symbols::DependencyRequirement::Guarded(guarded) => {
            guard_reaches_exact_thread(guarded.guard())
                || guarded.requirements().iter().any(requirement_reaches_exact_thread)
        }
    }
}

fn guard_reaches_exact_thread(guard: &bray_symbols::DependencyGuard) -> bool {
    let subject = match guard {
        bray_symbols::DependencyGuard::NullablePresent(subject)
        | bray_symbols::DependencyGuard::ActiveUnionVariant { subject, .. } => subject,
    };

    subject.subject_root().static_duration() == Some(StaticStorageDuration::ExactThread)
}

/// Returns the statics that a contract's requirements name.
pub(in crate::compilation) fn static_dependencies_from_contract(
    context: &CompilationBindingContext<'_>,
    contract: bray_symbols::DependencyContractTemplateId,
) -> BindingQueryResult<Vec<StaticSymbolId>> {
    let values = context.semantic_values();
    let mut statics = Vec::new();

    for requirement in values.dependency_contract_template_data(contract).requirements() {
        requirement.references(|reference| match reference {
            SemanticReference::Symbol(AnySymbolId::Static(id)) => statics.push(id),
            SemanticReference::StaticReference(id) => {
                statics.push(values.static_reference(id).template().declaration());
            }
            SemanticReference::ImplementationInstance(_)
            | SemanticReference::ImplementationRequirement(_)
            | SemanticReference::Type(_)
            | SemanticReference::ConstantValue(_)
            | SemanticReference::ConstantTerm(_)
            | SemanticReference::Substitution(_)
            | SemanticReference::TraitApplication(_)
            | SemanticReference::DependencyContract(_)
            | SemanticReference::CallableInstance(_)
            | SemanticReference::Symbol(_) => {}
        });
    }

    statics.sort_unstable();
    statics.dedup();

    Ok(statics)
}
