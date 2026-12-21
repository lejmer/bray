//! Compiler-style diagnostics emitted by Rust source-style rules.

use ra_ap_syntax::{TextRange, TextSize};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Severity {
    Warning,
    Error,
}

impl Severity {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Warning => "warning",
            Self::Error => "error",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Rule {
    BlankLineInList,
    CommentSeparation,
    ContextErasingFailureConversion,
    DestructuringLetSeparation,
    DiscardedFailureCause,
    FunctionTooLarge,
    GlobalMutableState,
    InvalidExemption,
    InvalidFailureCategory,
    LegacyModRs,
    LetElseSeparation,
    LetGroupSeparation,
    ModuleTooLarge,
    MultilineStatementSeparation,
    MultipleBlankLines,
    NonThinLibRoot,
    NonThinModuleRoot,
    ProseEmDash,
    ProseSemicolon,
    ProseSymbol,
    PublicAbbreviation,
    RepeatedModulePrefix,
    ReservedWord,
    ReturnedExpressionSeparation,
    SeparateTestModule,
    SiblingModulePrefix,
    UnsafeOutsideNativeCrate,
    UnusedExemption,
    WildcardImport,
}

impl Rule {
    pub(super) fn from_identifier(identifier: &str) -> Option<Self> {
        match identifier {
            "context-erasing-failure-conversion" => Some(Self::ContextErasingFailureConversion),
            "discarded-failure-cause" => Some(Self::DiscardedFailureCause),
            "function-too-large" => Some(Self::FunctionTooLarge),
            "global-mutable-state" => Some(Self::GlobalMutableState),
            "legacy-mod-rs" => Some(Self::LegacyModRs),
            "module-too-large" => Some(Self::ModuleTooLarge),
            "non-thin-lib-root" => Some(Self::NonThinLibRoot),
            "non-thin-module-root" => Some(Self::NonThinModuleRoot),
            "public-abbreviation" => Some(Self::PublicAbbreviation),
            "repeated-module-prefix" => Some(Self::RepeatedModulePrefix),
            "reserved-word" => Some(Self::ReservedWord),
            "separate-test-module" => Some(Self::SeparateTestModule),
            "sibling-module-prefix" => Some(Self::SiblingModulePrefix),
            "wildcard-import" => Some(Self::WildcardImport),
            _ => None,
        }
    }

    pub(super) fn identifier(self) -> &'static str {
        match self {
            Self::BlankLineInList => "blank-line-in-list",
            Self::CommentSeparation => "comment-separation",
            Self::ContextErasingFailureConversion => "context-erasing-failure-conversion",
            Self::DestructuringLetSeparation => "destructuring-let-separation",
            Self::DiscardedFailureCause => "discarded-failure-cause",
            Self::FunctionTooLarge => "function-too-large",
            Self::GlobalMutableState => "global-mutable-state",
            Self::InvalidExemption => "invalid-exemption",
            Self::InvalidFailureCategory => "invalid-failure-category",
            Self::LegacyModRs => "legacy-mod-rs",
            Self::LetElseSeparation => "let-else-separation",
            Self::LetGroupSeparation => "let-group-separation",
            Self::ModuleTooLarge => "module-too-large",
            Self::MultilineStatementSeparation => "multiline-statement-separation",
            Self::MultipleBlankLines => "multiple-blank-lines",
            Self::NonThinLibRoot => "non-thin-lib-root",
            Self::NonThinModuleRoot => "non-thin-module-root",
            Self::ProseEmDash => "prose-em-dash",
            Self::ProseSemicolon => "prose-semicolon",
            Self::ProseSymbol => "prose-symbol",
            Self::PublicAbbreviation => "public-abbreviation",
            Self::RepeatedModulePrefix => "repeated-module-prefix",
            Self::ReservedWord => "reserved-word",
            Self::ReturnedExpressionSeparation => "returned-expression-separation",
            Self::SeparateTestModule => "separate-test-module",
            Self::SiblingModulePrefix => "sibling-module-prefix",
            Self::UnsafeOutsideNativeCrate => "unsafe-outside-native-crate",
            Self::UnusedExemption => "unused-exemption",
            Self::WildcardImport => "wildcard-import",
        }
    }

    pub(super) fn severity(self) -> Severity {
        match self {
            Self::ModuleTooLarge | Self::RepeatedModulePrefix | Self::SiblingModulePrefix | Self::UnusedExemption => {
                Severity::Warning
            }
            _ => Severity::Error,
        }
    }

    pub(super) fn message(self) -> &'static str {
        match self {
            Self::BlankLineInList => "blank lines are not allowed inside this list",
            Self::CommentSeparation => "a block-level comment must have a blank line above it",
            Self::ContextErasingFailureConversion => {
                "a configured broad failure conversion discards exact cause or context"
            }
            Self::DestructuringLetSeparation => {
                "a destructuring let statement must be separated from adjacent statements"
            }
            Self::DiscardedFailureCause => "a failure is discarded together with its cause",
            Self::FunctionTooLarge => "function exceeds the production source-line limit",
            Self::GlobalMutableState => "a static holds state that can change",
            Self::InvalidExemption => "style exemption is invalid",
            Self::InvalidFailureCategory => "broad failure category marker is invalid",
            Self::LegacyModRs => "legacy mod.rs module layout is not allowed",
            Self::LetElseSeparation => "a let-else guard must be separated from adjacent statements",
            Self::LetGroupSeparation => "a let statement group must be separated from adjacent non-let statements",
            Self::ModuleTooLarge => "module exceeds the production source-line warning threshold",
            Self::MultilineStatementSeparation => "a multiline statement must be separated from adjacent statements",
            Self::MultipleBlankLines => "use at most one consecutive blank line",
            Self::NonThinLibRoot => "lib.rs must be a thin crate root",
            Self::NonThinModuleRoot => "a module paired with a same-named directory must be a thin root",
            Self::ProseEmDash => "comment prose uses an em dash",
            Self::ProseSemicolon => "comment prose uses a semicolon",
            Self::ProseSymbol => "comment prose uses a symbol that a keyboard does not type",
            Self::PublicAbbreviation => "a name that other modules use contains an abbreviation",
            Self::RepeatedModulePrefix => "submodule filename repeats its parent module name",
            Self::ReservedWord => "a name uses a word that has another meaning",
            Self::ReturnedExpressionSeparation => "a returned expression must be separated from preceding statements",
            Self::SeparateTestModule => "a short test module must be inline",
            Self::SiblingModulePrefix => "module file is named after a sibling module",
            Self::UnsafeOutsideNativeCrate => "only crates that border native code can contain unsafe code",
            Self::UnusedExemption => "style exemption does not suppress a diagnostic",
            Self::WildcardImport => "wildcard imports and re-exports are not allowed",
        }
    }

    pub(super) fn exemption_scope(self) -> Option<ExemptionScope> {
        match self {
            Self::ContextErasingFailureConversion | Self::DiscardedFailureCause => Some(ExemptionScope::Expression),
            Self::FunctionTooLarge
            | Self::GlobalMutableState
            | Self::NonThinLibRoot
            | Self::NonThinModuleRoot
            | Self::PublicAbbreviation
            | Self::ReservedWord
            | Self::SeparateTestModule
            | Self::WildcardImport => Some(ExemptionScope::Item),
            Self::LegacyModRs | Self::ModuleTooLarge | Self::RepeatedModulePrefix | Self::SiblingModulePrefix => {
                Some(ExemptionScope::File)
            }
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ExemptionScope {
    Expression,
    File,
    Item,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Target {
    None,
    File,
    Expression(TextRange),
    Item(TextRange),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Diagnostic {
    pub(super) rule: Rule,
    pub(super) offset: TextSize,
    pub(super) message: String,
    pub(super) help: Option<String>,
    pub(super) target: Target,
}

impl Diagnostic {
    pub(super) fn new(rule: Rule, offset: TextSize) -> Self {
        Self {
            rule,
            offset,
            message: rule.message().to_owned(),
            help: None,
            target: Target::None,
        }
    }

    pub(super) fn with_message(mut self, message: impl Into<String>) -> Self {
        self.message = message.into();

        self
    }

    pub(super) fn with_help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());

        self
    }

    pub(super) fn for_file(mut self) -> Self {
        self.target = Target::File;

        self
    }

    pub(super) fn for_item(mut self, range: TextRange) -> Self {
        self.target = Target::Item(range);

        self
    }

    pub(super) fn for_expression(mut self, range: TextRange) -> Self {
        self.target = Target::Expression(range);

        self
    }
}
