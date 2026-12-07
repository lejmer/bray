use crate::DiagnosticEmissionEvaluationFailure;

/// Quantity whose supported limit an inspection report exceeded.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticInspectionResource {
    /// Size of the inspected source text.
    SourceTextBytes,
    /// Number of lines in the inspected source.
    SourceLineCount,
    /// Nesting depth of an inspected type.
    TypeDepth,
    /// Number of storage alternatives in a bound-tree report.
    StorageAlternativeCount,
}

impl DiagnosticInspectionResource {
    /// Returns the stable machine key for this resource.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SourceTextBytes => "source_text_bytes",
            Self::SourceLineCount => "source_line_count",
            Self::TypeDepth => "type_depth",
            Self::StorageAlternativeCount => "inspection_storage_alternative_count",
        }
    }
}

/// Leaf reason of one inspection-report failure.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticInspectionFailureReason {
    /// The report exceeded the supported limit of one resource.
    ResourceLimit(DiagnosticInspectionResource),
    /// The source report could not be serialized as JSON.
    SourceJson,
    /// The token report could not be serialized as JSON.
    TokenJson,
    /// The syntax report could not be serialized as JSON.
    SyntaxJson,
    /// The declaration report could not be serialized as JSON.
    DeclarationJson,
    /// The symbol report could not be serialized as JSON.
    SymbolJson,
    /// The bound-tree report could not be serialized as JSON.
    BoundJson,
    /// The lowered-code report could not be serialized as JSON.
    LoweredJson,
}

impl DiagnosticInspectionFailureReason {
    /// Returns the stable machine key for this reason.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ResourceLimit(_) => "inspection_resource_limit",
            Self::SourceJson => "source_inspection_json",
            Self::TokenJson => "token_inspection_json",
            Self::SyntaxJson => "syntax_inspection_json",
            Self::DeclarationJson => "declaration_inspection_json",
            Self::SymbolJson => "symbol_inspection_json",
            Self::BoundJson => "bound_inspection_json",
            Self::LoweredJson => "lowered_inspection_json",
        }
    }
}

/// Exact machine-readable detail retained for an inspection-report failure.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DiagnosticInspectionFailureDetail {
    reason: DiagnosticInspectionFailureReason,
    context: Box<[crate::DiagnosticFailureField]>,
    facts: Box<[crate::DiagnosticFailureFact]>,
}

impl DiagnosticInspectionFailureDetail {
    /// Creates one exact inspection failure and its typed machine context.
    pub fn new(
        reason: DiagnosticInspectionFailureReason,
        context: impl Into<Box<[crate::DiagnosticFailureField]>>,
    ) -> Self {
        Self {
            reason,
            context: context.into(),
            facts: Box::new([]),
        }
    }

    /// Returns the leaf reason.
    pub const fn reason(&self) -> DiagnosticInspectionFailureReason {
        self.reason
    }

    /// Returns the typed context retained from the leaf failure.
    pub const fn context(&self) -> &[crate::DiagnosticFailureField] {
        &self.context
    }

    /// Adds the values that the failure message presents.
    #[must_use]
    pub fn with_facts(mut self, facts: impl Into<Box<[crate::DiagnosticFailureFact]>>) -> Self {
        self.facts = facts.into();

        self
    }

    /// Returns the values that the failure message presents.
    pub const fn facts(&self) -> &[crate::DiagnosticFailureFact] {
        &self.facts
    }
}

/// Exact symbol-report construction failure.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticSymbolInspectionFailure {
    /// Compiler evaluation failed while producing the report.
    Evaluation(DiagnosticEmissionEvaluationFailure),
    /// An exact payload-bearing report failure.
    Detail(DiagnosticInspectionFailureDetail),
}

/// Exact bound-tree report construction failure.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticBoundInspectionFailure {
    /// Compiler evaluation failed while producing the report.
    Evaluation(DiagnosticEmissionEvaluationFailure),
    /// The requested source or byte position is outside the loaded inputs.
    Source,
    /// An exact payload-bearing report failure.
    Detail(DiagnosticInspectionFailureDetail),
}

/// Exact lowered or MIR report construction failure.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticLoweredInspectionFailure {
    /// Compiler evaluation failed while producing the report.
    Evaluation(DiagnosticEmissionEvaluationFailure),
    /// The requested source or byte position is outside the loaded inputs.
    Source,
    /// An exact payload-bearing report failure.
    Detail(DiagnosticInspectionFailureDetail),
}

/// Selected rendering format for a compiler inspection report.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticInspectionOutputFormat {
    /// Human-readable text report.
    Text,
    /// Structured JSON report.
    Json,
}

/// Source and optional byte position selected for a semantic-unit inspection.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DiagnosticInspectionTarget {
    /// Raw loaded-source identity.
    pub source_id: u32,
    /// Selected UTF-8 byte offset when inspection is position-filtered.
    pub position: Option<u32>,
}

/// Payload-owning inspection report failure at the public tooling boundary.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticInspectionFailure {
    /// Source snapshot report failure.
    Source {
        /// Requested report format.
        format: DiagnosticInspectionOutputFormat,
        /// Exact report-construction failure.
        cause: DiagnosticInspectionFailureDetail,
    },
    /// Lexical token report failure.
    Token {
        /// Requested report format.
        format: DiagnosticInspectionOutputFormat,
        /// Exact report-construction failure.
        cause: DiagnosticInspectionFailureDetail,
    },
    /// Parsed syntax report failure.
    Syntax {
        /// Requested report format.
        format: DiagnosticInspectionOutputFormat,
        /// Exact report-construction failure.
        cause: DiagnosticInspectionFailureDetail,
    },
    /// Declaration report failure.
    Declaration {
        /// Requested report format.
        format: DiagnosticInspectionOutputFormat,
        /// Exact report-construction failure.
        cause: DiagnosticInspectionFailureDetail,
    },
    /// Symbol graph report failure.
    Symbol {
        /// Requested report format.
        format: DiagnosticInspectionOutputFormat,
        /// Exact report-construction failure.
        cause: DiagnosticSymbolInspectionFailure,
    },
    /// Bound-tree report failure.
    Bound {
        /// Selected source and optional byte position.
        target: DiagnosticInspectionTarget,
        /// Requested report format.
        format: DiagnosticInspectionOutputFormat,
        /// Exact report-construction failure.
        cause: DiagnosticBoundInspectionFailure,
    },
    /// Lowered-tree report failure.
    Lowered {
        /// Selected source and optional byte position.
        target: DiagnosticInspectionTarget,
        /// Requested report format.
        format: DiagnosticInspectionOutputFormat,
        /// Exact report-construction failure.
        cause: DiagnosticLoweredInspectionFailure,
    },
    /// MIR report failure.
    Mir {
        /// Selected source and optional byte position.
        target: DiagnosticInspectionTarget,
        /// Requested report format.
        format: DiagnosticInspectionOutputFormat,
        /// Exact report-construction failure.
        cause: DiagnosticLoweredInspectionFailure,
    },
}
