use bray_syntax::SyntaxKind;

use crate::{FormatterDecision, FormatterRule};

#[derive(Clone, Copy)]
pub(super) struct TokenSpacing {
    rule: FormatterRule,
    uses_space: bool,
}

impl TokenSpacing {
    pub(super) const fn rule(self) -> FormatterRule {
        self.rule
    }

    pub(super) const fn uses_space(self) -> bool {
        self.uses_space
    }
}

/// What the formatter keeps about the token it wrote last.
#[derive(Clone, Copy, Default)]
pub(super) struct PreviousToken {
    pub(super) kind: Option<SyntaxKind>,
    pub(super) operator_is_prefix: bool,
    pub(super) generic_delimiter: bool,
    pub(super) starts_list_entry: bool,
    pub(super) pattern_brace: bool,
    /// An `@` that starts a directive rather than a matrix multiplication.
    pub(super) directive_marker: bool,
    pub(super) closes_type_form_arguments: bool,
}

pub(super) fn token_spacing(
    previous: PreviousToken,
    current: SyntaxKind,
    current_operator_is_prefix: bool,
    current_is_generic_delimiter: bool,
) -> Option<TokenSpacing> {
    let PreviousToken {
        kind,
        operator_is_prefix: previous_operator_was_prefix,
        generic_delimiter: previous_was_generic_delimiter,
        directive_marker: previous_was_directive_marker,
        ..
    } = previous;

    let previous = kind?;

    // Outside a directive, `@` is the matrix multiplication operator.
    let previous_is_operator =
        is_operator(previous) || previous == SyntaxKind::AtToken && !previous_was_directive_marker;

    let generic = (current_is_generic_delimiter || previous_was_generic_delimiter).then_some(TokenSpacing {
        rule: FormatterRule::GenericDelimiterSpacing,
        // A prefix operator binds to what follows, so `<&T>` keeps the borrow next to the open angle.
        uses_space: !current_is_generic_delimiter && is_operator(current) && !current_operator_is_prefix,
    });

    let range = (previous == SyntaxKind::DotDotToken || current == SyntaxKind::DotDotToken).then_some(TokenSpacing {
        rule: FormatterRule::RangeSpacing,
        uses_space: previous == SyntaxKind::DotDotToken
            && matches!(current, SyntaxKind::PlusToken | SyntaxKind::MinusToken)
            || matches!(previous, SyntaxKind::SemicolonToken | SyntaxKind::CommaToken),
    });

    let leading_dot_pattern = current == SyntaxKind::DotToken
        && matches!(
            previous,
            SyntaxKind::CaseKeyword | SyntaxKind::LetKeyword | SyntaxKind::MatchesKeyword
        );

    let member = (previous == SyntaxKind::DotToken
        || matches!(current, SyntaxKind::DotToken | SyntaxKind::DotStarToken)
            && (can_end_expression(previous) || previous_was_generic_delimiter))
        .then_some(no_space(FormatterRule::MemberAccessSpacing));

    let directive = previous_was_directive_marker.then_some(no_space(FormatterRule::DirectiveMarkerSpacing));

    let previous_operator = (previous_is_operator && !leading_dot_pattern).then_some(TokenSpacing {
        rule: if previous_operator_was_prefix {
            FormatterRule::PrefixOperatorSpacing
        } else {
            FormatterRule::OperatorSpacing
        },
        uses_space: !previous_operator_was_prefix,
    });

    let uses_space =
        !current_operator_is_prefix || is_word(previous) || (previous_is_operator && !previous_operator_was_prefix);

    let current_operator = is_operator(current).then_some(TokenSpacing {
        rule: if current_operator_is_prefix && !uses_space {
            FormatterRule::PrefixOperatorSpacing
        } else {
            FormatterRule::OperatorSpacing
        },
        uses_space,
    });

    // A `.*` ends its operand like a closing delimiter, as in `slot.* as Int`.
    let word = (is_word(previous) || closes_delimiter(previous) || previous == SyntaxKind::DotStarToken)
        .then_some(space(FormatterRule::WordSpacing));

    [
        generic,
        range,
        member,
        directive,
        previous_operator,
        punctuation_spacing(previous, current),
        current_operator,
        word,
    ]
    .into_iter()
    .flatten()
    .reduce(|left, right| {
        if left.rule.preferred_for(right.rule, FormatterDecision::TokenSpacing) == left.rule {
            left
        } else {
            right
        }
    })
}

pub(super) fn is_operator(kind: SyntaxKind) -> bool {
    (kind.is_expression_operator() && !matches!(kind, SyntaxKind::AtToken | SyntaxKind::ColonToken))
        || matches!(kind, SyntaxKind::ArrowToken | SyntaxKind::DotDotToken)
}

pub(super) fn is_prefix_operator(operator: SyntaxKind, previous: SyntaxKind) -> bool {
    if matches!(operator, SyntaxKind::BangToken | SyntaxKind::TildeToken) {
        return true;
    }

    matches!(
        operator,
        SyntaxKind::PlusToken | SyntaxKind::MinusToken | SyntaxKind::StarToken | SyntaxKind::AmpersandToken
    ) && !can_end_expression(previous)
}

pub(super) fn is_generic_delimiter(kind: SyntaxKind, parent: Option<SyntaxKind>) -> bool {
    matches!(kind, SyntaxKind::LessToken | SyntaxKind::GreaterToken) && generic_list(parent)
}

pub(super) const fn comma_layout_rule(parent: Option<SyntaxKind>) -> Option<FormatterRule> {
    match parent {
        Some(SyntaxKind::StructConstructionBody) => Some(FormatterRule::StructConstructionLayout),
        Some(SyntaxKind::OverloadArmList) => Some(FormatterRule::OverloadArmLayout),
        _ => None,
    }
}

pub(super) const fn list_layout_rule(parent: Option<SyntaxKind>) -> Option<(FormatterRule, FormatterDecision)> {
    match parent {
        Some(
            SyntaxKind::DirectiveArgumentList
            | SyntaxKind::RequiresClause
            | SyntaxKind::EnsuresClause
            | SyntaxKind::ExecutesClause
            | SyntaxKind::WithClause
            | SyntaxKind::UsesClause
            | SyntaxKind::BorrowsClause
            | SyntaxKind::WritesClause
            | SyntaxKind::UnionVariantPayload
            | SyntaxKind::PredicateParameterList
            | SyntaxKind::ParameterList
            | SyntaxKind::ArgumentList
            | SyntaxKind::AssertionExpression
            | SyntaxKind::TypeFormConstructionExpression
            | SyntaxKind::TupleExpression
            | SyntaxKind::TypeExpression,
        ) => Some((
            FormatterRule::ParenthesizedListLayout,
            FormatterDecision::ParenthesizedListBreaks,
        )),
        Some(SyntaxKind::ArrayExpression | SyntaxKind::ElementIndexOperation | SyntaxKind::SliceIndexOperation) => {
            Some((FormatterRule::BracketedListLayout, FormatterDecision::BracketedListBreaks))
        }
        Some(SyntaxKind::GenericParameterList | SyntaxKind::GenericArgumentList | SyntaxKind::TypeFormArgumentList) => {
            Some((FormatterRule::GenericListLayout, FormatterDecision::GenericListBreaks))
        }
        _ => None,
    }
}

pub(super) const fn is_list_delimiter(kind: SyntaxKind, parent: Option<SyntaxKind>) -> bool {
    match list_layout_rule(parent) {
        Some((FormatterRule::ParenthesizedListLayout, _)) => {
            matches!(kind, SyntaxKind::OpenParenToken | SyntaxKind::CloseParenToken)
        }
        Some((FormatterRule::BracketedListLayout, _)) => {
            matches!(kind, SyntaxKind::OpenBracketToken | SyntaxKind::CloseBracketToken)
        }
        Some((FormatterRule::GenericListLayout, _)) => {
            matches!(kind, SyntaxKind::LessToken | SyntaxKind::GreaterToken)
        }
        _ => false,
    }
}

pub(super) fn semicolon_stays_inline(parent: Option<SyntaxKind>) -> bool {
    matches!(parent, Some(SyntaxKind::ArrayExpression | SyntaxKind::TypeExpression))
}

pub(super) fn is_directive(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::TargetDirective
            | SyntaxKind::TestDirective
            | SyntaxKind::LinkDirective
            | SyntaxKind::AbiDirective
            | SyntaxKind::SymbolDirective
            | SyntaxKind::EntrypointDirective
            | SyntaxKind::LayoutDirective
            | SyntaxKind::CopyDirective
            | SyntaxKind::TagDirective
            | SyntaxKind::ThreadLocalDirective
    )
}

pub(super) fn is_callable_declaration(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::FunctionDeclaration
            | SyntaxKind::TraitCallableMemberDeclaration
            | SyntaxKind::TypeCallableMemberDeclaration
            | SyntaxKind::TypeConstructorMemberDeclaration
            | SyntaxKind::FinalizerMemberDeclaration
            | SyntaxKind::DestructorMemberDeclaration
            | SyntaxKind::ScopeEnterMemberDeclaration
            | SyntaxKind::ScopeExitMemberDeclaration
            | SyntaxKind::TraitFinalizerRequirementDeclaration
            | SyntaxKind::TraitDestructorRequirementDeclaration
            | SyntaxKind::TraitScopeEnterRequirementDeclaration
            | SyntaxKind::TraitScopeExitRequirementDeclaration
    )
}

/// Whether a blank line in the source separates two members of a struct, union, trait or implementation body.
///
/// The author's blank lines group related members. Blank lines right after `{` and before `}` are not kept.
pub(super) fn separates_member_paragraph(
    current: SyntaxKind,
    previous: Option<SyntaxKind>,
    nodes: &[SyntaxKind],
    line_breaks: u8,
) -> bool {
    line_breaks >= 2
        && current != SyntaxKind::CloseBraceToken
        && matches!(previous, Some(SyntaxKind::SemicolonToken | SyntaxKind::CloseBraceToken))
        && nodes
            .iter()
            .rev()
            .copied()
            .find(|&kind| is_declaration_body(kind) || is_executable_body(kind))
            .is_some_and(is_declaration_body)
}

const fn is_declaration_body(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::StructBody | SyntaxKind::UnionBody | SyntaxKind::TraitBody | SyntaxKind::ImplementationBody
    )
}

const fn is_executable_body(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::BlockExpression
            | SyntaxKind::CallableBodyBlockExpression
            | SyntaxKind::MatchBody
            | SyntaxKind::StructConstructionBody
            | SyntaxKind::ModuleBody
            | SyntaxKind::SourceUnit
    )
}

pub(super) fn separation_rule(kind: SyntaxKind, parent: Option<SyntaxKind>) -> Option<FormatterRule> {
    if matches!(parent, Some(SyntaxKind::SourceUnit | SyntaxKind::ModuleBody)) {
        return is_module_declaration(kind).then_some(FormatterRule::ModuleItemSpacing);
    }

    is_separated_member(kind).then_some(FormatterRule::CallableMemberSpacing)
}

pub(super) fn leading_separation_rule(
    kind: SyntaxKind,
    parent: Option<SyntaxKind>,
    previous: Option<SyntaxKind>,
) -> Option<FormatterRule> {
    if matches!(parent, Some(SyntaxKind::SourceUnit | SyntaxKind::ModuleBody))
        && is_ordinary_module_declaration(kind)
        && previous == Some(SyntaxKind::SemicolonToken)
    {
        return Some(FormatterRule::ModuleItemSpacing);
    }

    is_separated_member(kind)
        .then_some(FormatterRule::CallableMemberSpacing)
        .filter(|_| previous == Some(SyntaxKind::SemicolonToken))
}

pub(super) fn is_line_comment(kind: SyntaxKind) -> bool {
    matches!(kind, SyntaxKind::LineCommentTrivia | SyntaxKind::DocumentationLineCommentTrivia)
}

fn punctuation_spacing(previous: SyntaxKind, current: SyntaxKind) -> Option<TokenSpacing> {
    match previous {
        // A trailing comma outside a list layout closes its delimiter directly, as in the pattern `(only,)`.
        SyntaxKind::CommaToken if matches!(current, SyntaxKind::CloseParenToken | SyntaxKind::CloseBracketToken) => {
            return Some(no_space(FormatterRule::CommaSpacing));
        }
        SyntaxKind::CommaToken => return Some(space(FormatterRule::CommaSpacing)),
        SyntaxKind::SemicolonToken => return Some(space(FormatterRule::SemicolonLayout)),
        SyntaxKind::ColonToken => return Some(space(FormatterRule::ColonSpacing)),
        _ => {}
    }

    match current {
        SyntaxKind::OpenParenToken
            if matches!(
                previous,
                SyntaxKind::LetKeyword
                    | SyntaxKind::OverloadKeyword
                    | SyntaxKind::ReturnKeyword
                    | SyntaxKind::YieldKeyword
                    | SyntaxKind::BreakKeyword
                    | SyntaxKind::IfKeyword
                    | SyntaxKind::WhileKeyword
                    | SyntaxKind::MatchKeyword
                    | SyntaxKind::CaseKeyword
                    | SyntaxKind::ForKeyword
                    | SyntaxKind::InKeyword
                    | SyntaxKind::MoveKeyword
                    | SyntaxKind::ConsumeKeyword
                    | SyntaxKind::AwaitKeyword
                    | SyntaxKind::TryKeyword
                    | SyntaxKind::CatchKeyword
                    | SyntaxKind::TrustedKeyword
            ) =>
        {
            Some(space(FormatterRule::WordSpacing))
        }
        SyntaxKind::OpenParenToken | SyntaxKind::CloseParenToken => {
            Some(no_space(FormatterRule::ParenthesizedListLayout))
        }
        // The storage policy in `box[S] T` belongs to the keyword. After every other keyword, a new type, pattern or
        // expression starts.
        SyntaxKind::OpenBracketToken
            if previous.is_keyword() && previous != SyntaxKind::BoxKeyword && !can_end_expression(previous) =>
        {
            Some(space(FormatterRule::WordSpacing))
        }
        SyntaxKind::OpenBracketToken | SyntaxKind::CloseBracketToken => {
            Some(no_space(FormatterRule::BracketedListLayout))
        }
        SyntaxKind::CommaToken => Some(no_space(FormatterRule::CommaSpacing)),
        SyntaxKind::SemicolonToken => Some(no_space(FormatterRule::SemicolonLayout)),
        SyntaxKind::ColonToken => Some(no_space(FormatterRule::ColonSpacing)),
        SyntaxKind::QuestionToken if matches!(previous, SyntaxKind::CaseKeyword | SyntaxKind::LetKeyword) => {
            Some(space(FormatterRule::WordSpacing))
        }
        // Prefix nullable patterns use their enclosing boundary's spacing.
        SyntaxKind::QuestionToken if can_end_expression(previous) => Some(no_space(FormatterRule::MemberAccessSpacing)),
        _ => match previous {
            SyntaxKind::OpenParenToken => Some(no_space(FormatterRule::ParenthesizedListLayout)),
            SyntaxKind::OpenBracketToken => Some(no_space(FormatterRule::BracketedListLayout)),
            _ => None,
        },
    }
}

const fn no_space(rule: FormatterRule) -> TokenSpacing {
    TokenSpacing { rule, uses_space: false }
}

const fn space(rule: FormatterRule) -> TokenSpacing {
    TokenSpacing { rule, uses_space: true }
}

const fn generic_list(parent: Option<SyntaxKind>) -> bool {
    matches!(
        parent,
        Some(SyntaxKind::GenericParameterList | SyntaxKind::GenericArgumentList | SyntaxKind::TypeFormArgumentList)
    )
}

fn is_word(kind: SyntaxKind) -> bool {
    kind.is_keyword()
        || kind.is_literal()
        || matches!(
            kind,
            SyntaxKind::IdentifierToken | SyntaxKind::TupleElementIndexToken | SyntaxKind::UnderscoreToken
        )
}

fn closes_delimiter(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::CloseParenToken | SyntaxKind::CloseBracketToken | SyntaxKind::CloseBraceToken
    )
}

fn can_end_expression(kind: SyntaxKind) -> bool {
    kind.is_literal()
        || matches!(
            kind,
            SyntaxKind::IdentifierToken
                | SyntaxKind::TupleElementIndexToken
                | SyntaxKind::TrueKeyword
                | SyntaxKind::FalseKeyword
                | SyntaxKind::NoneKeyword
                | SyntaxKind::SelfValueKeyword
                | SyntaxKind::SelfTypeKeyword
                | SyntaxKind::UnitKeyword
        )
        || closes_delimiter(kind)
        || matches!(kind, SyntaxKind::QuestionToken | SyntaxKind::DotStarToken)
}

fn is_module_declaration(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::SourceUnitModuleDeclaration
            | SyntaxKind::BlockModuleDeclaration
            | SyntaxKind::ConstantDeclaration
            | SyntaxKind::StaticDeclaration
            | SyntaxKind::FunctionDeclaration
            | SyntaxKind::PredicateDeclaration
            | SyntaxKind::CallableContractDeclaration
            | SyntaxKind::CallableOverloadDeclaration
            | SyntaxKind::ImplementationOverloadDeclaration
            | SyntaxKind::StructDeclaration
            | SyntaxKind::UnionDeclaration
            | SyntaxKind::TraitDeclaration
            | SyntaxKind::InherentImplementationDeclaration
            | SyntaxKind::UnnamedTraitImplementationDeclaration
            | SyntaxKind::NamedTraitImplementationDeclaration
    )
}

fn is_ordinary_module_declaration(kind: SyntaxKind) -> bool {
    is_module_declaration(kind)
        && !matches!(
            kind,
            SyntaxKind::SourceUnitModuleDeclaration | SyntaxKind::BlockModuleDeclaration
        )
}

fn is_separated_member(kind: SyntaxKind) -> bool {
    (is_callable_declaration(kind) && kind != SyntaxKind::FunctionDeclaration)
        || kind == SyntaxKind::CallableOverloadDeclaration
}
