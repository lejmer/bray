use bray_declarations::SyntaxAnchor;
use bray_symbols::{DirectiveKind, DirectiveSurface, DirectiveTemplate, SymbolName};
use bray_syntax::ExpressionSyntax;

use super::Compilation;

pub(super) fn first_directive(directives: &DirectiveSurface, kind: DirectiveKind) -> Option<&DirectiveTemplate> {
    directives.directives().iter().find(|directive| directive.kind() == kind)
}

pub(super) fn directives_of_kind(directives: &DirectiveSurface, kind: DirectiveKind) -> Vec<DirectiveTemplate> {
    directives
        .directives()
        .iter()
        .filter(|directive| directive.kind() == kind)
        .cloned()
        .collect()
}

pub(super) fn bare_directive_argument_name(compilation: &Compilation, anchor: SyntaxAnchor) -> Option<SymbolName> {
    let expression = anchor.find_descendant::<ExpressionSyntax>(|anchor| compilation.syntax(anchor))?;
    let access = expression.primary_expression()?.access_expression()?;
    let identifier = access.identifier_token()?;

    if identifier.range() != expression.range() {
        return None;
    }

    identifier
        .text(compilation.anchor_source(anchor).text())
        .and_then(SymbolName::try_new)
}
