use std::collections::HashMap;

use bray_diagnostics::{Diagnostic, DiagnosticBag, DiagnosticNoteKind};
use bray_source::{SourceSnapshot, TextSize};
use bray_syntax::{SyntaxKind, SyntaxToken};

use crate::cursor::{ParserCursor, ParserCursorCheckpoint};
use crate::diagnostic;
use crate::lexer::LexerTokenSource;

/// How deep the parser recurses.
pub(super) const MAX_SYNTAX_NESTING_DEPTH: usize = 128;

/// How many expressions lie inside each other in one syntax tree. A chain such as `a + b + c` adds one for each
/// operator without recursion of the parser. Everything that follows a tree recursively relies on this limit.
pub(super) const MAX_SYNTAX_TREE_DEPTH: usize = 1024;

pub(super) struct Parser {
    snapshot: SourceSnapshot,
    cursor: ParserCursor,
    syntax_nesting_depth: usize,
    /// How deep the finished syntax inside the current level goes.
    syntax_tree_depth: usize,
    syntax_nesting_limit_reported: bool,
    /// Whether the nesting limit had a part in what the parser has read since this was last cleared.
    met_syntax_nesting_limit: bool,
    lists: ListDecisions,
    /// Where an expression ended because it would chain operators such as `<` that can't be chained.
    chained_operator: Option<TextSize>,
}

/// Where the parser stops looking for each later `<`.
const GENERIC_LIST_SCAN_END: [SyntaxKind; 4] = [
    SyntaxKind::SemicolonToken,
    SyntaxKind::OpenBraceToken,
    SyntaxKind::CloseBraceToken,
    SyntaxKind::EndOfFileToken,
];

/// What the parser has decided about each `<` and `{` in an expression that can start a list, by position. Reading the
/// list that would follow decides the same about every later one, so without this the work would double with each of
/// them.
#[derive(Default)]
struct ListDecisions(HashMap<TextSize, ListDecision>);

struct ListDecision {
    /// The token after the list, if there is one.
    follower: Option<SyntaxKind>,
    /// The nesting from which the decision applies. With less nesting, the parser could read further.
    least_depth: usize,
}

/// How deep the finished syntax around a level of nested syntax goes.
#[must_use]
pub(super) struct OuterNesting(usize);

impl Parser {
    pub(super) fn new(snapshot: SourceSnapshot) -> Self {
        // LexerTokenSource owns a snapshot handle, cloning shares immutable source text.
        let token_source = LexerTokenSource::new(snapshot.clone());

        Self {
            snapshot,
            cursor: ParserCursor::new(token_source),
            syntax_nesting_depth: 0,
            syntax_tree_depth: 0,
            syntax_nesting_limit_reported: false,
            met_syntax_nesting_limit: false,
            lists: ListDecisions::default(),
            chained_operator: None,
        }
    }

    /// Ends every expression that ends here, because the next operator can't follow the last one. Without this, `return`
    /// would take `a < b` from `return a < b == c` and leave `== c` to compare the `return` itself.
    pub(super) fn reject_chained_operator(&mut self) {
        self.chained_operator = Some(self.peek().full_range().start());
    }

    pub(super) fn at_chained_operator(&mut self) -> bool {
        let next = self.peek().full_range().start();

        self.chained_operator == Some(next)
    }

    pub(super) fn finish(self) -> DiagnosticBag {
        self.cursor.finish()
    }

    /// Runs a syntax-only lookahead decision on a forked parser.
    pub(super) fn scan_ahead(&mut self, scan: impl FnOnce(&mut Parser) -> bool) -> bool {
        let checkpoint = self.cursor.checkpoint();

        self.scan_from(&checkpoint, scan)
    }

    /// Runs a lookahead decision on a parser that starts further ahead.
    fn scan_from(&mut self, checkpoint: &ParserCursorCheckpoint, scan: impl FnOnce(&mut Self) -> bool) -> bool {
        let mut fork = self.fork_from_checkpoint(checkpoint);

        let decision = scan(&mut fork);

        self.lists = fork.lists;
        self.met_syntax_nesting_limit |= fork.met_syntax_nesting_limit;
        self.cursor.absorb_lexical_diagnostics_from(&fork.cursor);

        decision
    }

    fn fork_from_checkpoint(&mut self, checkpoint: &ParserCursorCheckpoint) -> Self {
        Self {
            // Forked parsers share immutable source text with the main parser.
            snapshot: self.snapshot.clone(),
            cursor: checkpoint.fork(),
            syntax_nesting_depth: self.syntax_nesting_depth,
            syntax_tree_depth: self.syntax_tree_depth,
            syntax_nesting_limit_reported: self.syntax_nesting_limit_reported,
            met_syntax_nesting_limit: false,
            lists: std::mem::take(&mut self.lists),
            chained_operator: self.chained_operator,
        }
    }

    /// Enters a level of nested syntax, unless it would be too deep. Leaving it takes what this returns.
    pub(super) fn try_enter_syntax_nesting(&mut self) -> Option<OuterNesting> {
        if self.syntax_nesting_depth >= MAX_SYNTAX_NESTING_DEPTH {
            self.report_syntax_nesting_limit(MAX_SYNTAX_NESTING_DEPTH);

            return None;
        }

        self.syntax_nesting_depth += 1;

        Some(OuterNesting(std::mem::take(&mut self.syntax_tree_depth)))
    }

    /// Puts another expression around what the current level has so far, unless the tree would be too deep.
    pub(super) fn try_wrap_syntax(&mut self) -> bool {
        if self.syntax_tree_depth >= MAX_SYNTAX_TREE_DEPTH {
            self.report_syntax_nesting_limit(MAX_SYNTAX_TREE_DEPTH);

            return false;
        }

        self.syntax_tree_depth += 1;

        true
    }

    /// Decides whether the `<` at the cursor starts a generic argument list, unless that is known. It decides about the
    /// later ones in the same statement first, from the last one on, so that no attempt has to decide about another one.
    pub(super) fn decide_generic_list(
        &mut self,
        decide: impl Fn(&mut Self) -> Option<SyntaxKind>,
    ) -> Option<SyntaxKind> {
        if let Some(known) = self.known_list() {
            return known;
        }

        let mut later = Vec::new();

        self.scan_ahead(|scan| {
            scan.consume();

            while !scan.at_any(&GENERIC_LIST_SCAN_END) {
                if scan.at(SyntaxKind::LessToken) {
                    later.push(scan.cursor.checkpoint());
                }

                scan.consume();
            }

            false
        });

        for checkpoint in later.iter().rev() {
            self.scan_from(checkpoint, |scan| scan.decide_list(&decide).is_some());
        }

        self.add_list(decide)
    }

    /// Decides whether the token at the cursor starts a list, unless that is known.
    pub(super) fn decide_list(&mut self, decide: impl FnOnce(&mut Self) -> Option<SyntaxKind>) -> Option<SyntaxKind> {
        self.known_list().unwrap_or_else(|| self.add_list(decide))
    }

    /// Returns what is known about the list that the token at the cursor can start.
    fn known_list(&mut self) -> Option<Option<SyntaxKind>> {
        let start = self.peek().range().start();
        let known = self.lists.0.get(&start)?;

        if self.syntax_nesting_depth < known.least_depth {
            return None;
        }

        self.met_syntax_nesting_limit |= known.least_depth > 0;

        Some(known.follower)
    }

    fn add_list(&mut self, decide: impl FnOnce(&mut Self) -> Option<SyntaxKind>) -> Option<SyntaxKind> {
        let start = self.peek().range().start();
        let depth = self.syntax_nesting_depth;
        let met_before = std::mem::take(&mut self.met_syntax_nesting_limit);
        let follower = decide(self);

        let least_depth = if self.met_syntax_nesting_limit {
            depth
        } else {
            0
        };

        self.met_syntax_nesting_limit |= met_before;
        self.lists.0.insert(start, ListDecision { follower, least_depth });

        follower
    }

    fn report_syntax_nesting_limit(&mut self, limit: usize) {
        self.met_syntax_nesting_limit = true;

        if self.syntax_nesting_limit_reported {
            return;
        }

        let actual = self.peek();
        let source = self.syntax_source();

        self.record_syntax_diagnostic(diagnostic::nesting_limit_exceeded(&source, &actual, limit));

        self.syntax_nesting_limit_reported = true;
    }

    pub(super) fn leave_syntax_nesting(&mut self, OuterNesting(outer): OuterNesting) {
        self.syntax_tree_depth = outer.max(self.syntax_tree_depth + 1);

        self.syntax_nesting_depth = self
            .syntax_nesting_depth
            .checked_sub(1)
            .unwrap_or_else(|| panic!("parser syntax nesting depth became unbalanced"));

        if self.syntax_nesting_depth == 0 {
            self.syntax_nesting_limit_reported = false;
        }
    }

    pub(super) fn syntax_source(&self) -> SourceSnapshot {
        // Syntax nodes share immutable source text by cloning the snapshot handle.
        self.snapshot.clone()
    }

    pub(super) fn lookahead(&mut self, distance: usize) -> SyntaxToken {
        self.cursor.lookahead(distance)
    }

    pub(super) fn peek(&mut self) -> SyntaxToken {
        self.lookahead(0)
    }

    pub(super) fn at(&mut self, kind: SyntaxKind) -> bool {
        self.peek().kind() == kind
    }

    pub(super) fn at_any(&mut self, kinds: &[SyntaxKind]) -> bool {
        let kind = self.peek().kind();

        kinds.contains(&kind)
    }

    pub(super) fn consume_if(&mut self, kind: SyntaxKind) -> Option<SyntaxToken> {
        self.cursor.consume_if(kind)
    }

    pub(super) fn consume(&mut self) -> SyntaxToken {
        self.cursor.consume()
    }

    pub(super) fn consume_tuple_element_index_after_dot(&mut self) -> SyntaxToken {
        self.cursor.consume_tuple_element_index_after_dot()
    }

    pub(super) fn expect_generic_close(&mut self) -> SyntaxToken {
        if self.at_generic_close() {
            return self.consume_type_punctuation();
        }

        self.expect(SyntaxKind::GreaterToken)
    }

    pub(super) fn at_generic_close(&self) -> bool {
        self.cursor.at_generic_close()
    }

    pub(super) fn consume_type_punctuation(&mut self) -> SyntaxToken {
        self.cursor.consume_type_punctuation()
    }

    pub(super) fn expect(&mut self, kind: SyntaxKind) -> SyntaxToken {
        self.cursor.expect(kind)
    }

    pub(super) fn token_text(&self, token: &SyntaxToken) -> Option<&str> {
        token.text(self.snapshot.text())
    }

    pub(super) fn skip_until(&mut self, recovery_set: crate::cursor::RecoverySet<'_>) -> Vec<SyntaxToken> {
        self.cursor.skip_until(recovery_set)
    }

    pub(super) fn skip_current_and_until(&mut self, recovery_set: crate::cursor::RecoverySet<'_>) -> Vec<SyntaxToken> {
        self.cursor.skip_current_and_until(recovery_set)
    }

    pub(super) fn skip_one(&mut self) -> Option<SyntaxToken> {
        self.cursor.skip_one()
    }

    /// Runs `parse` with a help note on every syntax diagnostic that it reports.
    pub(super) fn parse_with_syntax_note<T>(
        &mut self,
        note: DiagnosticNoteKind,
        parse: impl FnOnce(&mut Parser) -> T,
    ) -> T {
        let outer = self.cursor.replace_syntax_note(Some(note));
        let parsed = parse(self);

        self.cursor.replace_syntax_note(outer);

        parsed
    }

    pub(super) fn record_syntax_diagnostic(&mut self, diagnostic: Diagnostic) {
        self.cursor.record_syntax_diagnostic(diagnostic);
    }

    pub(super) fn skip_until_balanced_close_brace_or_recovery(
        &mut self,
        recovery_set: crate::cursor::RecoverySet<'_>,
    ) -> Vec<SyntaxToken> {
        self.cursor.skip_until_balanced_close_brace_or_recovery(recovery_set)
    }

    pub(super) fn skip_current_and_until_balanced_close_brace_or_recovery(
        &mut self,
        recovery_set: crate::cursor::RecoverySet<'_>,
    ) -> Vec<SyntaxToken> {
        self.cursor
            .skip_current_and_until_balanced_close_brace_or_recovery(recovery_set)
    }
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::DiagnosticKind;
    use bray_syntax::{SourceUnitSyntax, SyntaxKind, SyntaxText};
    use bray_testing::test_source_store as source_store;

    use super::{MAX_SYNTAX_NESTING_DEPTH, Parser};
    use crate::test_support::{diagnostic_kinds, source};

    #[test]
    fn parser_scan_ahead_leaves_main_cursor_position_unchanged() {
        let sources = source_store(["func main"]);
        let snapshot = source(&sources, 0);
        let mut parser = Parser::new(snapshot);

        let saw_identifier_after_func = parser.scan_ahead(|scan| {
            assert_eq!(scan.consume().kind(), SyntaxKind::FuncKeyword);

            scan.at(SyntaxKind::IdentifierToken)
        });

        assert!(saw_identifier_after_func);
        assert_eq!(parser.peek().kind(), SyntaxKind::FuncKeyword);
    }

    #[test]
    fn parser_scan_ahead_discards_recovery_nodes_and_syntax_diagnostics() {
        let sources = source_store(["module main;"]);
        let snapshot = source(&sources, 0);
        let mut parser = Parser::new(snapshot.clone());

        let built_skipped_syntax_in_scan = parser.scan_ahead(|scan| {
            let mut builder = SourceUnitSyntax::builder(snapshot.clone());

            scan.recover_until(&mut builder, &[SyntaxKind::SemicolonToken]);

            builder.push_token(scan.expect(SyntaxKind::SemicolonToken));
            builder.push_token(scan.expect(SyntaxKind::EndOfFileToken));

            let speculative_unit = builder.build();

            speculative_unit.skipped_syntax().next().is_some()
        });

        assert!(built_skipped_syntax_in_scan);

        let source_unit = parser.parse_source_unit();
        let diagnostics = parser.finish();

        assert_eq!(source_unit.full_text(), "module main;");
        assert!(source_unit.skipped_syntax().next().is_none());
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn parser_scan_ahead_preserves_demanded_lexical_diagnostics() {
        let sources = source_store(["$"]);
        let snapshot = source(&sources, 0);
        let mut parser = Parser::new(snapshot);

        let saw_invalid_token = parser.scan_ahead(|scan| scan.at(SyntaxKind::InvalidToken));

        assert!(saw_invalid_token);

        let diagnostics = parser.finish();

        assert_eq!(diagnostic_kinds(&diagnostics), [DiagnosticKind::LexicalInvalidCharacter]);
    }

    #[test]
    fn parser_scan_ahead_discards_parser_diagnostics_from_abandoned_scan() {
        let sources = source_store(["main"]);
        let snapshot = source(&sources, 0);
        let mut parser = Parser::new(snapshot);

        let inserted_missing_token = parser.scan_ahead(|scan| scan.expect(SyntaxKind::FuncKeyword).is_missing());

        assert!(inserted_missing_token);
        assert_eq!(parser.peek().kind(), SyntaxKind::IdentifierToken);

        let diagnostics = parser.finish();

        assert!(diagnostics.is_empty());
    }

    #[test]
    fn deeply_nested_expressions_recover_without_exhausting_the_native_stack() {
        let expression_text = format!("{}value", "- ".repeat(MAX_SYNTAX_NESTING_DEPTH.saturating_mul(2)));

        let sources = source_store([format!("{expression_text};")]);
        let snapshot = source(&sources, 0);
        let mut parser = Parser::new(snapshot);
        let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken);

        let expression = parser.parse_expression_until(&mut boundary);

        assert_eq!(expression.full_text(), expression_text);
        assert_eq!(parser.peek().kind(), SyntaxKind::SemicolonToken);

        let diagnostics = parser.finish();

        bray_testing::assert_goal_state_diagnostic_kind(&diagnostics, DiagnosticKind::SyntaxNestingLimitExceeded);

        assert_eq!(diagnostic_kinds(&diagnostics), [DiagnosticKind::SyntaxNestingLimitExceeded]);
    }

    #[test]
    fn deeply_nested_expression_recovery_preserves_the_caller_close_delimiter() {
        let expression_text = "- ".repeat(MAX_SYNTAX_NESTING_DEPTH.saturating_sub(1));
        let sources = source_store([format!("{expression_text})")]);
        let snapshot = source(&sources, 0);
        let mut parser = Parser::new(snapshot);
        let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::CloseParenToken);

        let expression = parser.parse_expression_until(&mut boundary);

        assert_eq!(expression.full_text(), expression_text);
        assert_eq!(parser.peek().kind(), SyntaxKind::CloseParenToken);

        let diagnostics = parser.finish();

        assert_eq!(diagnostic_kinds(&diagnostics), [DiagnosticKind::SyntaxNestingLimitExceeded]);
    }

    #[test]
    fn deeply_nested_types_recover_without_losing_source_text() {
        for prefix in ["& ", "&"] {
            let type_text = format!("{}Value", prefix.repeat(MAX_SYNTAX_NESTING_DEPTH.saturating_mul(2)));

            let sources = source_store([type_text.as_str()]);
            let snapshot = source(&sources, 0);
            let mut parser = Parser::new(snapshot);
            let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::EndOfFileToken);

            let ty = parser.parse_type_expression_until(&mut boundary);

            assert_eq!(ty.full_text(), type_text);
            assert_eq!(parser.peek().kind(), SyntaxKind::EndOfFileToken);

            let diagnostics = parser.finish();

            assert_eq!(diagnostic_kinds(&diagnostics), [DiagnosticKind::SyntaxNestingLimitExceeded]);
        }
    }

    #[test]
    fn deeply_nested_patterns_recover_without_losing_source_text() {
        let pattern_text = format!("{}value", "? ".repeat(MAX_SYNTAX_NESTING_DEPTH.saturating_mul(2)));

        let sources = source_store([format!("{pattern_text};")]);
        let snapshot = source(&sources, 0);
        let mut parser = Parser::new(snapshot);
        let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken);

        let pattern = parser.parse_case_pattern_until(&mut boundary);

        assert_eq!(pattern.full_text(), pattern_text);
        assert_eq!(parser.peek().kind(), SyntaxKind::SemicolonToken);

        let diagnostics = parser.finish();

        assert_eq!(diagnostic_kinds(&diagnostics), [DiagnosticKind::SyntaxNestingLimitExceeded]);
    }
}
