//! What the syntax around a unit declares. A constant expression and a lambda are units of their own, so the scopes of
//! the body around them aren't scopes of theirs.

use bray_declarations::SyntaxAnchor;
use bray_source::{SourceSpan, TextRange};
use bray_symbols::{CallableSymbolId, LocalScopeId, SymbolOrdinal};
use bray_syntax::{
    BlockExpressionSyntax, BlockItemSyntax, ParameterSyntax, SourceSyntaxNode, SyntaxKind, SyntaxNodeView, SyntaxToken,
    SyntaxWalkControl, SyntaxWalkEvent, walk_direct_child_nodes, walk_syntax_node,
};

use super::pattern::binding_token;
use super::symbol_name;
use crate::BindingQueryContext;
use crate::binder::Binder;
use crate::lookup::{NameReference, runtime_value_diagnostic};
use crate::unit::BoundUnitConstructionError;

impl<C> Binder<'_, C>
where
    C: BindingQueryContext + ?Sized,
{
    /// Makes the constants visible that the blocks around `position` declare before it. A constant has the same value
    /// for every use in its scope, so a unit inside that scope can use it too.
    pub(crate) fn push_enclosing_constants(
        &mut self,
        scope: LocalScopeId,
        position: SyntaxAnchor,
    ) -> Result<(), BoundUnitConstructionError> {
        let mut constants = Vec::new();

        self.walk_enclosing_declaration(position, |node| {
            if !encloses(node.full_range(), position.full_range()) {
                return SyntaxWalkControl::SkipChildren;
            }

            if let Some(block) = node.cast::<BlockExpressionSyntax>() {
                constants.extend(
                    block
                        .block_items()
                        .filter_map(|item| item.constant_declaration())
                        .filter(|constant| constant.full_range().end() <= position.full_range().start()),
                );
            }

            SyntaxWalkControl::Continue
        });

        for constant in constants {
            let Some(name) = symbol_name(constant.source(), &constant.identifier_token()) else {
                continue;
            };

            // The unit that holds the block reports a name that is taken already.
            if !self.unit().local_symbols_named(scope, name.as_str()).is_empty() {
                continue;
            }

            let symbol = self.unit_mut().push_constant(
                scope,
                name,
                [SyntaxAnchor::from_node(&constant)],
                Some(SymbolOrdinal::new(0)),
                constant.is_recovered(),
            )?;

            self.unit_mut().activate_local(scope, symbol);
        }

        Ok(())
    }

    /// Reports a name that the constant expression in this unit can't read, because it names a parameter or a local of
    /// the body around it. Returns false when nothing around the expression declares such a name.
    pub(crate) fn report_runtime_value(&mut self, source: &bray_source::SourceSnapshot, token: &SyntaxToken) -> bool {
        if self.unit().key().kind() != bray_bound_tree::BoundUnitKind::EmbeddedConstant {
            return false;
        }

        let Some(name) = symbol_name(source, token) else {
            return false;
        };

        let declaration = if token.kind() == SyntaxKind::SelfValueKeyword {
            if !self.owner_has_receiver() {
                return false;
            }

            None
        } else {
            let Some(declaration) = self.enclosing_runtime_name(name.as_str()) else {
                return false;
            };

            Some(declaration)
        };

        let reference = NameReference::new(name.as_str(), source, token.range());

        self.add_diagnostic(runtime_value_diagnostic(&reference, declaration));

        true
    }

    fn owner_has_receiver(&self) -> bool {
        let symbols = self.binding_context().symbols();

        symbols
            .symbol_for_key(self.unit().key().declared_owner())
            .and_then(CallableSymbolId::try_from_any)
            .and_then(|callable| symbols.callable_parameters_and_receiver(callable))
            .is_some_and(|(_, receiver)| receiver.is_some())
    }

    /// Finds the parameter or the local with this name whose scope holds this unit.
    fn enclosing_runtime_name(&self, name: &str) -> Option<SourceSpan> {
        let position = self.unit().key().source().syntax();
        let mut declaration = None;
        let mut out_of_scope = Vec::<TextRange>::new();

        self.walk_enclosing_declaration(position, |node| {
            let range = node.full_range();

            if encloses(range, position.full_range()) {
                out_of_scope.extend(ended_scope(node, position));

                return SyntaxWalkControl::Continue;
            }

            if range.end() > position.full_range().start()
                || out_of_scope.iter().any(|ended| ended.contains_range(range))
            {
                return SyntaxWalkControl::SkipChildren;
            }

            let mut find = |node: SyntaxNodeView<'_>| {
                let token = match node.cast::<ParameterSyntax>() {
                    Some(parameter) => Some(parameter.identifier_token()),
                    None => binding_token(node),
                };

                if let Some(token) = token.filter(|token| token.text(node.source().text()) == Some(name)) {
                    declaration = Some(SourceSpan::new(node.source().source_id(), token.range()));

                    return SyntaxWalkControl::Stop;
                }

                SyntaxWalkControl::Continue
            };

            // A block before the position shares only its declarations, and no longer the scopes inside them.
            if let Some(item) = node.cast::<BlockItemSyntax>() {
                let pattern = item
                    .local_binding_declaration()
                    .map(|declaration| declaration.irrefutable_pattern());

                if let Some(pattern) = pattern {
                    walk_syntax_node(&pattern, |event| match event {
                        SyntaxWalkEvent::EnterNode(node) => find(node),
                        _ => SyntaxWalkControl::Continue,
                    });
                }

                return SyntaxWalkControl::SkipChildren;
            }

            if node.kind().is_block_shaped_expression()
                || matches!(
                    node.kind(),
                    SyntaxKind::MatchArm | SyntaxKind::LambdaExpression | SyntaxKind::GeneralGeneratorExpression
                )
            {
                return SyntaxWalkControl::SkipChildren;
            }

            find(node)
        });

        declaration
    }

    /// Walks the declaration that owns this unit, when `position` lies in its source.
    fn walk_enclosing_declaration(
        &self,
        position: SyntaxAnchor,
        mut visit: impl FnMut(SyntaxNodeView<'_>) -> SyntaxWalkControl,
    ) {
        let context = self.binding_context();

        let declaration = context
            .symbols()
            .symbol_for_key(self.unit().key().declared_owner())
            .and_then(|owner| {
                // The provider of a default value has the syntax of the declaration that it belongs to.
                let declared = context.symbols().runtime_default_subject(owner).unwrap_or(owner);

                context.symbols().declaration_syntax_anchor(declared)
            })
            .filter(|declaration| declaration.source_id() == position.source_id())
            .and_then(|declaration| {
                context.syntax().find_node(
                    declaration.source_id(),
                    declaration.syntax_kind(),
                    declaration.full_range(),
                    declaration.is_recovered(),
                )
            });

        let Some(declaration) = declaration else {
            return;
        };

        walk_syntax_node(&declaration, |event| match event {
            SyntaxWalkEvent::EnterNode(node) => visit(node),
            _ => SyntaxWalkControl::Continue,
        });
    }
}

/// Returns the part of a branch or a loop whose names have left scope at `position`, because `position` lies in the
/// `else` after its body.
fn ended_scope(node: SyntaxNodeView<'_>, position: SyntaxAnchor) -> Option<TextRange> {
    let mut body = None;

    walk_direct_child_nodes(&node, |child| {
        if child.kind() == SyntaxKind::BlockExpression {
            body = Some(child.full_range());

            return SyntaxWalkControl::Stop;
        }

        SyntaxWalkControl::Continue
    });

    let start = node.full_range().start();

    body.filter(|body| body.end() <= position.full_range().start())
        .map(|body| TextRange::new(start, body.end()))
}

fn encloses(outer: TextRange, inner: TextRange) -> bool {
    outer != inner && outer.contains_range(inner)
}
