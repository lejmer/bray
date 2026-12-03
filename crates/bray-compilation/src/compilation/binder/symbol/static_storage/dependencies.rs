use crate::compilation::binder::{
    BindingQueryResult, CompilationBindingContext,
    semantic_contract_binding_error as binding_contract,
};
use crate::compilation::{SemanticDataKind, SemanticQueryContext, SemanticQueryViolation};
use bray_binder::BindingQueryContext;
use bray_bound_tree::BoundUnitKey;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticDependencySubjectKind, DiagnosticId, DiagnosticKind,
    DiagnosticLabel, DiagnosticLabelKind, SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{SemanticValue, SemanticVisitor, StaticStorageDuration, StaticSymbolId, SymbolIds};
use std::convert::Infallible;

pub(super) fn validate_static_dependency_duration(
    context: &CompilationBindingContext<'_>,
    duration: StaticStorageDuration,
    contract: bray_symbols::DependencyContractTemplateId,
    key: &BoundUnitKey,
) -> BindingQueryResult<Vec<Diagnostic>> {
    if duration != StaticStorageDuration::Product {
        return Ok(Vec::new());
    }

    let contract = context
        .semantic_values()
        .dependency_contract_template_data(contract);

    if !contract
        .requirements()
        .iter()
        .any(requirement_reaches_exact_thread)
    {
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
        .with_label(DiagnosticLabel::primary(
            DiagnosticLabelKind::InvalidConstantExpression,
            span,
        ))
        .with_arg(DiagnosticArg::dependency_subject_kind(
            DiagnosticDependencySubjectKind::ExactThreadStatic,
        )),
    ])
}

fn requirement_reaches_exact_thread(requirement: &bray_symbols::DependencyRequirement) -> bool {
    match requirement {
        bray_symbols::DependencyRequirement::CleanupDependencies { requirements, .. } => {
            requirements.iter().any(requirement_reaches_exact_thread)
        }
        bray_symbols::DependencyRequirement::FixedPoint {
            definitions,
            result,
        } => definitions
            .iter()
            .flat_map(|definition| definition.iter())
            .chain(result.iter())
            .any(requirement_reaches_exact_thread),
        bray_symbols::DependencyRequirement::Variable { .. }
        | bray_symbols::DependencyRequirement::SynchronousCleanup(_)
        | bray_symbols::DependencyRequirement::SynchronousInputCleanup { .. }
        | bray_symbols::DependencyRequirement::FinalizerBodyCleanup(_)
        | bray_symbols::DependencyRequirement::DefaultCleanup { .. } => false,
        bray_symbols::DependencyRequirement::ResultCall { inputs, .. } => {
            inputs.iter().any(|input| {
                input
                    .values()
                    .iter()
                    .chain(input.storage())
                    .any(requirement_reaches_exact_thread)
            })
        }
        bray_symbols::DependencyRequirement::Direct { subject, .. } => subject.subject_root().static_duration() == Some(StaticStorageDuration::ExactThread),
        bray_symbols::DependencyRequirement::Guarded(guarded) => {
            guard_reaches_exact_thread(guarded.guard())
                || guarded
                    .requirements()
                    .iter()
                    .any(requirement_reaches_exact_thread)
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

pub(in crate::compilation) fn static_dependencies_from_contract(
    context: &CompilationBindingContext<'_>,
    contract: bray_symbols::DependencyContractTemplateId,
) -> BindingQueryResult<Vec<StaticSymbolId>> {
    let mut statics = ContractIds::collect(context, contract).statics;

    statics.sort_unstable();
    statics.dedup();

    Ok(statics)
}

pub(super) fn witness_requirements_from_contract(
    context: &CompilationBindingContext<'_>,
    contract: bray_symbols::DependencyContractTemplateId,
) -> BindingQueryResult<Vec<bray_symbols::SymbolKey>> {
    let ids = ContractIds::collect(context, contract);
    let mut witnesses = ids.witnesses;

    for requirement in ids.requirements {
        let selected = context
            .compilation()
            .implementation_selection_result_with_cancellation(requirement, context.cancellation())
            .map_err(super::super::binding::binder_error)?;

        if let bray_symbols::ImplementationSelection::Selected(witness) = selected.value() {
            witnesses.push(*witness);
        }
    }

    let mut keys = witnesses
        .into_iter()
        .map(|witness| {
            let definition = context.semantic_values().implementation_instance_data(witness).definition().into_any();

            context.symbols().symbol_key(definition).cloned().ok_or_else(|| {
                binding_contract(
                    SemanticQueryContext::Symbol(definition),
                    SemanticQueryViolation::Missing(SemanticDataKind::SymbolKey),
                )
            })
        })
        .collect::<BindingQueryResult<Vec<_>>>()?;

    keys.sort();
    keys.dedup();

    Ok(keys)
}

/// The statics and implementation witnesses that a contract's requirements name.
struct ContractIds<'a> {
    values: &'a bray_symbols::SemanticValueStore,
    statics: Vec<StaticSymbolId>,
    witnesses: Vec<bray_symbols::ImplementationInstanceId>,
    requirements: Vec<bray_symbols::ImplementationRequirementKey>,
}

impl<'a> ContractIds<'a> {
    fn collect(context: &'a CompilationBindingContext<'_>, contract: bray_symbols::DependencyContractTemplateId) -> Self {
        let values = context.semantic_values();

        let mut ids = Self { values, statics: Vec::new(), witnesses: Vec::new(), requirements: Vec::new() };

        for requirement in values.dependency_contract_template_data(contract).requirements() {
            let Ok(()) = requirement.visit(&mut ids);
        }

        ids
    }
}

impl SemanticVisitor<SymbolIds> for ContractIds<'_> {
    type Error = Infallible;

    fn variant(&mut self, _tag: u32) -> Result<(), Infallible> {
        Ok(())
    }

    fn word(&mut self, _value: u32) -> Result<(), Infallible> {
        Ok(())
    }

    fn count(&mut self, _count: usize) -> Result<(), Infallible> {
        Ok(())
    }

    fn ty(&mut self, _id: &bray_symbols::TypeId) -> Result<(), Infallible> {
        Ok(())
    }

    fn constant_term(&mut self, _id: &bray_symbols::ConstantTermId) -> Result<(), Infallible> {
        Ok(())
    }

    fn substitution(&mut self, _id: &bray_symbols::GenericSubstitutionId) -> Result<(), Infallible> {
        Ok(())
    }

    fn callable_instance(&mut self, _id: &bray_symbols::CallableInstanceId) -> Result<(), Infallible> {
        Ok(())
    }

    fn implementation_instance(&mut self, id: &bray_symbols::ImplementationInstanceId) -> Result<(), Infallible> {
        self.witnesses.push(*id);

        Ok(())
    }

    fn implementation_requirement(&mut self, id: &bray_symbols::ImplementationRequirementKey) -> Result<(), Infallible> {
        self.requirements.push(*id);

        Ok(())
    }

    fn static_declaration(&mut self, id: &StaticSymbolId) -> Result<(), Infallible> {
        self.statics.push(*id);

        Ok(())
    }

    fn static_reference(&mut self, id: &bray_symbols::StaticReferenceId) -> Result<(), Infallible> {
        self.statics.push(self.values.static_reference(*id).template().declaration());

        Ok(())
    }

    fn static_selection(&mut self, selection: &bray_symbols::StaticReferenceSelection) -> Result<(), Infallible> {
        self.statics.push(selection.template().declaration());

        Ok(())
    }

    fn struct_field(&mut self, _id: &bray_symbols::StructFieldSymbolId) -> Result<(), Infallible> {
        Ok(())
    }

    fn union_payload_field(&mut self, _id: &bray_symbols::UnionPayloadFieldSymbolId) -> Result<(), Infallible> {
        Ok(())
    }

    fn union_variant(&mut self, _id: &bray_symbols::UnionVariantSymbolId) -> Result<(), Infallible> {
        Ok(())
    }

    fn default_provider(&mut self, _id: &bray_symbols::DefaultValueProvider) -> Result<(), Infallible> {
        Ok(())
    }

    fn self_context(&mut self, _id: &bray_symbols::SelfTypeContext) -> Result<(), Infallible> {
        Ok(())
    }
}
