use bray_syntax::{
    BlockExpressionSyntax, BlockExpressionSyntaxBuilder, BlockItemSyntax, BlockItemSyntaxBuilder,
    ExpressionSyntax, LocalBindingDeclarationSyntax, SequencedExpressionSyntax, SyntaxKind,
    SyntaxToken,
};

use super::expression::EXPRESSION_START_KINDS;
use super::state::Parser;

const LOCAL_BINDING_PATTERN_BOUNDARY_KINDS: [SyntaxKind; 5] = [
    SyntaxKind::ColonToken,
    SyntaxKind::EqualsToken,
    SyntaxKind::SemicolonToken,
    SyntaxKind::CloseBraceToken,
    SyntaxKind::EndOfFileToken,
];

const LOCAL_BINDING_TYPE_BOUNDARY_KINDS: [SyntaxKind; 4] = [
    SyntaxKind::EqualsToken,
    SyntaxKind::SemicolonToken,
    SyntaxKind::CloseBraceToken,
    SyntaxKind::EndOfFileToken,
];

const BLOCK_ITEM_END_KINDS: [SyntaxKind; 3] = [
    SyntaxKind::SemicolonToken,
    SyntaxKind::CloseBraceToken,
    SyntaxKind::EndOfFileToken,
];

impl Parser {
    pub(super) fn parse_block_expression_until(
        &mut self,
        at_missing_open_boundary: &mut dyn FnMut(&mut Parser) -> bool,
    ) -> BlockExpressionSyntax {
        let start = self.peek().full_range().start();
        let mut builder = BlockExpressionSyntax::builder(self.syntax_source(), start);

        self.parse_braced_body_contents(
            &mut builder,
            at_missing_open_boundary,
            |parser, builder| {
                parser.parse_block_items(builder);
            },
        );

        builder.build()
    }

    pub(in crate::parser) fn missing_block_expression(&mut self) -> BlockExpressionSyntax {
        let start = self.peek().full_range().start();
        let mut builder = BlockExpressionSyntax::builder(self.syntax_source(), start);

        builder.push_open_brace_token(self.expect(SyntaxKind::OpenBraceToken));
        builder.push_close_brace_token(SyntaxToken::missing(SyntaxKind::CloseBraceToken, start));

        builder.build()
    }

    fn parse_block_items(&mut self, builder: &mut BlockExpressionSyntaxBuilder) {
        while !self.at(SyntaxKind::CloseBraceToken) && !self.at(SyntaxKind::EndOfFileToken) {
            builder.push_block_item(self.parse_block_item());
        }
    }

    fn parse_block_item(&mut self) -> BlockItemSyntax {
        let start = self.peek().full_range().start();
        let mut builder = BlockItemSyntax::builder(self.syntax_source(), start);

        if self.at(SyntaxKind::LetKeyword) || self.at_discard_shorthand() {
            builder.push_local_binding_declaration(self.parse_local_binding_declaration());
        } else if self.at_constant_declaration_start() {
            builder.push_constant_declaration(self.parse_constant_declaration());
        } else if self.at(SyntaxKind::EachKeyword) {
            builder
                .push_generator_iteration_expression(self.parse_generator_iteration_expression());
        } else if self.at_block_expression_item_start() {
            self.parse_expression_block_item(&mut builder);
        } else {
            self.recover_unknown_block_item(&mut builder);
        }

        builder.build()
    }

    fn parse_local_binding_declaration(&mut self) -> LocalBindingDeclarationSyntax {
        let start = self.peek().full_range().start();
        let mut builder = LocalBindingDeclarationSyntax::builder(self.syntax_source(), start);

        let let_keyword = self.consume_if(SyntaxKind::LetKeyword);
        let has_let = let_keyword.is_some();

        if let Some(keyword) = let_keyword {
            builder.push_let_keyword(keyword);
        }

        let mut at_pattern_boundary = Parser::at_local_binding_pattern_boundary;

        builder.push_irrefutable_pattern(
            self.parse_irrefutable_pattern_until(&mut at_pattern_boundary),
        );

        if has_let && self.at(SyntaxKind::ColonToken) {
            let mut at_type_boundary = Parser::at_local_binding_type_boundary;

            builder.push_type_annotation(self.parse_type_annotation_until(&mut at_type_boundary));
        }

        let equals_token = self.expect(SyntaxKind::EqualsToken);
        let equals_missing = equals_token.is_missing();

        builder.push_equals_token(equals_token);

        if !(equals_missing && self.at_block_item_end_or_following_declaration()) {
            let mut at_value_boundary = Parser::at_block_item_end_or_following_declaration;

            builder.push_expression(self.parse_expression_until(&mut at_value_boundary));
        }

        self.recover_until_predicate(&mut builder, Parser::at_block_item_end_or_following_item);

        builder.push_semicolon_token(self.expect(SyntaxKind::SemicolonToken));

        builder.build()
    }

    fn parse_expression_block_item(&mut self, builder: &mut BlockItemSyntaxBuilder) {
        let mut at_expression_boundary = Parser::at_block_item_end_or_following_declaration;
        let expression = self.parse_expression_until(&mut at_expression_boundary);

        if expression.is_block_shaped() && !self.at(SyntaxKind::SemicolonToken) {
            builder.push_block_shaped_expression(expression);

            return;
        }

        builder.push_sequenced_expression(self.parse_sequenced_expression(expression));
    }

    fn parse_sequenced_expression(
        &mut self,
        expression: ExpressionSyntax,
    ) -> SequencedExpressionSyntax {
        let start = expression.full_range().start();
        let mut builder = SequencedExpressionSyntax::builder(self.syntax_source(), start);

        builder.push_expression(expression);

        self.recover_until_predicate(&mut builder, Parser::at_block_item_end_or_following_item);

        builder.push_semicolon_token(self.expect(SyntaxKind::SemicolonToken));

        builder.build()
    }

    fn recover_unknown_block_item(&mut self, builder: &mut BlockItemSyntaxBuilder) {
        let mut skipped_tokens = Vec::from_iter(self.skip_one());

        while !self.at_block_item_end_or_following_declaration() {
            skipped_tokens.extend(self.skip_one());
        }

        if self.at(SyntaxKind::SemicolonToken) {
            skipped_tokens.extend(self.skip_one());
        }

        builder.push_skipped_tokens(skipped_tokens);
    }

    fn at_local_binding_pattern_boundary(&mut self) -> bool {
        self.at_any(&LOCAL_BINDING_PATTERN_BOUNDARY_KINDS)
            || self.at_following_block_declaration_start()
    }

    fn at_local_binding_type_boundary(&mut self) -> bool {
        self.at_any(&LOCAL_BINDING_TYPE_BOUNDARY_KINDS)
            || self.at_following_block_declaration_start()
    }

    fn at_block_item_end_or_following_declaration(&mut self) -> bool {
        self.at_any(&BLOCK_ITEM_END_KINDS)
            || self.at_following_block_declaration_start()
            || self.at_discard_shorthand()
    }

    /// A following expression is a new item, so a missing semicolon does not drop it.
    fn at_block_item_end_or_following_item(&mut self) -> bool {
        self.at_block_item_end_or_following_declaration() || self.at_block_expression_item_start()
    }

    fn at_discard_shorthand(&mut self) -> bool {
        self.at(SyntaxKind::UnderscoreToken) && self.lookahead(1).kind() == SyntaxKind::EqualsToken
    }

    fn at_following_block_declaration_start(&mut self) -> bool {
        self.at(SyntaxKind::LetKeyword)
            || self.at(SyntaxKind::EachKeyword)
            || self.at_constant_declaration_start()
    }

    fn at_block_expression_item_start(&mut self) -> bool {
        self.at_any(&EXPRESSION_START_KINDS) || self.at(SyntaxKind::UnderscoreToken)
    }
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::DiagnosticKind;
    use bray_source::TextRange;
    use bray_syntax::{SyntaxKind, SyntaxText};
    use bray_testing::test_source_store as source_store;

    use crate::test_support::{diagnostic_kinds, marker_offset, source};

    use super::super::state::Parser;

    #[test]
    fn discard_shorthand_reuses_the_local_pattern_syntax_without_a_let_token() {
        let text =
            "{ _ = first(); _ /* acknowledgement */ = trusted second(); let _: Value = third(); }";

        let sources = source_store([text]);
        let mut parser = Parser::new(source(&sources, 0));

        let block = parser
            .parse_block_expression_until(&mut |parser| parser.at(SyntaxKind::EndOfFileToken));

        assert!(parser.finish().is_empty());
        assert_eq!(block.full_text(), text);

        let declarations = block
            .block_items()
            .map(|item| {
                item.local_binding_declaration()
                    .expect("fixture `local_binding_declaration` call must succeed")
            })
            .collect::<Vec<_>>();

        assert_eq!(declarations.len(), 3);
        assert!(declarations[0].let_keyword().is_none());
        assert!(declarations[1].let_keyword().is_none());
        assert!(declarations[2].let_keyword().is_some());
        assert!(declarations[2].type_annotation().is_some());
        assert!(!block.is_recovered());
    }

    #[test]
    fn discard_recovery_preserves_following_discards_and_declarations() {
        for text in [
            "{ _ = first() _ = second(); let next = 1; }",
            "{ _ = ; _ = second(); let next = 1; }",
            "{ first() _ = second(); let next = 1; }",
        ] {
            let sources = source_store([text]);
            let mut parser = Parser::new(source(&sources, 0));

            let block = parser
                .parse_block_expression_until(&mut |parser| parser.at(SyntaxKind::EndOfFileToken));

            assert!(!parser.finish().is_empty(), "{text}");
            assert_eq!(block.full_text(), text);

            let items = block.block_items().collect::<Vec<_>>();

            assert_eq!(items.len(), 3, "{text}");

            assert!(
                items[1]
                    .local_binding_declaration()
                    .expect("fixture `local_binding_declaration` call must succeed")
                    .let_keyword()
                    .is_none()
            );

            assert!(
                items[2]
                    .local_binding_declaration()
                    .expect("fixture `local_binding_declaration` call must succeed")
                    .let_keyword()
                    .is_some()
            );
        }
    }

    #[test]
    fn only_exact_discard_assignment_is_shorthand() {
        for text in [
            "{ _ += 1; }",
            "{ _: Value = value; }",
            "{ (_) = value; }",
            "{ _ == value; }",
        ] {
            let sources = source_store([text]);
            let mut parser = Parser::new(source(&sources, 0));

            let block = parser
                .parse_block_expression_until(&mut |parser| parser.at(SyntaxKind::EndOfFileToken));

            assert!(!parser.finish().is_empty(), "{text}");

            assert!(
                block
                    .block_items()
                    .all(|item| item.local_binding_declaration().is_none())
            );

            assert_eq!(block.full_text(), text);
        }
    }

    #[test]
    fn const_lambdas_do_not_start_a_following_constant_declaration() {
        for source_text in [
            "{ let action = const lambda() {}; }",
            "{ const action: const func() = const lambda() {}; }",
            "{ const lambda() {}; }",
        ] {
            let sources = source_store([source_text]);
            let mut parser = Parser::new(source(&sources, 0));

            parser
                .parse_block_expression_until(&mut |parser| parser.at(SyntaxKind::EndOfFileToken));

            assert!(parser.finish().is_empty(), "{source_text}");
        }
    }

    #[test]
    fn internal_access_starts_a_sequenced_expression() {
        let source_text = "{ internal app.detail(); }";
        let sources = source_store([source_text]);
        let mut parser = Parser::new(source(&sources, 0));

        let block = parser
            .parse_block_expression_until(&mut |parser| parser.at(SyntaxKind::EndOfFileToken));

        assert!(parser.finish().is_empty());
        assert!(!block.is_recovered());

        let item = block
            .block_items()
            .next()
            .expect("internal call must remain in the block");

        assert!(item.sequenced_expression().is_some());
        assert_eq!(block.full_text(), source_text);
    }

    #[test]
    fn parser_parses_block_expression_items() {
        let source_text = "{ let value: Int = 1; const Answer: Int = 42; value + Answer; }";

        let sources = source_store([source_text]);
        let snapshot = source(&sources, 0);
        let mut parser = Parser::new(snapshot);

        let block = parser
            .parse_block_expression_until(&mut |parser| parser.at(SyntaxKind::EndOfFileToken));

        let diagnostics = parser.finish();
        let items = block.block_items().collect::<Vec<_>>();

        let [local_item, constant_item, sequence_item] = items.as_slice() else {
            panic!("expected local, constant, and sequenced block items: {items:?}");
        };

        let local = match local_item.local_binding_declaration() {
            Some(local) => local,
            None => panic!("expected local binding declaration"),
        };

        let sequence = match sequence_item.sequenced_expression() {
            Some(sequence) => sequence,
            None => panic!("expected sequenced expression"),
        };

        assert_eq!(block.full_text(), source_text);
        assert!(local.type_annotation().is_some());

        assert_eq!(
            local.expression().map(|expression| expression.full_text()),
            Some(String::from("1"))
        );

        assert!(constant_item.constant_declaration().is_some());

        assert_eq!(
            sequence
                .expression()
                .map(|expression| expression.full_text()),
            Some(String::from("value + Answer"))
        );

        assert!(diagnostics.is_empty());
    }

    #[test]
    fn parser_parses_unterminated_block_shaped_expression_items() {
        let source_text = concat!(
            "{ ",
            "{} ",
            "if true {} ",
            "match value { case _ {} } ",
            "while true {} ",
            "for item in items {} ",
            "loop {} ",
            "with item = value {} ",
            "tail; ",
            "}",
        );

        let sources = source_store([source_text]);
        let snapshot = source(&sources, 0);
        let mut parser = Parser::new(snapshot);

        let block = parser
            .parse_block_expression_until(&mut |parser| parser.at(SyntaxKind::EndOfFileToken));

        let diagnostics = parser.finish();
        let items = block.block_items().collect::<Vec<_>>();

        let [
            block_item,
            conditional,
            match_item,
            while_item,
            for_item,
            loop_item,
            with_item,
            tail,
        ] = items.as_slice()
        else {
            panic!("expected seven block-shaped items and one sequence: {items:?}");
        };

        for item in [
            block_item,
            conditional,
            match_item,
            while_item,
            for_item,
            loop_item,
            with_item,
        ] {
            let Some(expression) = item.block_shaped_expression() else {
                panic!("expected unterminated block-shaped expression: {item:?}");
            };

            assert!(expression.is_block_shaped());
        }

        assert!(tail.sequenced_expression().is_some());
        assert_eq!(block.full_text(), source_text);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn parser_keeps_explicitly_terminated_block_shaped_expressions_sequenced() {
        let source_text = "{ if true {}; tail; }";
        let sources = source_store([source_text]);
        let snapshot = source(&sources, 0);
        let mut parser = Parser::new(snapshot);

        let block = parser
            .parse_block_expression_until(&mut |parser| parser.at(SyntaxKind::EndOfFileToken));

        let diagnostics = parser.finish();
        let items = block.block_items().collect::<Vec<_>>();

        let [conditional, tail] = items.as_slice() else {
            panic!("expected two sequenced expressions: {items:?}");
        };

        assert!(conditional.sequenced_expression().is_some());
        assert!(tail.sequenced_expression().is_some());
        assert_eq!(block.full_text(), source_text);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn parser_requires_semicolons_after_postfixes_on_block_shaped_primaries() {
        let expressions = [
            "if true {}.member",
            "if true {}[0]",
            "if true {}[0..1]",
            "if true {}()",
            "if true {}?",
            "if true {} as i32",
            "if true {}(Display).format",
        ];

        for expression_text in expressions {
            let source_text = format!("{{ {expression_text} let next = 1; }}");
            let sources = source_store([source_text.as_str()]);
            let snapshot = source(&sources, 0);
            let insertion = marker_offset(&source_text, "let");
            let mut parser = Parser::new(snapshot);

            let block = parser
                .parse_block_expression_until(&mut |parser| parser.at(SyntaxKind::EndOfFileToken));

            let diagnostics = parser.finish();
            let items = block.block_items().collect::<Vec<_>>();

            let [expression_item, following_item] = items.as_slice() else {
                panic!("expected expression and following local binding: {items:?}");
            };

            let Some(sequence) = expression_item.sequenced_expression() else {
                panic!("postfix expression must require a semicolon: {expression_item:?}");
            };

            let Some(expression) = sequence.expression() else {
                panic!("sequenced block item must retain its expression");
            };

            assert!(!expression.is_block_shaped(), "{expression_text}");
            assert!(sequence.semicolon_token().is_missing(), "{expression_text}");

            assert_eq!(
                sequence.semicolon_token().range(),
                TextRange::empty(insertion)
            );

            assert!(following_item.local_binding_declaration().is_some());
            assert_eq!(block.full_text(), source_text);

            assert_eq!(
                diagnostic_kinds(&diagnostics),
                [DiagnosticKind::SyntaxExpectedToken],
                "{expression_text}"
            );
        }
    }

    #[test]
    fn parser_requires_semicolons_for_non_block_shaped_expression_items() {
        let source_text = "{ value }";
        let sources = source_store([source_text]);
        let snapshot = source(&sources, 0);
        let insertion = marker_offset(source_text, "}");
        let mut parser = Parser::new(snapshot);

        let block = parser
            .parse_block_expression_until(&mut |parser| parser.at(SyntaxKind::EndOfFileToken));

        let diagnostics = parser.finish();
        let items = block.block_items().collect::<Vec<_>>();

        let [item] = items.as_slice() else {
            panic!("expected one sequenced expression: {items:?}");
        };

        let Some(sequence) = item.sequenced_expression() else {
            panic!("expected non-block-shaped expression to remain sequenced");
        };

        assert!(sequence.semicolon_token().is_missing());

        assert_eq!(
            sequence.semicolon_token().range(),
            TextRange::empty(insertion)
        );

        assert_eq!(block.full_text(), source_text);

        assert_eq!(
            diagnostic_kinds(&diagnostics),
            [DiagnosticKind::SyntaxExpectedToken]
        );
    }

    #[test]
    fn parser_reports_missing_local_binding_semicolon_before_following_const() {
        let source_text = "{ let value = 1\nconst Answer: Int = 42; }";

        let sources = source_store([source_text]);
        let snapshot = source(&sources, 0);
        let insertion = marker_offset(source_text, "const");

        let mut parser = Parser::new(snapshot);

        let block = parser
            .parse_block_expression_until(&mut |parser| parser.at(SyntaxKind::EndOfFileToken));

        let diagnostics = parser.finish();
        let items = block.block_items().collect::<Vec<_>>();

        let [local_item, constant_item] = items.as_slice() else {
            panic!("expected local and constant block items: {items:?}");
        };

        let local = match local_item.local_binding_declaration() {
            Some(local) => local,
            None => panic!("expected local binding declaration"),
        };

        let semicolon_token = local.semicolon_token();

        assert_eq!(block.full_text(), source_text);
        assert!(constant_item.constant_declaration().is_some());
        assert!(semicolon_token.is_missing());
        assert_eq!(semicolon_token.range(), TextRange::empty(insertion));

        assert_eq!(
            diagnostic_kinds(&diagnostics),
            [DiagnosticKind::SyntaxExpectedToken]
        );
    }

    #[test]
    fn parser_recovers_bad_block_items_without_losing_later_items() {
        let source_text = "{ $; value; }";

        let sources = source_store([source_text]);
        let snapshot = source(&sources, 0);

        let mut parser = Parser::new(snapshot);

        let block = parser
            .parse_block_expression_until(&mut |parser| parser.at(SyntaxKind::EndOfFileToken));

        let diagnostics = parser.finish();
        let items = block.block_items().collect::<Vec<_>>();

        let [bad_item, sequence_item] = items.as_slice() else {
            panic!("expected recovered and sequenced block items: {items:?}");
        };

        let skipped_syntax = bad_item.skipped_syntax().collect::<Vec<_>>();

        let [skipped] = skipped_syntax.as_slice() else {
            panic!("expected skipped block item syntax: {skipped_syntax:?}");
        };

        assert_eq!(block.full_text(), source_text);
        assert_eq!(skipped.full_text(), "$; ");
        assert!(sequence_item.sequenced_expression().is_some());

        assert_eq!(
            diagnostic_kinds(&diagnostics),
            [DiagnosticKind::LexicalInvalidCharacter]
        );
    }

    #[test]
    fn missing_semicolon_is_reported_and_keeps_the_following_statement() {
        for source_text in ["{ first() second(); }", "{ let value = 1 second(); }"] {
            let sources = source_store([source_text]);
            let mut parser = Parser::new(source(&sources, 0));

            let block = parser
                .parse_block_expression_until(&mut |parser| parser.at(SyntaxKind::EndOfFileToken));

            let diagnostics = parser.finish();
            let items = block.block_items().collect::<Vec<_>>();

            assert_eq!(
                diagnostic_kinds(&diagnostics),
                [DiagnosticKind::SyntaxExpectedToken],
                "{source_text}"
            );

            let [_, following] = items.as_slice() else {
                panic!("expected both statements of {source_text}: {items:?}");
            };

            let following = following
                .sequenced_expression()
                .expect("following statement must be an expression");

            assert_eq!(following.full_text(), "second(); ");
        }
    }

    #[test]
    fn skipped_block_text_is_reported() {
        for source_text in [
            "{ *target = value; }",
            "{ = value; }",
            "{ if ready ready {} }",
            "{ while ready ready {} }",
        ] {
            let sources = source_store([source_text]);
            let mut parser = Parser::new(source(&sources, 0));

            parser
                .parse_block_expression_until(&mut |parser| parser.at(SyntaxKind::EndOfFileToken));

            assert_eq!(
                diagnostic_kinds(&parser.finish()),
                [DiagnosticKind::SyntaxUnexpectedToken],
                "{source_text}"
            );
        }
    }
}
