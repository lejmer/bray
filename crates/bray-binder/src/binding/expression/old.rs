use std::borrow::Cow;

use bray_bound_tree::{BoundExpression, BoundExpressionId, BoundNameExpression, BoundReferenceTarget, EntryInput};
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticArgName, DiagnosticId, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind,
    DiagnosticNameKind, DiagnosticNote, DiagnosticNoteKind, DiagnosticSnippet, DiagnosticSnippetSource, SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{LocalScopeId, MemberLookupResult};
use bray_syntax::{
    AccessExpressionSyntax, ExpressionSyntax, MemberAccessOperationSyntax, SourceSyntaxNode, SyntaxToken,
    SyntaxWalkControl, walk_direct_child_nodes,
};

use super::super::BindingResult;
use super::ExpressionBinder;
use super::fold::{bare_callee_name, sole_call_postfix};
use crate::BindingQueryContext;
use crate::binder::Binder;
use crate::lookup::{NameAccess, NameReference, lookup_diagnostic};

const OLD: &str = "old";

/// The scope whose inputs a postcondition can name through `old`.
#[derive(Clone, Copy)]
pub(crate) struct EntryScope {
    pub(crate) scope: LocalScopeId,
    /// Whether the postcondition is asserted. A check at runtime has no earlier values.
    pub(crate) is_asserted: bool,
}

/// The path from `old` to what a source path names.
struct PathFromOld<'source>(&'source str);

impl DiagnosticSnippetSource for PathFromOld<'_> {
    fn diagnostic_snippet(&self) -> Cow<'_, str> {
        Cow::Owned(format!("{OLD}.{}", self.0))
    }
}

impl ExpressionBinder {
    /// Lets the expressions that this binder binds next name the inputs of `scope` through `old`.
    pub(crate) const fn set_entry_scope(&mut self, scope: Option<EntryScope>) {
        self.entry_scope = scope;
    }

    /// Returns the scope whose inputs `old` names in `scope`, where nothing else has that name.
    fn old_scope<C>(
        &self,
        binder: &Binder<'_, C>,
        scope: LocalScopeId,
        source: &bray_source::SourceSnapshot,
        name: Option<&SyntaxToken>,
    ) -> BindingResult<Option<EntryScope>, C::UpstreamError>
    where
        C: BindingQueryContext + ?Sized,
    {
        let Some(entry) = self.entry_scope else {
            return Ok(None);
        };

        if name.and_then(|name| name.text(source.text())) != Some(OLD) {
            return Ok(None);
        }

        if binder.contextual_pattern_binding(scope, OLD)?.is_some() {
            return Ok(None);
        }

        let unit = binder.unit();
        let mut current = scope;

        while current != entry.scope {
            if !unit.local_symbols_named(current, OLD).is_empty() {
                return Ok(None);
            }

            let Some(parent) = unit.scope_parent(current) else {
                return Ok(None);
            };

            current = parent;
        }

        Ok(Some(entry))
    }

    /// Binds the first two names of a path such as `old.self.count` to the input that they name.
    pub(super) fn bind_old_input<C>(
        &mut self,
        binder: &mut Binder<'_, C>,
        scope: LocalScopeId,
        syntax: &AccessExpressionSyntax,
        access: NameAccess,
    ) -> BindingResult<Option<BoundExpressionId>, C::UpstreamError>
    where
        C: BindingQueryContext + ?Sized,
    {
        let root = syntax.identifier_token();

        let Some(entry) = self.old_scope(binder, scope, syntax.source(), root.as_ref())? else {
            return Ok(None);
        };

        let source = syntax.source();
        let root = root.expect("a path that starts with `old` has its name");
        let span = SourceSpan::new(source.source_id(), root.range());
        let mut member = None;

        walk_direct_child_nodes(syntax, |operation| {
            member = operation.cast::<MemberAccessOperationSyntax>();

            SyntaxWalkControl::Stop
        });

        let name = member
            .as_ref()
            .and_then(|member| member.identifier_token().or_else(|| member.self_token()));

        let Some(name) = name else {
            binder.add_diagnostic(
                old_diagnostic(span, DiagnosticKind::BindingOldWithoutInput)
                    .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::EarlierValue, span))
                    .with_note(DiagnosticNote::new(DiagnosticNoteKind::NameInputAfterOld)),
            );

            return self.push_error(binder, Some(syntax)).map(Some);
        };

        if entry.is_asserted {
            binder.add_diagnostic(
                old_diagnostic(span, DiagnosticKind::BindingOldInAssertedPostcondition)
                    .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::EarlierValue, span))
                    .with_note(DiagnosticNote::new(DiagnosticNoteKind::KeepEarlierValueInBody)),
            );

            return self.push_error(binder, Some(syntax)).map(Some);
        }

        // The parser reports a missing name.
        let Some(spelling) = name.text(source.text()).filter(|_| !name.is_missing()) else {
            return self.push_error(binder, Some(syntax)).map(Some);
        };

        let Some(input) = input_named(binder, entry.scope, spelling) else {
            let reference = NameReference::new(spelling, source, name.range());

            binder.add_diagnostic(
                lookup_diagnostic(&reference, DiagnosticNameKind::Value, &MemberLookupResult::<(), ()>::NotFound)
                    .expect("a name that isn't found has a diagnostic"),
            );

            return self.push_error(binder, Some(syntax)).map(Some);
        };

        let origin = binder.source_origin(syntax);
        let ty = binder.value_type(input.into());

        self.push(
            binder,
            BoundExpression::Name(BoundNameExpression::new(
                origin,
                BoundReferenceTarget::Entry(input),
                ty,
                false,
                access,
            )),
        )
        .map(Some)
    }

    /// Reports `old(self.count)`, which other languages use for `old.self.count`. Any other call of `old` lacks an input.
    pub(super) fn bind_old_call<C>(
        &mut self,
        binder: &mut Binder<'_, C>,
        scope: LocalScopeId,
        syntax: &ExpressionSyntax,
    ) -> BindingResult<Option<BoundExpressionId>, C::UpstreamError>
    where
        C: BindingQueryContext + ?Sized,
    {
        let source = syntax.source();
        let name = sole_call_postfix(syntax).and_then(|call| Some((call, bare_callee_name(syntax)?)));

        let Some((call, name)) = name else {
            return Ok(None);
        };

        let Some(entry) = self.old_scope(binder, scope, source, Some(&name))? else {
            return Ok(None);
        };

        let list = call.argument_list();
        let mut arguments = list.arguments();

        let path = arguments
            .next()
            .filter(|_| arguments.next().is_none())
            .and_then(|argument| argument.expression().primary_expression()?.access_expression())
            .filter(|path| {
                let root = path.identifier_token().or_else(|| path.self_token());

                root.and_then(|root| root.text(source.text()))
                    .is_some_and(|root| input_named(binder, entry.scope, root).is_some())
            });

        let Some(path) = path else {
            return Ok(None);
        };

        let text = source.text_slice(path.range()).expect("a syntax range lies in its source");
        let span = SourceSpan::new(source.source_id(), syntax.range());

        let path =
            DiagnosticArg::spelling(DiagnosticArgName::ReferencedName, DiagnosticSnippet::of(&PathFromOld(text)));

        binder.add_diagnostic(
            old_diagnostic(span, DiagnosticKind::BindingOldCalled)
                .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::EarlierValue, span))
                .with_note(DiagnosticNote::new(DiagnosticNoteKind::WritePathFromOld).with_arg(path)),
        );

        self.push_error(binder, Some(syntax)).map(Some)
    }
}

/// Returns the error for `.self` after a name other than `old`, or where `old` isn't available.
pub(in crate::binding) fn self_member(span: SourceSpan) -> Diagnostic {
    old_diagnostic(span, DiagnosticKind::BindingSelfMemberOutsideOld)
        .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::SelfMember, span))
        .with_note(DiagnosticNote::new(DiagnosticNoteKind::SelfMemberBelongsToOld))
}

/// Returns the input of a postcondition's scope with this name.
fn input_named<C>(binder: &Binder<'_, C>, scope: LocalScopeId, name: &str) -> Option<EntryInput>
where
    C: BindingQueryContext + ?Sized,
{
    let unit = binder.unit();
    let locals = unit.local_symbols_named(scope, name).iter().copied();
    let surfaces = unit.surface_symbols_named(scope, name).iter().copied();

    locals
        .map(BoundReferenceTarget::Local)
        .chain(surfaces.map(BoundReferenceTarget::Surface))
        .find_map(EntryInput::try_new)
}

fn old_diagnostic(span: SourceSpan, kind: DiagnosticKind) -> Diagnostic {
    Diagnostic::new(DiagnosticId::new(span.start().bytes()), kind, SeverityKind::Error).with_primary_span(span)
}
