use bray_syntax::{ExpressionSyntax, SyntaxKind};

use crate::parser::state::Parser;

const PREFIX_RIGHT_BINDING_POWER: u8 = 20;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum OperatorAssociativity {
    Left,
    Right,
    None,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct InfixOperator {
    left_binding_power: u8,
    right_binding_power: u8,
    associativity: OperatorAssociativity,
}

impl Parser {
    pub(in crate::parser) fn parse_expression_until(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> ExpressionSyntax {
        let Some(outer) = self.try_enter_syntax_nesting() else {
            return self.recover_expression_nesting_limit(at_boundary);
        };

        let expression = self.parse_assignment_expression_until(at_boundary);

        self.leave_syntax_nesting(outer);

        expression
    }

    pub(in crate::parser) fn parse_non_assignment_expression_until(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> ExpressionSyntax {
        self.parse_expression_with_min_binding_power_until(at_boundary, 0)
    }

    fn parse_assignment_expression_until(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> ExpressionSyntax {
        let left = self.parse_non_assignment_expression_until(at_boundary);

        if at_boundary(self) || !at_assignment_operator(self.peek().kind()) {
            return left;
        }

        let start = left.full_range().start();
        let mut builder = ExpressionSyntax::builder(self.syntax_source(), start);

        builder.push_expression(left);
        builder.push_operator_token(self.consume());
        builder.push_expression(self.parse_expression_until(at_boundary));

        builder.build()
    }

    pub(in crate::parser::expression) fn parse_expression_with_min_binding_power_until(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
        min_binding_power: u8,
    ) -> ExpressionSyntax {
        let Some(outer) = self.try_enter_syntax_nesting() else {
            return self.recover_expression_nesting_limit(at_boundary);
        };

        let mut expression = self.parse_prefix_expression_until(at_boundary);
        let mut non_associative_binding_power = None;

        loop {
            if at_boundary(self) {
                break;
            }

            let Some(operator) = infix_operator(self.peek().kind()) else {
                break;
            };

            if self.at_chained_operator() {
                break;
            }

            if non_associative_binding_power == Some(operator.left_binding_power) {
                self.reject_chained_operator();
                break;
            }

            if operator.left_binding_power < min_binding_power {
                break;
            }

            let start = expression.full_range().start();
            let mut builder = ExpressionSyntax::builder(self.syntax_source(), start);

            builder.push_expression(expression);

            let token = self.consume();
            let is_pattern_test = token.kind() == SyntaxKind::MatchesKeyword;

            builder.push_operator_token(token);

            if is_pattern_test {
                builder.push_case_pattern(self.parse_case_pattern_until(at_boundary));
            } else {
                builder.push_expression(
                    self.parse_expression_with_min_binding_power_until(at_boundary, operator.right_binding_power),
                );
            }

            expression = builder.build();

            if !self.try_wrap_syntax() {
                expression = self.recover_expression_chain_limit(expression, at_boundary);
                break;
            }

            if operator.associativity == OperatorAssociativity::None {
                non_associative_binding_power = Some(operator.left_binding_power);
            }
        }

        self.leave_syntax_nesting(outer);

        expression
    }

    fn parse_prefix_expression_until(&mut self, at_boundary: &mut dyn FnMut(&mut Parser) -> bool) -> ExpressionSyntax {
        if at_boundary(self) {
            return self.missing_expression();
        }

        if !at_unary_operator(self.peek().kind()) {
            return self.parse_postfix_expression_until(at_boundary);
        }

        let start = self.peek().full_range().start();
        let mut builder = ExpressionSyntax::builder(self.syntax_source(), start);

        builder.push_operator_token(self.consume());

        builder.push_expression(
            self.parse_expression_with_min_binding_power_until(at_boundary, PREFIX_RIGHT_BINDING_POWER),
        );

        builder.build()
    }
}

pub(in crate::parser) fn at_infix_operator(kind: SyntaxKind) -> bool {
    infix_operator(kind).is_some()
}

fn at_assignment_operator(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::EqualsToken
            | SyntaxKind::PlusEqualsToken
            | SyntaxKind::MinusEqualsToken
            | SyntaxKind::StarEqualsToken
            | SyntaxKind::SlashEqualsToken
            | SyntaxKind::PercentEqualsToken
            | SyntaxKind::AtEqualsToken
            | SyntaxKind::AmpersandEqualsToken
            | SyntaxKind::PipeEqualsToken
            | SyntaxKind::CaretEqualsToken
            | SyntaxKind::LessLessEqualsToken
            | SyntaxKind::GreaterGreaterEqualsToken
            | SyntaxKind::StarStarEqualsToken
    )
}

fn infix_operator(kind: SyntaxKind) -> Option<InfixOperator> {
    let (left_binding_power, right_binding_power, associativity) = match kind {
        SyntaxKind::DotDotToken => (0, 1, OperatorAssociativity::None),
        SyntaxKind::PipePipeToken => (1, 2, OperatorAssociativity::Left),
        SyntaxKind::AmpersandAmpersandToken => (3, 4, OperatorAssociativity::Left),
        SyntaxKind::MatchesKeyword
        | SyntaxKind::EqualsEqualsToken
        | SyntaxKind::BangEqualsToken
        | SyntaxKind::LessToken
        | SyntaxKind::LessEqualsToken
        | SyntaxKind::GreaterToken
        | SyntaxKind::GreaterEqualsToken => (5, 6, OperatorAssociativity::None),
        SyntaxKind::PipeToken => (7, 8, OperatorAssociativity::Left),
        SyntaxKind::CaretToken => (9, 10, OperatorAssociativity::Left),
        SyntaxKind::AmpersandToken => (11, 12, OperatorAssociativity::Left),
        SyntaxKind::LessLessToken | SyntaxKind::GreaterGreaterToken => (13, 14, OperatorAssociativity::Left),
        SyntaxKind::PlusToken | SyntaxKind::MinusToken => (15, 16, OperatorAssociativity::Left),
        SyntaxKind::StarToken | SyntaxKind::SlashToken | SyntaxKind::PercentToken | SyntaxKind::AtToken => {
            (17, 18, OperatorAssociativity::Left)
        }
        SyntaxKind::StarStarToken => (21, 20, OperatorAssociativity::Right),
        _ => return None,
    };

    Some(InfixOperator {
        left_binding_power,
        right_binding_power,
        associativity,
    })
}

fn at_unary_operator(kind: SyntaxKind) -> bool {
    matches!(kind, SyntaxKind::MinusToken | SyntaxKind::TildeToken | SyntaxKind::BangToken)
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::DiagnosticKind;
    use bray_syntax::{SyntaxKind, SyntaxText};
    use bray_testing::test_source_store as source_store;

    use crate::parser::state::{MAX_SYNTAX_TREE_DEPTH, Parser};
    use crate::test_support::{diagnostic_kinds, source};

    #[test]
    fn parser_rejects_chained_comparisons_after_every_expression_prefix() {
        for text in [
            "module app; func f(pos a: i32, pos b: bool) -> bool { return a > 0 != b; }",
            "module app; func f(pos a: i32, pos b: bool) -> bool { return trusted a > 0 != b; }",
            "module app; func f(pos a: i32, pos b: bool) -> bool { let c: bool = a > 0 != b; return c; }",
        ] {
            let sources = source_store([text]);
            let result = crate::parser::parse_compilation_unit(&sources);

            assert!(
                diagnostic_kinds(result.diagnostics()).contains(&DiagnosticKind::SyntaxUnexpectedToken),
                "{text}"
            );
        }
    }

    #[test]
    fn parser_parses_expression_precedence_and_associativity() {
        let sources = source_store(["left + right * -tail ** middle ** end;"]);
        let snapshot = source(&sources, 0);

        let mut parser = Parser::new(snapshot);
        let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken);

        let expression = parser.parse_expression_until(&mut boundary);
        let diagnostics = parser.finish();
        let children = expression.expressions().collect::<Vec<_>>();

        let [left, right] = children.as_slice() else {
            panic!("expected binary expression children: {children:?}");
        };

        assert_eq!(expression.full_text(), "left + right * -tail ** middle ** end");

        assert_eq!(
            expression.operator_token().map(|token| token.kind()),
            Some(SyntaxKind::PlusToken)
        );

        assert!(left.primary_expression().is_some());

        assert_eq!(right.operator_token().map(|token| token.kind()), Some(SyntaxKind::StarToken));

        let [factor, negation]: [_; 2] = right
            .expressions()
            .collect::<Vec<_>>()
            .try_into()
            .expect("multiplication has two operands");

        let [power]: [_; 1] = negation
            .expressions()
            .collect::<Vec<_>>()
            .try_into()
            .expect("negation has one operand");

        let [base, exponent]: [_; 2] = power
            .expressions()
            .collect::<Vec<_>>()
            .try_into()
            .expect("power has a base and an exponent");

        let [exponent_base, exponent_power]: [_; 2] = exponent
            .expressions()
            .collect::<Vec<_>>()
            .try_into()
            .expect("the outer exponent is itself a power");

        assert_eq!(factor.full_text().trim(), "right");

        assert_eq!(
            negation.operator_token().map(|token| token.kind()),
            Some(SyntaxKind::MinusToken)
        );

        assert_eq!(
            power.operator_token().map(|token| token.kind()),
            Some(SyntaxKind::StarStarToken)
        );

        assert_eq!(base.full_text().trim(), "tail");

        assert_eq!(
            exponent.operator_token().map(|token| token.kind()),
            Some(SyntaxKind::StarStarToken)
        );

        assert_eq!(exponent_base.full_text().trim(), "middle");
        assert_eq!(exponent_power.full_text().trim(), "end");

        assert!(diagnostics.is_empty());
    }

    #[test]
    fn parser_parses_assignment_as_right_associative() {
        let sources = source_store(["left = middle = right;"]);
        let snapshot = source(&sources, 0);

        let mut parser = Parser::new(snapshot);
        let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken);

        let expression = parser.parse_expression_until(&mut boundary);
        let diagnostics = parser.finish();
        let children = expression.expressions().collect::<Vec<_>>();

        let [_left, right] = children.as_slice() else {
            panic!("expected assignment expression children: {children:?}");
        };

        assert_eq!(expression.full_text(), "left = middle = right");

        assert_eq!(
            expression.operator_token().map(|token| token.kind()),
            Some(SyntaxKind::EqualsToken)
        );

        assert_eq!(right.operator_token().map(|token| token.kind()), Some(SyntaxKind::EqualsToken));

        assert!(diagnostics.is_empty());
    }

    #[test]
    fn parser_preserves_every_compound_assignment_operator() {
        let cases = [
            ("+=", SyntaxKind::PlusEqualsToken),
            ("-=", SyntaxKind::MinusEqualsToken),
            ("*=", SyntaxKind::StarEqualsToken),
            ("/=", SyntaxKind::SlashEqualsToken),
            ("%=", SyntaxKind::PercentEqualsToken),
            ("@=", SyntaxKind::AtEqualsToken),
            ("&=", SyntaxKind::AmpersandEqualsToken),
            ("|=", SyntaxKind::PipeEqualsToken),
            ("^=", SyntaxKind::CaretEqualsToken),
            ("<<=", SyntaxKind::LessLessEqualsToken),
            (">>=", SyntaxKind::GreaterGreaterEqualsToken),
            ("**=", SyntaxKind::StarStarEqualsToken),
        ];

        for (spelling, kind) in cases {
            let source_text = format!("left {spelling} right;");
            let sources = source_store([source_text.as_str()]);
            let snapshot = source(&sources, 0);
            let mut parser = Parser::new(snapshot);
            let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken);

            let expression = parser.parse_expression_until(&mut boundary);
            let diagnostics = parser.finish();

            assert_eq!(expression.full_text(), format!("left {spelling} right"));

            assert_eq!(expression.operator_token().map(|token| token.kind()), Some(kind));

            assert!(diagnostics.is_empty(), "{spelling}: {diagnostics:?}");
        }
    }

    #[test]
    fn parser_non_assignment_expression_stops_before_assignment() {
        let sources = source_store(["left = right;"]);
        let snapshot = source(&sources, 0);

        let mut parser = Parser::new(snapshot);
        let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken);

        let expression = parser.parse_non_assignment_expression_until(&mut boundary);

        assert_eq!(expression.full_text(), "left ");
        assert_eq!(parser.peek().kind(), SyntaxKind::EqualsToken);

        let diagnostics = parser.finish();

        assert!(diagnostics.is_empty());
    }

    #[test]
    fn pattern_conditions_stop_before_a_second_comparison() {
        for text in [
            "value matches 0 matches 1;",
            "value matches 0 == true;",
            "value < other matches _;",
        ] {
            let sources = source_store([text]);
            let mut parser = Parser::new(source(&sources, 0));

            let expression = parser.parse_expression_until(&mut |parser| parser.at(SyntaxKind::SemicolonToken));

            assert!(!parser.at(SyntaxKind::SemicolonToken), "{text}: {expression:?}");

            assert!(parser.finish().is_empty());
        }
    }

    #[test]
    fn pattern_conditions_group_patterns_inside_boolean_operators() {
        let sources = source_store(["value + 1 matches 0 | 1 && flag;"]);
        let mut parser = Parser::new(source(&sources, 0));

        let expression = parser.parse_expression_until(&mut |parser| parser.at(SyntaxKind::SemicolonToken));

        assert_eq!(
            expression
                .operator_token()
                .expect("fixture `operator_token` call must succeed")
                .kind(),
            SyntaxKind::AmpersandAmpersandToken
        );

        let tested = expression
            .expressions()
            .next()
            .expect("fixture iterator must provide its expected item");

        assert_eq!(
            tested
                .operator_token()
                .expect("fixture `operator_token` call must succeed")
                .kind(),
            SyntaxKind::MatchesKeyword
        );

        assert_eq!(tested.case_patterns().count(), 1);

        assert_eq!(
            tested
                .expressions()
                .next()
                .expect("fixture iterator must provide its expected item")
                .operator_token()
                .expect("fixture `operator_token` call must succeed")
                .kind(),
            SyntaxKind::PlusToken
        );

        assert!(parser.finish().is_empty());
    }

    #[test]
    fn parser_leaves_second_comparison_for_recovery() {
        let sources = source_store(["left < middle < right;"]);
        let snapshot = source(&sources, 0);

        let mut parser = Parser::new(snapshot);
        let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken);

        let expression = parser.parse_expression_until(&mut boundary);

        assert_eq!(expression.full_text(), "left < middle ");
        assert_eq!(parser.peek().kind(), SyntaxKind::LessToken);

        let diagnostics = parser.finish();

        assert!(diagnostics.is_empty());
    }

    #[test]
    fn parser_parses_half_open_range_below_logical_or() {
        let sources = source_store(["left || middle..right || tail;"]);
        let snapshot = source(&sources, 0);

        let mut parser = Parser::new(snapshot);
        let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken);

        let expression = parser.parse_expression_until(&mut boundary);
        let diagnostics = parser.finish();
        let operands = expression.expressions().collect::<Vec<_>>();

        let [left, right] = operands.as_slice() else {
            panic!("expected range expression operands: {operands:?}");
        };

        assert_eq!(expression.full_text(), "left || middle..right || tail");

        assert_eq!(
            expression.operator_token().map(|token| token.kind()),
            Some(SyntaxKind::DotDotToken)
        );

        assert_eq!(left.operator_token().map(|token| token.kind()), Some(SyntaxKind::PipePipeToken));

        assert_eq!(
            right.operator_token().map(|token| token.kind()),
            Some(SyntaxKind::PipePipeToken)
        );

        assert!(diagnostics.is_empty());
    }

    #[test]
    fn parser_leaves_second_range_for_recovery() {
        let sources = source_store(["start..middle..end;"]);
        let snapshot = source(&sources, 0);

        let mut parser = Parser::new(snapshot);
        let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken);

        let expression = parser.parse_expression_until(&mut boundary);

        assert_eq!(expression.full_text(), "start..middle");
        assert_eq!(parser.peek().kind(), SyntaxKind::DotDotToken);
        assert!(parser.finish().is_empty());
    }

    #[test]
    fn parser_continues_from_comparison_into_logical_operator() {
        let sources = source_store(["left < middle && middle < right;"]);
        let snapshot = source(&sources, 0);

        let mut parser = Parser::new(snapshot);
        let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken);

        let expression = parser.parse_expression_until(&mut boundary);

        assert_eq!(expression.full_text(), "left < middle && middle < right");

        assert_eq!(
            expression.operator_token().map(|token| token.kind()),
            Some(SyntaxKind::AmpersandAmpersandToken)
        );

        assert_eq!(parser.peek().kind(), SyntaxKind::SemicolonToken);

        let diagnostics = parser.finish();

        assert!(diagnostics.is_empty());
    }

    #[test]
    fn parser_inserts_missing_expression_operand_at_boundary() {
        let sources = source_store(["value + ;"]);
        let snapshot = source(&sources, 0);

        let mut parser = Parser::new(snapshot);
        let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken);

        let expression = parser.parse_expression_until(&mut boundary);
        let diagnostics = parser.finish();
        let children = expression.expressions().collect::<Vec<_>>();

        let [_left, right] = children.as_slice() else {
            panic!("expected binary expression children: {children:?}");
        };

        let primary = match right.primary_expression() {
            Some(primary) => primary,
            None => panic!("expected missing primary expression"),
        };

        let token = match primary.primary_token() {
            Some(token) => token,
            None => panic!("expected missing primary token"),
        };

        assert_eq!(expression.full_text(), "value + ");
        assert!(token.is_missing());

        assert_eq!(diagnostic_kinds(&diagnostics), [DiagnosticKind::SyntaxExpectedToken]);
    }

    #[test]
    fn chains_up_to_the_depth_limit_have_no_errors() {
        for (start, link, end) in CHAINS {
            assert_eq!(chain_diagnostics(start, link, end, MAX_SYNTAX_TREE_DEPTH - STARTING_DEPTH), []);
        }
    }

    #[test]
    fn chains_beyond_the_depth_limit_report_it_once_and_keep_their_text() {
        for (start, link, end) in CHAINS {
            assert_eq!(
                chain_diagnostics(start, link, end, 2 * MAX_SYNTAX_TREE_DEPTH),
                [DiagnosticKind::SyntaxNestingLimitExceeded]
            );
        }
    }

    /// Without what the parser remembers about each `<`, this would take longer than anyone can wait.
    #[test]
    fn a_long_condition_of_comparisons_reads_each_one_once() {
        assert_eq!(chain_diagnostics("a < b", " && a < b", "", 200), []);
        assert_eq!(chain_diagnostics("if a < b", " || a < b", " { c; }", 200), []);
    }

    #[test]
    fn a_generic_call_after_many_comparisons_is_still_a_call() {
        let text = format!("{}make<u32>(b)", "a < b && ".repeat(100));
        let sources = source_store([format!("{text};")]);
        let mut parser = Parser::new(source(&sources, 0));

        let expression =
            parser.parse_expression_until(&mut |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken));

        let last = expression.expressions().last().expect("the condition has a last part");

        assert_eq!(expression.full_text(), text);
        assert_eq!(last.call_operations().count(), 1);
        assert!(parser.finish().is_empty());
    }

    /// More than how deep the start and the end of each chain go.
    const STARTING_DEPTH: usize = 8;

    /// Expressions that grow by a link, as their start, the link and their end.
    const CHAINS: [(&str, &str, &str); 6] = [
        ("a", " + a", ""),
        ("a", ".next", ""),
        ("a", "()", ""),
        ("if a", " && a", " { b; }"),
        ("if a", " || a", " { b; }"),
        ("if a { b; }", " else if a { b; }", ""),
    ];

    fn chain_diagnostics(start: &str, link: &str, end: &str, links: usize) -> Vec<DiagnosticKind> {
        let text = format!("{start}{}{end}", link.repeat(links));
        let sources = source_store([format!("{text};")]);
        let mut parser = Parser::new(source(&sources, 0));

        let expression =
            parser.parse_expression_until(&mut |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken));

        assert_eq!(expression.full_text(), text);
        assert_eq!(parser.peek().kind(), SyntaxKind::SemicolonToken);

        diagnostic_kinds(&parser.finish())
    }
}
