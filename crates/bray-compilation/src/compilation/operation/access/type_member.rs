//! Type members of inherent implementations in written types, such as `Buffer<u8>.Cursor`.

use bray_binder::{BindingQueryContext, InherentTypeMemberLookup, NameAccess};
use bray_checker::{normalize_type_valued_members, resolve_type_expression_template};
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticId, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticName,
    DiagnosticNote, DiagnosticNoteKind, DiagnosticResult, SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{
    AnySymbolId, InherentTypeMemberValueQuery, MemberLookupResult, SymbolQueryRequest, TypeData,
    TypeExpressionTemplate, TypeId,
};

use crate::compilation::Compilation;
use crate::compilation::binder::{CompilationBindingContext, binding_query_error};
use crate::compilation::checker::CompilationCheckerContext;
use crate::fact::FactQueryError;

impl Compilation {
    /// Finds the type member `name` that an inherent implementation declares for a written type.
    ///
    /// The `with(...)` clause of the implementation is checked with the written type, because proving it can need the
    /// declaration that writes the type.
    pub(in crate::compilation) fn inherent_type_member(
        &self,
        context: &CompilationBindingContext<'_>,
        subject: &TypeExpressionTemplate,
        name: &str,
        reference: SourceSpan,
    ) -> Result<InherentTypeMemberLookup, FactQueryError> {
        let values = context.semantic_values();
        let checker = CompilationCheckerContext::new(*context);

        let error = values
            .intern_type(TypeData::Error)
            .map(TypeExpressionTemplate::Resolved)
            .map_err(FactQueryError::SemanticValueStore)?;

        let (constants, mut diagnostics) = self
            .checked_constant_terms_for_templates_with_cancellation([subject], context.cancellation())?
            .into_parts();

        let Some(subject) = resolve_type_expression_template(values, subject, &constants) else {
            return Ok(DiagnosticResult::new(MemberLookupResult::Found(error), diagnostics));
        };

        let subject = self.resolve_contextual_self_type(context, subject, &mut diagnostics)?;

        let subject =
            normalize_type_valued_members(&checker, subject, &mut diagnostics).map_err(FactQueryError::from)?;

        let (definition, arguments) = match values.type_data(subject) {
            TypeData::Named { definition, substitution } => (*definition, *substitution),
            TypeData::Error => return Ok(DiagnosticResult::new(MemberLookupResult::Found(error), diagnostics)),
            _ => return Ok(DiagnosticResult::new(MemberLookupResult::NotFound, diagnostics)),
        };

        let member = match context
            .semantic_member_lookup(definition.into_any(), name, NameAccess::Local)
            .map_err(binding_query_error)?
        {
            MemberLookupResult::Found(AnySymbolId::InherentTypeMember(member)) => member,
            MemberLookupResult::Found(member) => {
                return Ok(DiagnosticResult::new(
                    MemberLookupResult::WrongKind(Box::new([member])),
                    diagnostics,
                ));
            }
            missing => {
                return Ok(DiagnosticResult::new(
                    missing.map(|_| error, |candidate| candidate),
                    diagnostics,
                ));
            }
        };

        let surface = context.type_associated_surface(definition).map_err(binding_query_error)?;

        let origin = surface
            .value()
            .member(member.into())
            .expect("a found type member belongs to its type's surface")
            .origin();

        let Some(implementation) =
            self.member_substitution(context, surface.value(), origin, arguments, subject, &mut diagnostics)?
        else {
            diagnostics.add(inapplicable_member_diagnostic(
                context,
                DiagnosticId::from_index(diagnostics.len()),
                member.into(),
                subject,
                reference,
            )?);

            return Ok(DiagnosticResult::new(MemberLookupResult::Found(error), diagnostics));
        };

        let ty = self.resolve_member_type(
            context,
            SymbolQueryRequest::<InherentTypeMemberValueQuery>::new(member),
            implementation,
            &mut diagnostics,
        )?;

        let found = ty.map_or(error, |ty| TypeExpressionTemplate::InherentTypeMember {
            member,
            implementation,
            ty,
        });

        Ok(DiagnosticResult::new(MemberLookupResult::Found(found), diagnostics))
    }
}

/// Reports a member whose implementation doesn't apply to the type it is used with.
pub(in crate::compilation) fn inapplicable_member_diagnostic(
    context: &CompilationBindingContext<'_>,
    id: DiagnosticId,
    member: AnySymbolId,
    subject: TypeId,
    span: SourceSpan,
) -> Result<Diagnostic, FactQueryError> {
    let name = context
        .member_name(member)
        .map_err(binding_query_error)?
        .expect("a member found by its name has one");

    let subject = bray_checker::diagnostic_type(&CompilationCheckerContext::new(*context), subject)
        .map_err(FactQueryError::from)?;

    Ok(
        Diagnostic::new(id, DiagnosticKind::CheckingInapplicableMember, SeverityKind::Error)
            .with_arg(DiagnosticArg::referenced_name(DiagnosticName::of(name)))
            .with_arg(DiagnosticArg::actual_type(subject))
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::InapplicableMember, span))
            .with_note(DiagnosticNote::new(DiagnosticNoteKind::MeetMemberImplementation)),
    )
}
