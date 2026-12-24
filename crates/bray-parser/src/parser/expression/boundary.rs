use bray_syntax::SyntaxKind;

use crate::parser::delimiter::DelimiterDepth;
use crate::parser::state::Parser;

use super::grammar::at_primary_hard_boundary;
use super::grammar::{
    ARGUMENT_LIST_TERMINATORS, ARRAY_EXPRESSION_TERMINATORS, EXPRESSION_START_KINDS, GENERIC_ARGUMENT_LIST_FOLLOWERS,
    SLICE_END_TERMINATORS, SLICE_SELECTOR_TERMINATORS, STRUCT_CONSTRUCTION_BODY_TERMINATORS,
};
use super::operator::at_infix_operator;
use super::postfix::postfix_operation_start;

impl Parser {
    /// Returns the token after the generic argument list that the `<` at the cursor starts, if it starts one.
    ///
    /// In an expression, `<` starts a generic argument list only when its matching `>` is followed by a token in
    /// `GENERIC_ARGUMENT_LIST_FOLLOWERS`. Otherwise it is less-than, so `a < b && c >> 1 > 0` is a comparison. A `>`
    /// that recovery reaches only by skipping tokens doesn't match, so `a < b, trusted f<T>(c)` compares `a` with `b`.
    /// Neither does the `>` of `>=`, so `a < b, c >= d` holds two comparisons.
    pub(in crate::parser::expression) fn generic_argument_list_follower(&mut self) -> Option<SyntaxKind> {
        if !self.at(SyntaxKind::LessToken) {
            return None;
        }

        self.decide_generic_list(|parser| {
            let mut follower = None;

            parser.scan_ahead(|scan| {
                let list = scan.parse_generic_argument_list();
                let next = scan.peek();
                let kind = next.kind();

                let ends_in_comparison =
                    kind == SyntaxKind::EqualsToken && next.range().start() == list.greater_token().range().end();

                let closed =
                    !list.greater_token().is_missing() && list.skipped_syntax().next().is_none() && !ends_in_comparison;

                if closed && GENERIC_ARGUMENT_LIST_FOLLOWERS.contains(&kind) {
                    follower = Some(kind);
                }

                follower.is_some()
            });

            follower
        })
    }

    pub(in crate::parser::expression) fn should_parse_slice_index_operation(&mut self) -> bool {
        self.scan_ahead(|scan| {
            scan.scan_delimited_contains_top_level(
                SyntaxKind::OpenBracketToken,
                SyntaxKind::CloseBracketToken,
                SyntaxKind::DotDotToken,
            )
        })
    }

    fn scan_delimited_contains_top_level(
        &mut self,
        opening: SyntaxKind,
        closing: SyntaxKind,
        sought: SyntaxKind,
    ) -> bool {
        if !self.at(opening) {
            return false;
        }

        self.consume();

        let mut depth = DelimiterDepth::default();

        while !self.at(SyntaxKind::EndOfFileToken) {
            let kind = self.peek().kind();

            if depth.is_at_root() && kind == sought {
                return true;
            }

            if depth.is_at_root() && kind == closing {
                return false;
            }

            depth.observe_grouping(kind);
            self.consume();
        }

        false
    }

    pub(in crate::parser::expression) fn should_parse_expected_type_struct_construction(&mut self) -> bool {
        self.at(SyntaxKind::OpenBraceToken)
            && self.lookahead(1).kind() == SyntaxKind::IdentifierToken
            && self.lookahead(2).kind() == SyntaxKind::EqualsToken
            && !self.scan_ahead(|scan| {
                scan.scan_delimited_contains_top_level(
                    SyntaxKind::OpenBraceToken,
                    SyntaxKind::CloseBraceToken,
                    SyntaxKind::SemicolonToken,
                )
            })
    }

    pub(in crate::parser::expression) fn should_parse_general_generator_expression(&mut self) -> bool {
        self.at(SyntaxKind::OpenBraceToken) && self.lookahead(1).kind() == SyntaxKind::EachKeyword
    }

    pub(in crate::parser::expression) fn at_named_argument_start(&mut self) -> bool {
        self.at(SyntaxKind::IdentifierToken) && self.lookahead(1).kind() == SyntaxKind::EqualsToken
    }

    pub(in crate::parser::expression) fn at_parenthesized_tuple_missing_separator(&mut self) -> bool {
        EXPRESSION_START_KINDS.contains(&self.peek().kind())
    }

    pub(in crate::parser::expression) fn at_tuple_expression_element_boundary(&mut self) -> bool {
        self.at(SyntaxKind::CommaToken) || self.at(SyntaxKind::CloseParenToken) || self.at(SyntaxKind::EndOfFileToken)
    }

    pub(in crate::parser::expression) fn at_array_expression_element_boundary(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> bool {
        self.at(SyntaxKind::CommaToken)
            || self.at(SyntaxKind::SemicolonToken)
            || self.at_any(&ARRAY_EXPRESSION_TERMINATORS)
            || at_boundary(self)
    }

    pub(in crate::parser::expression) fn at_array_element_missing_separator(&mut self) -> bool {
        EXPRESSION_START_KINDS.contains(&self.peek().kind())
    }

    pub(in crate::parser::expression) fn at_repeated_array_count_boundary(&mut self) -> bool {
        self.at(SyntaxKind::CloseBracketToken) || self.at(SyntaxKind::EndOfFileToken)
    }

    pub(in crate::parser::expression) fn at_element_index_boundary(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> bool {
        self.at(SyntaxKind::CloseBracketToken) || at_boundary(self)
    }

    pub(in crate::parser::expression) fn at_argument_boundary(&mut self) -> bool {
        self.at(SyntaxKind::CommaToken) || self.at_any(&ARGUMENT_LIST_TERMINATORS)
    }

    pub(in crate::parser::expression) fn at_slice_selector_start_boundary(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> bool {
        self.at_any(&SLICE_SELECTOR_TERMINATORS) || at_boundary(self)
    }

    pub(in crate::parser::expression) fn at_slice_selector_end_boundary(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> bool {
        self.at_any(&SLICE_END_TERMINATORS) || at_boundary(self)
    }

    pub(in crate::parser::expression) fn at_conversion_type_boundary(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> bool {
        let kind = self.peek().kind();

        at_boundary(self)
            || at_primary_hard_boundary(kind)
            || kind == SyntaxKind::CommaToken
            || (at_infix_operator(kind) && self.generic_argument_list_follower().is_none())
    }

    pub(in crate::parser::expression) fn at_struct_field_initializer_boundary(&mut self) -> bool {
        self.at(SyntaxKind::CommaToken) || self.at_any(&STRUCT_CONSTRUCTION_BODY_TERMINATORS)
    }

    pub(in crate::parser::expression) fn at_expression_before_block_boundary(&mut self) -> bool {
        if !self.at(SyntaxKind::OpenBraceToken) {
            return self.at(SyntaxKind::EndOfFileToken);
        }

        !self.construction_body_follower().is_some_and(|follower| {
            at_infix_operator(follower)
                || postfix_operation_start(follower).is_some()
                || matches!(
                    follower,
                    SyntaxKind::OpenBraceToken
                        | SyntaxKind::CloseParenToken
                        | SyntaxKind::CloseBracketToken
                        | SyntaxKind::CommaToken
                )
        })
    }

    /// Returns the token after the struct construction body that the `{` at the cursor starts, if it starts one.
    fn construction_body_follower(&mut self) -> Option<SyntaxKind> {
        self.decide_list(|parser| {
            let mut follower = None;

            parser.scan_ahead(|scan| {
                if scan.scan_construction_body() {
                    follower = Some(scan.peek().kind());
                }

                follower.is_some()
            });

            follower
        })
    }

    /// Reads a struct construction body. It stops at the first token that can't be part of one, because the block that
    /// is there instead can hold many more braces to decide about.
    fn scan_construction_body(&mut self) -> bool {
        self.consume();

        while self.consume_if(SyntaxKind::CloseBraceToken).is_none() {
            if self.consume_if(SyntaxKind::IdentifierToken).is_none()
                || self.consume_if(SyntaxKind::EqualsToken).is_none()
                || self
                    .parse_expression_until(&mut Parser::at_struct_field_initializer_boundary)
                    .is_recovered()
            {
                return false;
            }

            if self.consume_if(SyntaxKind::CommaToken).is_none() && !self.at(SyntaxKind::CloseBraceToken) {
                return false;
            }
        }

        true
    }

    pub(in crate::parser::expression) fn at_expression_before_block_recovery_boundary(&mut self) -> bool {
        let kind = self.peek().kind();

        kind == SyntaxKind::OpenBraceToken
            || at_primary_hard_boundary(kind)
            || matches!(
                kind,
                SyntaxKind::CaseKeyword | SyntaxKind::ElseKeyword | SyntaxKind::WhenKeyword
            )
    }

    pub(in crate::parser::expression) fn at_flow_block_missing_boundary(&mut self) -> bool {
        let kind = self.peek().kind();

        EXPRESSION_START_KINDS.contains(&kind)
            || at_primary_hard_boundary(kind)
            || matches!(
                kind,
                SyntaxKind::CaseKeyword | SyntaxKind::ElseKeyword | SyntaxKind::WhenKeyword
            )
    }

    pub(in crate::parser::expression) fn at_expression_operand_boundary(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> bool {
        at_boundary(self) || at_primary_hard_boundary(self.peek().kind())
    }

    pub(in crate::parser::expression) fn at_match_arm_boundary(&mut self) -> bool {
        self.at(SyntaxKind::CaseKeyword) || self.at(SyntaxKind::CloseBraceToken) || self.at(SyntaxKind::EndOfFileToken)
    }

    pub(in crate::parser::expression) fn at_match_arm_pattern_boundary(&mut self) -> bool {
        self.at(SyntaxKind::WhenKeyword) || self.at(SyntaxKind::OpenBraceToken) || self.at_match_arm_boundary()
    }

    pub(in crate::parser::expression) fn at_match_arm_guard_boundary(&mut self) -> bool {
        self.at(SyntaxKind::OpenBraceToken) || self.at_match_arm_boundary()
    }

    pub(in crate::parser::expression) fn at_iteration_pattern_boundary(&mut self) -> bool {
        self.at(SyntaxKind::InKeyword) || self.at(SyntaxKind::OpenBraceToken) || self.at(SyntaxKind::EndOfFileToken)
    }

    pub(in crate::parser::expression) fn at_primary_tail_boundary(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> bool {
        let kind = self.peek().kind();

        at_boundary(self)
            || at_primary_hard_boundary(kind)
            || kind == SyntaxKind::EqualsToken
            || at_infix_operator(kind)
    }
}
