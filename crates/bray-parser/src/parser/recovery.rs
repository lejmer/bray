use bray_syntax::{
    AccessExpressionSyntaxBuilder, ArgumentListSyntaxBuilder, ArgumentSyntaxBuilder, ArrayExpressionSyntaxBuilder,
    AssertionExpressionSyntaxBuilder, AwaitExpressionSyntaxBuilder, BlockExpressionSyntaxBuilder,
    BlockItemSyntaxBuilder, BlockModuleDeclarationSyntaxBuilder, BorrowExpressionSyntaxBuilder,
    BorrowsClauseSyntaxBuilder, BreakExpressionSyntaxBuilder, CallableContractDeclarationSyntaxBuilder,
    CallableDirectivesSyntaxBuilder, CallableOverloadDeclarationSyntaxBuilder, CallableResultClauseSyntaxBuilder,
    CatchExpressionSyntaxBuilder, ConditionalElseSyntaxBuilder, ConditionalExpressionSyntaxBuilder,
    ConstantDeclarationSyntaxBuilder, ContinueExpressionSyntaxBuilder, ConversionOperationSyntaxBuilder,
    DestructorMemberDeclarationSyntaxBuilder, DirectiveArgumentListSyntaxBuilder, ElementIndexOperationSyntaxBuilder,
    EnsuresClauseSyntaxBuilder, ExecutesClauseSyntaxBuilder, ExecutionPropertySyntaxBuilder,
    ExportDeclarationSyntaxBuilder, ExpressionSyntaxBuilder, FinalizerMemberDeclarationSyntaxBuilder,
    ForExpressionSyntaxBuilder, FunctionDeclarationSyntaxBuilder, FunctionDirectivesSyntaxBuilder,
    GeneralGeneratorExpressionSyntaxBuilder, GeneratorIterationExpressionSyntaxBuilder,
    GenericArgumentListSyntaxBuilder, GenericParameterListSyntaxBuilder, GroupedExpressionSyntaxBuilder,
    IdentifierListSyntaxBuilder, ImplementationBodySyntaxBuilder, ImplementationOverloadDeclarationSyntaxBuilder,
    ImplementationOverloadSubjectSyntaxBuilder, ImplementationSubjectSyntaxBuilder,
    ImplementationTypeMemberBindingSyntaxBuilder, InherentImplementationDeclarationSyntaxBuilder,
    IterationSourceSyntaxBuilder, LambdaExpressionSyntaxBuilder, LocalBindingDeclarationSyntaxBuilder,
    LoopExpressionSyntaxBuilder, MatchArmSyntaxBuilder, MatchBodySyntaxBuilder, MatchExpressionSyntaxBuilder,
    MatchSubjectSyntaxBuilder, MemberAccessOperationSyntaxBuilder, ModuleBodySyntaxBuilder,
    ModuleDirectivesSyntaxBuilder, NamedTraitImplementationDeclarationSyntaxBuilder, OverloadArmListSyntaxBuilder,
    PanicExpressionSyntaxBuilder, ParameterListSyntaxBuilder, ParameterSyntaxBuilder,
    PredicateDeclarationSyntaxBuilder, PredicateParameterListSyntaxBuilder, PredicateParameterSyntaxBuilder,
    PrimaryExpressionSyntaxBuilder, RequiresClauseSyntaxBuilder, ResultPropagationExpressionSyntaxBuilder,
    ReturnExpressionSyntaxBuilder, ScopeEnterMemberDeclarationSyntaxBuilder, ScopeExitMemberDeclarationSyntaxBuilder,
    SequencedExpressionSyntaxBuilder, SliceIndexOperationSyntaxBuilder, SourceUnitModuleDeclarationSyntaxBuilder,
    SourceUnitSyntaxBuilder, StaticDeclarationSyntaxBuilder, StaticDirectivesSyntaxBuilder, StructBodySyntaxBuilder,
    StructConstructionBodySyntaxBuilder, StructDeclarationSyntaxBuilder, StructFieldDeclarationSyntaxBuilder,
    StructFieldInitializerSyntaxBuilder, SyntaxKind, SyntaxToken, TraitApplicationSyntaxBuilder,
    TraitBodySyntaxBuilder, TraitCallableMemberDeclarationSyntaxBuilder, TraitConstantMemberDeclarationSyntaxBuilder,
    TraitDeclarationSyntaxBuilder, TraitDestructorRequirementDeclarationSyntaxBuilder,
    TraitFinalizerRequirementDeclarationSyntaxBuilder, TraitPredicateMemberDeclarationSyntaxBuilder,
    TraitScopeEnterRequirementDeclarationSyntaxBuilder, TraitScopeExitRequirementDeclarationSyntaxBuilder,
    TraitTypeMemberDeclarationSyntaxBuilder, TrustBoundaryExpressionSyntaxBuilder, TupleExpressionSyntaxBuilder,
    TypeCallableMemberDeclarationSyntaxBuilder, TypeConstructorMemberDeclarationSyntaxBuilder,
    TypeDirectivesSyntaxBuilder, TypeExpressionSyntaxBuilder, TypeFormArgumentListSyntaxBuilder,
    TypeFormConstructionExpressionSyntaxBuilder, UnionBodySyntaxBuilder, UnionDeclarationSyntaxBuilder,
    UnionPayloadFieldSyntaxBuilder, UnionVariantDeclarationSyntaxBuilder, UnionVariantPayloadSyntaxBuilder,
    UnnamedTraitImplementationDeclarationSyntaxBuilder, UsesClauseSyntaxBuilder, UsingDeclarationSyntaxBuilder,
    VariantDirectivesSyntaxBuilder, WhenClauseSyntaxBuilder, WhileExpressionSyntaxBuilder, WithClauseSyntaxBuilder,
    WithExpressionSyntaxBuilder, WritesClauseSyntaxBuilder, YieldExpressionSyntaxBuilder,
};

use crate::cursor::RecoverySet;

use super::state::Parser;

pub(super) trait RecoverySyntaxSink {
    fn push_skipped_tokens(&mut self, tokens: Vec<SyntaxToken>);
}

pub(super) trait BracedBodySyntaxSink: RecoverySyntaxSink {
    fn push_open_brace_token(&mut self, token: SyntaxToken);

    fn push_close_brace_token(&mut self, token: SyntaxToken);
}

macro_rules! impl_recovery_syntax_sink {
    ($($builder:ident),+ $(,)?) => {
        $(
            impl RecoverySyntaxSink for $builder {
                fn push_skipped_tokens(&mut self, tokens: Vec<SyntaxToken>) {
                    $builder::push_skipped_tokens(self, tokens);
                }
            }
        )+
    };
}

impl Parser {
    /// Reports the current token before recovery skips it.
    pub(super) fn report_unexpected_token(&mut self, expected: SyntaxKind) {
        let actual = self.peek();

        // The lexer already reported an invalid token.
        if actual.kind() == SyntaxKind::InvalidToken {
            return;
        }

        let source = self.syntax_source();

        self.record_syntax_diagnostic(crate::diagnostic::expected_token(&source, expected, &actual));
    }

    pub(super) fn recover_until(&mut self, builder: &mut impl RecoverySyntaxSink, stop_kinds: &[SyntaxKind]) -> bool {
        self.recover_until_set(builder, RecoverySet::new(stop_kinds))
    }

    pub(super) fn recover_until_set(
        &mut self,
        builder: &mut impl RecoverySyntaxSink,
        recovery_set: RecoverySet<'_>,
    ) -> bool {
        let skipped_tokens = self.skip_until(recovery_set);
        let skipped_any = !skipped_tokens.is_empty();

        builder.push_skipped_tokens(skipped_tokens);

        skipped_any
    }

    pub(super) fn recover_current_token(&mut self, builder: &mut impl RecoverySyntaxSink) {
        let Some(skipped_token) = self.skip_one() else {
            return;
        };

        builder.push_skipped_tokens(vec![skipped_token]);
    }

    pub(super) fn recover_current_and_until(
        &mut self,
        builder: &mut impl RecoverySyntaxSink,
        stop_kinds: &[SyntaxKind],
    ) -> bool {
        let skipped_tokens = self.skip_current_and_until(RecoverySet::new(stop_kinds));
        let skipped_any = !skipped_tokens.is_empty();

        builder.push_skipped_tokens(skipped_tokens);

        skipped_any
    }

    pub(super) fn recover_current_and_until_predicate(
        &mut self,
        builder: &mut impl RecoverySyntaxSink,
        mut at_stop: impl FnMut(&mut Parser) -> bool,
    ) -> bool {
        let mut skipped_tokens = Vec::new();

        skipped_tokens.extend(self.skip_one());

        while !self.at(SyntaxKind::EndOfFileToken) && !at_stop(self) {
            skipped_tokens.extend(self.skip_one());
        }

        let skipped_any = !skipped_tokens.is_empty();

        builder.push_skipped_tokens(skipped_tokens);

        skipped_any
    }

    pub(super) fn recover_until_balanced_close_brace_or_recovery_set(
        &mut self,
        builder: &mut impl RecoverySyntaxSink,
        recovery_set: RecoverySet<'_>,
    ) -> bool {
        let skipped_tokens = self.skip_until_balanced_close_brace_or_recovery(recovery_set);
        let skipped_any = !skipped_tokens.is_empty();

        builder.push_skipped_tokens(skipped_tokens);

        skipped_any
    }

    pub(super) fn recover_until_predicate(
        &mut self,
        builder: &mut impl RecoverySyntaxSink,
        mut at_stop: impl FnMut(&mut Parser) -> bool,
    ) -> bool {
        let mut skipped_tokens = Vec::new();

        while !self.at(SyntaxKind::EndOfFileToken) && !at_stop(self) {
            skipped_tokens.extend(self.skip_one());
        }

        let skipped_any = !skipped_tokens.is_empty();

        builder.push_skipped_tokens(skipped_tokens);

        skipped_any
    }

    pub(super) fn recover_current_and_until_balanced_close_brace_or_recovery_set(
        &mut self,
        builder: &mut impl RecoverySyntaxSink,
        recovery_set: RecoverySet<'_>,
    ) -> bool {
        let skipped_tokens = self.skip_current_and_until_balanced_close_brace_or_recovery(recovery_set);

        let skipped_any = !skipped_tokens.is_empty();

        builder.push_skipped_tokens(skipped_tokens);

        skipped_any
    }

    pub(super) fn parse_braced_body_contents<Builder>(
        &mut self,
        builder: &mut Builder,
        mut at_missing_body_boundary: impl FnMut(&mut Parser) -> bool,
        mut parse_contents: impl FnMut(&mut Parser, &mut Builder),
    ) where
        Builder: BracedBodySyntaxSink,
    {
        let open_brace_token = self.expect(SyntaxKind::OpenBraceToken);
        let open_brace_missing = open_brace_token.is_missing();

        builder.push_open_brace_token(open_brace_token);

        if open_brace_missing && at_missing_body_boundary(self) {
            builder.push_close_brace_token(self.expect(SyntaxKind::CloseBraceToken));

            return;
        }

        parse_contents(self, builder);

        builder.push_close_brace_token(self.expect(SyntaxKind::CloseBraceToken));
    }
}

impl_recovery_syntax_sink!(
    SourceUnitSyntaxBuilder,
    SourceUnitModuleDeclarationSyntaxBuilder,
    BlockModuleDeclarationSyntaxBuilder,
    ModuleBodySyntaxBuilder,
    UsingDeclarationSyntaxBuilder,
    ExportDeclarationSyntaxBuilder,
    ConstantDeclarationSyntaxBuilder,
    StaticDeclarationSyntaxBuilder,
    StaticDirectivesSyntaxBuilder,
    ModuleDirectivesSyntaxBuilder,
    FunctionDirectivesSyntaxBuilder,
    FunctionDeclarationSyntaxBuilder,
    CallableDirectivesSyntaxBuilder,
    GenericParameterListSyntaxBuilder,
    GenericArgumentListSyntaxBuilder,
    TypeFormArgumentListSyntaxBuilder,
    PredicateDeclarationSyntaxBuilder,
    PredicateParameterListSyntaxBuilder,
    PredicateParameterSyntaxBuilder,
    CallableContractDeclarationSyntaxBuilder,
    CallableOverloadDeclarationSyntaxBuilder,
    ImplementationOverloadDeclarationSyntaxBuilder,
    ImplementationOverloadSubjectSyntaxBuilder,
    OverloadArmListSyntaxBuilder,
    TraitDeclarationSyntaxBuilder,
    TraitBodySyntaxBuilder,
    ImplementationSubjectSyntaxBuilder,
    TraitApplicationSyntaxBuilder,
    InherentImplementationDeclarationSyntaxBuilder,
    ImplementationBodySyntaxBuilder,
    UnnamedTraitImplementationDeclarationSyntaxBuilder,
    NamedTraitImplementationDeclarationSyntaxBuilder,
    ImplementationTypeMemberBindingSyntaxBuilder,
    TypeDirectivesSyntaxBuilder,
    StructDeclarationSyntaxBuilder,
    StructBodySyntaxBuilder,
    StructFieldDeclarationSyntaxBuilder,
    UnionDeclarationSyntaxBuilder,
    UnionBodySyntaxBuilder,
    VariantDirectivesSyntaxBuilder,
    UnionVariantDeclarationSyntaxBuilder,
    UnionVariantPayloadSyntaxBuilder,
    UnionPayloadFieldSyntaxBuilder,
    TypeCallableMemberDeclarationSyntaxBuilder,
    TypeConstructorMemberDeclarationSyntaxBuilder,
    FinalizerMemberDeclarationSyntaxBuilder,
    DestructorMemberDeclarationSyntaxBuilder,
    ScopeEnterMemberDeclarationSyntaxBuilder,
    ScopeExitMemberDeclarationSyntaxBuilder,
    TraitCallableMemberDeclarationSyntaxBuilder,
    TraitConstantMemberDeclarationSyntaxBuilder,
    TraitTypeMemberDeclarationSyntaxBuilder,
    TraitPredicateMemberDeclarationSyntaxBuilder,
    TraitFinalizerRequirementDeclarationSyntaxBuilder,
    TraitDestructorRequirementDeclarationSyntaxBuilder,
    TraitScopeEnterRequirementDeclarationSyntaxBuilder,
    TraitScopeExitRequirementDeclarationSyntaxBuilder,
    ParameterListSyntaxBuilder,
    ParameterSyntaxBuilder,
    CallableResultClauseSyntaxBuilder,
    RequiresClauseSyntaxBuilder,
    EnsuresClauseSyntaxBuilder,
    ExecutesClauseSyntaxBuilder,
    ExecutionPropertySyntaxBuilder,
    WhenClauseSyntaxBuilder,
    WithClauseSyntaxBuilder,
    UsesClauseSyntaxBuilder,
    BorrowsClauseSyntaxBuilder,
    WritesClauseSyntaxBuilder,
    BlockExpressionSyntaxBuilder,
    BlockItemSyntaxBuilder,
    LocalBindingDeclarationSyntaxBuilder,
    SequencedExpressionSyntaxBuilder,
    TypeExpressionSyntaxBuilder,
    ExpressionSyntaxBuilder,
    PrimaryExpressionSyntaxBuilder,
    AccessExpressionSyntaxBuilder,
    MemberAccessOperationSyntaxBuilder,
    ElementIndexOperationSyntaxBuilder,
    ArgumentListSyntaxBuilder,
    ArgumentSyntaxBuilder,
    SliceIndexOperationSyntaxBuilder,
    ConversionOperationSyntaxBuilder,
    StructConstructionBodySyntaxBuilder,
    StructFieldInitializerSyntaxBuilder,
    GroupedExpressionSyntaxBuilder,
    TupleExpressionSyntaxBuilder,
    ArrayExpressionSyntaxBuilder,
    GeneralGeneratorExpressionSyntaxBuilder,
    GeneratorIterationExpressionSyntaxBuilder,
    ConditionalExpressionSyntaxBuilder,
    ConditionalElseSyntaxBuilder,
    MatchExpressionSyntaxBuilder,
    MatchSubjectSyntaxBuilder,
    MatchBodySyntaxBuilder,
    MatchArmSyntaxBuilder,
    WhileExpressionSyntaxBuilder,
    ForExpressionSyntaxBuilder,
    IterationSourceSyntaxBuilder,
    LoopExpressionSyntaxBuilder,
    WithExpressionSyntaxBuilder,
    LambdaExpressionSyntaxBuilder,
    BorrowExpressionSyntaxBuilder,
    TrustBoundaryExpressionSyntaxBuilder,
    AssertionExpressionSyntaxBuilder,
    ResultPropagationExpressionSyntaxBuilder,
    CatchExpressionSyntaxBuilder,
    AwaitExpressionSyntaxBuilder,
    TypeFormConstructionExpressionSyntaxBuilder,
    YieldExpressionSyntaxBuilder,
    ReturnExpressionSyntaxBuilder,
    PanicExpressionSyntaxBuilder,
    BreakExpressionSyntaxBuilder,
    ContinueExpressionSyntaxBuilder,
    DirectiveArgumentListSyntaxBuilder,
    IdentifierListSyntaxBuilder,
);

impl BracedBodySyntaxSink for TraitBodySyntaxBuilder {
    fn push_open_brace_token(&mut self, token: SyntaxToken) {
        TraitBodySyntaxBuilder::push_open_brace_token(self, token);
    }

    fn push_close_brace_token(&mut self, token: SyntaxToken) {
        TraitBodySyntaxBuilder::push_close_brace_token(self, token);
    }
}

impl BracedBodySyntaxSink for ImplementationBodySyntaxBuilder {
    fn push_open_brace_token(&mut self, token: SyntaxToken) {
        ImplementationBodySyntaxBuilder::push_open_brace_token(self, token);
    }

    fn push_close_brace_token(&mut self, token: SyntaxToken) {
        ImplementationBodySyntaxBuilder::push_close_brace_token(self, token);
    }
}

impl BracedBodySyntaxSink for StructBodySyntaxBuilder {
    fn push_open_brace_token(&mut self, token: SyntaxToken) {
        StructBodySyntaxBuilder::push_open_brace_token(self, token);
    }

    fn push_close_brace_token(&mut self, token: SyntaxToken) {
        StructBodySyntaxBuilder::push_close_brace_token(self, token);
    }
}

impl BracedBodySyntaxSink for UnionBodySyntaxBuilder {
    fn push_open_brace_token(&mut self, token: SyntaxToken) {
        UnionBodySyntaxBuilder::push_open_brace_token(self, token);
    }

    fn push_close_brace_token(&mut self, token: SyntaxToken) {
        UnionBodySyntaxBuilder::push_close_brace_token(self, token);
    }
}

impl BracedBodySyntaxSink for BlockExpressionSyntaxBuilder {
    fn push_open_brace_token(&mut self, token: SyntaxToken) {
        BlockExpressionSyntaxBuilder::push_open_brace_token(self, token);
    }

    fn push_close_brace_token(&mut self, token: SyntaxToken) {
        BlockExpressionSyntaxBuilder::push_close_brace_token(self, token);
    }
}

impl BracedBodySyntaxSink for MatchBodySyntaxBuilder {
    fn push_open_brace_token(&mut self, token: SyntaxToken) {
        MatchBodySyntaxBuilder::push_open_brace_token(self, token);
    }

    fn push_close_brace_token(&mut self, token: SyntaxToken) {
        MatchBodySyntaxBuilder::push_close_brace_token(self, token);
    }
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::DiagnosticKind;
    use bray_syntax::{SourceUnitSyntax, SyntaxKind, SyntaxText};
    use bray_testing::test_source_store as source_store;

    use super::super::state::Parser;
    use crate::parser::parse_compilation_unit;
    use crate::test_support::{diagnostic_kinds, parse_diagnostic_kinds, source};

    #[test]
    fn parser_recovers_invalid_tokens_as_skipped_syntax() {
        let sources = source_store(["$"]);
        let result = parse_compilation_unit(&sources);
        let source_unit = &result.syntax_tree().root().source_units()[0];
        let skipped_syntax = source_unit.skipped_syntax().collect::<Vec<_>>();

        assert_eq!(
            parse_diagnostic_kinds(&result),
            [
                DiagnosticKind::LexicalInvalidCharacter,
                DiagnosticKind::SyntaxUnexpectedEof,
                DiagnosticKind::SyntaxUnexpectedEof,
                DiagnosticKind::SyntaxUnexpectedEof
            ]
        );

        let [skipped] = skipped_syntax.as_slice() else {
            panic!("expected one skipped-syntax node: {skipped_syntax:?}");
        };

        assert_eq!(skipped.full_text(), "$");
    }

    #[test]
    fn parser_recovery_helper_attaches_skipped_syntax_before_stop_token() {
        let sources = source_store(["main;"]);
        let snapshot = source(&sources, 0);

        let mut parser = Parser::new(snapshot.clone());
        let mut builder = SourceUnitSyntax::builder(snapshot.clone());

        parser.recover_until(&mut builder, &[SyntaxKind::SemicolonToken]);

        builder.push_token(parser.expect(SyntaxKind::SemicolonToken));
        builder.push_token(parser.expect(SyntaxKind::EndOfFileToken));

        let source_unit = builder.build();
        let diagnostics = parser.finish();
        let skipped_syntax = source_unit.skipped_syntax().collect::<Vec<_>>();

        let [skipped] = skipped_syntax.as_slice() else {
            panic!("expected one skipped-syntax node: {skipped_syntax:?}");
        };

        assert_eq!(skipped.full_text(), "main");
        assert_eq!(source_unit.full_text(), "main;");

        assert_eq!(diagnostic_kinds(&diagnostics), [DiagnosticKind::SyntaxUnexpectedToken]);
    }
}
