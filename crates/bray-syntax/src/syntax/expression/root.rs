use crate::green::GreenElement;
use crate::node::{child_nodes, define_source_syntax_node};
use crate::{
    CallOperationSyntax, CasePatternSyntax, ConversionOperationSyntax, ElementIndexOperationSyntax,
    GenericArgumentListSyntax, MemberAccessOperationSyntax, NullablePropagationOperationSyntax,
    PrimaryExpressionSyntax, SliceIndexOperationSyntax, StructConstructionBodySyntax, SyntaxKind, SyntaxToken,
    TargetSelectionOperationSyntax, TraitApplicationSyntax, TypeExpressionSyntax,
};

pub(in crate::syntax) fn first_expression(
    source: &bray_source::SourceSnapshot,
    node: &crate::green::GreenNode,
    start: bray_source::TextSize,
) -> Option<ExpressionSyntax> {
    child_nodes(source, node, start, SyntaxKind::Expression, ExpressionSyntax::from_green).next()
}

define_source_syntax_node! {
    /// Source expression.
    pub struct ExpressionSyntax {
        builder: ExpressionSyntaxBuilder,
        kind: SyntaxKind::Expression,
        source_slot: "expression.source",
        node_name: "expression",
        range_description: "expression",
        debug_name: "ExpressionSyntax",
        builder_debug_name: "ExpressionSyntaxBuilder",
        skipped_syntax: true,
        required_tokens: [],
        optional_tokens: [
            {
                /// Returns the `let` token of a conditional pattern binding.
                let_keyword;
                /// Appends the conditional binding's `let` token.
                push_let_keyword;
                kind: SyntaxKind::LetKeyword;
                slot: "expression.let_keyword";
            },
            {
                /// Returns the initializer separator of a conditional pattern binding.
                equals_token;
                /// Appends the conditional binding's initializer separator.
                push_equals_token;
                kind: SyntaxKind::EqualsToken;
                slot: "expression.equals_token";
            }
        ],
        required_children: [],
        repeated_children: [
            {
                /// Returns structural test patterns in source order.
                case_patterns;
                /// Appends a structural test pattern.
                push_case_pattern;
                ty: CasePatternSyntax;
                kind: SyntaxKind::CasePattern;
            },
            {
                /// Returns direct nested expression children in source order.
                expressions;
                /// Appends a nested expression child.
                push_expression;
                ty: ExpressionSyntax;
                kind: SyntaxKind::Expression;
            },
            {
                /// Returns direct primary-expression children in source order.
                primary_expressions;
                /// Appends a primary-expression child.
                push_primary_expression;
                ty: PrimaryExpressionSyntax;
                kind: SyntaxKind::PrimaryExpression;
            },
            {
                /// Returns direct type-expression children in source order.
                type_expressions;
                /// Appends a direct type-expression child.
                push_type_expression;
                ty: TypeExpressionSyntax;
                kind: SyntaxKind::TypeExpression;
            },
            {
                /// Returns direct trait-application children in source order.
                trait_applications;
                /// Appends a direct trait-application child.
                push_trait_application;
                ty: TraitApplicationSyntax;
                kind: SyntaxKind::TraitApplication;
            },
            {
                /// Returns direct generic applications in source order.
                generic_argument_lists;
                /// Appends a direct generic application.
                push_generic_argument_list;
                ty: GenericArgumentListSyntax;
                kind: SyntaxKind::GenericArgumentList;
            },
            {
                /// Returns member-access postfix operations in source order.
                member_access_operations;
                /// Appends a member-access postfix operation.
                push_member_access_operation;
                ty: MemberAccessOperationSyntax;
                kind: SyntaxKind::MemberAccessOperation;
            },
            {
                /// Returns target-selection postfix operations in source order.
                target_selection_operations;
                /// Appends a target-selection postfix operation.
                push_target_selection_operation;
                ty: TargetSelectionOperationSyntax;
                kind: SyntaxKind::TargetSelectionOperation;
            },
            {
                /// Returns element-index postfix operations in source order.
                element_index_operations;
                /// Appends an element-index postfix operation.
                push_element_index_operation;
                ty: ElementIndexOperationSyntax;
                kind: SyntaxKind::ElementIndexOperation;
            },
            {
                /// Returns call postfix operations in source order.
                call_operations;
                /// Appends a call postfix operation.
                push_call_operation;
                ty: CallOperationSyntax;
                kind: SyntaxKind::CallOperation;
            },
            {
                /// Returns slice-index postfix operations in source order.
                slice_index_operations;
                /// Appends a slice-index postfix operation.
                push_slice_index_operation;
                ty: SliceIndexOperationSyntax;
                kind: SyntaxKind::SliceIndexOperation;
            },
            {
                /// Returns nullable-propagation postfix operations in source order.
                nullable_propagation_operations;
                /// Appends a nullable-propagation postfix operation.
                push_nullable_propagation_operation;
                ty: NullablePropagationOperationSyntax;
                kind: SyntaxKind::NullablePropagationOperation;
            },
            {
                /// Returns conversion postfix operations in source order.
                conversion_operations;
                /// Appends a conversion postfix operation.
                push_conversion_operation;
                ty: ConversionOperationSyntax;
                kind: SyntaxKind::ConversionOperation;
            },
            {
                /// Returns the bodies of constructions whose type has generic arguments, in source order.
                struct_construction_bodies;
                /// Appends the body of a construction whose type has generic arguments.
                push_struct_construction_body;
                ty: StructConstructionBodySyntax;
                kind: SyntaxKind::StructConstructionBody;
            },
        ],
    }
}

impl ExpressionSyntax {
    /// Returns whether this expression is a direct block-shaped expression.
    pub fn is_block_shaped(&self) -> bool {
        if !matches!(
            self.node.children(),
            [GreenElement::Node(node)] if node.kind() == SyntaxKind::PrimaryExpression
        ) {
            return false;
        }

        self.primary_expression().is_some_and(|primary| primary.is_block_shaped())
    }

    /// Returns the operator token when this expression is operator-shaped.
    pub fn operator_token(&self) -> Option<SyntaxToken> {
        self.node
            .first_child_token_matching(self.start, SyntaxKind::is_expression_operator)
    }

    /// Returns the primary-expression child when this is a primary expression.
    pub fn primary_expression(&self) -> Option<PrimaryExpressionSyntax> {
        child_nodes(
            &self.source,
            &self.node,
            self.start,
            SyntaxKind::PrimaryExpression,
            PrimaryExpressionSyntax::from_green,
        )
        .next()
    }
}

impl ExpressionSyntaxBuilder {
    /// Appends an expression operator token.
    pub fn push_operator_token(&mut self, token: SyntaxToken) {
        assert!(
            token.kind().is_expression_operator(),
            "expression.operator_token expected an expression operator"
        );

        self.node.push_token(token);
    }
}

#[cfg(test)]
mod tests {
    use bray_source::TextSize;

    use crate::test_support::{keyword, snapshot as test_snapshot, token};
    use crate::{ExpressionSyntax, PrimaryExpressionSyntax, SyntaxKind, SyntaxText};

    #[test]
    fn expressions_store_operator_children_and_exact_text() {
        let snapshot = test_snapshot("syntax-expression-test", "left + right");

        let mut left = PrimaryExpressionSyntax::builder(snapshot.clone(), TextSize::new(0));

        left.push_token(keyword(SyntaxKind::IdentifierToken, 0, 4, true));

        let mut left_expression = ExpressionSyntax::builder(snapshot.clone(), TextSize::new(0));

        left_expression.push_primary_expression(left.build());

        let mut right = PrimaryExpressionSyntax::builder(snapshot.clone(), TextSize::new(7));

        right.push_token(token(SyntaxKind::IdentifierToken, 7, 12));

        let mut right_expression = ExpressionSyntax::builder(snapshot.clone(), TextSize::new(7));

        right_expression.push_primary_expression(right.build());

        let mut builder = ExpressionSyntax::builder(snapshot, TextSize::new(0));

        builder.push_expression(left_expression.build());
        builder.push_operator_token(keyword(SyntaxKind::PlusToken, 5, 6, true));
        builder.push_expression(right_expression.build());

        let expression = builder.build();
        let children = expression.expressions().collect::<Vec<_>>();

        assert_eq!(expression.full_text(), "left + right");

        assert_eq!(
            expression.operator_token().map(|token| token.kind()),
            Some(SyntaxKind::PlusToken)
        );

        assert_eq!(children.len(), 2);
    }
}
