use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundLeadingDotVariantExpression, BoundMemberAccessExpression,
    BoundMemberSelector, BoundNodeOrigin, BoundReferenceTarget, BoundTraitQualifiedMemberExpression,
};
use bray_declarations::SyntaxAnchor;
use bray_symbols::{AnySymbolId, MemberLookupResult, NameAccess};
use bray_syntax::{
    CallOperationSyntax, LeadingDotVariantExpressionSyntax, MemberAccessOperationSyntax, SourceSyntaxNode,
    TargetSelectionOperationSyntax,
};

use super::super::name::symbol_name;
use super::ExpressionBinder;
use super::support::member_selector;
use crate::BindingQueryContext;
use crate::binder::Binder;
use crate::binding::BindingResult;

impl ExpressionBinder {
    pub(super) fn bind_leading_dot_variant<C>(
        &self,
        binder: &mut Binder<'_, C>,
        syntax: &LeadingDotVariantExpressionSyntax,
    ) -> BindingResult<BoundExpressionId, C::UpstreamError>
    where
        C: BindingQueryContext + ?Sized,
    {
        let selector = symbol_name(syntax.source(), &syntax.identifier_token()).map(BoundMemberSelector::Name);

        let expression =
            BoundLeadingDotVariantExpression::new(binder.source_origin(syntax), selector, None, syntax.is_recovered());

        self.push(binder, BoundExpression::LeadingDotVariant(expression))
    }

    pub(super) fn bind_call_member<C>(
        &mut self,
        binder: &mut Binder<'_, C>,
        syntax: &MemberAccessOperationSyntax,
        origin: BoundNodeOrigin,
        call: BoundExpression,
    ) -> BindingResult<BoundExpressionId, C::UpstreamError>
    where
        C: BindingQueryContext + ?Sized,
    {
        let access = match &call {
            BoundExpression::Call(call) => binder
                .unit_view()
                .name_access(call.callee())
                .expect("bound call callee has lexical name access"),
            _ => self.path_context.access(),
        };

        if let BoundExpression::Call(call) = &call
            && (call.generic_arguments().is_empty()
                || binder.unit_view().is_compile_time_qualifier(call.callee(), None))
            && let [argument] = call.arguments()
            && argument.name().is_none()
            && let Some(BoundExpression::Name(name)) = binder.unit_view().expression(argument.expression())
            && matches!(name.target(), BoundReferenceTarget::Surface(AnySymbolId::Trait(_)))
        {
            let receiver = call.callee();

            if !call.generic_arguments().is_empty() {
                let syntax = call
                    .origin()
                    .source_anchor()
                    .syntax()
                    .find_descendant::<CallOperationSyntax>(binder.binding_context().syntax())
                    .expect("trait qualifier retains its call syntax");

                for arguments in syntax.generic_argument_lists() {
                    binder
                        .unit_mut()
                        .tree_mut()
                        .apply_generic_arguments(receiver, SyntaxAnchor::from_node(&arguments));
                }
            }

            let access = if binder.unit_view().name_access(argument.expression()) == Some(NameAccess::Internal) {
                NameAccess::Internal
            } else {
                access
            };

            let expression = BoundTraitQualifiedMemberExpression::new(
                origin,
                receiver,
                argument.expression(),
                member_selector(syntax),
                None,
                syntax.is_recovered() || call.is_recovered(),
                access,
            );

            return self.push(binder, BoundExpression::TraitQualifiedMember(expression));
        }

        let receiver = self.push(binder, call)?;

        self.bind_member_access(binder, syntax, origin, receiver, access, access)
    }

    pub(super) fn bind_member_access<C>(
        &mut self,
        binder: &mut Binder<'_, C>,
        syntax: &MemberAccessOperationSyntax,
        origin: BoundNodeOrigin,
        receiver: BoundExpressionId,
        lookup_access: NameAccess,
        access: NameAccess,
    ) -> BindingResult<BoundExpressionId, C::UpstreamError>
    where
        C: BindingQueryContext + ?Sized,
    {
        if let Some(token) = syntax.self_token() {
            if !binder.expression_is_recovered(receiver) {
                binder.add_diagnostic(super::old::self_member(bray_source::SourceSpan::new(
                    syntax.source().source_id(),
                    token.range(),
                )));
            }

            return self.push_error_at(binder, origin);
        }

        let namespace = match binder.unit_view().expression(receiver) {
            Some(BoundExpression::Name(name)) => match name.target() {
                BoundReferenceTarget::Surface(AnySymbolId::Module(module)) => Some(module),
                BoundReferenceTarget::Local(_) | BoundReferenceTarget::Surface(_) | BoundReferenceTarget::Entry(_) => {
                    None
                }
            },
            _ => None,
        };

        if let Some(namespace) = namespace {
            let Some(token) = syntax.identifier_token() else {
                // The parser reports a missing name. A module has no numbered elements.
                if let Some(token) = syntax.tuple_element_index_token() {
                    let source = syntax.source();
                    let spelling = token.text(source.text()).unwrap_or_default().trim_start_matches('.');
                    let reference = crate::lookup::NameReference::new(spelling, source, token.range());

                    binder.add_diagnostic(crate::lookup::unresolved_name(&reference));
                }

                return self.push_error_at(binder, origin);
            };

            let member = binder.bind_member(namespace.into(), syntax.source(), token, lookup_access)?;

            return match member {
                MemberLookupResult::Found(member) => self.push_resolved_reference(
                    binder,
                    origin,
                    syntax.is_recovered(),
                    BoundReferenceTarget::Surface(member.symbol()),
                    access,
                ),
                MemberLookupResult::NotFound
                | MemberLookupResult::UndeclaredDependency
                | MemberLookupResult::WrongKind(_)
                | MemberLookupResult::Ambiguous(_)
                | MemberLookupResult::Inaccessible(_)
                | MemberLookupResult::Malformed(_) => self.push_error_at(binder, origin),
            };
        }

        let selector = member_selector(syntax);

        let is_recovered = syntax.is_recovered() || selector.is_none() || binder.expression_is_recovered(receiver);

        let expression = BoundMemberAccessExpression::new(origin, receiver, selector, None, is_recovered, access);

        self.push(binder, BoundExpression::MemberAccess(expression))
    }

    /// Binds `receiver.*`, which names the target of the indirection that `receiver` holds.
    pub(super) fn bind_target_selection<C>(
        &mut self,
        binder: &mut Binder<'_, C>,
        syntax: &TargetSelectionOperationSyntax,
        origin: BoundNodeOrigin,
        receiver: BoundExpressionId,
        access: NameAccess,
    ) -> BindingResult<BoundExpressionId, C::UpstreamError>
    where
        C: BindingQueryContext + ?Sized,
    {
        let is_recovered = syntax.is_recovered() || binder.expression_is_recovered(receiver);

        let expression = BoundMemberAccessExpression::new(
            origin,
            receiver,
            Some(BoundMemberSelector::Target),
            None,
            is_recovered,
            access,
        );

        self.push(binder, BoundExpression::MemberAccess(expression))
    }
}
