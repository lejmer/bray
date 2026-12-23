use bray_syntax::{
    AbsenceExpressionSyntax, AccessExpressionSyntax, ExpressionSyntax, GroupedExpressionSyntax,
    LeadingDotVariantExpressionSyntax, LiteralExpressionSyntax, PrimaryExpressionSyntax, SyntaxKind, SyntaxToken,
    TupleExpressionSyntax, TupleExpressionSyntaxBuilder, UnitExpressionSyntax,
};

use crate::diagnostic;
use crate::parser::delimiter::DelimiterDepth;
use crate::parser::state::Parser;

use super::grammar::{
    EXPRESSION_START_KINDS, at_access_expression_start, at_literal_expression_start, at_primary_hard_boundary,
};

impl Parser {
    pub(in crate::parser::expression) fn parse_primary_expression_until(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> PrimaryExpressionSyntax {
        if at_boundary(self) || at_primary_hard_boundary(self.peek().kind()) {
            return self.missing_primary_expression();
        }

        match self.peek().kind() {
            kind if at_literal_expression_start(kind) => self.parse_literal_primary_expression(),
            SyntaxKind::UnitKeyword => self.parse_unit_primary_expression(),
            SyntaxKind::NoneKeyword => self.parse_absence_primary_expression(),
            kind if at_access_expression_start(kind) => self.parse_access_primary_expression(at_boundary),
            SyntaxKind::OpenParenToken => self.parse_parenthesized_primary_expression(at_boundary),
            SyntaxKind::OpenBracketToken => self.parse_array_primary_expression(at_boundary),
            SyntaxKind::OpenBraceToken if self.should_parse_general_generator_expression() => {
                self.parse_general_generator_primary_expression()
            }
            SyntaxKind::OpenBraceToken if self.should_parse_expected_type_struct_construction() => {
                self.parse_expected_type_struct_construction_primary()
            }
            SyntaxKind::OpenBraceToken => self.parse_block_primary_expression(at_boundary),
            SyntaxKind::DotToken => self.parse_leading_dot_variant_primary_expression(),
            SyntaxKind::IfKeyword => self.parse_conditional_primary_expression(),
            SyntaxKind::MatchKeyword => self.parse_match_primary_expression(),
            SyntaxKind::WhileKeyword => self.parse_while_primary_expression(),
            SyntaxKind::ForKeyword => self.parse_for_primary_expression(),
            SyntaxKind::LoopKeyword => self.parse_loop_primary_expression(),
            SyntaxKind::WithKeyword => self.parse_with_primary_expression(),
            _ if self.should_parse_lambda_expression() => self.parse_lambda_primary_expression(),
            SyntaxKind::AmpersandToken => self.parse_borrow_primary_expression(at_boundary),
            SyntaxKind::TrustedKeyword => self.parse_trust_boundary_primary_expression(at_boundary),
            SyntaxKind::AssertKeyword => self.parse_assertion_primary_expression(),
            SyntaxKind::TryKeyword => self.parse_result_propagation_primary_expression(at_boundary),
            SyntaxKind::CatchKeyword => self.parse_catch_primary_expression(at_boundary),
            SyntaxKind::AwaitKeyword => self.parse_await_primary_expression(at_boundary),
            SyntaxKind::BoxKeyword => self.parse_type_form_construction_primary_expression(),
            SyntaxKind::YieldKeyword => self.parse_yield_primary_expression(at_boundary),
            SyntaxKind::ReturnKeyword => self.parse_return_primary_expression(at_boundary),
            SyntaxKind::PanicKeyword => self.parse_panic_primary_expression(),
            SyntaxKind::BreakKeyword => self.parse_break_primary_expression(at_boundary),
            SyntaxKind::ContinueKeyword => self.parse_continue_primary_expression(),
            kind if EXPRESSION_START_KINDS.contains(&kind) => self.parse_invalid_primary_expression_start(at_boundary),
            _ => self.parse_unknown_primary_expression(at_boundary),
        }
    }

    fn parse_literal_primary_expression(&mut self) -> PrimaryExpressionSyntax {
        let start = self.peek().full_range().start();

        let mut literal = LiteralExpressionSyntax::builder(self.syntax_source(), start);
        let mut primary = PrimaryExpressionSyntax::builder(self.syntax_source(), start);

        literal.push_literal_token(self.consume());
        primary.push_literal_expression(literal.build());

        primary.build()
    }

    fn parse_unit_primary_expression(&mut self) -> PrimaryExpressionSyntax {
        let start = self.peek().full_range().start();

        let mut unit = UnitExpressionSyntax::builder(self.syntax_source(), start);
        let mut primary = PrimaryExpressionSyntax::builder(self.syntax_source(), start);

        unit.push_unit_keyword(self.expect(SyntaxKind::UnitKeyword));
        primary.push_unit_expression(unit.build());

        primary.build()
    }

    fn parse_absence_primary_expression(&mut self) -> PrimaryExpressionSyntax {
        let start = self.peek().full_range().start();

        let mut absence = AbsenceExpressionSyntax::builder(self.syntax_source(), start);
        let mut primary = PrimaryExpressionSyntax::builder(self.syntax_source(), start);

        absence.push_none_keyword(self.expect(SyntaxKind::NoneKeyword));
        primary.push_absence_expression(absence.build());

        primary.build()
    }

    fn parse_access_primary_expression(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> PrimaryExpressionSyntax {
        let start = self.peek().full_range().start();
        let mut primary = PrimaryExpressionSyntax::builder(self.syntax_source(), start);

        primary.push_access_expression(self.parse_access_expression(at_boundary));

        if self.at(SyntaxKind::OpenBraceToken) && !at_boundary(self) {
            primary.push_struct_construction_body(self.parse_struct_construction_body());
        }

        primary.build()
    }

    fn parse_expected_type_struct_construction_primary(&mut self) -> PrimaryExpressionSyntax {
        let start = self.peek().full_range().start();
        let mut primary = PrimaryExpressionSyntax::builder(self.syntax_source(), start);

        primary.push_struct_construction_body(self.parse_struct_construction_body());

        primary.build()
    }

    fn parse_block_primary_expression(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> PrimaryExpressionSyntax {
        let start = self.peek().full_range().start();
        let mut primary = PrimaryExpressionSyntax::builder(self.syntax_source(), start);

        primary.push_block_expression(self.parse_block_expression_until(at_boundary));

        primary.build()
    }

    fn parse_parenthesized_primary_expression(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> PrimaryExpressionSyntax {
        let start = self.peek().full_range().start();
        let open_paren = self.expect(SyntaxKind::OpenParenToken);

        let mut at_expression_boundary = Parser::at_tuple_expression_element_boundary;

        let expression = self.parse_expression_until(&mut at_expression_boundary);

        let mut primary = PrimaryExpressionSyntax::builder(self.syntax_source(), start);

        if self.at(SyntaxKind::CommaToken) || self.at_parenthesized_tuple_missing_separator() {
            primary.push_tuple_expression(self.parse_tuple_expression_tail(open_paren, expression, at_boundary));
        } else {
            primary.push_grouped_expression(self.parse_grouped_expression_tail(open_paren, expression));
        }

        primary.build()
    }

    fn parse_grouped_expression_tail(
        &mut self,
        open_paren: SyntaxToken,
        expression: ExpressionSyntax,
    ) -> GroupedExpressionSyntax {
        let start = open_paren.full_range().start();
        let mut builder = GroupedExpressionSyntax::builder(self.syntax_source(), start);

        builder.push_open_paren_token(open_paren);
        builder.push_expression(expression);
        builder.push_close_paren_token(self.expect(SyntaxKind::CloseParenToken));

        builder.build()
    }

    fn parse_tuple_expression_tail(
        &mut self,
        open_paren: SyntaxToken,
        expression: ExpressionSyntax,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> TupleExpressionSyntax {
        let start = open_paren.full_range().start();
        let mut builder = TupleExpressionSyntax::builder(self.syntax_source(), start);

        builder.push_open_paren_token(open_paren);

        builder.push_expression(expression);
        self.parse_tuple_expression_tail_items(&mut builder, at_boundary);

        builder.push_close_paren_token(self.expect(SyntaxKind::CloseParenToken));

        builder.build()
    }

    fn parse_tuple_expression_tail_items(
        &mut self,
        builder: &mut TupleExpressionSyntaxBuilder,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) {
        loop {
            if at_primary_hard_boundary(self.peek().kind()) && !self.at(SyntaxKind::CommaToken) {
                break;
            }

            if !self.at(SyntaxKind::CommaToken) && !self.at_parenthesized_tuple_missing_separator() && at_boundary(self)
            {
                break;
            }

            builder.push_separator_token(self.expect(SyntaxKind::CommaToken));

            if self.at(SyntaxKind::CloseParenToken) || self.at(SyntaxKind::EndOfFileToken) {
                break;
            }

            let mut at_tuple_boundary = Parser::at_tuple_expression_element_boundary;

            builder.push_expression(self.parse_expression_until(&mut at_tuple_boundary));
        }
    }

    fn parse_array_primary_expression(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> PrimaryExpressionSyntax {
        let start = self.peek().full_range().start();
        let mut primary = PrimaryExpressionSyntax::builder(self.syntax_source(), start);

        primary.push_array_expression(self.parse_array_expression(at_boundary));

        primary.build()
    }

    fn parse_general_generator_primary_expression(&mut self) -> PrimaryExpressionSyntax {
        let start = self.peek().full_range().start();
        let mut primary = PrimaryExpressionSyntax::builder(self.syntax_source(), start);

        primary.push_general_generator_expression(self.parse_general_generator_expression());

        primary.build()
    }

    fn parse_leading_dot_variant_primary_expression(&mut self) -> PrimaryExpressionSyntax {
        let start = self.peek().full_range().start();

        let mut variant = LeadingDotVariantExpressionSyntax::builder(self.syntax_source(), start);
        let mut primary = PrimaryExpressionSyntax::builder(self.syntax_source(), start);

        variant.push_dot_token(self.expect(SyntaxKind::DotToken));
        variant.push_identifier_token(self.parse_identifier());
        primary.push_leading_dot_variant_expression(variant.build());

        primary.build()
    }

    fn parse_conditional_primary_expression(&mut self) -> PrimaryExpressionSyntax {
        let start = self.peek().full_range().start();
        let mut primary = PrimaryExpressionSyntax::builder(self.syntax_source(), start);

        primary.push_conditional_expression(self.parse_conditional_expression());

        primary.build()
    }

    fn parse_match_primary_expression(&mut self) -> PrimaryExpressionSyntax {
        let start = self.peek().full_range().start();
        let mut primary = PrimaryExpressionSyntax::builder(self.syntax_source(), start);

        primary.push_match_expression(self.parse_match_expression());

        primary.build()
    }

    fn parse_while_primary_expression(&mut self) -> PrimaryExpressionSyntax {
        let start = self.peek().full_range().start();
        let mut primary = PrimaryExpressionSyntax::builder(self.syntax_source(), start);

        primary.push_while_expression(self.parse_while_expression());

        primary.build()
    }

    fn parse_for_primary_expression(&mut self) -> PrimaryExpressionSyntax {
        let start = self.peek().full_range().start();
        let mut primary = PrimaryExpressionSyntax::builder(self.syntax_source(), start);

        primary.push_for_expression(self.parse_for_expression());

        primary.build()
    }

    fn parse_loop_primary_expression(&mut self) -> PrimaryExpressionSyntax {
        let start = self.peek().full_range().start();
        let mut primary = PrimaryExpressionSyntax::builder(self.syntax_source(), start);

        primary.push_loop_expression(self.parse_loop_expression());

        primary.build()
    }

    fn parse_with_primary_expression(&mut self) -> PrimaryExpressionSyntax {
        let start = self.peek().full_range().start();
        let mut primary = PrimaryExpressionSyntax::builder(self.syntax_source(), start);

        primary.push_with_expression(self.parse_with_expression());

        primary.build()
    }

    fn parse_lambda_primary_expression(&mut self) -> PrimaryExpressionSyntax {
        let start = self.peek().full_range().start();
        let mut primary = PrimaryExpressionSyntax::builder(self.syntax_source(), start);

        primary.push_lambda_expression(self.parse_lambda_expression());

        primary.build()
    }

    fn parse_borrow_primary_expression(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> PrimaryExpressionSyntax {
        let start = self.peek().full_range().start();
        let mut primary = PrimaryExpressionSyntax::builder(self.syntax_source(), start);

        primary.push_borrow_expression(self.parse_borrow_expression(at_boundary));

        primary.build()
    }

    fn parse_trust_boundary_primary_expression(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> PrimaryExpressionSyntax {
        let start = self.peek().full_range().start();
        let mut primary = PrimaryExpressionSyntax::builder(self.syntax_source(), start);

        primary.push_trust_boundary_expression(self.parse_trust_boundary_expression(at_boundary));

        primary.build()
    }

    fn parse_assertion_primary_expression(&mut self) -> PrimaryExpressionSyntax {
        let start = self.peek().full_range().start();
        let mut primary = PrimaryExpressionSyntax::builder(self.syntax_source(), start);

        primary.push_assertion_expression(self.parse_assertion_expression());

        primary.build()
    }

    fn parse_result_propagation_primary_expression(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> PrimaryExpressionSyntax {
        let start = self.peek().full_range().start();
        let mut primary = PrimaryExpressionSyntax::builder(self.syntax_source(), start);

        primary.push_result_propagation_expression(self.parse_result_propagation_expression(at_boundary));

        primary.build()
    }

    fn parse_catch_primary_expression(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> PrimaryExpressionSyntax {
        let start = self.peek().full_range().start();
        let mut primary = PrimaryExpressionSyntax::builder(self.syntax_source(), start);

        primary.push_catch_expression(self.parse_catch_expression(at_boundary));

        primary.build()
    }

    fn parse_await_primary_expression(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> PrimaryExpressionSyntax {
        let start = self.peek().full_range().start();
        let mut primary = PrimaryExpressionSyntax::builder(self.syntax_source(), start);

        primary.push_await_expression(self.parse_await_expression(at_boundary));

        primary.build()
    }

    fn parse_type_form_construction_primary_expression(&mut self) -> PrimaryExpressionSyntax {
        let start = self.peek().full_range().start();
        let mut primary = PrimaryExpressionSyntax::builder(self.syntax_source(), start);

        primary.push_type_form_construction_expression(self.parse_type_form_construction_expression());

        primary.build()
    }

    fn parse_yield_primary_expression(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> PrimaryExpressionSyntax {
        let start = self.peek().full_range().start();
        let mut primary = PrimaryExpressionSyntax::builder(self.syntax_source(), start);

        primary.push_yield_expression(self.parse_yield_expression(at_boundary));

        primary.build()
    }

    fn parse_return_primary_expression(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> PrimaryExpressionSyntax {
        let start = self.peek().full_range().start();
        let mut primary = PrimaryExpressionSyntax::builder(self.syntax_source(), start);

        primary.push_return_expression(self.parse_return_expression(at_boundary));

        primary.build()
    }

    fn parse_panic_primary_expression(&mut self) -> PrimaryExpressionSyntax {
        let start = self.peek().full_range().start();
        let mut primary = PrimaryExpressionSyntax::builder(self.syntax_source(), start);

        primary.push_panic_expression(self.parse_panic_expression());

        primary.build()
    }

    fn parse_break_primary_expression(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> PrimaryExpressionSyntax {
        let start = self.peek().full_range().start();
        let mut primary = PrimaryExpressionSyntax::builder(self.syntax_source(), start);

        primary.push_break_expression(self.parse_break_expression(at_boundary));

        primary.build()
    }

    fn parse_continue_primary_expression(&mut self) -> PrimaryExpressionSyntax {
        let start = self.peek().full_range().start();
        let mut primary = PrimaryExpressionSyntax::builder(self.syntax_source(), start);

        primary.push_continue_expression(self.parse_continue_expression());

        primary.build()
    }

    fn parse_invalid_primary_expression_start(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> PrimaryExpressionSyntax {
        let start = self.peek().full_range().start();

        let mut builder = PrimaryExpressionSyntax::builder(self.syntax_source(), start);

        let actual = self.peek();
        let source = self.syntax_source();

        self.record_syntax_diagnostic(diagnostic::expected_expression(&source, &actual));

        self.recover_current_and_until_predicate(&mut builder, |parser| parser.at_primary_tail_boundary(at_boundary));

        builder.build()
    }

    fn parse_unknown_primary_expression(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> PrimaryExpressionSyntax {
        let start = self.peek().full_range().start();
        let mut builder = PrimaryExpressionSyntax::builder(self.syntax_source(), start);
        let actual = self.peek();
        let source = self.syntax_source();

        self.record_syntax_diagnostic(diagnostic::expected_expression(&source, &actual));

        self.recover_current_and_until_predicate(&mut builder, |parser| parser.at_primary_tail_boundary(at_boundary));

        builder.build()
    }

    pub(in crate::parser) fn recover_expression_nesting_limit(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> ExpressionSyntax {
        let start = self.peek().full_range().start();
        let mut builder = PrimaryExpressionSyntax::builder(self.syntax_source(), start);

        self.recover_until_predicate(&mut builder, |parser| parser.at_primary_tail_boundary(at_boundary));

        let primary = builder.build();

        self.primary_to_expression(primary)
    }

    /// Keeps an expression and skips the rest of its chain, because the tree would be too deep.
    pub(in crate::parser::expression) fn recover_expression_chain_limit(
        &mut self,
        expression: ExpressionSyntax,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> ExpressionSyntax {
        let start = expression.full_range().start();
        let mut builder = ExpressionSyntax::builder(self.syntax_source(), start);
        let mut depth = DelimiterDepth::default();

        builder.push_expression(expression);

        self.recover_until_predicate(&mut builder, |parser| {
            let kind = parser.peek().kind();
            let is_end = depth.is_at_root() && (at_primary_hard_boundary(kind) || at_boundary(parser));

            depth.observe_grouping(kind);

            is_end
        });

        builder.build()
    }

    fn parse_access_expression(&mut self, at_boundary: &mut dyn FnMut(&mut Parser) -> bool) -> AccessExpressionSyntax {
        self.parse_access_path(at_boundary, false)
    }

    /// Parses an entry of a contract clause. A `<` in it can't compare anything, so it starts generic arguments.
    pub(in crate::parser) fn parse_clause_access_path(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> AccessExpressionSyntax {
        self.parse_access_path(at_boundary, true)
    }

    fn parse_access_path(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
        in_clause: bool,
    ) -> AccessExpressionSyntax {
        let Some(outer) = self.try_enter_syntax_nesting() else {
            let start = self.peek().full_range().start();
            let mut builder = AccessExpressionSyntax::builder(self.syntax_source(), start);

            self.recover_until_predicate(&mut builder, |parser| parser.at_primary_tail_boundary(at_boundary));

            return builder.build();
        };

        let start = self.peek().full_range().start();
        let mut builder = AccessExpressionSyntax::builder(self.syntax_source(), start);

        match self.peek().kind() {
            SyntaxKind::IdentifierToken => {
                builder.push_identifier_token(self.parse_identifier());

                if self.at(SyntaxKind::DotToken) && self.lookahead(1).kind() == SyntaxKind::SelfValueKeyword {
                    builder.push_member_access_operation(self.parse_self_member_operation());
                }
            }
            SyntaxKind::SelfValueKeyword => {
                builder.push_self_token(self.expect(SyntaxKind::SelfValueKeyword));
            }
            SyntaxKind::InternalKeyword => {
                builder.push_internal_token(self.expect(SyntaxKind::InternalKeyword));
                builder.push_access_expression(self.parse_access_path(at_boundary, in_clause));
            }
            SyntaxKind::OpenParenToken => {
                builder.push_open_paren_token(self.expect(SyntaxKind::OpenParenToken));
                builder.push_access_expression(self.parse_access_path(at_boundary, in_clause));
                builder.push_close_paren_token(self.expect(SyntaxKind::CloseParenToken));
            }
            _ => {
                self.report_unexpected_token(SyntaxKind::IdentifierToken);

                self.recover_current_and_until_predicate(&mut builder, |parser| {
                    parser.at_primary_tail_boundary(at_boundary)
                });
            }
        }

        self.parse_access_expression_postfixes(&mut builder, at_boundary, in_clause);

        let expression = builder.build();

        self.leave_syntax_nesting(outer);

        expression
    }

    fn parse_access_expression_postfixes(
        &mut self,
        builder: &mut bray_syntax::AccessExpressionSyntaxBuilder,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
        in_clause: bool,
    ) {
        loop {
            if at_boundary(self) {
                break;
            }

            match self.peek().kind() {
                SyntaxKind::DotToken => {
                    builder.push_member_access_operation(self.parse_member_access_operation());
                }
                SyntaxKind::DotStarToken => {
                    builder.push_target_selection_operation(self.parse_target_selection_operation());
                }
                SyntaxKind::OpenBracketToken if self.should_parse_slice_index_operation() => {
                    builder.push_slice_index_operation(self.parse_slice_index_operation(at_boundary));
                }
                SyntaxKind::OpenBracketToken => {
                    builder.push_element_index_operation(self.parse_element_index_operation(at_boundary));
                }
                SyntaxKind::LessToken if in_clause => {
                    builder.push_generic_argument_list(self.parse_generic_argument_list());
                }
                _ => break,
            }

            if !self.try_wrap_syntax() {
                self.recover_until_predicate(builder, |parser| parser.at_primary_tail_boundary(at_boundary));
                break;
            }
        }
    }

    pub(in crate::parser::expression) fn missing_expression(&mut self) -> ExpressionSyntax {
        let primary = self.missing_primary_expression();

        self.primary_to_expression(primary)
    }

    pub(in crate::parser::expression) fn missing_primary_expression(&mut self) -> PrimaryExpressionSyntax {
        let start = self.peek().full_range().start();
        let mut builder = PrimaryExpressionSyntax::builder(self.syntax_source(), start);

        builder.push_token(self.expect(SyntaxKind::IdentifierToken));

        builder.build()
    }
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::DiagnosticKind;
    use bray_source::{TextRange, TextSize};
    use bray_syntax::{ExpressionSyntax, PrimaryExpressionSyntax, SyntaxKind, SyntaxText};

    use crate::parser::expression::test_support::{
        parse_expression_until_semicolon_for_test, primary_contains_child_kind_for_test,
    };
    use crate::test_support::diagnostic_kinds;

    #[test]
    fn grouped_conditions_accept_assignment_blocks_and_nested_initializers() {
        for source in [
            "if !(value matches none || { value = none; yield false; }) { 11; };",
            "if (ready && ({ value = none; yield true; })) { 11; };",
            "({ value = none; yield false; });",
            "{ value = { let result = 1; yield result; }, other = 2 };",
        ] {
            let (expression, diagnostics) = parse_expression_until_semicolon_for_test(source);

            assert!(diagnostics.is_empty(), "{source}: {diagnostics:?}");
            assert_eq!(expression.full_text(), source.trim_end_matches(';'));
        }
    }

    #[test]
    fn tuple_recovery_stops_at_hard_boundaries() {
        for (source, boundary) in [
            ("(first second;", SyntaxKind::SemicolonToken),
            ("(first second]", SyntaxKind::CloseBracketToken),
            ("(first second}", SyntaxKind::CloseBraceToken),
        ] {
            let snapshot = bray_testing::test_source_snapshot(source);
            let mut parser = super::Parser::new(snapshot);
            let expression = parser.parse_expression_until(&mut |parser| parser.at(SyntaxKind::SemicolonToken));

            assert!(parser.at(boundary), "{source}");
            assert!(!parser.finish().is_empty(), "{source}");
            assert!(expression.is_recovered(), "{source}");
            assert_eq!(expression.full_text(), "(first second");
        }
    }

    #[test]
    fn parser_parses_grouped_tuple_array_literals_structs_and_leading_dot_variants() {
        let cases = [
            ("(value);", "(value)", SyntaxKind::GroupedExpression),
            ("(value, next,);", "(value, next,)", SyntaxKind::TupleExpression),
            ("[value, next,];", "[value, next,]", SyntaxKind::ArrayExpression),
            ("[value; 3];", "[value; 3]", SyntaxKind::ArrayExpression),
            ("Point { x = 1, };", "Point { x = 1, }", SyntaxKind::StructConstructionBody),
            ("{ x = 1 };", "{ x = 1 }", SyntaxKind::StructConstructionBody),
            (".Some(1);", ".Some(1)", SyntaxKind::LeadingDotVariantExpression),
            ("true;", "true", SyntaxKind::LiteralExpression),
            ("unit;", "unit", SyntaxKind::UnitExpression),
            ("none;", "none", SyntaxKind::AbsenceExpression),
        ];

        for (source_text, expected_text, expected_kind) in cases {
            let (expression, diagnostics) = parse_expression_until_semicolon_for_test(source_text);

            assert_eq!(expression.full_text(), expected_text, "{source_text}");

            assert!(
                expression.tokens().next().is_some_and(|token| !token.is_missing()),
                "{source_text}"
            );

            assert!(first_primary_expression(&expression).is_some(), "{source_text}");

            assert!(
                first_primary_expression(&expression)
                    .is_some_and(|primary| { primary_contains_child_kind_for_test(&primary, expected_kind) }),
                "{source_text}"
            );

            assert!(diagnostics.is_empty(), "{source_text}: {diagnostics:?}");
        }
    }

    #[test]
    fn parser_reports_missing_close_for_grouped_expression_at_insertion_point() {
        let (expression, diagnostics) = parse_expression_until_semicolon_for_test("(value next;");

        let token = match expression
            .primary_expression()
            .and_then(|primary| primary.tuple_expressions().next())
            .map(|tuple| tuple.close_paren_token())
        {
            Some(token) => token,
            None => panic!("tuple close paren token should be present"),
        };

        assert_eq!(expression.full_text(), "(value next");
        assert!(token.is_missing());
        assert_eq!(token.range(), TextRange::empty(TextSize::new(11)));

        assert_eq!(
            diagnostic_kinds(&diagnostics),
            [
                DiagnosticKind::SyntaxExpectedToken,
                DiagnosticKind::SyntaxExpectedToken
            ]
        );
    }

    #[test]
    fn parser_reports_expected_expression_for_invalid_primary_expression_start() {
        let (expression, diagnostics) = parse_expression_until_semicolon_for_test("@value;");

        let primary = match expression.primary_expression() {
            Some(primary) => primary,
            None => panic!("expected primary expression"),
        };

        let skipped_syntax = primary.skipped_syntax().collect::<Vec<_>>();

        let [skipped] = skipped_syntax.as_slice() else {
            panic!("expected skipped invalid primary syntax: {skipped_syntax:?}");
        };

        assert_eq!(expression.full_text(), "@value");
        assert_eq!(skipped.full_text(), "@value");

        bray_testing::assert_goal_state_diagnostic_kind(&diagnostics, DiagnosticKind::SyntaxExpectedExpression);

        assert_eq!(diagnostic_kinds(&diagnostics), [DiagnosticKind::SyntaxExpectedExpression]);
    }

    #[test]
    fn parser_reports_expected_expression_for_unknown_primary_expression_start() {
        let (expression, diagnostics) = parse_expression_until_semicolon_for_test("consume output.write(borrowed);");

        let primary = expression
            .primary_expression()
            .unwrap_or_else(|| panic!("expected primary expression"));

        let skipped_syntax = primary.skipped_syntax().collect::<Vec<_>>();

        let [skipped] = skipped_syntax.as_slice() else {
            panic!("expected skipped unknown primary syntax: {skipped_syntax:?}");
        };

        assert_eq!(skipped.full_text(), "consume output.write(borrowed");

        assert_eq!(diagnostic_kinds(&diagnostics), [DiagnosticKind::SyntaxExpectedExpression]);
    }

    #[test]
    fn parser_reports_skipped_internal_access_targets() {
        let (expression, diagnostics) = parse_expression_until_semicolon_for_test("internal 5;");

        assert_eq!(expression.full_text(), "internal 5");
        assert!(expression.is_recovered());

        assert_eq!(diagnostic_kinds(&diagnostics), [DiagnosticKind::SyntaxExpectedToken]);
    }

    #[test]
    fn parser_rejects_removed_async_block_syntax() {
        let (expression, diagnostics) = parse_expression_until_semicolon_for_test("async { return value; };");

        assert!(expression.is_recovered());

        assert_eq!(diagnostic_kinds(&diagnostics), [DiagnosticKind::SyntaxExpectedExpression]);
    }

    fn first_primary_expression(expression: &ExpressionSyntax) -> Option<PrimaryExpressionSyntax> {
        expression
            .primary_expression()
            .or_else(|| expression.expressions().find_map(|child| first_primary_expression(&child)))
    }
}
