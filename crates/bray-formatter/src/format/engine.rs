use bray_parser::{SourceUnitSyntaxResult, parse_source_unit};
use bray_source::{
    SourceIdentity, SourceLoadError, SourceLoader, SourceOrigin, SourceSnapshot, SourceVersion, leading_utf8_bom_len,
};
use bray_syntax::{
    SourceSyntaxNode, SyntaxKind, SyntaxNodeView, SyntaxText, SyntaxToken, SyntaxTrivia, SyntaxWalkControl,
    SyntaxWalkEvent, walk_source_unit,
};

use super::block::BlockParagraphs;
use super::context::{
    comma_layout_rule, is_directive, is_generic_delimiter, is_line_comment, is_list_delimiter, is_operator,
    is_prefix_operator, leading_separation_rule, list_layout_rule, semicolon_stays_inline, separates_member_paragraph, separation_rule,
    token_spacing,
};
use super::header::Headers;
use super::line_ending;
use super::model::{FormatTextError, FormattedSource, SourceSyntaxErrors};
use super::rewrite::simplify_nested_conditionals;
use super::syntax::{
    braced_body_is_empty, compact_match_arm_body_is_empty, is_close_delimiter, is_declaration_clause_keyword,
    is_open_delimiter,
};
use super::writer::FormatWriter;
use crate::{FormatterConfiguration, FormatterDecision, FormatterRule};

/// Parses and formats one UTF-8 Bray source text.
///
/// Source with syntax errors is left unformatted and reported with the
/// parser's diagnostics.
pub fn format_text(
    source_text: &str,
    configuration: &FormatterConfiguration,
) -> Result<FormattedSource, FormatTextError> {
    let has_byte_order_mark = leading_utf8_bom_len(source_text.as_bytes()) > 0;
    let mut loader = SourceLoader::new();

    let snapshot = loader
        .load_snapshot(
            SourceIdentity::new(0),
            SourceOrigin::virtual_source("formatter"),
            SourceVersion::new(0),
            source_text,
        )
        .map_err(|error| match error {
            SourceLoadError::TextTooLarge(error) => FormatTextError::SourceTooLarge(error),
            SourceLoadError::InvalidUtf8(_) => {
                unreachable!("owned UTF-8 formatter text cannot fail UTF-8 validation")
            }
            SourceLoadError::TooManySources { .. } => {
                unreachable!("a fresh formatter source loader must accept its first source")
            }
        })?;

    let formatted = format_snapshot(&snapshot, configuration).map_err(FormatTextError::SyntaxErrors)?;

    Ok(if has_byte_order_mark {
        formatted.with_leading_byte_order_mark()
    } else {
        formatted
    })
}

pub(crate) fn format_snapshot(
    snapshot: &SourceSnapshot,
    configuration: &FormatterConfiguration,
) -> Result<FormattedSource, SourceSyntaxErrors> {
    format_source_unit(&parse_source_unit(snapshot), configuration)
}

/// Formats one parsed Bray source unit.
///
/// Token spellings, comments, and skipped recovery nodes are copied from the
/// owning source snapshot. A source unit containing recovery is left
/// unformatted so whitespace edits cannot move its recovery boundaries. It is
/// reported with the parser's diagnostics.
pub fn format_source_unit(
    parsed: &SourceUnitSyntaxResult,
    configuration: &FormatterConfiguration,
) -> Result<FormattedSource, SourceSyntaxErrors> {
    let source_unit = parsed.source_unit();

    if source_unit.is_recovered() {
        return Err(SourceSyntaxErrors::new(
            source_unit.source().clone(),
            parsed.diagnostics().clone(),
        ));
    }

    let source_text = source_unit.source().text();

    if configuration.is_enabled(FormatterRule::SimplifyNestedIf)
        && let Some(rewritten) = simplify_nested_conditionals(source_unit)
    {
        let configuration = (*configuration).with_rule(FormatterRule::SimplifyNestedIf, false);

        let formatted = format_text(&rewritten, &configuration)
            .unwrap_or_else(|error| panic!("a formatter rewrite of valid source must stay formattable: {error:?}"));

        let changed = formatted.text() != source_text;

        return Ok(FormattedSource { text: formatted.into_text(), changed });
    }

    let line_ending = if configuration.is_enabled(FormatterRule::LineEndingStyle) {
        line_ending::detect(source_text)
    } else {
        "\n"
    };

    let mut formatter = Formatter::new(source_text, line_ending, configuration);

    walk_source_unit(source_unit, |event| formatter.visit(event));

    let text = formatter.finish();
    let changed = text != source_text;

    Ok(FormattedSource { text, changed })
}

struct Formatter<'source, 'configuration> {
    source_text: &'source str,
    configuration: &'configuration FormatterConfiguration,
    writer: FormatWriter,
    nodes: Vec<SyntaxKind>,
    previous_token: Option<SyntaxKind>,
    previous_operator_was_prefix: bool,
    previous_was_generic_delimiter: bool,
    previous_starts_list_entry: bool,
    previous_was_pattern_brace: bool,
    previous_was_directive_marker: bool,
    previous_closed_type_form_arguments: bool,
    source_space_pending: bool,
    source_line_breaks_pending: u8,
    headers: Headers,
    continuations: Vec<usize>,
    compact_match_arms: Vec<CompactMatchArm>,
    empty_braced_body: Option<usize>,
    block_paragraphs: BlockParagraphs,
}

#[derive(Clone, Copy)]
struct CompactMatchArm {
    depth: usize,
    empty: bool,
}

impl<'source, 'configuration> Formatter<'source, 'configuration> {
    fn new(
        source_text: &'source str,
        line_ending: &'static str,
        configuration: &'configuration FormatterConfiguration,
    ) -> Self {
        Self {
            source_text,
            configuration,
            writer: FormatWriter::new(
                line_ending,
                configuration.maximum_line_width().into(),
                configuration.is_enabled(FormatterRule::FinalNewline) || source_text.ends_with(['\r', '\n']),
            ),
            nodes: Vec::new(),
            previous_token: None,
            previous_operator_was_prefix: false,
            previous_was_generic_delimiter: false,
            previous_starts_list_entry: false,
            previous_was_pattern_brace: false,
            previous_was_directive_marker: false,
            previous_closed_type_form_arguments: false,
            source_space_pending: false,
            source_line_breaks_pending: 0,
            headers: Headers::new(
                configuration.is_enabled(FormatterRule::Indentation),
                configuration.is_enabled(FormatterRule::DirectiveLineBreaks),
            ),
            continuations: Vec::new(),
            compact_match_arms: Vec::new(),
            empty_braced_body: None,
            block_paragraphs: BlockParagraphs::new(configuration.is_enabled(FormatterRule::BlockParagraphSpacing)),
        }
    }

    fn visit(&mut self, event: SyntaxWalkEvent<'_>) -> SyntaxWalkControl {
        match event {
            SyntaxWalkEvent::EnterNode(node) => self.enter_node(node),
            SyntaxWalkEvent::Token(token) => self.write_token(&token),
            SyntaxWalkEvent::ExitNode(node) => self.exit_node(node),
        }
    }

    fn enter_node(&mut self, node: SyntaxNodeView<'_>) -> SyntaxWalkControl {
        if node.kind() == SyntaxKind::SkippedSyntax {
            self.write_skipped_syntax(node);

            return SyntaxWalkControl::SkipChildren;
        }

        if leading_separation_rule(node.kind(), self.nodes.last().copied(), self.previous_token)
            .is_some_and(|rule| self.configuration.is_enabled(rule))
        {
            self.writer.request_newlines(2);
        }

        if let Some((item, previous, separate)) = self.block_paragraphs.enter_node(node, self.nodes.len()) {
            self.writer.begin_block_item(item, previous, separate);
        }

        let compact_match_arm = (node.kind() == SyntaxKind::MatchArm)
            .then(|| compact_match_arm_body_is_empty(node))
            .flatten();

        if node.kind() == SyntaxKind::MatchArm
            && self
                .configuration
                .applies_to(FormatterRule::MatchArmBodyLayout, FormatterDecision::BracePlacement)
            && FormatterRule::MatchArmBodyLayout
                .preferred_for(FormatterRule::BlockBraces, FormatterDecision::BracePlacement)
                == FormatterRule::MatchArmBodyLayout
            && let Some(empty) = compact_match_arm
        {
            if self.previous_token == Some(SyntaxKind::CloseBraceToken) {
                self.writer.request_newlines(1);
            }

            self.writer.begin_group();

            self.compact_match_arms.push(CompactMatchArm { depth: self.nodes.len(), empty });
        }

        // A construct that starts a statement or a list entry keeps that
        // line's indentation, and an operator's continuation indents the rest.
        let indent_directives = !self.previous_starts_list_entry
            && !self.writer.continues_operator()
            && !matches!(
                self.previous_token,
                None | Some(SyntaxKind::OpenBraceToken | SyntaxKind::CloseBraceToken | SyntaxKind::SemicolonToken)
            );

        self.headers.enter_node(
            node,
            self.nodes.last().copied(),
            self.nodes.len(),
            indent_directives,
            &mut self.writer,
        );

        if self.configuration.is_enabled(FormatterRule::BlockBraces) && braced_body_is_empty(node) {
            self.empty_braced_body = Some(self.nodes.len());
        }

        self.nodes.push(node.kind());

        SyntaxWalkControl::Continue
    }

    fn exit_node(&mut self, node: SyntaxNodeView<'_>) -> SyntaxWalkControl {
        if node.kind() == SyntaxKind::SkippedSyntax {
            return SyntaxWalkControl::Continue;
        }

        if let Some(item) = self.block_paragraphs.leave_node(node.kind(), self.nodes.len()) {
            self.writer.end_block_item(item);
        }

        let popped = self.nodes.pop();

        assert_eq!(popped, Some(node.kind()), "formatter syntax traversal must remain balanced");

        self.headers.leave_node(self.nodes.len(), &mut self.writer);

        while self.continuations.last() == Some(&self.nodes.len()) {
            self.continuations.pop();
            self.writer.end_continuation();
        }

        if is_directive(node.kind())
            && (self.nodes.last() != Some(&SyntaxKind::CallableDirectives) || self.headers.separates_directives())
            && self.configuration.is_enabled(FormatterRule::DirectiveLineBreaks)
        {
            self.writer.request_newlines(1);
        }

        if separation_rule(node.kind(), self.nodes.last().copied())
            .is_some_and(|rule| self.configuration.is_enabled(rule))
        {
            self.writer.request_newlines(2);
        }

        if node.kind() == SyntaxKind::MatchArm
            && self.compact_match_arms.last().is_some_and(|arm| arm.depth == self.nodes.len())
        {
            self.writer.end_group();
            self.writer.request_newlines(1);
            self.compact_match_arms.pop();
        }

        SyntaxWalkControl::Continue
    }

    fn write_skipped_syntax(&mut self, node: SyntaxNodeView<'_>) {
        let last_token = node.tokens().filter(|token| token.is_present()).last();
        let text = node.full_text();

        self.writer.write_exact(&text);
        self.previous_token = last_token.map(|token| token.kind());
        self.previous_operator_was_prefix = false;
        self.previous_was_generic_delimiter = false;
        self.previous_starts_list_entry = false;
        self.previous_was_pattern_brace = false;
        self.previous_was_directive_marker = false;
        self.previous_closed_type_form_arguments = false;
        self.source_space_pending = false;
        self.source_line_breaks_pending = 0;
    }

    fn write_token(&mut self, token: &SyntaxToken) -> SyntaxWalkControl {
        if token.is_missing() {
            return SyntaxWalkControl::Continue;
        }

        self.write_trivia(token.leading_trivia());

        if token.is_end_of_file() {
            self.write_trivia(token.trailing_trivia());

            return SyntaxWalkControl::Continue;
        }

        let kind = token.kind();
        let parent = self.nodes.last().copied();
        let generic_delimiter = is_generic_delimiter(kind, parent);
        let list_layout = self.enabled_list_layout(parent);
        let list_delimiter = list_layout && is_list_delimiter(kind, parent);

        let callable_parameter_list =
            parent == Some(SyntaxKind::ParameterList) && self.headers.is_callable_parameter_list(self.nodes.len() - 1);

        let operator_is_prefix = is_operator(kind)
            && !generic_delimiter
            && self.previous_token.is_none_or(|previous| is_prefix_operator(kind, previous));

        self.prepare_token(kind, operator_is_prefix, generic_delimiter, list_delimiter);

        if is_open_delimiter(kind) && list_delimiter {
            if callable_parameter_list {
                self.headers.open_parameter_group(&mut self.writer);
            } else {
                self.writer.begin_group();
            }
        }

        self.writer.write(required_token_text(token, self.source_text));

        // A group ends at its closing delimiter, so line breaks around a
        // trailing comment cannot break the group.
        if kind == SyntaxKind::CloseBraceToken && self.empty_braced_body.take().is_some()
            || is_close_delimiter(kind) && list_delimiter && !callable_parameter_list
        {
            self.writer.end_group();
        }

        self.previous_token = Some(kind);
        self.previous_operator_was_prefix = operator_is_prefix;
        self.previous_was_generic_delimiter = generic_delimiter;

        self.previous_starts_list_entry = is_open_delimiter(kind) && list_delimiter
            || kind == SyntaxKind::CommaToken && self.enabled_list_layout(parent);

        self.previous_was_pattern_brace = self.is_pattern_brace(kind);
        self.previous_was_directive_marker = kind == SyntaxKind::AtToken && parent != Some(SyntaxKind::Expression);

        self.previous_closed_type_form_arguments =
            kind == SyntaxKind::CloseBracketToken && parent == Some(SyntaxKind::TypeFormArgumentList);

        self.write_trivia(token.trailing_trivia());

        self.finish_token(kind, parent, list_delimiter, operator_is_prefix, generic_delimiter);

        if is_close_delimiter(kind) && callable_parameter_list {
            self.headers.finish_parameters(&mut self.writer);
        }

        SyntaxWalkControl::Continue
    }

    fn prepare_token(
        &mut self,
        kind: SyntaxKind,
        operator_is_prefix: bool,
        generic_delimiter: bool,
        list_delimiter: bool,
    ) {
        let source_space = std::mem::take(&mut self.source_space_pending);
        let source_line_breaks = std::mem::take(&mut self.source_line_breaks_pending);

        if kind == SyntaxKind::SemicolonToken {
            self.headers.terminate(self.nodes.len() - 1, &mut self.writer);
        }

        // A brace that starts an operand is block layout, not a continuation.
        if kind == SyntaxKind::OpenBraceToken && self.writer.continues_operator() && self.continuations.pop().is_some()
        {
            self.writer.end_continuation();
        }

        if kind == SyntaxKind::OpenBraceToken && self.empty_braced_body.is_some() {
            self.writer.begin_group();
        }

        if is_declaration_clause_keyword(kind)
            && self.nodes.iter().any(|kind| {
                matches!(
                    kind,
                    SyntaxKind::RequiresClause
                        | SyntaxKind::EnsuresClause
                        | SyntaxKind::ExecutesClause
                        | SyntaxKind::WhenClause
                        | SyntaxKind::WithClause
                        | SyntaxKind::UsesClause
                        | SyntaxKind::BorrowsClause
                        | SyntaxKind::WritesClause
                )
            })
        {
            self.headers.begin_clause(&mut self.writer);
            self.writer.request_newlines(1);
        }

        // The braces of a record pattern stay on the pattern's line with one space inside, as in `Point { x, y }`.
        let pattern_brace = self.is_pattern_brace(kind);

        let after_pattern_close =
            self.previous_was_pattern_brace && self.previous_token == Some(SyntaxKind::CloseBraceToken);

        let pattern_inner_space = pattern_brace && kind == SyntaxKind::CloseBraceToken
            || self.previous_was_pattern_brace && self.previous_token == Some(SyntaxKind::OpenBraceToken);

        // A type form's operand type is a separate type after its argument list, as in `box[Heap] [u8]`.
        let type_form_operand =
            self.previous_closed_type_form_arguments && self.nodes.last() == Some(&SyntaxKind::TypeExpression);

        let block_brace = !pattern_brace
            && !after_pattern_close
            && (kind == SyntaxKind::OpenBraceToken
                || kind == SyntaxKind::CloseBraceToken
                || matches!(self.previous_token, Some(SyntaxKind::CloseBraceToken)));

        let block_braces_enabled = self.configuration.is_enabled(FormatterRule::BlockBraces);
        let compact_match_arm_body = self.compact_match_arm_body();
        let compact_empty_block = self.empty_braced_body.is_some();

        let preserve_block_paragraph = self.block_paragraphs.preserves_source_separation(
            kind,
            self.previous_token,
            &self.nodes,
            source_line_breaks,
            self.configuration,
        );

        let trailing_comma_layout = !matches!(self.previous_token, Some(SyntaxKind::CommaToken))
            || self
                .configuration
                .applies_to(FormatterRule::TrailingCommaLayout, FormatterDecision::TrailingComma);

        if is_close_delimiter(kind)
            && list_delimiter
            && matches!(self.previous_token, Some(SyntaxKind::CommaToken))
            && self
                .configuration
                .applies_to(FormatterRule::TrailingCommaLayout, FormatterDecision::TrailingComma)
            && !matches!(
                self.nodes.last(),
                Some(SyntaxKind::TupleExpression | SyntaxKind::TypeExpression)
            )
        {
            self.writer.omit_trailing_comma_when_flat();
        }

        if is_close_delimiter(kind) && list_delimiter && trailing_comma_layout {
            if self.configuration.is_enabled(FormatterRule::Indentation) {
                self.writer.decrease_indent();
            }

            self.writer.request_optional_break(false);
        } else if is_close_delimiter(kind) && list_delimiter {
            if self.configuration.is_enabled(FormatterRule::Indentation) {
                self.writer.decrease_indent();
            }

            if source_line_breaks > 0 {
                self.writer.request_newlines(source_line_breaks.min(2));
            } else if source_space {
                self.writer.request_space();
            }
        } else if kind == SyntaxKind::CloseBraceToken && compact_empty_block {
            if self.configuration.is_enabled(FormatterRule::Indentation) {
                self.writer.decrease_indent();
            }

            self.writer.request_optional_break(false);
        } else if kind == SyntaxKind::CloseBraceToken
            && let Some(arm) = compact_match_arm_body
        {
            if self.configuration.is_enabled(FormatterRule::Indentation) {
                self.writer.decrease_indent();
            }

            self.writer.request_optional_break(!arm.empty);
        } else if kind == SyntaxKind::CloseBraceToken && block_braces_enabled && !pattern_brace {
            if self.configuration.is_enabled(FormatterRule::Indentation) {
                self.writer.decrease_indent();
            }

            self.writer.set_newlines(1);
        } else if kind == SyntaxKind::OpenBraceToken && (compact_empty_block || compact_match_arm_body.is_some()) {
            if !self.writer.is_line_start() {
                self.writer.request_optional_break(true);
            }
        } else if block_braces_enabled
            && !pattern_brace
            && !after_pattern_close
            && (kind == SyntaxKind::OpenBraceToken
                || matches!(self.previous_token, Some(SyntaxKind::CloseBraceToken))
                    && !(kind == SyntaxKind::CaseKeyword && self.writer.is_line_start())
                    && !matches!(
                        kind,
                        SyntaxKind::SemicolonToken | SyntaxKind::CommaToken | SyntaxKind::CloseBraceToken
                    ))
        {
            self.writer.request_newlines(1);
        }

        let mut spacing_enforced = block_brace && block_braces_enabled
            || list_delimiter && trailing_comma_layout
            || kind == SyntaxKind::CaseKeyword && self.compact_match_arm_active()
            || self.inside_compact_match_arm_body()
            || compact_empty_block;

        let preserve_member_paragraph = self.configuration.is_enabled(FormatterRule::MemberParagraphSpacing)
            && separates_member_paragraph(kind, self.previous_token, &self.nodes, source_line_breaks);

        if preserve_block_paragraph || preserve_member_paragraph {
            self.writer.request_newlines(2);
            spacing_enforced = true;
        }

        // A `with` expression binds a pattern like `let`, as in `with (file, metadata) = open(path)`. A `with(...)` clause
        // keeps its list next to the keyword.
        let with_pattern = self.previous_token == Some(SyntaxKind::WithKeyword)
            && self.nodes.last() == Some(&SyntaxKind::IrrefutablePattern);

        let forced_space = pattern_inner_space && block_braces_enabled || type_form_operand || with_pattern;

        if forced_space {
            self.writer.request_space();
            spacing_enforced = true;
        }

        if !block_brace
            && !forced_space
            && let Some(spacing) = token_spacing(
                self.previous_token,
                self.previous_operator_was_prefix,
                self.previous_was_generic_delimiter,
                self.previous_was_directive_marker,
                kind,
                operator_is_prefix,
                generic_delimiter,
            )
            && self.configuration.is_enabled(spacing.rule())
        {
            spacing_enforced = true;

            if spacing.uses_space() {
                if spacing.rule() == FormatterRule::GenericDelimiterSpacing {
                    self.writer.request_space_when_flat();
                } else {
                    self.writer.request_space();
                }
            } else {
                self.writer.clear_space();
            }
        }

        if !spacing_enforced {
            // A body never starts with a blank line.
            let maximum_line_breaks = if self.previous_token == Some(SyntaxKind::OpenBraceToken) { 1 } else { 2 };

            if source_line_breaks > 0 {
                self.writer.request_newlines(source_line_breaks.min(maximum_line_breaks));
            } else if source_space {
                self.writer.request_space();
            }
        }
    }

    fn finish_token(
        &mut self,
        kind: SyntaxKind,
        parent: Option<SyntaxKind>,
        list_delimiter: bool,
        operator_is_prefix: bool,
        generic_delimiter: bool,
    ) {
        match kind {
            kind if is_open_delimiter(kind) && list_delimiter => {
                if self.configuration.is_enabled(FormatterRule::Indentation) {
                    self.writer.increase_indent();
                }

                self.writer.request_optional_break(false);
            }
            SyntaxKind::OpenBraceToken if self.empty_braced_body.is_some() => {
                if self.configuration.is_enabled(FormatterRule::Indentation) {
                    self.writer.increase_indent();
                }

                self.writer.request_optional_break(false);
            }
            SyntaxKind::OpenBraceToken if let Some(arm) = self.compact_match_arm_body() => {
                if self.configuration.is_enabled(FormatterRule::Indentation) {
                    self.writer.increase_indent();
                }

                self.writer.request_optional_break(!arm.empty);
            }
            SyntaxKind::OpenBraceToken
                if self.configuration.is_enabled(FormatterRule::BlockBraces) && !self.is_pattern_brace(kind) =>
            {
                if self.configuration.is_enabled(FormatterRule::Indentation) {
                    self.writer.increase_indent();
                }

                self.writer.request_newlines(1);
            }
            SyntaxKind::CommaToken if self.enabled_list_layout(parent) => {
                self.writer.request_optional_break(true);
            }
            SyntaxKind::CommaToken
                if comma_layout_rule(parent).is_some_and(|rule| self.configuration.is_enabled(rule)) =>
            {
                self.writer.request_newlines(1);
            }
            SyntaxKind::SemicolonToken
                if !semicolon_stays_inline(parent)
                    && (!self.inside_compact_match_arm_body()
                        || FormatterRule::SemicolonLayout.preferred_for(
                            FormatterRule::MatchArmBodyLayout,
                            FormatterDecision::StatementSeparation,
                        ) == FormatterRule::SemicolonLayout)
                    && self.configuration.is_enabled(FormatterRule::SemicolonLayout) =>
            {
                self.writer.request_newlines(1);
            }
            kind if is_operator(kind)
                && kind != SyntaxKind::DotDotToken
                && !operator_is_prefix
                && !generic_delimiter =>
            {
                if self.configuration.is_enabled(FormatterRule::LineWrapping) {
                    self.writer.request_fill_break(false);
                }

                self.begin_continuation();
            }
            _ => {}
        }
    }

    fn write_trivia(&mut self, trivia: &[SyntaxTrivia]) {
        let mut line_breaks = 0_u8;
        let mut saw_comment = false;

        for item in trivia {
            let text = required_trivia_text(item, self.source_text);

            if item.kind() == SyntaxKind::WhitespaceTrivia {
                let item_line_breaks = line_ending::count(text);

                line_breaks = line_breaks.saturating_add(item_line_breaks);

                if item_line_breaks == 0 && !text.is_empty() {
                    self.source_space_pending = true;
                } else if item_line_breaks > 0 {
                    self.source_line_breaks_pending = self.source_line_breaks_pending.saturating_add(item_line_breaks);

                    self.source_space_pending = false;
                }

                continue;
            }

            // A comment that starts a member paragraph keeps the blank line before it. The trailing trivia of the previous
            // member holds that line break.
            let member_paragraph = self.configuration.is_enabled(FormatterRule::MemberParagraphSpacing)
                && separates_member_paragraph(
                    item.kind(),
                    self.previous_token,
                    &self.nodes,
                    self.source_line_breaks_pending,
                );

            self.apply_trivia_line_breaks(if member_paragraph { 2 } else { line_breaks });
            line_breaks = 0;
            saw_comment = true;

            if !self.writer.is_line_start() && self.configuration.is_enabled(FormatterRule::CommentPlacement) {
                self.writer.request_space();
            }

            self.writer.write_comment(text);

            if is_line_comment(item.kind()) || line_ending::contains(text) {
                self.writer.request_newlines(1);
            }
        }

        if saw_comment {
            self.apply_trivia_line_breaks(line_breaks);
        }
    }

    fn apply_trivia_line_breaks(&mut self, line_breaks: u8) {
        match line_breaks {
            0 => {}
            1 => self.writer.request_newlines(1),
            _ => self.writer.request_newlines(2),
        }

        self.source_space_pending = false;
        self.source_line_breaks_pending = 0;
    }

    fn finish(self) -> String {
        self.writer.finish()
    }

    fn enabled_list_layout(&self, parent: Option<SyntaxKind>) -> bool {
        list_layout_rule(parent).is_some_and(|(rule, decision)| self.configuration.applies_to(rule, decision))
    }

    /// Continues the operator's parent node, so the scope ends with that node.
    /// A second operator of the same node replaces the earlier continuation.
    fn begin_continuation(&mut self) {
        if !self.configuration.is_enabled(FormatterRule::Indentation) {
            return;
        }

        let owner = self.nodes.len() - 1;

        if self.continuations.last() == Some(&owner) {
            self.continuations.pop();
            self.writer.end_continuation();
        }

        self.continuations.push(owner);
        self.writer.begin_continuation();
    }

    fn is_pattern_brace(&self, kind: SyntaxKind) -> bool {
        matches!(kind, SyntaxKind::OpenBraceToken | SyntaxKind::CloseBraceToken)
            && matches!(
                self.nodes.last(),
                Some(SyntaxKind::IrrefutablePattern | SyntaxKind::CasePattern)
            )
    }

    fn compact_match_arm_body(&self) -> Option<CompactMatchArm> {
        let arm = self.compact_match_arms.last().copied()?;

        (self.nodes.get(arm.depth) == Some(&SyntaxKind::MatchArm)
            && self.nodes.last() == Some(&SyntaxKind::BlockExpression)
            && self.inside_compact_match_arm_body())
        .then_some(arm)
    }

    fn compact_match_arm_active(&self) -> bool {
        self.compact_match_arms
            .last()
            .is_some_and(|arm| self.nodes.get(arm.depth) == Some(&SyntaxKind::MatchArm))
    }

    fn inside_compact_match_arm_body(&self) -> bool {
        let Some(arm) = self.compact_match_arms.last() else {
            return false;
        };

        self.nodes.get(arm.depth) == Some(&SyntaxKind::MatchArm)
            && self.nodes[arm.depth + 1..]
                .iter()
                .filter(|kind| **kind == SyntaxKind::BlockExpression)
                .count()
                == 1
    }
}

fn required_token_text<'source>(token: &SyntaxToken, source_text: &'source str) -> &'source str {
    match token.text(source_text) {
        Some(text) => text,
        None => panic!("syntax token range must be covered by its source snapshot"),
    }
}

fn required_trivia_text<'source>(trivia: &SyntaxTrivia, source_text: &'source str) -> &'source str {
    match trivia.text(source_text) {
        Some(text) => text,
        None => panic!("syntax trivia range must be covered by its source snapshot"),
    }
}

#[cfg(test)]
mod tests {
    use bray_parser::parse_source_unit;
    use bray_testing::test_source_snapshot;

    use super::format_text;
    use crate::FormatterConfiguration;

    fn format(source: &str) -> crate::FormattedSource {
        format_text(source, &FormatterConfiguration::default())
            .unwrap_or_else(|error| panic!("fixture must format: {error:?}"))
    }

    #[test]
    fn pattern_conditions_preserve_scope_and_round_trip() {
        let source = "module app; func main() { if let ?value=input&&value>0 { if flag { use(value); } } while let Data(value)=next()&&value>0 { assert(value matches 0|1); } else {} if input matches Empty {} else if input matches Data(_) {} if let true=(ready||fallback)&&permitted {} }";
        let output = format(source);
        let snapshot = test_source_snapshot(output.text());
        let parsed = parse_source_unit(&snapshot);

        assert!(parsed.diagnostics().is_empty(), "{}: {:?}", output.text(), parsed.diagnostics());

        assert!(
            output.text().contains("if let ?value = input && value > 0"),
            "{}",
            output.text()
        );

        assert!(output.text().contains("if flag"), "{}", output.text());

        assert!(
            output.text().contains("while let Data(value) = next() && value > 0"),
            "{}",
            output.text()
        );

        assert!(output.text().contains("value matches 0 | 1"), "{}", output.text());

        assert!(!format(output.text()).changed());
    }

    #[test]
    fn keeps_prefix_borrows_next_to_generic_delimiters() {
        let source = "module app; func borrow<T, E>(pos value: &T) -> Result< &T, E> { return Ok(value); }";

        let output = format(source);

        assert!(output.text().contains("Result<&T, E>"), "{}", output.text());

        let snapshot = test_source_snapshot(output.text());
        let parsed = parse_source_unit(&snapshot);

        assert!(parsed.diagnostics().is_empty());
        assert!(!parsed.source_unit().is_recovered());
        assert!(!format(output.text()).changed());
    }

    #[test]
    fn flattens_callable_typed_parameters_without_leaking_header_indentation() {
        let source = concat!(
            "module app;\n",
            "struct Once<T>\n",
            "{\n",
            "    trusted func get_or_init(\n",
            "        pos initializer: func() -> T,\n",
            "    ) -> &T\n",
            "    {}\n",
            "\n",
            "    trusted func get_or_try_init<E>(\n",
            "        pos initializer: func() -> Result<T, E>,\n",
            "    ) -> Result< &T, E>\n",
            "    {}\n",
            "}\n",
            "struct S {}\n",
        );

        let output = format(source);

        assert!(
            output
                .text()
                .contains("trusted func get_or_init(pos initializer: func() -> T) -> &T {}"),
            "{}",
            output.text(),
        );

        assert!(output.text().contains("\nstruct S {}\n"), "{}", output.text(),);

        assert!(!format(output.text()).changed());
    }

    #[test]
    fn long_extern_callable_headers_wrap_parameters() {
        let source = "trusted module fixture;\n\nextern trusted func create_thread(pos attributes: DataPointer<SecurityAttributes>, pos stack_size: usize, pos entry: ThreadStartRoutine, pos context: DataPointer<u8>, pos creation_flags: u32, pos thread_identifier: DataPointer<u32>) -> DataPointer<u8>\n    uses(foreign_call);\n";

        let formatted = format_text(source, &FormatterConfiguration::default())
            .unwrap_or_else(|error| panic!("fixture must format: {error:?}"));

        assert_eq!(
            formatted.text(),
            "trusted module fixture;\n\nextern trusted func create_thread(\n    pos attributes: DataPointer<SecurityAttributes>,\n    pos stack_size: usize,\n    pos entry: ThreadStartRoutine,\n    pos context: DataPointer<u8>,\n    pos creation_flags: u32,\n    pos thread_identifier: DataPointer<u32>\n) -> DataPointer<u8>\n    uses(foreign_call);\n"
        );
    }

    #[test]
    fn execution_guarantees_format_every_callable_form() {
        let source = bray_testing::EXECUTION_GUARANTEES_SOURCE;
        let output = format(source);
        let snapshot = test_source_snapshot(output.text());
        let parsed = bray_parser::parse_source_unit(&snapshot);

        assert!(parsed.diagnostics().is_empty(), "{:?}", parsed.diagnostics());

        assert_eq!(output.text().matches("executes(pure, total)").count(), 21);
        assert_eq!(output.text().matches("when(true)").count(), 42);
        assert!(!format(output.text()).changed(), "{}", output.text());
    }

    #[test]
    fn guarded_guarantees_keep_nested_contract_indentation() {
        let source = "module fixture; func check(pos ready: bool) when(ready){executes(pure,total) ensures(true) when(true){executes(total)}} ensures(true){}";
        let output = format(source);

        assert_eq!(
            output.text(),
            concat!(
                "module fixture;\n\n",
                "func check(pos ready: bool)\n",
                "    when(ready)\n",
                "    {\n",
                "        executes(pure, total)\n",
                "        ensures(true)\n",
                "        when(true)\n",
                "        {\n",
                "            executes(total)\n",
                "        }\n",
                "    }\n",
                "    ensures(true) {}\n",
            )
        );

        assert!(!format(output.text()).changed());
    }
}
