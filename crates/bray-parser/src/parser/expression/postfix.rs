use bray_diagnostics::DiagnosticNoteKind;
use bray_syntax::{
    CallOperationSyntax, ConversionOperationSyntax, ElementIndexOperationSyntax, ExpressionSyntax,
    ExpressionSyntaxBuilder, GenericArgumentListSyntax, MemberAccessOperationSyntax,
    NullablePropagationOperationSyntax, PrimaryExpressionSyntax, SliceIndexOperationSyntax, SyntaxKind, SyntaxToken,
    TargetSelectionOperationSyntax,
};

use crate::parser::state::Parser;

#[derive(Clone, Copy)]
pub(super) enum PostfixOperationStart {
    MemberAccess,
    TargetSelection,
    Index,
    Parenthesized,
    Generic,
    NullablePropagation,
    Conversion,
}

impl Parser {
    pub(in crate::parser::expression) fn parse_postfix_expression_until(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> ExpressionSyntax {
        let primary = self.parse_primary_expression_until(at_boundary);
        let mut expression = self.primary_to_expression(primary);

        loop {
            if at_boundary(self) {
                break;
            }

            let Some(operation) = postfix_operation_start(self.peek().kind()) else {
                break;
            };

            expression = match operation {
                PostfixOperationStart::MemberAccess => self.parse_member_access_postfix(expression, at_boundary),
                PostfixOperationStart::TargetSelection => self.parse_target_selection_postfix(expression),
                PostfixOperationStart::Index if self.should_parse_slice_index_operation() => {
                    self.parse_slice_index_postfix(expression, at_boundary)
                }
                PostfixOperationStart::Index => self.parse_element_index_postfix(expression, at_boundary),
                PostfixOperationStart::Parenthesized => self.parse_call_postfix(expression),
                PostfixOperationStart::Generic => match self.generic_argument_list_follower() {
                    Some(SyntaxKind::OpenParenToken) => self.parse_call_postfix(expression),
                    Some(_) => self.parse_generic_application_postfix(expression, at_boundary),
                    None => break,
                },
                PostfixOperationStart::NullablePropagation => self.parse_nullable_propagation_postfix(expression),
                PostfixOperationStart::Conversion => self.parse_conversion_postfix(expression, at_boundary),
            };

            if !self.try_wrap_syntax() {
                return self.recover_expression_chain_limit(expression, at_boundary);
            }
        }

        expression
    }

    pub(in crate::parser::expression) fn primary_to_expression(
        &mut self,
        primary: PrimaryExpressionSyntax,
    ) -> ExpressionSyntax {
        let start = primary.full_range().start();
        let mut builder = ExpressionSyntax::builder(self.syntax_source(), start);

        builder.push_primary_expression(primary);

        builder.build()
    }

    /// Parses a member access after an expression, and the body of a construction when one follows, as in
    /// `Holder<u32>.Entry { value = 1 }`.
    fn parse_member_access_postfix(
        &mut self,
        expression: ExpressionSyntax,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> ExpressionSyntax {
        let start = expression.full_range().start();
        let mut builder = ExpressionSyntax::builder(self.syntax_source(), start);

        builder.push_expression(expression);
        builder.push_member_access_operation(self.parse_member_access_operation());
        self.parse_construction_body_postfix(&mut builder, at_boundary);

        builder.build()
    }

    fn parse_target_selection_postfix(&mut self, expression: ExpressionSyntax) -> ExpressionSyntax {
        let start = expression.full_range().start();
        let mut builder = ExpressionSyntax::builder(self.syntax_source(), start);

        builder.push_expression(expression);
        builder.push_target_selection_operation(self.parse_target_selection_operation());

        builder.build()
    }

    fn parse_element_index_postfix(
        &mut self,
        expression: ExpressionSyntax,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> ExpressionSyntax {
        let start = expression.full_range().start();
        let mut builder = ExpressionSyntax::builder(self.syntax_source(), start);

        builder.push_expression(expression);
        builder.push_element_index_operation(self.parse_element_index_operation(at_boundary));

        builder.build()
    }

    fn parse_call_postfix(&mut self, expression: ExpressionSyntax) -> ExpressionSyntax {
        let start = expression.full_range().start();
        let mut builder = ExpressionSyntax::builder(self.syntax_source(), start);

        builder.push_expression(expression);
        builder.push_call_operation(self.parse_call_operation());

        builder.build()
    }

    /// Parses a generic argument list after an expression, and the body of a construction when one follows, as in
    /// `Holder<u32> { value = 1 }`.
    fn parse_generic_application_postfix(
        &mut self,
        expression: ExpressionSyntax,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> ExpressionSyntax {
        let start = expression.full_range().start();
        let mut builder = ExpressionSyntax::builder(self.syntax_source(), start);

        builder.push_expression(expression);
        builder.push_generic_argument_list(self.parse_expression_generic_argument_list());
        self.parse_construction_body_postfix(&mut builder, at_boundary);

        builder.build()
    }

    fn parse_construction_body_postfix(
        &mut self,
        builder: &mut ExpressionSyntaxBuilder,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) {
        if self.at(SyntaxKind::OpenBraceToken) && !at_boundary(self) {
            builder.push_struct_construction_body(self.parse_struct_construction_body());
        }
    }

    /// Parses a generic argument list that follows an expression. Its syntax errors suggest that the `<` may have been
    /// meant as a comparison.
    fn parse_expression_generic_argument_list(&mut self) -> GenericArgumentListSyntax {
        self.parse_with_syntax_note(DiagnosticNoteKind::ParenthesizeComparison, Parser::parse_generic_argument_list)
    }

    fn parse_slice_index_postfix(
        &mut self,
        expression: ExpressionSyntax,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> ExpressionSyntax {
        let start = expression.full_range().start();
        let mut builder = ExpressionSyntax::builder(self.syntax_source(), start);

        builder.push_expression(expression);
        builder.push_slice_index_operation(self.parse_slice_index_operation(at_boundary));

        builder.build()
    }

    fn parse_nullable_propagation_postfix(&mut self, expression: ExpressionSyntax) -> ExpressionSyntax {
        let start = expression.full_range().start();
        let mut builder = ExpressionSyntax::builder(self.syntax_source(), start);

        builder.push_expression(expression);
        builder.push_nullable_propagation_operation(self.parse_nullable_propagation_operation());

        builder.build()
    }

    fn parse_conversion_postfix(
        &mut self,
        expression: ExpressionSyntax,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> ExpressionSyntax {
        let start = expression.full_range().start();
        let mut builder = ExpressionSyntax::builder(self.syntax_source(), start);

        builder.push_expression(expression);
        builder.push_conversion_operation(self.parse_conversion_operation(at_boundary));

        builder.build()
    }

    pub(in crate::parser::expression) fn parse_member_access_operation(&mut self) -> MemberAccessOperationSyntax {
        let start = self.peek().full_range().start();
        let mut builder = MemberAccessOperationSyntax::builder(self.syntax_source(), start);

        builder.push_dot_token(self.expect(SyntaxKind::DotToken));

        match self.peek().kind() {
            // Outside this place, the positions in `entry.1.0` are a real number.
            SyntaxKind::DecimalIntegerLiteralToken | SyntaxKind::RealLiteralToken => {
                let index = self.consume_tuple_element_index_after_dot();

                if index.kind() == SyntaxKind::TupleElementIndexToken {
                    builder.push_tuple_element_index_token(index);
                } else {
                    // The lexer already reported a number that is no position, such as `01`.
                    let position = index.range().start();

                    builder.push_skipped_tokens(vec![index]);

                    builder.push_tuple_element_index_token(SyntaxToken::missing(
                        SyntaxKind::TupleElementIndexToken,
                        position,
                    ));
                }
            }
            _ => builder.push_identifier_token(self.parse_identifier()),
        }

        builder.build()
    }

    /// Parses the `.self` after the first name of a path.
    pub(in crate::parser::expression) fn parse_self_member_operation(&mut self) -> MemberAccessOperationSyntax {
        let start = self.peek().full_range().start();
        let mut builder = MemberAccessOperationSyntax::builder(self.syntax_source(), start);

        builder.push_dot_token(self.expect(SyntaxKind::DotToken));
        builder.push_self_token(self.expect(SyntaxKind::SelfValueKeyword));

        builder.build()
    }

    pub(in crate::parser::expression) fn parse_target_selection_operation(&mut self) -> TargetSelectionOperationSyntax {
        let start = self.peek().full_range().start();
        let mut builder = TargetSelectionOperationSyntax::builder(self.syntax_source(), start);

        builder.push_dot_star_token(self.expect(SyntaxKind::DotStarToken));

        builder.build()
    }

    pub(in crate::parser::expression) fn parse_element_index_operation(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> ElementIndexOperationSyntax {
        let start = self.peek().full_range().start();
        let mut builder = ElementIndexOperationSyntax::builder(self.syntax_source(), start);

        builder.push_open_bracket_token(self.expect(SyntaxKind::OpenBracketToken));

        builder
            .push_expression(self.parse_expression_until(&mut |parser| parser.at_element_index_boundary(at_boundary)));

        builder.push_close_bracket_token(self.expect(SyntaxKind::CloseBracketToken));

        builder.build()
    }

    fn parse_call_operation(&mut self) -> CallOperationSyntax {
        let start = self.peek().full_range().start();
        let mut builder = CallOperationSyntax::builder(self.syntax_source(), start);

        if self.at(SyntaxKind::LessToken) {
            builder.push_generic_argument_list(self.parse_expression_generic_argument_list());
        }

        builder.push_argument_list(self.parse_argument_list());

        builder.build()
    }

    pub(in crate::parser::expression) fn parse_slice_index_operation(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> SliceIndexOperationSyntax {
        let start = self.peek().full_range().start();
        let mut builder = SliceIndexOperationSyntax::builder(self.syntax_source(), start);

        builder.push_open_bracket_token(self.expect(SyntaxKind::OpenBracketToken));

        if !self.at(SyntaxKind::DotDotToken) {
            let mut at_start_boundary = |parser: &mut Parser| parser.at_slice_selector_start_boundary(at_boundary);

            builder.push_expression(self.parse_expression_until(&mut at_start_boundary));
        }

        builder.push_dot_dot_token(self.expect(SyntaxKind::DotDotToken));

        if !self.at(SyntaxKind::CloseBracketToken) && !at_boundary(self) {
            let mut at_end_boundary = |parser: &mut Parser| parser.at_slice_selector_end_boundary(at_boundary);

            builder.push_expression(self.parse_expression_until(&mut at_end_boundary));
        }

        builder.push_close_bracket_token(self.expect(SyntaxKind::CloseBracketToken));

        builder.build()
    }

    fn parse_nullable_propagation_operation(&mut self) -> NullablePropagationOperationSyntax {
        let start = self.peek().full_range().start();
        let mut builder = NullablePropagationOperationSyntax::builder(self.syntax_source(), start);

        builder.push_question_token(self.expect(SyntaxKind::QuestionToken));

        builder.build()
    }

    fn parse_conversion_operation(
        &mut self,
        at_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> ConversionOperationSyntax {
        let start = self.peek().full_range().start();

        let mut builder = ConversionOperationSyntax::builder(self.syntax_source(), start);

        let mut at_type_boundary = |parser: &mut Parser| parser.at_conversion_type_boundary(at_boundary);

        builder.push_as_keyword(self.expect(SyntaxKind::AsKeyword));
        builder.push_type_expression(self.parse_type_expression_until(&mut at_type_boundary));

        builder.build()
    }
}

pub(super) const fn postfix_operation_start(kind: SyntaxKind) -> Option<PostfixOperationStart> {
    match kind {
        SyntaxKind::DotToken => Some(PostfixOperationStart::MemberAccess),
        SyntaxKind::DotStarToken => Some(PostfixOperationStart::TargetSelection),
        SyntaxKind::OpenBracketToken => Some(PostfixOperationStart::Index),
        SyntaxKind::OpenParenToken => Some(PostfixOperationStart::Parenthesized),
        SyntaxKind::LessToken => Some(PostfixOperationStart::Generic),
        SyntaxKind::QuestionToken => Some(PostfixOperationStart::NullablePropagation),
        SyntaxKind::AsKeyword => Some(PostfixOperationStart::Conversion),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::{DiagnosticKind, DiagnosticNoteKind};
    use bray_syntax::SeparatedSyntaxNode;
    use bray_syntax::{ExpressionSyntax, SyntaxKind, SyntaxText};
    use bray_testing::test_source_store as source_store;

    use crate::parser::state::Parser;
    use crate::test_support::{diagnostic_kinds, source};

    #[test]
    fn parser_parses_typed_access_call_index_slice_and_conversion_postfixes() {
        let sources = source_store(["target.call(1, named = value)[0][start..end]? as Result;"]);
        let snapshot = source(&sources, 0);

        let mut parser = Parser::new(snapshot);
        let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken);

        let expression = parser.parse_expression_until(&mut boundary);
        let diagnostics = parser.finish();

        assert_eq!(
            expression.full_text(),
            "target.call(1, named = value)[0][start..end]? as Result"
        );

        assert_eq!(count_call_operations(&expression), 1);
        assert_eq!(count_element_index_operations(&expression), 1);
        assert_eq!(count_slice_index_operations(&expression), 1);
        assert_eq!(count_nullable_propagation_operations(&expression), 1);
        assert_eq!(count_conversion_operations(&expression), 1);

        assert!(diagnostics.is_empty());
    }

    #[test]
    fn a_number_that_is_no_position_stays_in_the_member_access_as_skipped_text() {
        for (text, valid) in [("pair.01", false), ("pair.1_0", false), ("pair.10", true)] {
            let sources = source_store([text]);
            let mut parser = Parser::new(source(&sources, 0));
            let expression = parser.parse_expression_until(&mut |_| false);

            assert_eq!(expression.full_text(), text);
            assert_eq!(expression.is_recovered(), !valid, "{text}");
        }
    }

    #[test]
    fn positions_after_each_other_are_no_real_number() {
        for (text, positions) in [
            ("entry.1.0", 2),
            ("entry.1.2.3", 3),
            ("entry.0.10.value", 2),
        ] {
            let sources = source_store([text]);
            let mut parser = Parser::new(source(&sources, 0));
            let expression = parser.parse_expression_until(&mut |_| false);

            assert_eq!(expression.full_text(), text);
            assert!(!expression.is_recovered(), "{text}");
            assert!(parser.finish().is_empty(), "{text}");

            let mut found = 0;

            bray_syntax::walk_syntax_node(&expression, |event| {
                if let bray_syntax::SyntaxWalkEvent::Token(token) = event {
                    found += usize::from(token.kind() == SyntaxKind::TupleElementIndexToken);
                }

                bray_syntax::SyntaxWalkControl::Continue
            });

            assert_eq!(found, positions, "{text}");
        }
    }

    #[test]
    fn conversion_targets_preserve_generic_arguments_and_comparison_boundaries() {
        for (text, target) in [
            ("action as Plain<bool>;", "Plain<bool>"),
            ("action as Plain<Box<bool>>;", "Plain<Box<bool>>"),
            ("value as i32 < other;", "i32"),
        ] {
            let sources = source_store([text]);
            let snapshot = source(&sources, 0);
            let mut parser = Parser::new(snapshot);
            let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken);
            let expression = parser.parse_expression_until(&mut boundary);
            let diagnostics = parser.finish();
            let mut targets = Vec::new();

            bray_syntax::walk_syntax_node(&expression, |event| {
                if let bray_syntax::SyntaxWalkEvent::EnterNode(node) = event
                    && let Some(conversion) = node.cast::<bray_syntax::ConversionOperationSyntax>()
                {
                    targets.push(conversion.type_expression().full_text().trim().to_owned());
                }

                bray_syntax::SyntaxWalkControl::Continue
            });

            assert_eq!(targets, [target], "{text}");
            assert!(diagnostics.is_empty(), "{text}: {diagnostics:?}");
        }
    }

    #[test]
    fn only_the_first_name_of_a_path_takes_self_as_a_member() {
        for (text, valid) in [
            ("old.self;", true),
            ("old.self.count;", true),
            ("old.count.self;", false),
            ("old.self.self;", false),
            ("self.self;", false),
            ("values[0].self;", false),
            ("values.*.self;", false),
            ("get().self;", false),
        ] {
            let sources = source_store([text]);
            let mut parser = Parser::new(source(&sources, 0));
            let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken);

            parser.parse_expression_until(&mut boundary);

            assert_eq!(parser.finish().is_empty(), valid, "{text}");
        }
    }

    #[test]
    fn target_selection_is_a_postfix_on_access_paths_and_other_expressions() {
        for (text, count) in [
            ("slot.*;", 1),
            ("node.*.children[0].*.size;", 2),
            ("get().*.value;", 1),
            ("pointer.*.*;", 2),
            ("items.*[1..2];", 1),
        ] {
            let sources = source_store([text]);
            let snapshot = source(&sources, 0);
            let mut parser = Parser::new(snapshot);
            let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken);
            let expression = parser.parse_expression_until(&mut boundary);
            let diagnostics = parser.finish();
            let mut found = 0;

            bray_syntax::walk_syntax_node(&expression, |event| {
                if let bray_syntax::SyntaxWalkEvent::EnterNode(node) = event
                    && node.kind() == SyntaxKind::TargetSelectionOperation
                {
                    found += 1;
                }

                bray_syntax::SyntaxWalkControl::Continue
            });

            assert_eq!(expression.full_text(), text.trim_end_matches(';'));
            assert_eq!(found, count, "{text}");
            assert!(diagnostics.is_empty(), "{text}: {diagnostics:?}");
        }
    }

    #[test]
    fn parser_leaves_trait_qualification_as_call_and_member_syntax() {
        let sources = source_store(["target(Display).format;"]);
        let snapshot = source(&sources, 0);

        let mut parser = Parser::new(snapshot);
        let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken);

        let expression = parser.parse_expression_until(&mut boundary);
        let diagnostics = parser.finish();

        assert_eq!(expression.full_text(), "target(Display).format");
        assert_eq!(count_call_operations(&expression), 1);
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn parser_contextually_scans_tuple_element_indices_after_dots() {
        let sources = source_store(["pair.0;"]);
        let snapshot = source(&sources, 0);

        let mut parser = Parser::new(snapshot);
        let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken);

        let expression = parser.parse_expression_until(&mut boundary);
        let diagnostics = parser.finish();

        assert_eq!(expression.full_text(), "pair.0");
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn parser_parses_explicit_generic_call_arguments() {
        let sources = source_store(["target.method<Result, 4>(value);"]);
        let snapshot = source(&sources, 0);

        let mut parser = Parser::new(snapshot);
        let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken);

        let expression = parser.parse_expression_until(&mut boundary);
        let diagnostics = parser.finish();

        let Some(call) = expression.call_operations().next() else {
            panic!("generic application must produce a call operation");
        };

        let generic_lists = call.generic_argument_lists().collect::<Vec<_>>();

        let [generic_list] = generic_lists.as_slice() else {
            panic!("call must retain exactly one generic argument list: {generic_lists:?}");
        };

        let generic_arguments = generic_list.generic_arguments().collect::<Vec<_>>();

        let [type_argument, constant_argument] = generic_arguments.as_slice() else {
            panic!("call must retain both generic arguments: {generic_arguments:?}");
        };

        assert_eq!(expression.full_text(), "target.method<Result, 4>(value)");
        assert_eq!(type_argument.type_expressions().count(), 1);
        assert_eq!(constant_argument.expressions().count(), 1);
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn parser_parses_direct_explicit_generic_call_arguments() {
        let sources = source_store(["target<Item, 4>(0);"]);
        let snapshot = source(&sources, 0);

        let mut parser = Parser::new(snapshot);
        let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken);

        let expression = parser.parse_expression_until(&mut boundary);
        let diagnostics = parser.finish();

        assert_eq!(expression.call_operations().count(), 1);
        assert!(expression.operator_token().is_none());
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn parser_preserves_calls_followed_by_member_access() {
        const CASES: [(&str, usize); 5] = [
            ("send_sequence(first_sender, first = 0, count = 64).start();", 2),
            ("hold(&value).start();", 2),
            ("projected(reference).value;", 1),
            ("projected(Reference).value;", 1),
            ("projected<Flag>(reference).value;", 1),
        ];

        for (source_text, calls) in CASES {
            let sources = source_store([source_text]);
            let snapshot = source(&sources, 0);

            let mut parser = Parser::new(snapshot);
            let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken);

            let expression = parser.parse_expression_until(&mut boundary);
            let diagnostics = parser.finish();

            assert_eq!(expression.full_text(), source_text.trim_end_matches(';'));
            assert_eq!(count_call_operations(&expression), calls, "{source_text}");
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
        }
    }

    #[test]
    fn parser_parses_bare_generic_access_path_arguments() {
        let sources = source_store(["Value<1>;"]);
        let snapshot = source(&sources, 0);

        let mut parser = Parser::new(snapshot);
        let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken);

        let expression = parser.parse_expression_until(&mut boundary);
        let diagnostics = parser.finish();

        let lists = expression.generic_argument_lists().collect::<Vec<_>>();

        let [arguments] = lists.as_slice() else {
            panic!("generic access path must retain one argument list: {lists:?}");
        };

        assert_eq!(expression.full_text(), "Value<1>");
        assert_eq!(arguments.generic_arguments().count(), 1);
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn parser_does_not_treat_comparison_as_a_generic_call() {
        let sources = source_store(["left < right;"]);
        let snapshot = source(&sources, 0);

        let mut parser = Parser::new(snapshot);
        let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken);

        let expression = parser.parse_expression_until(&mut boundary);
        let diagnostics = parser.finish();

        assert_eq!(expression.full_text(), "left < right");
        assert_eq!(count_call_operations(&expression), 0);
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn parser_keeps_generic_applications_before_binary_operators() {
        let sources = source_store(["Value<1> == expected;"]);
        let snapshot = source(&sources, 0);

        let mut parser = Parser::new(snapshot);
        let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken);

        let expression = parser.parse_expression_until(&mut boundary);
        let diagnostics = parser.finish();
        let operands = expression.expressions().collect::<Vec<_>>();

        let [left, _right] = operands.as_slice() else {
            panic!("expected equality expression operands: {operands:?}");
        };

        assert_eq!(
            expression.operator_token().map(|token| token.kind()),
            Some(SyntaxKind::EqualsEqualsToken)
        );

        assert_eq!(left.generic_argument_lists().count(), 1);
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn parser_does_not_treat_logical_comparisons_as_a_generic_application() {
        let sources = source_store(["radix < 2 || radix > 36;"]);
        let snapshot = source(&sources, 0);

        let mut parser = Parser::new(snapshot);
        let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken);

        let expression = parser.parse_expression_until(&mut boundary);
        let diagnostics = parser.finish();
        let operands = expression.expressions().collect::<Vec<_>>();

        let [left, right] = operands.as_slice() else {
            panic!("expected logical expression operands: {operands:?}");
        };

        assert_eq!(expression.full_text(), "radix < 2 || radix > 36");

        assert_eq!(
            expression.operator_token().map(|token| token.kind()),
            Some(SyntaxKind::PipePipeToken)
        );

        assert_eq!(left.operator_token().map(|token| token.kind()), Some(SyntaxKind::LessToken));

        assert_eq!(right.operator_token().map(|token| token.kind()), Some(SyntaxKind::GreaterToken));

        assert!(expression.generic_argument_lists().next().is_none());
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn comparisons_with_prefix_operands_are_not_generic_applications() {
        for (text, operator) in [
            ("scalar < 10 && scalar > -10;", SyntaxKind::AmpersandAmpersandToken),
            ("left < right && right > &other;", SyntaxKind::AmpersandAmpersandToken),
        ] {
            let sources = source_store([text]);
            let snapshot = source(&sources, 0);
            let mut parser = Parser::new(snapshot);
            let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken);

            let expression = parser.parse_expression_until(&mut boundary);
            let diagnostics = parser.finish();

            assert_eq!(expression.operator_token().map(|token| token.kind()), Some(operator), "{text}");
            assert!(expression.generic_argument_lists().next().is_none(), "{text}");
            assert!(diagnostics.is_empty(), "{text}: {diagnostics:?}");
        }
    }

    #[test]
    fn parser_recovers_missing_generic_call_argument_separators() {
        let sources = source_store(["target<Result 4>(value);"]);
        let snapshot = source(&sources, 0);

        let mut parser = Parser::new(snapshot);
        let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken);

        let expression = parser.parse_expression_until(&mut boundary);
        let diagnostics = parser.finish();

        let Some(call) = expression.call_operations().next() else {
            panic!("recovered generic application must remain a call operation");
        };

        let Some(generic_list) = call.generic_argument_lists().next() else {
            panic!("recovered call must retain its generic argument list");
        };

        let separators = generic_list.separator_tokens().collect::<Vec<_>>();

        let [separator] = separators.as_slice() else {
            panic!("recovered list must retain one separator: {separators:?}");
        };

        assert_eq!(expression.full_text(), "target<Result 4>(value)");
        assert_eq!(generic_list.generic_arguments().count(), 2);
        assert!(separator.is_missing());

        assert_eq!(diagnostic_kinds(&diagnostics), [DiagnosticKind::SyntaxExpectedToken]);

        assert!(
            diagnostics.iter().all(|diagnostic| {
                diagnostic
                    .notes()
                    .iter()
                    .any(|note| note.kind() == DiagnosticNoteKind::ParenthesizeComparison)
            }),
            "{diagnostics:?}"
        );
    }

    #[test]
    fn generic_argument_lists_need_a_listed_token_after_their_closing_angle() {
        for text in [
            "Value<1>;",
            "Value<1>",
            "Value<1>(x);",
            "Value<1>.member;",
            "Value<1>[0];",
            "Value<1> {};",
            "(Value<1>);",
            "[Value<1>];",
            "f(Value<1>, x);",
            "Value<1>?;",
            "Value<1> == x;",
            "Value<1> != x;",
            "Value<1> && x;",
            "Value<1> || x;",
            "Value<1> | x;",
            "Value<1> ^ x;",
        ] {
            let sources = source_store([text]);
            let mut parser = Parser::new(source(&sources, 0));
            let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken);
            let expression = parser.parse_expression_until(&mut boundary);

            assert_eq!(count_generic_argument_lists(&expression), 1, "{text}: {:?}", parser.finish());
        }

        for (text, operator) in [
            ("a < b && c >> 1 > 0;", SyntaxKind::AmpersandAmpersandToken),
            ("low < high && high > 0;", SyntaxKind::AmpersandAmpersandToken),
            ("a < b || c > d + 1;", SyntaxKind::PipePipeToken),
            ("left < right + 1 && right > other;", SyntaxKind::AmpersandAmpersandToken),
            ("a < b && c >= d;", SyntaxKind::AmpersandAmpersandToken),
        ] {
            let sources = source_store([text]);
            let mut parser = Parser::new(source(&sources, 0));
            let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken);
            let expression = parser.parse_expression_until(&mut boundary);
            let diagnostics = parser.finish();

            assert_eq!(expression.operator_token().map(|token| token.kind()), Some(operator), "{text}");
            assert_eq!(count_generic_argument_lists(&expression), 0, "{text}");
            assert!(diagnostics.is_empty(), "{text}: {diagnostics:?}");
        }
    }

    #[test]
    fn a_comparison_before_a_generic_call_in_one_list_stays_a_comparison() {
        for text in ["f(a < b, trusted g<u32>(c));", "f(a < b, g<u32>(c));"] {
            let sources = source_store([text]);
            let mut parser = Parser::new(source(&sources, 0));
            let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken);
            let expression = parser.parse_expression_until(&mut boundary);
            let diagnostics = parser.finish();

            assert_eq!(count_generic_argument_lists(&expression), 1, "{text}");
            assert!(diagnostics.is_empty(), "{text}: {diagnostics:?}");
        }
    }

    #[test]
    fn a_later_greater_or_equal_comparison_does_not_close_a_generic_argument_list() {
        for text in [
            "f(a < b, c >= d);",
            "f(a < b(), c, d >= e);",
            "f(a < b, c < d >>= e);",
        ] {
            let sources = source_store([text]);
            let mut parser = Parser::new(source(&sources, 0));
            let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken);
            let expression = parser.parse_expression_until(&mut boundary);

            assert_eq!(count_generic_argument_lists(&expression), 0, "{text}");
        }
    }

    #[test]
    fn a_construction_body_follows_generic_arguments() {
        for (text, bodies) in [
            ("Holder<u32> { value = 1 };", 1),
            ("Holder<u32> {};", 1),
            ("Holder<u32> { value = 1 }.value;", 1),
            ("Holder<u32>.Entry { value = 1 };", 1),
            ("Holder<u32>.Entry {}.value;", 1),
            ("Holder<u32>;", 0),
        ] {
            let sources = source_store([text]);
            let mut parser = Parser::new(source(&sources, 0));
            let mut boundary = |parser: &mut Parser| parser.at(SyntaxKind::SemicolonToken);
            let expression = parser.parse_expression_until(&mut boundary);
            let diagnostics = parser.finish();
            let mut found = 0;

            bray_syntax::walk_syntax_node(&expression, |event| {
                if let bray_syntax::SyntaxWalkEvent::EnterNode(node) = event
                    && node.kind() == SyntaxKind::StructConstructionBody
                {
                    found += 1;
                }

                bray_syntax::SyntaxWalkControl::Continue
            });

            assert_eq!(found, bodies, "{text}");
            assert_eq!(count_generic_argument_lists(&expression), 1, "{text}");
            assert!(diagnostics.is_empty(), "{text}: {diagnostics:?}");
        }
    }

    fn count_generic_argument_lists(expression: &ExpressionSyntax) -> usize {
        let mut found = 0;

        bray_syntax::walk_syntax_node(expression, |event| {
            if let bray_syntax::SyntaxWalkEvent::EnterNode(node) = event
                && node.kind() == SyntaxKind::GenericArgumentList
            {
                found += 1;
            }

            bray_syntax::SyntaxWalkControl::Continue
        });

        found
    }

    fn count_call_operations(expression: &ExpressionSyntax) -> usize {
        expression.call_operations().count()
            + expression
                .expressions()
                .map(|child| count_call_operations(&child))
                .sum::<usize>()
    }

    fn count_element_index_operations(expression: &ExpressionSyntax) -> usize {
        expression.element_index_operations().count()
            + expression
                .expressions()
                .map(|child| count_element_index_operations(&child))
                .sum::<usize>()
    }

    fn count_slice_index_operations(expression: &ExpressionSyntax) -> usize {
        expression.slice_index_operations().count()
            + expression
                .expressions()
                .map(|child| count_slice_index_operations(&child))
                .sum::<usize>()
    }

    fn count_nullable_propagation_operations(expression: &ExpressionSyntax) -> usize {
        expression.nullable_propagation_operations().count()
            + expression
                .expressions()
                .map(|child| count_nullable_propagation_operations(&child))
                .sum::<usize>()
    }

    fn count_conversion_operations(expression: &ExpressionSyntax) -> usize {
        expression.conversion_operations().count()
            + expression
                .expressions()
                .map(|child| count_conversion_operations(&child))
                .sum::<usize>()
    }
}
