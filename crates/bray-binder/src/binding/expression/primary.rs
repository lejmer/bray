use bray_bound_tree::{
    BoundAnonymousCallableExpression, BoundBlockExpression, BoundExpression, BoundExpressionId, BoundNameExpression,
    BoundPatternReferenceExpression, BoundStructuredExpressionKind, BoundUnqualifiedVariantExpression,
    BoundUnresolvedReferenceExpression,
};
use bray_symbols::{LocalScopeId, SymbolName};
use bray_syntax::{
    AccessExpressionSyntax, ArrayExpressionSyntax, AwaitExpressionSyntax, ConditionalExpressionSyntax,
    ForExpressionSyntax, GeneralGeneratorExpressionSyntax, LambdaExpressionSyntax, LeadingDotVariantExpressionSyntax,
    LiteralExpressionSyntax, MatchExpressionSyntax, PrimaryExpressionSyntax, SourceSyntaxNode, SyntaxKind,
    SyntaxNodeView, SyntaxWalkControl, TypeExpressionSyntax, WhileExpressionSyntax, WithExpressionSyntax,
    walk_direct_child_nodes,
};

use super::super::{BindingError, BindingResult};
use super::ExpressionBinder;
use super::core::UnresolvedNameBinding;
use super::support::{ReferenceResolution, classify_reference_result, structured_kind};
use crate::BindingQueryContext;
use crate::binder::Binder;
use crate::lookup::{NameAccess, ResolvedValueName};

impl ExpressionBinder {
    pub(crate) fn bind_type_expression_value<C>(
        &mut self,
        binder: &mut Binder<'_, C>,
        scope: LocalScopeId,
        syntax: &TypeExpressionSyntax,
    ) -> BindingResult<BoundExpressionId, C::UpstreamError>
    where
        C: BindingQueryContext + ?Sized,
    {
        let Some(path) = syntax.path() else {
            if !syntax.is_recovered() {
                binder.add_diagnostic(crate::binding::type_expression::constant_argument_diagnostic(syntax));
            }

            return self.push_error(binder, Some(syntax));
        };

        let access = self.path_context.access();
        let context = self.path_context_for(scope, access);

        if let Some(root) = path.identifier_tokens().next()
            && matches!(
                binder.lookup_reference_identifier(context, path.source(), root.clone())?,
                bray_symbols::MemberLookupResult::NotFound
            )
            && binder.report_runtime_value(path.source(), &root)
        {
            return self.push_error(binder, Some(syntax));
        }

        let result = binder.bind_value_path(context, &path)?;

        let resolution = classify_reference_result(result.map(ResolvedValueName::into_name, |candidate| candidate));

        match resolution {
            ReferenceResolution::Resolved(target) => {
                let origin = binder.source_origin(syntax);

                self.push_resolved_reference(binder, origin, syntax.is_recovered(), target, access)
            }
            ReferenceResolution::Unresolved(kind, candidates) => self.push(
                binder,
                BoundExpression::UnresolvedReference(BoundUnresolvedReferenceExpression::new(
                    binder.source_origin(syntax),
                    kind,
                    candidates,
                    self.error_type,
                )),
            ),
        }
    }

    fn check_access_dependency<C>(
        &self,
        binder: &mut Binder<'_, C>,
        context: crate::lookup::PathBindingContext,
        syntax: &AccessExpressionSyntax,
        current: BoundExpressionId,
        route_tokens: &[bray_syntax::SyntaxToken],
    ) -> bool
    where
        C: BindingQueryContext + ?Sized,
    {
        let Some(module) = context.module() else {
            return true;
        };

        let Some(BoundExpression::Name(name)) = binder.unit_view().expression(current) else {
            return true;
        };

        let bray_bound_tree::BoundReferenceTarget::Surface(namespace) = name.target() else {
            return true;
        };

        let components = route_tokens
            .iter()
            .filter_map(|token| token.text(syntax.source().text()))
            .collect::<Vec<_>>();

        let lookup = bray_symbols::MemberLookupResult::Found(crate::lookup::ResolvedName::Surface(namespace));

        if crate::lookup::lookup_dependency_declared(
            binder.binding_context().symbols(),
            binder.binding_context().declarations(),
            module,
            &components,
            &lookup,
        ) {
            return true;
        }

        let reference = crate::lookup::NameReference::new(components.join("."), syntax.source(), syntax.range());

        binder.add_diagnostic(
            crate::lookup::lookup_diagnostic(
                &reference,
                bray_diagnostics::DiagnosticNameKind::Module,
                &bray_symbols::MemberLookupResult::<crate::lookup::ResolvedName>::UndeclaredDependency,
            )
            .expect("undeclared dependency produces a diagnostic"),
        );

        false
    }

    pub(super) fn bind_primary<C>(
        &mut self,
        binder: &mut Binder<'_, C>,
        scope: LocalScopeId,
        syntax: &PrimaryExpressionSyntax,
    ) -> BindingResult<BoundExpressionId, C::UpstreamError>
    where
        C: BindingQueryContext + ?Sized,
    {
        if let Some(access) = syntax.access_expression() {
            let head = self.bind_access(binder, scope, &access)?;

            return match syntax.struct_construction_body() {
                Some(body) => self.bind_struct_construction(binder, scope, &body, Some(head)),
                None => Ok(head),
            };
        }

        if let Some(body) = syntax.struct_construction_body() {
            return self.bind_struct_construction(binder, scope, &body, None);
        }

        if let Some(block) = syntax.block_expression() {
            if !block.is_recovered() && block.block_items().next().is_none() {
                return self.bind_empty_braces(binder, &block);
            }

            let block_id = binder.bind_block(scope, &block, self)?;
            let recovered = block.is_recovered();

            return self.push(
                binder,
                BoundExpression::Block(BoundBlockExpression::new(
                    binder.source_origin(&block),
                    block_id,
                    None,
                    recovered,
                )),
            );
        }

        let mut result = None;

        walk_direct_child_nodes(syntax, |root| {
            result = Some(self.bind_primary_node(binder, scope, root, syntax));

            SyntaxWalkControl::Stop
        });

        match result {
            Some(result) => result,
            None => self.push_error(binder, Some(syntax)),
        }
    }

    fn bind_primary_node<C>(
        &mut self,
        binder: &mut Binder<'_, C>,
        scope: LocalScopeId,
        root: SyntaxNodeView<'_>,
        recovery_origin: &PrimaryExpressionSyntax,
    ) -> BindingResult<BoundExpressionId, C::UpstreamError>
    where
        C: BindingQueryContext + ?Sized,
    {
        if matches!(
            root.kind(),
            SyntaxKind::YieldExpression
                | SyntaxKind::ReturnExpression
                | SyntaxKind::BreakExpression
                | SyntaxKind::ContinueExpression
        ) {
            return self.bind_control_transfer(binder, scope, root);
        }

        if root.kind() == SyntaxKind::GeneralGeneratorExpression {
            let Some(generator) = root.cast::<GeneralGeneratorExpressionSyntax>() else {
                return self.push_error(binder, Some(recovery_origin));
            };

            return self.bind_generator_region(
                binder,
                scope,
                &generator,
                &generator.generator_iteration_expression(),
                BoundStructuredExpressionKind::GeneralGenerator,
            );
        }

        if let Some(expression) = root.cast::<ConditionalExpressionSyntax>() {
            return self.bind_conditional(binder, scope, &expression);
        }

        if let Some(expression) = root.cast::<WhileExpressionSyntax>() {
            return self.bind_while(binder, scope, &expression);
        }

        if root.kind() == SyntaxKind::ForExpression {
            let Some(expression) = root.cast::<ForExpressionSyntax>() else {
                return self.push_error(binder, Some(recovery_origin));
            };

            return self.bind_for_expression(binder, scope, &expression);
        }

        if root.kind() == SyntaxKind::WithExpression {
            let Some(expression) = root.cast::<WithExpressionSyntax>() else {
                return self.push_error(binder, Some(recovery_origin));
            };

            return self.bind_with_expression(binder, scope, &expression);
        }

        if root.kind() == SyntaxKind::AwaitExpression {
            let Some(await_expression) = root.cast::<AwaitExpressionSyntax>() else {
                return self.push_error(binder, Some(recovery_origin));
            };

            return self.bind_await(binder, scope, &await_expression);
        }

        if root.kind() == SyntaxKind::MatchExpression {
            let Some(expression) = root.cast::<MatchExpressionSyntax>() else {
                return self.push_error(binder, Some(recovery_origin));
            };

            return self.bind_match_expression(binder, scope, &expression);
        }

        if root.kind() == SyntaxKind::LambdaExpression {
            let Some(lambda) = root.cast::<LambdaExpressionSyntax>() else {
                return self.push_error(binder, Some(recovery_origin));
            };

            let unit = binder.bind_anonymous_callable_reference(&lambda)?;

            return self.push(
                binder,
                BoundExpression::AnonymousCallable(BoundAnonymousCallableExpression::new(
                    binder.source_origin(&lambda),
                    unit,
                    None,
                    lambda.is_recovered(),
                )),
            );
        }

        if root.kind() == SyntaxKind::LeadingDotVariantExpression {
            let Some(variant) = root.cast::<LeadingDotVariantExpressionSyntax>() else {
                return self.push_error(binder, Some(recovery_origin));
            };

            return self.bind_leading_dot_variant(binder, &variant);
        }

        if root.kind() == SyntaxKind::GroupedExpression {
            return self.bind_first_descendant_expression(binder, scope, root, recovery_origin);
        }

        if let Some(construction) = root.cast::<bray_syntax::TypeFormConstructionExpressionSyntax>() {
            return self.bind_box_construction(binder, scope, &construction);
        }

        if root.kind() == SyntaxKind::LiteralExpression {
            let Some(literal) = root.cast::<LiteralExpressionSyntax>() else {
                return self.push_error(binder, Some(recovery_origin));
            };

            return self.bind_literal(binder, &literal);
        }

        if root.kind() == SyntaxKind::ArrayExpression {
            let Some(array) = root.cast::<ArrayExpressionSyntax>() else {
                return self.push_error(binder, Some(recovery_origin));
            };

            if let Some(iteration) = array.generator_iteration_expressions().next() {
                return self.bind_generator_region(
                    binder,
                    scope,
                    &array,
                    &iteration,
                    BoundStructuredExpressionKind::ArrayGenerator,
                );
            }

            let kind = if array.semicolon_token().is_some() {
                BoundStructuredExpressionKind::RepeatedArray
            } else {
                BoundStructuredExpressionKind::Array
            };

            return self.bind_structured(binder, scope, root, kind);
        }

        let Some(kind) = structured_kind(root.kind()) else {
            return self.push_error(binder, Some(recovery_origin));
        };

        self.bind_structured(binder, scope, root, kind)
    }

    pub(in crate::binding::expression) fn bind_access<C>(
        &mut self,
        binder: &mut Binder<'_, C>,
        scope: LocalScopeId,
        syntax: &AccessExpressionSyntax,
    ) -> BindingResult<BoundExpressionId, C::UpstreamError>
    where
        C: BindingQueryContext + ?Sized,
    {
        self.bind_access_with_access(binder, scope, syntax, self.path_context.access())
    }

    fn bind_access_with_access<C>(
        &mut self,
        binder: &mut Binder<'_, C>,
        scope: LocalScopeId,
        syntax: &AccessExpressionSyntax,
        access: NameAccess,
    ) -> BindingResult<BoundExpressionId, C::UpstreamError>
    where
        C: BindingQueryContext + ?Sized,
    {
        let old_input = self.bind_old_input(binder, scope, syntax, access)?;

        if let Some(input) = old_input
            && binder.expression_is_recovered(input)
        {
            return Ok(input);
        }

        // `old` belongs to the input that it names, so it has no root of its own to look up.
        let root_token = match old_input {
            Some(_) => None,
            None => syntax.identifier_token().or_else(|| syntax.self_token()),
        };

        let route_tokens = crate::lookup::access_path_tokens(syntax);

        let context = self.path_context_for(scope, access);

        let route = if let Some(token) = root_token.as_ref() {
            let root = binder.lookup_reference_identifier(context, syntax.source(), token.clone())?;

            if matches!(root, bray_symbols::MemberLookupResult::NotFound) {
                binder.lookup_module_route(context, syntax.source(), route_tokens.iter().cloned())?
            } else {
                None
            }
        } else {
            None
        };

        let mut lookup_access = route.as_ref().map_or(access, |(_, _, access)| *access);
        let route_length = route.as_ref().map(|(_, length, _)| *length);

        let mut current = match (route, root_token) {
            _ if let Some(input) = old_input => input,
            (Some((lookup, _, _)), _) => match lookup.result {
                bray_symbols::MemberLookupResult::Found(crate::lookup::ResolvedName::Surface(
                    bray_symbols::AnySymbolId::Module(module),
                )) => {
                    let origin = binder.source_origin(syntax);

                    self.push_resolved_reference(
                        binder,
                        origin,
                        syntax.is_recovered(),
                        bray_bound_tree::BoundReferenceTarget::Surface(module.into()),
                        access,
                    )?
                }
                bray_symbols::MemberLookupResult::Found(actual) => {
                    panic!("module route resolved a non-module reference: {actual:?}");
                }
                result => {
                    if let Some(reference) = lookup.reference
                        && let Some(diagnostic) = crate::lookup::lookup_diagnostic(
                            &reference,
                            bray_diagnostics::DiagnosticNameKind::Module,
                            &result,
                        )
                    {
                        binder.add_diagnostic(diagnostic);
                    }

                    self.push_error(binder, Some(syntax))?
                }
            },
            (None, Some(token)) => self.bind_root_reference(binder, scope, syntax, token, access)?,
            (None, None) => match syntax.access_expressions().next() {
                Some(nested) => {
                    let nested_access = if syntax.internal_token().is_some() {
                        NameAccess::Internal
                    } else {
                        access
                    };

                    self.bind_access_with_access(binder, scope, &nested, nested_access)?
                }
                None => self.push_error(binder, Some(syntax))?,
            },
        };

        if route_length.is_none()
            && access == NameAccess::Local
            && matches!(
                binder.unit_view().expression(current),
                Some(BoundExpression::Name(name))
                    if matches!(name.target(), bray_bound_tree::BoundReferenceTarget::Surface(
                        bray_symbols::AnySymbolId::Module(module)
                    ) if binder.binding_context().symbols().symbol_origin(module.into())
                        == Some(bray_symbols::SymbolOrigin::Source))
            )
            && binder.binding_context().imported_symbols()?.is_some()
        {
            let components = route_tokens
                .iter()
                .filter_map(|token| token.text(syntax.source().text()))
                .collect::<Vec<_>>();

            if let Some(module) = context.module()
                && crate::lookup::module_using_access(
                    binder.binding_context().symbols(),
                    binder.binding_context().declarations(),
                    module,
                    &components,
                )
                .is_some_and(|(_, internal)| internal)
            {
                lookup_access = NameAccess::Internal;
            }
        }

        if !self.check_access_dependency(binder, context, syntax, current, &route_tokens) {
            return self.push_error(binder, Some(syntax));
        }

        let mut failure = None;
        let mut member_index = 0_usize;

        walk_direct_child_nodes(syntax, |operation| {
            let result = match operation.kind() {
                SyntaxKind::MemberAccessOperation => {
                    member_index += 1;

                    if route_length.is_some_and(|length| member_index < length)
                        || (old_input.is_some() && member_index == 1)
                    {
                        return SyntaxWalkControl::Continue;
                    }

                    let Some(member) = operation.cast::<bray_syntax::MemberAccessOperationSyntax>() else {
                        failure = Some(BindingError::UnsupportedSyntax);

                        return SyntaxWalkControl::Stop;
                    };

                    let origin = binder.postfix_origin(syntax, &member);

                    self.bind_member_access(binder, &member, origin, current, lookup_access, access)
                }
                SyntaxKind::TargetSelectionOperation => {
                    let target = operation
                        .cast::<bray_syntax::TargetSelectionOperationSyntax>()
                        .expect("a target selection operation node casts to its syntax");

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

    fn bind_root_reference<C>(
        &mut self,
        binder: &mut Binder<'_, C>,
        scope: LocalScopeId,
        syntax: &AccessExpressionSyntax,
        token: bray_syntax::SyntaxToken,
        access: NameAccess,
    ) -> BindingResult<BoundExpressionId, C::UpstreamError>
    where
        C: BindingQueryContext + ?Sized,
    {
        let name = token.text(syntax.source().text()).and_then(SymbolName::try_new);

        // The root name is recovered only when its own token is. Recovery later in the access, such as a
        // missing member name, belongs to the member access that follows.
        let is_recovered = token.is_missing();

        let context = self.path_context_for(scope, access);

        let contextual_pattern = match name.as_ref() {
            Some(name) => binder.contextual_pattern_binding(scope, name.as_str())?,
            None => None,
        };

        if let Some((binding, pattern)) = contextual_pattern {
            let Some(name) = name else {
                return self.push_error(binder, Some(syntax));
            };

            let resolution =
                classify_reference_result(binder.lookup_reference_identifier(context, syntax.source(), token)?);

            return match resolution {
                ReferenceResolution::Unresolved(kind, candidates) => self.push(
                    binder,
                    BoundExpression::PatternReference(BoundPatternReferenceExpression::new(
                        binder.source_origin(syntax),
                        pattern,
                        binding,
                        name,
                        kind,
                        candidates,
                        is_recovered,
                    )),
                ),
                ReferenceResolution::Resolved(target) => {
                    let origin = binder.source_origin(syntax);

                    self.push_resolved_reference(binder, origin, is_recovered, target, access)
                }
            };
        }

        let result = binder.bind_contextual_variant_identifier(context, syntax.source(), token.clone())?;

        if matches!(result, bray_symbols::MemberLookupResult::NotFound) {
            if binder.report_runtime_value(syntax.source(), &token) {
                return self.push_error(binder, Some(syntax));
            }

            if self.unresolved_names == UnresolvedNameBinding::Diagnostic {
                binder.bind_reference_identifier(context, syntax.source(), token)?;
            }
        }

        let resolution = classify_reference_result(result);

        match resolution {
            ReferenceResolution::Resolved(target) => {
                let origin = binder.source_origin(syntax);

                self.push_resolved_reference(binder, origin, is_recovered, target, access)
            }
            ReferenceResolution::Unresolved(bray_bound_tree::BoundUnresolvedReferenceKind::NotFound, _)
                if name.is_some() && self.unresolved_names == UnresolvedNameBinding::ContextualVariant =>
            {
                let Some(name) = name else {
                    return self.push_error(binder, Some(syntax));
                };

                self.push(
                    binder,
                    BoundExpression::UnqualifiedVariant(BoundUnqualifiedVariantExpression::new(
                        binder.source_origin(syntax),
                        name,
                        None,
                        is_recovered,
                    )),
                )
            }
            ReferenceResolution::Unresolved(kind, candidates) => self.push(
                binder,
                BoundExpression::UnresolvedReference(BoundUnresolvedReferenceExpression::new(
                    binder.source_origin(syntax),
                    kind,
                    candidates,
                    self.error_type,
                )),
            ),
        }
    }

    pub(in crate::binding::expression) fn push_resolved_reference<C>(
        &mut self,
        binder: &mut Binder<'_, C>,
        origin: bray_bound_tree::BoundNodeOrigin,
        is_recovered: bool,
        target: bray_bound_tree::BoundReferenceTarget,
        access: NameAccess,
    ) -> BindingResult<BoundExpressionId, C::UpstreamError>
    where
        C: BindingQueryContext + ?Sized,
    {
        let ty = binder.value_type(target);

        self.push(
            binder,
            BoundExpression::Name(BoundNameExpression::new(origin, target, ty, is_recovered, access)),
        )
    }
}
