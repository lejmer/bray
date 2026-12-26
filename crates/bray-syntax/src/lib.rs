//! Syntax data structures produced by the Bray parser.

#![forbid(unsafe_code)]

mod builder;
mod fixed_text;
mod fragment;
mod green;
mod identifier;
mod index;
mod kind;
mod layout;
mod list;
mod node;
mod surface;
mod syntax;
#[cfg(test)]
mod test_support;
mod text;
mod token;
mod tree;
mod trivia;
mod walk;

pub use fragment::{PreparsedSyntaxEvent, PreparsedSyntaxFragment, PreparsedSyntaxFragmentError};
pub use identifier::{is_identifier, is_identifier_continue, is_identifier_start};
pub use kind::SyntaxKind;
pub use node::{SeparatedSyntaxNode, SourceSyntaxNode, SyntaxNode};
pub use syntax::{
    AbiDirectiveSyntax, AbiDirectiveSyntaxBuilder, AbsenceExpressionSyntax, AbsenceExpressionSyntaxBuilder,
    AccessExpressionSyntax, AccessExpressionSyntaxBuilder, ArgumentListSyntax, ArgumentListSyntaxBuilder,
    ArgumentSyntax, ArgumentSyntaxBuilder, ArrayExpressionSyntax, ArrayExpressionSyntaxBuilder,
    AssertionExpressionSyntax, AssertionExpressionSyntaxBuilder, AsyncCapableLifecycleMemberModifiersSyntax,
    AsyncCapableLifecycleMemberModifiersSyntaxBuilder, AwaitExpressionSyntax, AwaitExpressionSyntaxBuilder,
    BlockExpressionSyntax, BlockExpressionSyntaxBuilder, BlockItemSyntax, BlockItemSyntaxBuilder,
    BlockModuleDeclarationSyntax, BlockModuleDeclarationSyntaxBuilder, BorrowExpressionSyntax,
    BorrowExpressionSyntaxBuilder, BorrowsClauseSyntax, BorrowsClauseSyntaxBuilder, BreakExpressionSyntax,
    BreakExpressionSyntaxBuilder, CallOperationSyntax, CallOperationSyntaxBuilder, CallableBodyBlockExpressionSyntax,
    CallableBodyBlockExpressionSyntaxBuilder, CallableContractDeclarationSyntax,
    CallableContractDeclarationSyntaxBuilder, CallableContractModifiersSyntax, CallableContractModifiersSyntaxBuilder,
    CallableDirectivesSyntax, CallableDirectivesSyntaxBuilder, CallableModifiersSyntax, CallableModifiersSyntaxBuilder,
    CallableOverloadDeclarationSyntax, CallableOverloadDeclarationSyntaxBuilder, CallableResultClauseSyntax,
    CallableResultClauseSyntaxBuilder, CasePatternEntrySyntax, CasePatternEntrySyntaxBuilder, CasePatternSyntax,
    CasePatternSyntaxBuilder, CatchExpressionSyntax, CatchExpressionSyntaxBuilder, CompilationUnitSyntax,
    CompilationUnitSyntaxBuilder, ConditionalElseSyntax, ConditionalElseSyntaxBuilder, ConditionalExpressionSyntax,
    ConditionalExpressionSyntaxBuilder, ConstantDeclarationSyntax, ConstantDeclarationSyntaxBuilder,
    ConstantModifiersSyntax, ConstantModifiersSyntaxBuilder, ConstructorMemberModifiersSyntax,
    ConstructorMemberModifiersSyntaxBuilder, ContinueExpressionSyntax, ContinueExpressionSyntaxBuilder,
    ConversionOperationSyntax, ConversionOperationSyntaxBuilder, CopyDirectiveSyntax, CopyDirectiveSyntaxBuilder,
    DependencyEntrySyntax, DependencyEntrySyntaxBuilder, DestructorMemberDeclarationSyntax,
    DestructorMemberDeclarationSyntaxBuilder, DirectiveArgumentListSyntax, DirectiveArgumentListSyntaxBuilder,
    DirectiveArgumentSyntax, DirectiveArgumentSyntaxBuilder, ElementIndexOperationSyntax,
    ElementIndexOperationSyntaxBuilder, EnsuresClauseSyntax, EnsuresClauseSyntaxBuilder, EntrypointDirectiveSyntax,
    EntrypointDirectiveSyntaxBuilder, ExportDeclarationSyntax, ExportDeclarationSyntaxBuilder, ExpressionSyntax,
    ExpressionSyntaxBuilder, FieldModifiersSyntax, FieldModifiersSyntaxBuilder, FinalizerMemberDeclarationSyntax,
    FinalizerMemberDeclarationSyntaxBuilder, ForExpressionSyntax, ForExpressionSyntaxBuilder,
    FunctionDeclarationSyntax, FunctionDeclarationSyntaxBuilder, FunctionDirectivesSyntax,
    FunctionDirectivesSyntaxBuilder, FunctionModifiersSyntax, FunctionModifiersSyntaxBuilder,
    GeneralGeneratorExpressionSyntax, GeneralGeneratorExpressionSyntaxBuilder, GeneratorIterationExpressionSyntax,
    GeneratorIterationExpressionSyntaxBuilder, GenericArgumentListSyntax, GenericArgumentListSyntaxBuilder,
    GenericArgumentSyntax, GenericArgumentSyntaxBuilder, GenericConstParameterSyntax,
    GenericConstParameterSyntaxBuilder, GenericParameterListSyntax, GenericParameterListSyntaxBuilder,
    GenericTypeParameterSyntax, GenericTypeParameterSyntaxBuilder, GroupedExpressionSyntax,
    GroupedExpressionSyntaxBuilder, IdentifierListItemSyntax, IdentifierListItemSyntaxBuilder, IdentifierListSyntax,
    IdentifierListSyntaxBuilder, ImplementationBodySyntax, ImplementationBodySyntaxBuilder,
    ImplementationOverloadDeclarationSyntax, ImplementationOverloadDeclarationSyntaxBuilder,
    ImplementationOverloadSubjectSyntax, ImplementationOverloadSubjectSyntaxBuilder, ImplementationSubjectSyntax,
    ImplementationSubjectSyntaxBuilder, ImplementationTypeMemberBindingSyntax,
    ImplementationTypeMemberBindingSyntaxBuilder, InherentImplementationDeclarationSyntax,
    InherentImplementationDeclarationSyntaxBuilder, IrrefutablePatternEntrySyntax,
    IrrefutablePatternEntrySyntaxBuilder, IrrefutablePatternSyntax, IrrefutablePatternSyntaxBuilder,
    IterationSourceSyntax, IterationSourceSyntaxBuilder, LambdaExpressionSyntax, LambdaExpressionSyntaxBuilder,
    LayoutDirectiveSyntax, LayoutDirectiveSyntaxBuilder, LeadingDotVariantExpressionSyntax,
    LeadingDotVariantExpressionSyntaxBuilder, LinkDirectiveSyntax, LinkDirectiveSyntaxBuilder, LiteralExpressionSyntax,
    LiteralExpressionSyntaxBuilder, LocalBindingDeclarationSyntax, LocalBindingDeclarationSyntaxBuilder,
    LoopExpressionSyntax, LoopExpressionSyntaxBuilder, MatchArmSyntax, MatchArmSyntaxBuilder, MatchBodySyntax,
    MatchBodySyntaxBuilder, MatchExpressionSyntax, MatchExpressionSyntaxBuilder, MatchSubjectSyntax,
    MatchSubjectSyntaxBuilder, MemberAccessOperationSyntax, MemberAccessOperationSyntaxBuilder, ModuleBodySyntax,
    ModuleBodySyntaxBuilder, ModuleDirectivesSyntax, ModuleDirectivesSyntaxBuilder, ModuleModifiersSyntax,
    ModuleModifiersSyntaxBuilder, NamedTraitImplementationDeclarationSyntax,
    NamedTraitImplementationDeclarationSyntaxBuilder, NullablePropagationOperationSyntax,
    NullablePropagationOperationSyntaxBuilder, OverloadArmListSyntax, OverloadArmListSyntaxBuilder, OverloadArmSyntax,
    OverloadArmSyntaxBuilder, OverloadModifiersSyntax, OverloadModifiersSyntaxBuilder, PanicExpressionSyntax,
    PanicExpressionSyntaxBuilder, ParameterListSyntax, ParameterListSyntaxBuilder, ParameterModifiersSyntax,
    ParameterModifiersSyntaxBuilder, ParameterSyntax, ParameterSyntaxBuilder, PathSyntax, PathSyntaxBuilder,
    PayloadFieldModifiersSyntax, PayloadFieldModifiersSyntaxBuilder, PredicateDeclarationSyntax,
    PredicateDeclarationSyntaxBuilder, PredicateModifiersSyntax, PredicateModifiersSyntaxBuilder,
    PredicateParameterListSyntax, PredicateParameterListSyntaxBuilder, PredicateParameterSyntax,
    PredicateParameterSyntaxBuilder, PrimaryExpressionSyntax, PrimaryExpressionSyntaxBuilder, RequiresClauseSyntax,
    RequiresClauseSyntaxBuilder, ResultPropagationExpressionSyntax, ResultPropagationExpressionSyntaxBuilder,
    ReturnExpressionSyntax, ReturnExpressionSyntaxBuilder, ScopeEnterMemberDeclarationSyntax,
    ScopeEnterMemberDeclarationSyntaxBuilder, ScopeEnterMemberModifiersSyntax, ScopeEnterMemberModifiersSyntaxBuilder,
    ScopeExitMemberDeclarationSyntax, ScopeExitMemberDeclarationSyntaxBuilder, SequencedExpressionSyntax,
    SequencedExpressionSyntaxBuilder, SkippedSyntax, SliceIndexOperationSyntax, SliceIndexOperationSyntaxBuilder,
    SourceUnitModuleDeclarationSyntax, SourceUnitModuleDeclarationSyntaxBuilder, SourceUnitSyntax,
    SourceUnitSyntaxBuilder, StaticDeclarationModifiersSyntax, StaticDeclarationModifiersSyntaxBuilder,
    StaticDeclarationSyntax, StaticDeclarationSyntaxBuilder, StaticDirectivesSyntax, StaticDirectivesSyntaxBuilder,
    StaticTypeOperandSyntax, StructBodySyntax, StructBodySyntaxBuilder, StructConstructionBodySyntax,
    StructConstructionBodySyntaxBuilder, StructDeclarationSyntax, StructDeclarationSyntaxBuilder,
    StructFieldDeclarationSyntax, StructFieldDeclarationSyntaxBuilder, StructFieldInitializerSyntax,
    StructFieldInitializerSyntaxBuilder, SymbolDirectiveSyntax, SymbolDirectiveSyntaxBuilder,
    SyncLifecycleMemberModifiersSyntax, SyncLifecycleMemberModifiersSyntaxBuilder, TagDirectiveSyntax,
    TagDirectiveSyntaxBuilder, TargetDirectiveSyntax, TargetDirectiveSyntaxBuilder, TargetSelectionOperationSyntax,
    TargetSelectionOperationSyntaxBuilder, TestDirectiveSyntax, TestDirectiveSyntaxBuilder, ThreadLocalDirectiveSyntax,
    ThreadLocalDirectiveSyntaxBuilder, TraitApplicationSyntax, TraitApplicationSyntaxBuilder, TraitBodySyntax,
    TraitBodySyntaxBuilder, TraitCallableMemberDeclarationSyntax, TraitCallableMemberDeclarationSyntaxBuilder,
    TraitCallableMemberModifiersSyntax, TraitCallableMemberModifiersSyntaxBuilder,
    TraitConstantMemberDeclarationSyntax, TraitConstantMemberDeclarationSyntaxBuilder, TraitDeclarationSyntax,
    TraitDeclarationSyntaxBuilder, TraitDestructorRequirementDeclarationSyntax,
    TraitDestructorRequirementDeclarationSyntaxBuilder, TraitFinalizerRequirementDeclarationSyntax,
    TraitFinalizerRequirementDeclarationSyntaxBuilder, TraitModifiersSyntax, TraitModifiersSyntaxBuilder,
    TraitPredicateMemberDeclarationSyntax, TraitPredicateMemberDeclarationSyntaxBuilder,
    TraitPredicateMemberModifiersSyntax, TraitPredicateMemberModifiersSyntaxBuilder, TraitSatisfactionConstraintSyntax,
    TraitScopeEnterRequirementDeclarationSyntax, TraitScopeEnterRequirementDeclarationSyntaxBuilder,
    TraitScopeExitRequirementDeclarationSyntax, TraitScopeExitRequirementDeclarationSyntaxBuilder,
    TraitTypeMemberDeclarationSyntax, TraitTypeMemberDeclarationSyntaxBuilder, TrustBoundaryExpressionSyntax,
    TrustBoundaryExpressionSyntaxBuilder, TupleExpressionSyntax, TupleExpressionSyntaxBuilder, TypeAnnotationSyntax,
    TypeAnnotationSyntaxBuilder, TypeCallableMemberDeclarationSyntax, TypeCallableMemberDeclarationSyntaxBuilder,
    TypeCallableMemberModifiersSyntax, TypeCallableMemberModifiersSyntaxBuilder,
    TypeConstructorMemberDeclarationSyntax, TypeConstructorMemberDeclarationSyntaxBuilder, TypeDirectivesSyntax,
    TypeDirectivesSyntaxBuilder, TypeEqualityConstraintSyntax, TypeExpressionSyntax, TypeExpressionSyntaxBuilder,
    TypeFormArgumentListSyntax, TypeFormArgumentListSyntaxBuilder, TypeFormArgumentSyntax,
    TypeFormArgumentSyntaxBuilder, TypeFormConstructionExpressionSyntax, TypeFormConstructionExpressionSyntaxBuilder,
    TypeModifiersSyntax, TypeModifiersSyntaxBuilder, TypedIdentifierSyntax, TypedIdentifierSyntaxBuilder,
    UnionBodySyntax, UnionBodySyntaxBuilder, UnionDeclarationSyntax, UnionDeclarationSyntaxBuilder,
    UnionPayloadFieldSyntax, UnionPayloadFieldSyntaxBuilder, UnionVariantDeclarationSyntax,
    UnionVariantDeclarationSyntaxBuilder, UnionVariantPayloadSyntax, UnionVariantPayloadSyntaxBuilder,
    UnitExpressionSyntax, UnitExpressionSyntaxBuilder, UnnamedTraitImplementationDeclarationSyntax,
    UnnamedTraitImplementationDeclarationSyntaxBuilder, UsesClauseSyntax, UsesClauseSyntaxBuilder,
    UsingDeclarationSyntax, UsingDeclarationSyntaxBuilder, VariantDirectivesSyntax, VariantDirectivesSyntaxBuilder,
    WhileExpressionSyntax, WhileExpressionSyntaxBuilder, WithClauseSyntax, WithClauseSyntaxBuilder,
    WithExpressionSyntax, WithExpressionSyntaxBuilder, WritesClauseSyntax, WritesClauseSyntaxBuilder,
    YieldExpressionSyntax, YieldExpressionSyntaxBuilder,
};
pub use text::SyntaxText;
pub use token::{SyntaxToken, SyntaxTokenPresence, SyntaxTokenView};
pub use tree::{GeneratedSyntax, SyntaxTree};
pub use trivia::SyntaxTrivia;
pub use walk::{
    SyntaxCast, SyntaxNodeView, SyntaxWalkControl, SyntaxWalkEvent, SyntaxWalkRoot, syntax_node_view,
    walk_direct_child_nodes, walk_source_unit, walk_syntax_node, walk_syntax_tree,
};

pub use syntax::{
    ExecutesClauseSyntax, ExecutesClauseSyntaxBuilder, ExecutionPropertySyntax, ExecutionPropertySyntaxBuilder,
    WhenClauseSyntax, WhenClauseSyntaxBuilder,
};
