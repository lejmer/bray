use bray_bound_tree::{
    BoundArgument, BoundCallExpression, BoundConversionExpression, BoundErrorCallExpression,
    BoundErrorConversionExpression, BoundExpression, BoundExpressionId, BoundGenericArgument, BoundNodeOrigin,
    BoundStructuredExpressionKind,
};
use bray_declarations::SyntaxAnchor;
use bray_symbols::LocalScopeId;
use bray_syntax::{
    ArgumentListSyntax, CallOperationSyntax, ConversionOperationSyntax, ExpressionSyntax, GenericArgumentListSyntax,
    SourceSyntaxNode, SyntaxKind, SyntaxWalkControl, walk_direct_child_nodes,
};

use super::super::BindingResult;
use super::super::name::symbol_name;
use super::ExpressionBinder;
use crate::BindingQueryContext;
use crate::binder::Binder;
use crate::binding::BindingError;

impl ExpressionBinder {
    pub(super) fn bind_postfixes<C>(
        &mut self,
        binder: &mut Binder<'_, C>,
        scope: LocalScopeId,
        syntax: &ExpressionSyntax,
        mut current: BoundExpressionId,
    ) -> BindingResult<BoundExpressionId, C::UpstreamError>
    where
        C: BindingQueryContext + ?Sized,
    {
        let mut failure = None;

        walk_direct_child_nodes(syntax, |operation| {
            let result = match operation.kind() {
                SyntaxKind::CallOperation => {
                    let Some(call) = operation.cast::<CallOperationSyntax>() else {
                        failure = Some(BindingError::UnsupportedSyntax);

                        return SyntaxWalkControl::Stop;
                    };

                    let origin = binder.postfix_origin(syntax, &call);

                    self.bind_call(binder, scope, &call, origin, current)
                        .and_then(|expression| self.push(binder, expression))
                }
                SyntaxKind::GenericArgumentList => {
                    let Some(arguments) = operation.cast::<GenericArgumentListSyntax>() else {
                        failure = Some(BindingError::UnsupportedSyntax);

                        return SyntaxWalkControl::Stop;
                    };

                    self.bind_generic_application(binder, &arguments, current)
                }
                SyntaxKind::StructConstructionBody => {
                    let body = operation
                        .cast::<bray_syntax::StructConstructionBodySyntax>()
                        .expect("a construction body node casts to its syntax");

                    self.bind_struct_construction(binder, scope, &body, Some(current))
                }
                SyntaxKind::ConversionOperation => {
                    let Some(conversion) = operation.cast::<ConversionOperationSyntax>() else {
                        failure = Some(BindingError::UnsupportedSyntax);

                        return SyntaxWalkControl::Stop;
                    };

                    let origin = binder.postfix_origin(syntax, &conversion);

                    self.bind_conversion(binder, &conversion, origin, current)
                }
                SyntaxKind::MemberAccessOperation => {
                    let Some(member) = operation.cast::<bray_syntax::MemberAccessOperationSyntax>() else {
                        failure = Some(BindingError::UnsupportedSyntax);

                        return SyntaxWalkControl::Stop;
                    };

                    let access = binder
                        .unit_view()
                        .name_access(current)
                        .expect("bound postfix receiver has lexical name access");

                    let origin = binder.postfix_origin(syntax, &member);

                    self.bind_member_access(binder, &member, origin, current, access, access)
                }
                SyntaxKind::TargetSelectionOperation => {
                    let target = operation
                        .cast::<bray_syntax::TargetSelectionOperationSyntax>()
                        .expect("a target selection operation node casts to its syntax");

                    let access = binder
                        .unit_view()
                        .name_access(current)
                        .expect("bound postfix receiver has lexical name access");

                    let origin = binder.postfix_origin(syntax, &target);

                    self.bind_target_selection(binder, &target, origin, current, access)
                }
                SyntaxKind::ElementIndexOperation => self.bind_structured_with_operand(
                    binder,
                    scope,
                    syntax,
                    operation,
                    BoundStructuredExpressionKind::ElementIndex,
                    current,
                ),
                SyntaxKind::SliceIndexOperation => self.bind_structured_with_operand(
                    binder,
                    scope,
                    syntax,
                    operation,
                    BoundStructuredExpressionKind::SliceIndex,
                    current,
                ),
                SyntaxKind::NullablePropagationOperation => self.bind_structured_with_operand(
                    binder,
                    scope,
                    syntax,
                    operation,
                    BoundStructuredExpressionKind::NullablePropagation,
                    current,
                ),
                _ => return SyntaxWalkControl::Continue,
            };

            match result {
                Ok(expression) => current = expression,
                Err(error) => {
                    failure = Some(error);

                    return SyntaxWalkControl::Stop;
                }
            }

            SyntaxWalkControl::Continue
        });

        failure.map_or(Ok(current), Err)
    }

    pub(super) fn bind_generic_application<C>(
        &mut self,
        binder: &mut Binder<'_, C>,
        syntax: &GenericArgumentListSyntax,
        subject: BoundExpressionId,
    ) -> BindingResult<BoundExpressionId, C::UpstreamError>
    where
        C: BindingQueryContext + ?Sized,
    {
        let Some(BoundExpression::Name(name)) = binder.unit_view().expression(subject) else {
            return Ok(subject);
        };

        self.push(
            binder,
            BoundExpression::Name(name.with_generic_argument_list(SyntaxAnchor::from_node(syntax))),
        )
    }

    pub(super) fn bind_call<C>(
        &mut self,
        binder: &mut Binder<'_, C>,
        scope: LocalScopeId,
        syntax: &CallOperationSyntax,
        origin: BoundNodeOrigin,
        callee: BoundExpressionId,
    ) -> BindingResult<BoundExpression, C::UpstreamError>
    where
        C: BindingQueryContext + ?Sized,
    {
        let mut generic_arguments = Vec::new();

        for arguments in syntax.generic_argument_lists() {
            generic_arguments.extend(
                arguments
                    .generic_arguments()
                    .map(|argument| BoundGenericArgument::new(SyntaxAnchor::from_node(&argument))),
            );
        }

        let arguments = self.bind_arguments(binder, scope, &syntax.argument_list())?;

        let recovered = syntax.is_recovered()
            || generic_arguments.iter().any(|argument| argument.is_recovered())
            || arguments.iter().any(BoundArgument::is_recovered)
            || binder.expression_is_recovered(callee);

        let expression = if recovered {
            BoundExpression::ErrorCall(BoundErrorCallExpression::new(
                origin,
                callee,
                generic_arguments,
                arguments,
                self.error_type,
            ))
        } else {
            BoundExpression::Call(BoundCallExpression::pending(origin, callee, generic_arguments, arguments))
        };

        Ok(expression)
    }

    pub(in crate::binding::expression) fn bind_arguments<C>(
        &mut self,
        binder: &mut Binder<'_, C>,
        scope: LocalScopeId,
        syntax: &ArgumentListSyntax,
    ) -> BindingResult<Vec<BoundArgument>, C::UpstreamError>
    where
        C: BindingQueryContext + ?Sized,
    {
        let mut arguments = Vec::new();

        for argument in syntax.arguments() {
            let expression = self.bind_expression(binder, scope, Some(&argument.expression()))?;

            let name = argument
                .identifier_token()
                .and_then(|token| symbol_name(argument.source(), &token));

            arguments.push(BoundArgument::new(expression, name, argument.is_recovered()));
        }

        Ok(arguments)
    }

    fn bind_conversion<C>(
        &mut self,
        binder: &mut Binder<'_, C>,
        syntax: &ConversionOperationSyntax,
        origin: BoundNodeOrigin,
        operand: BoundExpressionId,
    ) -> BindingResult<BoundExpressionId, C::UpstreamError>
    where
        C: BindingQueryContext + ?Sized,
    {
        let recovered = syntax.is_recovered() || binder.expression_is_recovered(operand);
        let target_syntax = SyntaxAnchor::from_node(&syntax.type_expression());

        let expression = if recovered {
            BoundExpression::ErrorConversion(BoundErrorConversionExpression::new(
                origin,
                operand,
                target_syntax,
                None,
                self.error_type,
            ))
        } else {
            BoundExpression::Conversion(BoundConversionExpression::new(
                origin,
                operand,
                target_syntax,
                None,
                None,
                false,
            ))
        };

        self.push(binder, expression)
    }
}
