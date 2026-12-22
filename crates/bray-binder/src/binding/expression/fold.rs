use bray_bound_tree::{BoundExpression, BoundExpressionId, BoundStructuredExpression, BoundStructuredExpressionKind};
use bray_compiler_known::CompilerKnownDeclarationKey;
use bray_symbols::{AnySymbolId, FunctionSymbolId, LocalScopeId, MemberLookupResult};
use bray_syntax::{
    CallOperationSyntax, ExpressionSyntax, SourceSyntaxNode, SyntaxKind, SyntaxToken, SyntaxWalkControl,
    walk_direct_child_nodes,
};

use super::super::BindingResult;
use super::ExpressionBinder;
use crate::BindingQueryContext;
use crate::binder::Binder;
use crate::lookup::ResolvedName;

const FOLDS: [(&str, BoundStructuredExpressionKind); 2] = [
    ("BooleanAll", BoundStructuredExpressionKind::BooleanAllFold),
    ("BooleanAny", BoundStructuredExpressionKind::BooleanAnyFold),
];

impl ExpressionBinder {
    /// Binds `all(values)` or `any(values)` as a Boolean fold when the name resolves to the compiler-known function.
    ///
    /// Other call shapes stay ordinary calls, so the declared signature reports their argument errors.
    pub(super) fn bind_boolean_fold_call<C>(
        &mut self,
        binder: &mut Binder<'_, C>,
        scope: LocalScopeId,
        syntax: &ExpressionSyntax,
    ) -> BindingResult<Option<BoundExpressionId>, C::UpstreamError>
    where
        C: BindingQueryContext + ?Sized,
    {
        let Some(call) = sole_call_postfix(syntax) else {
            return Ok(None);
        };

        let Some(name) = bare_callee_name(syntax) else {
            return Ok(None);
        };

        let list = call.argument_list();
        let mut arguments = list.arguments();

        let (Some(argument), None) = (arguments.next(), arguments.next()) else {
            return Ok(None);
        };

        if argument.identifier_token().is_some() {
            return Ok(None);
        }

        let Some(kind) = self.boolean_fold_kind(binder, scope, syntax, name)? else {
            return Ok(None);
        };

        let operand = self.bind_expression(binder, scope, Some(&argument.expression()))?;
        let recovered = syntax.is_recovered() || binder.expression_is_recovered(operand);

        let expression =
            BoundStructuredExpression::new(binder.source_origin(syntax), kind, [operand], [], [], None, recovered);

        self.push(binder, BoundExpression::Structured(expression)).map(Some)
    }

    fn boolean_fold_kind<C>(
        &self,
        binder: &mut Binder<'_, C>,
        scope: LocalScopeId,
        syntax: &ExpressionSyntax,
        name: SyntaxToken,
    ) -> BindingResult<Option<BoundStructuredExpressionKind>, C::UpstreamError>
    where
        C: BindingQueryContext + ?Sized,
    {
        let context = self.path_context_for(scope, self.path_context.access());
        let lookup = binder.lookup_reference_identifier(context, syntax.source(), name)?;

        let MemberLookupResult::Found(ResolvedName::Surface(symbol)) = lookup else {
            return Ok(None);
        };

        let provider = binder.binding_context().symbols().compiler_known_provider();

        Ok(FOLDS.into_iter().find_map(|(key, kind)| {
            let key = CompilerKnownDeclarationKey::try_new(key).expect("closed Boolean fold keys are valid");

            (provider.declaration_symbol::<FunctionSymbolId>(&key).map(AnySymbolId::from) == Some(symbol))
                .then_some(kind)
        }))
    }
}

/// Returns the call operation when it is the expression's only postfix operation.
pub(super) fn sole_call_postfix(syntax: &ExpressionSyntax) -> Option<CallOperationSyntax> {
    let mut call = None;
    let mut other = false;

    walk_direct_child_nodes(syntax, |child| {
        match child.kind() {
            SyntaxKind::PrimaryExpression | SyntaxKind::Expression => {}
            SyntaxKind::CallOperation if call.is_none() => call = child.cast::<CallOperationSyntax>(),
            _ => other = true,
        }

        SyntaxWalkControl::Continue
    });

    call.filter(|_| !other)
}

/// Returns the callee identifier when the callee is a bare name.
pub(super) fn bare_callee_name(syntax: &ExpressionSyntax) -> Option<SyntaxToken> {
    let primary = match syntax.primary_expression() {
        Some(primary) => primary,
        None => {
            let mut callees = syntax.expressions();
            let callee = callees.next().filter(|_| callees.next().is_none())?;

            if callee.operator_token().is_some() || sole_call_postfix(&callee).is_some() {
                return None;
            }

            callee.primary_expression()?
        }
    };

    let access = primary.access_expression()?;

    let bare = primary.struct_construction_body().is_none()
        && access.member_access_operations().next().is_none()
        && access.element_index_operations().next().is_none();

    access.identifier_token().filter(|_| bare)
}
