use bray_binder::{BindingQueryContext, SymbolQueryProvider, bind_member_callable_template};
use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundMemberSelector, CheckedExpressionSemantics, MemberTarget,
    SelectedOperation,
};
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticId, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind,
    DiagnosticName, DiagnosticNote, DiagnosticNoteKind, SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{
    AnySymbolId, CallableDefinitionId, CallableInstanceData, CallableParameterDefaultProviderSymbolId,
    CallableParameterDefaultTemplateQuery, CallableParameterSymbolId, CallableSignature,
    GenericDeclarationTemplateQuery, GenericOwnerId, SymbolName, SymbolQueryRequest, TypeData,
};
use bray_syntax::GenericArgumentSyntax;

use crate::compilation::Compilation;
use crate::compilation::binder::{CompilationBindingContext, binding_query_error, type_scope};
use crate::compilation::generic_constraint::KnownConditions;
use crate::compilation::substitution::substitution_for_owner;
use crate::compilation::{SemanticDataKind, SemanticQueryViolation, SemanticSymbolCategory};
use crate::fact::FactQueryError;

use super::super::model::{OperationSite, SemanticResolution};
use super::super::query::{
    expression_contract_failure, member_selection_diagnostic, symbol_contract_failure, unit_contract_failure,
};

pub(in crate::compilation::operation) struct ResolvedCallableMember {
    pub(in crate::compilation::operation) signature: CallableSignature,
    pub(in crate::compilation::operation) instance: CallableInstanceData,
    pub(super) template: Option<bray_bound_tree::CallableDeclarationTemplate>,
}

/// Selects a member function that a path names without calling it. The function gets its type from the context, as the
/// name of any other function does.
pub(super) fn callable_member_value(
    site: &OperationSite<'_, '_>,
    semantics: &CheckedExpressionSemantics,
    target: &MemberTarget,
    diagnostics: &mut DiagnosticBag,
) -> Result<Option<SemanticResolution>, FactQueryError> {
    let view = site.unit.view();

    let (origin, receiver, selector) = match view.expression(site.expression) {
        Some(BoundExpression::MemberAccess(member)) => (member.origin(), member.receiver(), member.selector()),
        Some(BoundExpression::TraitQualifiedMember(member)) => (member.origin(), member.receiver(), member.selector()),
        expression => panic!("a member is selected for a member path, actual: {expression:?}"),
    };

    let Some(BoundMemberSelector::Name(name)) = selector else {
        panic!("a member function has a name, actual: {selector:?}");
    };

    let note = if target.is_overload() {
        Some(DiagnosticNoteKind::NameOverloadedFunction)
    } else {
        target.receiver().map(|_| DiagnosticNoteKind::WrapMethodInLambda)
    };

    let diagnostic = if let Some(note) = note {
        call_required_diagnostic(origin.source_anchor().syntax(), name, note)
    } else if view.is_compile_time_qualifier(receiver, Some(semantics.selections())) {
        return Ok(Some(SemanticResolution::new(
            site.expression,
            None,
            [],
            Some(SelectedOperation::Member(target.clone().into_function_value())),
        )));
    } else {
        member_selection_diagnostic(site.unit, site.expression, name, DiagnosticKind::CheckingNoApplicableCandidate)
    };

    diagnostics.add(diagnostic);

    recovered_member(site).map(Some)
}

/// Returns what a member path selects after an error, so that nothing else reports the missing type.
pub(super) fn recovered_member(site: &OperationSite<'_, '_>) -> Result<SemanticResolution, FactQueryError> {
    let recovered = site
        .binding_context
        .semantic_values()
        .intern_type(TypeData::Error)
        .map_err(FactQueryError::SemanticValueStore)?;

    Ok(SemanticResolution::new(site.expression, recovered, [], None))
}

/// Reports a path that only a call can use.
pub(in crate::compilation) fn call_required_diagnostic(
    path: SyntaxAnchor,
    name: &SymbolName,
    note: DiagnosticNoteKind,
) -> Diagnostic {
    let span = SourceSpan::new(path.source_id(), path.range());

    Diagnostic::new(
        DiagnosticId::new(span.start().bytes()),
        DiagnosticKind::CheckingCallRequired,
        SeverityKind::Error,
    )
    .with_primary_span(span)
    .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::SelectionFailure, span))
    .with_arg(DiagnosticArg::referenced_name(DiagnosticName::of(name)))
    .with_note(DiagnosticNote::new(note))
}

pub(super) fn member_call_generic_arguments(
    compilation: &Compilation,
    unit: &bray_bound_tree::BoundUnit,
    expression: BoundExpressionId,
) -> Result<Vec<GenericArgumentSyntax>, FactQueryError> {
    let Some(parent) = unit.view().expression_parent(expression) else {
        return Ok(Vec::new());
    };

    let Some(BoundExpression::Call(call)) = unit.view().expression(parent) else {
        return Ok(Vec::new());
    };

    if call.callee() != expression {
        return Ok(Vec::new());
    }

    call.generic_arguments()
        .iter()
        .map(|argument| {
            argument
                .syntax()
                .find_descendant::<GenericArgumentSyntax>(compilation.syntax_tree())
                .ok_or_else(|| {
                    expression_contract_failure(
                        unit.key(),
                        expression,
                        SemanticQueryViolation::Missing(SemanticDataKind::Syntax),
                    )
                })
        })
        .collect()
}

impl Compilation {
    pub(super) fn resolve_callable_member_signature(
        &self,
        site: &OperationSite<'_, '_>,
        member: AnySymbolId,
        receiver_substitution: bray_symbols::GenericSubstitutionId,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<ResolvedCallableMember>, FactQueryError> {
        let binding_context = site.binding_context;

        let callable =
            self.resolve_callable_signature(binding_context, member, [receiver_substitution], diagnostics)?;

        let Some(mut callable) = callable else {
            return Ok(None);
        };

        callable.template = self.bind_callable_member_template(site, member, receiver_substitution, diagnostics)?;

        Ok(Some(callable))
    }

    pub(super) fn bind_callable_member_template(
        &self,
        site: &OperationSite<'_, '_>,
        member: AnySymbolId,
        inherited_substitution: bray_symbols::GenericSubstitutionId,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<bray_bound_tree::CallableDeclarationTemplate>, FactQueryError> {
        let binding_context = site.binding_context;
        let unit = site.unit;
        let expression = site.expression;

        let arguments = member_call_generic_arguments(self, unit, expression)?;

        self.bind_callable_member_template_with_arguments(
            binding_context,
            unit,
            member,
            inherited_substitution,
            &arguments,
            diagnostics,
        )
    }

    pub(super) fn bind_trait_callable_member_template(
        &self,
        site: &OperationSite<'_, '_>,
        member: AnySymbolId,
        inherited_substitution: bray_symbols::GenericSubstitutionId,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<bray_bound_tree::CallableDeclarationTemplate>, FactQueryError> {
        let binding_context = site.binding_context;
        let unit = site.unit;
        let expression = site.expression;

        let arguments = member_call_generic_arguments(self, unit, expression)?;

        let member_owner = GenericOwnerId::try_new(member).ok_or_else(|| {
            symbol_contract_failure(
                member,
                SemanticQueryViolation::UnexpectedSymbolKind {
                    expected: SemanticSymbolCategory::GenericOwner,
                    actual: member.kind(),
                },
            )
        })?;

        let direct_generic = binding_context
            .resolve_symbol_query(SymbolQueryRequest::<GenericDeclarationTemplateQuery>::new(member_owner))
            .map_err(binding_query_error)?;

        *diagnostics = diagnostics.merged(direct_generic.diagnostics());

        if arguments.is_empty() && direct_generic.value().parameters().is_empty() {
            return Ok(None);
        }

        self.bind_callable_member_template_with_arguments(
            binding_context,
            unit,
            member,
            inherited_substitution,
            &arguments,
            diagnostics,
        )
    }

    fn bind_callable_member_template_with_arguments(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        unit: &bray_bound_tree::BoundUnit,
        member: AnySymbolId,
        inherited_substitution: bray_symbols::GenericSubstitutionId,
        arguments: &[GenericArgumentSyntax],
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<bray_bound_tree::CallableDeclarationTemplate>, FactQueryError> {
        let owner = binding_context
            .symbols()
            .symbol_for_key(unit.key().declared_owner())
            .ok_or_else(|| {
                unit_contract_failure(unit.key(), SemanticQueryViolation::Missing(SemanticDataKind::Symbol))
            })?;

        let scope = type_scope(binding_context, owner).map_err(binding_query_error)?;

        let template =
            bind_member_callable_template(binding_context, member, inherited_substitution, arguments, &scope)
                .map_err(binding_query_error)?;

        *diagnostics = diagnostics.merged(template.diagnostics());

        Ok(template.value().clone())
    }

    pub(in crate::compilation::operation) fn resolve_callable_defaults(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        signature: &CallableSignature,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Vec<(CallableParameterSymbolId, CallableParameterDefaultProviderSymbolId)>, FactQueryError> {
        let mut defaults = Vec::new();

        for parameter in signature.parameters() {
            let parameter = parameter.parameter();

            let result = binding_context
                .resolve_symbol_query(SymbolQueryRequest::<CallableParameterDefaultTemplateQuery>::new(parameter))
                .map_err(binding_query_error)?;

            *diagnostics = diagnostics.merged(result.diagnostics());

            if !result.value().is_present() {
                continue;
            }

            let provider = binding_context
                .callable_parameter_default_provider(parameter)
                .map_err(binding_query_error)?
                .ok_or_else(|| {
                    symbol_contract_failure(
                        parameter.into(),
                        SemanticQueryViolation::Missing(SemanticDataKind::ConstantDefinition),
                    )
                })?;

            defaults.push((parameter, provider));
        }

        Ok(defaults)
    }

    pub(in crate::compilation::operation) fn resolve_callable_signature(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        member: AnySymbolId,
        substitutions: impl IntoIterator<Item = bray_symbols::GenericSubstitutionId>,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<ResolvedCallableMember>, FactQueryError> {
        let definition = CallableDefinitionId::try_new(member).ok_or_else(|| {
            symbol_contract_failure(
                member,
                SemanticQueryViolation::UnexpectedSymbolKind {
                    expected: SemanticSymbolCategory::Callable,
                    actual: member.kind(),
                },
            )
        })?;

        let substitution = substitution_for_owner(binding_context.semantic_values(), member, substitutions)?;

        self.resolved_callable_instance_member(
            binding_context,
            CallableInstanceData::new(definition, substitution),
            diagnostics,
        )
    }

    pub(super) fn resolved_callable_instance_member(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        instance: CallableInstanceData,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<ResolvedCallableMember>, FactQueryError> {
        Ok(self
            .resolve_callable_instance_signature(binding_context, instance, &KnownConditions::default(), diagnostics)?
            .map(|signature| ResolvedCallableMember { signature, instance, template: None }))
    }
}
