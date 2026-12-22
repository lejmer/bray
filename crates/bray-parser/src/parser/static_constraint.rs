//! The entries of `with(...)` clauses.

use bray_syntax::{ExpressionSyntax, SyntaxKind, TypeExpressionSyntax};

use super::contract::ContractBoundary;
use super::expression::EXPRESSION_START_KINDS;
use super::state::Parser;

impl Parser {
    pub(super) fn parse_static_predicate_expression(&mut self, at_boundary: ContractBoundary) -> ExpressionSyntax {
        if self.scan_ahead(|scan| scan.scan_explicit_type_equality(at_boundary)) {
            return self.parse_explicit_type_equality(at_boundary);
        }

        if !self.scan_ahead(|scan| {
            let mut at_subject_boundary = |parser: &mut Parser| {
                parser.at(SyntaxKind::ColonToken)
                    || parser.at(SyntaxKind::CommaToken)
                    || parser.at_contract_clause_sequence_end(at_boundary, &EXPRESSION_START_KINDS)
            };

            scan.parse_type_expression_until(&mut at_subject_boundary);

            scan.at(SyntaxKind::ColonToken)
        }) {
            return self.parse_contract_clause_expression(at_boundary);
        }

        let start = self.peek().full_range().start();
        let mut builder = ExpressionSyntax::builder(self.syntax_source(), start);

        let mut at_subject_boundary = |parser: &mut Parser| {
            parser.at(SyntaxKind::ColonToken)
                || parser.at(SyntaxKind::CommaToken)
                || parser.at_contract_clause_sequence_end(at_boundary, &EXPRESSION_START_KINDS)
        };

        builder.push_type_expression(self.parse_type_expression_until(&mut at_subject_boundary));

        builder.push_operator_token(self.expect(SyntaxKind::ColonToken));
        builder.push_trait_application(self.parse_trait_application());

        builder.build()
    }

    fn scan_explicit_type_equality(&mut self, at_boundary: ContractBoundary) -> bool {
        let mut at_left_boundary = |parser: &mut Parser| {
            parser.at(SyntaxKind::EqualsEqualsToken)
                || parser.at(SyntaxKind::CommaToken)
                || parser.at_contract_clause_sequence_end(at_boundary, &EXPRESSION_START_KINDS)
        };

        let left = self.parse_type_expression_until(&mut at_left_boundary);

        if !self.at(SyntaxKind::EqualsEqualsToken) {
            return false;
        }

        if has_explicit_type_syntax(&left) {
            return true;
        }

        self.expect(SyntaxKind::EqualsEqualsToken);

        let mut at_right_boundary = |parser: &mut Parser| {
            parser.at(SyntaxKind::CommaToken)
                || parser.at_contract_clause_sequence_end(at_boundary, &EXPRESSION_START_KINDS)
        };

        let right = self.parse_type_expression_until(&mut at_right_boundary);

        if !at_right_boundary(self) {
            return false;
        }

        // A name can stand for a type or a value, and so can `x(y).z`, which is also the field of what a call returns.
        // The other side then has to say which one it is, and `[x; 8]` says so only for a type member.
        has_type_only_syntax(&right) || names_trait_member(&left) && has_explicit_type_syntax(&right)
    }

    fn parse_explicit_type_equality(&mut self, at_boundary: ContractBoundary) -> ExpressionSyntax {
        let start = self.peek().full_range().start();
        let mut builder = ExpressionSyntax::builder(self.syntax_source(), start);

        let mut at_left_boundary = |parser: &mut Parser| {
            parser.at(SyntaxKind::EqualsEqualsToken)
                || parser.at(SyntaxKind::CommaToken)
                || parser.at_contract_clause_sequence_end(at_boundary, &EXPRESSION_START_KINDS)
        };

        builder.push_type_expression(self.parse_type_expression_until(&mut at_left_boundary));
        builder.push_operator_token(self.expect(SyntaxKind::EqualsEqualsToken));

        let mut at_right_boundary = |parser: &mut Parser| {
            parser.at(SyntaxKind::CommaToken)
                || parser.at_contract_clause_sequence_end(at_boundary, &EXPRESSION_START_KINDS)
        };

        builder.push_type_expression(self.parse_type_expression_until(&mut at_right_boundary));

        builder.build()
    }
}

fn has_explicit_type_syntax(syntax: &TypeExpressionSyntax) -> bool {
    if syntax.trait_applications().next().is_some() {
        return names_trait_member(syntax)
            && syntax
                .type_expressions()
                .next()
                .is_some_and(|subject| has_explicit_type_syntax(&subject));
    }

    syntax.generic_argument_lists().next().is_some()
        || syntax.type_expressions().next().is_some()
        || syntax.func_keyword().is_some()
        || syntax.unit_keyword().is_some()
        || syntax.self_keyword().is_some()
        || syntax.ampersand_token().is_some()
        || syntax.box_keyword().is_some()
        || syntax.view_keyword().is_some()
        || syntax.open_bracket_token().is_some()
        || syntax.open_paren_token().is_some()
}

/// Whether no value has the syntax of a type.
fn has_type_only_syntax(syntax: &TypeExpressionSyntax) -> bool {
    syntax.func_keyword().is_some()
        || syntax.view_keyword().is_some()
        || syntax.unit_keyword().is_some()
        // `box(x)` constructs a box.
        || syntax.box_keyword().is_some()
            && syntax.type_expressions().all(|target| target.open_paren_token().is_none())
        || syntax.type_expressions().any(|part| has_type_only_syntax(&part))
}

/// Whether a type names a member of a trait application. Without one, `x(y)` is a call and no type.
fn names_trait_member(syntax: &TypeExpressionSyntax) -> bool {
    syntax.trait_applications().next().is_some() && syntax.dot_token().is_some_and(|dot| !dot.is_missing())
}

#[cfg(test)]
mod tests {
    use bray_syntax::SyntaxText;
    use bray_testing::test_source_store as source_store;

    use crate::parser::parse_compilation_unit;

    #[test]
    fn static_predicate_scan_stops_before_later_declaration_colons() {
        let source = "module main; struct Wrapper with(true) { value: bool; }";
        let sources = source_store([source]);
        let result = parse_compilation_unit(&sources);

        assert_eq!(result.syntax_tree().full_text(), source);
        assert!(result.diagnostics().is_empty());
    }

    #[test]
    fn parser_preserves_static_trait_satisfaction_constraints() {
        let source = concat!(
            "module main; ",
            "func copy<T>(value: T) -> T ",
            "with(T: Copyable) ",
            "{ return value; }",
        );

        let sources = source_store([source]);
        let result = parse_compilation_unit(&sources);

        let source_unit = &result.syntax_tree().root().source_units()[0];
        let declarations = source_unit.function_declarations().collect::<Vec<_>>();

        let [declaration] = declarations.as_slice() else {
            panic!("expected one function declaration: {declarations:?}");
        };

        let constraints = declaration.with_clauses().collect::<Vec<_>>();

        let [constraint] = constraints.as_slice() else {
            panic!("expected one static constraint clause: {constraints:?}");
        };

        let expressions = constraint.expressions().collect::<Vec<_>>();

        let [expression] = expressions.as_slice() else {
            panic!("expected one static predicate expression: {expressions:?}");
        };

        assert_eq!(expression.full_text(), "T: Copyable");
        assert_eq!(expression.type_expressions().count(), 1);
        assert_eq!(expression.trait_applications().count(), 1);

        assert!(result.diagnostics().is_empty(), "{:#?}", result.diagnostics());
    }

    #[test]
    fn equality_compares_types_only_where_the_syntax_says_so() {
        for (constraint, types, values) in [
            ("I(Iterable).Element == &u32", 2, 0),
            ("List<I> == I", 2, 0),
            ("&I == &u32", 2, 0),
            ("[I; 8] == I", 2, 0),
            ("I == box u32", 2, 0),
            ("I == box[Heap] [u32; 8]", 2, 0),
            ("I == [&view Iterable; 2]", 2, 0),
            ("I == func(pos value: u32) -> u32", 2, 0),
            // The binder decides about these, since names don't say what they are.
            ("I(Iterable).Element == u32", 0, 2),
            ("I == u32", 0, 2),
            ("I == [u32; 8]", 0, 2),
            ("I == u32?", 0, 2),
            ("I == box(N)", 0, 2),
            ("same(N) == 7", 0, 2),
            ("pair(N).left == 7", 0, 2),
            ("7 == pair(N).left", 0, 2),
        ] {
            let source = format!("module main; func check<I, const N: u32>() with({constraint}) {{}}");
            let sources = source_store([source.as_str()]);
            let result = parse_compilation_unit(&sources);

            assert!(result.diagnostics().is_empty(), "{constraint}: {:#?}", result.diagnostics());

            let expression = result.syntax_tree().root().source_units()[0]
                .function_declarations()
                .flat_map(|function| function.with_clauses().collect::<Vec<_>>())
                .flat_map(|clause| clause.expressions().collect::<Vec<_>>())
                .next()
                .expect("the function has a constraint");

            assert_eq!(expression.full_text(), constraint);
            assert_eq!(expression.type_expressions().count(), types, "{constraint}");
            assert_eq!(expression.expressions().count(), values, "{constraint}");
        }
    }
}
