use bray_syntax::SyntaxKind;

use super::source::format_english_quoted_text;

/// Declares the English phrase of every syntax kind without a fixed source spelling.
///
/// Kinds listed as spelled render as their quoted source spelling. The generated `match` is exhaustive, so a new
/// syntax kind cannot render until it is listed here.
macro_rules! syntax_kind_phrases {
    (spelled: [$($spelled:ident),+ $(,)?], phrased: [$($phrased:ident => $phrase:literal),+ $(,)?] $(,)?) => {
        const fn syntax_kind_phrase(kind: SyntaxKind) -> Option<&'static str> {
            match kind {
                $(SyntaxKind::$spelled)|+ => None,
                $(SyntaxKind::$phrased => Some($phrase),)+
            }
        }

        #[cfg(test)]
        const ALL_SYNTAX_KINDS: &[SyntaxKind] = &[$(SyntaxKind::$spelled,)+ $(SyntaxKind::$phrased,)+];
    };
}

pub(super) fn format_english_syntax_kind(kind: SyntaxKind) -> String {
    if let Some(phrase) = syntax_kind_phrase(kind) {
        return phrase.to_owned();
    }

    if let Some(text) = kind.fixed_text() {
        return format_english_quoted_text(text);
    }

    let directive = kind
        .directive_name()
        .unwrap_or_else(|| panic!("syntax kind {kind:?} is listed as spelled but has no fixed source spelling"));

    format_english_quoted_text(&format!("@{directive}"))
}

syntax_kind_phrases! {
    spelled: [
        TargetDirective,
        TestDirective,
        LinkDirective,
        AbiDirective,
        SymbolDirective,
        EntrypointDirective,
        ThreadLocalDirective,
        LayoutDirective,
        CopyDirective,
        TagDirective,
        AsKeyword,
        AssertKeyword,
        AsyncKeyword,
        AwaitKeyword,
        BorrowsKeyword,
        BoxKeyword,
        BreakKeyword,
        CallableKeyword,
        CaseKeyword,
        CatchKeyword,
        ConstKeyword,
        ConstructKeyword,
        ConsumeKeyword,
        ContinueKeyword,
        DestructKeyword,
        EachKeyword,
        ElseKeyword,
        EnsuresKeyword,
        ExecutesKeyword,
        EnterKeyword,
        ExitKeyword,
        ExportKeyword,
        ExternKeyword,
        FalseKeyword,
        FinalizeKeyword,
        ForKeyword,
        FuncKeyword,
        IfKeyword,
        ImplKeyword,
        InKeyword,
        InternalKeyword,
        LambdaKeyword,
        LetKeyword,
        LoopKeyword,
        MatchKeyword,
        MatchesKeyword,
        ModuleKeyword,
        MoveKeyword,
        MutKeyword,
        NoneKeyword,
        OverloadKeyword,
        PanicKeyword,
        PosKeyword,
        PredicateKeyword,
        PublicKeyword,
        RequiresKeyword,
        ReturnKeyword,
        SelfValueKeyword,
        SelfTypeKeyword,
        StaticKeyword,
        StructKeyword,
        TraitKeyword,
        TrustedKeyword,
        TrueKeyword,
        TryKeyword,
        TypeKeyword,
        UnionKeyword,
        UnitKeyword,
        UsingKeyword,
        UsesKeyword,
        ViewKeyword,
        WhenKeyword,
        WhileKeyword,
        WithKeyword,
        WritesKeyword,
        YieldKeyword,
        ArrowToken,
        EqualsEqualsToken,
        BangEqualsToken,
        LessEqualsToken,
        GreaterEqualsToken,
        AmpersandAmpersandToken,
        PipePipeToken,
        LessLessToken,
        GreaterGreaterToken,
        StarStarToken,
        PlusEqualsToken,
        MinusEqualsToken,
        StarEqualsToken,
        SlashEqualsToken,
        PercentEqualsToken,
        AtEqualsToken,
        AmpersandEqualsToken,
        PipeEqualsToken,
        CaretEqualsToken,
        LessLessEqualsToken,
        GreaterGreaterEqualsToken,
        StarStarEqualsToken,
        EllipsisToken,
        DotDotToken,
        OpenParenToken,
        CloseParenToken,
        OpenBraceToken,
        CloseBraceToken,
        OpenBracketToken,
        CloseBracketToken,
        CommaToken,
        SemicolonToken,
        ColonToken,
        DotToken,
        QuestionToken,
        EqualsToken,
        PlusToken,
        MinusToken,
        StarToken,
        SlashToken,
        PercentToken,
        AtToken,
        AmpersandToken,
        PipeToken,
        CaretToken,
        TildeToken,
        BangToken,
        LessToken,
        GreaterToken,
        UnderscoreToken,
    ],
    phrased: [
        CompilationUnit => "compilation unit",
        SourceUnit => "source file",
        SourceUnitModuleDeclaration => "file module declaration",
        BlockModuleDeclaration => "block module declaration",
        ModuleDirectives => "module directives",
        DirectiveArgumentList => "directive argument list",
        DirectiveArgument => "directive argument",
        ModuleModifiers => "module modifiers",
        ModuleBody => "module body",
        UsingDeclaration => "using declaration",
        ExportDeclaration => "export declaration",
        ConstantDeclaration => "constant declaration",
        ConstantModifiers => "constant modifiers",
        StaticDeclaration => "static declaration",
        StaticDirectives => "static directives",
        StaticDeclarationModifiers => "static declaration modifiers",
        FunctionDeclaration => "function declaration",
        FunctionDirectives => "function directives",
        FunctionModifiers => "function modifiers",
        GenericParameterList => "generic parameter list",
        GenericTypeParameter => "generic type parameter",
        GenericConstParameter => "generic const parameter",
        GenericArgumentList => "generic argument list",
        GenericArgument => "generic argument",
        TypeFormArgumentList => "type form argument list",
        TypeFormArgument => "type form argument",
        PredicateDeclaration => "predicate declaration",
        PredicateModifiers => "predicate modifiers",
        PredicateParameterList => "predicate parameter list",
        PredicateParameter => "predicate parameter",
        CallableContractDeclaration => "callable contract declaration",
        CallableContractModifiers => "callable contract modifiers",
        RequiresClause => "requires clause",
        EnsuresClause => "ensures clause",
        WhenClause => "when clause",
        ExecutesClause => "executes clause",
        ExecutionProperty => "execution property",
        WithClause => "with clause",
        UsesClause => "uses clause",
        BorrowsClause => "borrows clause",
        WritesClause => "writes clause",
        OverloadModifiers => "overload modifiers",
        CallableOverloadDeclaration => "callable overload declaration",
        ImplementationOverloadDeclaration => "implementation overload declaration",
        ImplementationOverloadSubject => "implementation overload subject",
        OverloadArmList => "overload arm list",
        OverloadArm => "overload arm",
        StructDeclaration => "struct declaration",
        TypeDirectives => "type directives",
        TypeModifiers => "type modifiers",
        StructBody => "struct body",
        FieldModifiers => "field modifiers",
        StructFieldDeclaration => "struct field declaration",
        UnionDeclaration => "union declaration",
        UnionBody => "union body",
        VariantDirectives => "variant directives",
        UnionVariantDeclaration => "union variant declaration",
        UnionVariantPayload => "union variant payload",
        UnionPayloadField => "union payload field",
        PayloadFieldModifiers => "payload field modifiers",
        TraitDeclaration => "trait declaration",
        TraitModifiers => "trait modifiers",
        TraitBody => "trait body",
        TraitConstantMemberDeclaration => "trait constant member declaration",
        TraitTypeMemberDeclaration => "trait type member declaration",
        TraitPredicateMemberModifiers => "trait predicate member modifiers",
        TraitPredicateMemberDeclaration => "trait predicate member declaration",
        TraitCallableMemberModifiers => "trait callable member modifiers",
        TraitCallableMemberDeclaration => "trait callable member declaration",
        ImplementationSubject => "implementation subject",
        TraitApplication => "trait application",
        InherentImplementationDeclaration => "inherent implementation",
        ImplementationBody => "implementation body",
        ImplementationTypeMemberBinding => "implementation type member binding",
        UnnamedTraitImplementationDeclaration => "unnamed trait implementation",
        NamedTraitImplementationDeclaration => "named trait implementation",
        ConstructorMemberModifiers => "constructor member modifiers",
        TypeConstructorMemberDeclaration => "type constructor member declaration",
        AsyncCapableLifecycleMemberModifiers => "async-capable lifecycle member modifiers",
        ScopeEnterMemberModifiers => "scope enter member modifiers",
        SyncLifecycleMemberModifiers => "sync lifecycle member modifiers",
        FinalizerMemberDeclaration => "finalizer member declaration",
        DestructorMemberDeclaration => "destructor member declaration",
        ScopeEnterMemberDeclaration => "scope enter member declaration",
        ScopeExitMemberDeclaration => "scope exit member declaration",
        TraitFinalizerRequirementDeclaration => "trait finalizer requirement declaration",
        TraitDestructorRequirementDeclaration => "trait destructor requirement declaration",
        TraitScopeEnterRequirementDeclaration => "trait scope enter requirement declaration",
        TraitScopeExitRequirementDeclaration => "trait scope exit requirement declaration",
        TypeCallableMemberModifiers => "type callable member modifiers",
        TypeCallableMemberDeclaration => "type callable member declaration",
        CallableDirectives => "callable directives",
        CallableModifiers => "callable modifiers",
        ParameterList => "parameter list",
        Parameter => "parameter",
        ParameterModifiers => "parameter modifiers",
        CallableResultClause => "callable result clause",
        CallableBodyBlockExpression => "callable body",
        Expression => "expression",
        PrimaryExpression => "primary expression",
        AccessExpression => "access expression",
        MemberAccessOperation => "member access operation",
        ElementIndexOperation => "element index operation",
        CallOperation => "call operation",
        SliceIndexOperation => "slice index operation",
        NullablePropagationOperation => "nullable propagation operation",
        ConversionOperation => "conversion operation",
        ArgumentList => "argument list",
        Argument => "argument",
        StructConstructionBody => "struct construction body",
        StructFieldInitializer => "struct field initializer",
        LiteralExpression => "literal expression",
        UnitExpression => "unit expression",
        AbsenceExpression => "absence expression",
        GroupedExpression => "grouped expression",
        TupleExpression => "tuple expression",
        ArrayExpression => "array expression",
        GeneralGeneratorExpression => "generator expression",
        GeneratorIterationExpression => "generator iteration expression",
        LeadingDotVariantExpression => "leading-dot variant",
        BlockExpression => "block expression",
        BlockItem => "block item",
        LocalBindingDeclaration => "local binding declaration",
        SequencedExpression => "sequenced expression",
        ConditionalExpression => "conditional expression",
        ConditionalElse => "else branch",
        MatchExpression => "match expression",
        MatchSubject => "match subject",
        MatchBody => "match body",
        MatchArm => "match arm",
        WhileExpression => "while expression",
        ForExpression => "for expression",
        IterationSource => "iteration source",
        LoopExpression => "loop expression",
        WithExpression => "with expression",
        LambdaExpression => "lambda expression",
        BorrowExpression => "borrow expression",
        TrustBoundaryExpression => "trust boundary expression",
        AssertionExpression => "assertion expression",
        ResultPropagationExpression => "result propagation expression",
        CatchExpression => "catch expression",
        AwaitExpression => "await expression",
        TypeFormConstructionExpression => "type form construction",
        YieldExpression => "yield expression",
        ReturnExpression => "return expression",
        PanicExpression => "panic expression",
        BreakExpression => "break expression",
        ContinueExpression => "continue expression",
        IrrefutablePattern => "irrefutable pattern",
        IrrefutablePatternEntry => "irrefutable pattern entry",
        CasePattern => "case pattern",
        CasePatternEntry => "case pattern entry",
        TypeExpression => "type expression",
        TypeAnnotation => "type annotation",
        TypedIdentifier => "typed identifier",
        Path => "path",
        IdentifierList => "identifier list",
        IdentifierListItem => "identifier list item",
        SkippedSyntax => "unparsed source text",
        EndOfFileToken => "end of file",
        InvalidToken => "text that is not valid Bray",
        IdentifierToken => "identifier",
        TupleElementIndexToken => "tuple element index",
        DecimalIntegerLiteralToken => "decimal integer literal",
        BinaryIntegerLiteralToken => "binary integer literal",
        HexadecimalIntegerLiteralToken => "hexadecimal integer literal",
        RealLiteralToken => "real literal",
        ImaginaryLiteralToken => "imaginary literal",
        CharacterLiteralToken => "character literal",
        StringLiteralToken => "string literal",
        ByteStringLiteralToken => "byte string literal",
        WhitespaceTrivia => "whitespace",
        LineCommentTrivia => "line comment",
        BlockCommentTrivia => "block comment",
        DocumentationLineCommentTrivia => "documentation line comment",
        DocumentationBlockCommentTrivia => "documentation block comment",
    ],
}

#[cfg(test)]
mod tests {
    use bray_syntax::SyntaxKind;

    use super::{ALL_SYNTAX_KINDS, format_english_syntax_kind, syntax_kind_phrase};
    use crate::catalog::forbidden_ordinary_diagnostic_term;

    #[test]
    fn every_syntax_kind_renders_its_spelling_or_a_catalog_phrase() {
        for &kind in ALL_SYNTAX_KINDS {
            let rendered = format_english_syntax_kind(kind);

            match syntax_kind_phrase(kind) {
                Some(phrase) => {
                    assert_eq!(rendered, phrase);

                    assert!(
                        !phrase.contains([';', '—']),
                        "{kind:?} phrase uses prohibited prose punctuation: {phrase:?}"
                    );

                    assert_eq!(forbidden_ordinary_diagnostic_term(phrase), None, "{kind:?} phrase: {phrase:?}");
                }
                None => {
                    let spelling = kind
                        .fixed_text()
                        .map(str::to_owned)
                        .or_else(|| kind.directive_name().map(|name| format!("@{name}")));

                    assert_eq!(Some(rendered), spelling.map(|spelling| format!("'{spelling}'")), "{kind:?}");
                }
            }
        }
    }

    #[test]
    fn syntax_kinds_render_as_quoted_spellings_or_phrases() {
        assert_eq!(format_english_syntax_kind(SyntaxKind::CloseParenToken), "')'");
        assert_eq!(format_english_syntax_kind(SyntaxKind::SemicolonToken), "';'");
        assert_eq!(format_english_syntax_kind(SyntaxKind::ElseKeyword), "'else'");
        assert_eq!(format_english_syntax_kind(SyntaxKind::ThreadLocalDirective), "'@thread_local'");
        assert_eq!(format_english_syntax_kind(SyntaxKind::EndOfFileToken), "end of file");

        assert_eq!(
            format_english_syntax_kind(SyntaxKind::FunctionDeclaration),
            "function declaration"
        );
    }
}
