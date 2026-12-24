use bray_diagnostics::{DiagnosticInterfaceLimit, DiagnosticInterfaceSection};

pub(crate) const fn format_english_interface_limit(limit: DiagnosticInterfaceLimit) -> &'static str {
    match limit {
        DiagnosticInterfaceLimit::LoadedInterfaceCount => "selected package-interface count",
        DiagnosticInterfaceLimit::CompilationSymbolCount => "compilation symbol count",
        DiagnosticInterfaceLimit::FileSize => "file size",
        DiagnosticInterfaceLimit::ImplementationFileSize => "implementation file size",
        DiagnosticInterfaceLimit::SectionCount => "section count",
        DiagnosticInterfaceLimit::ImplementationEntryCount => "implementation artifact entry count",
        DiagnosticInterfaceLimit::RecordCount => "record count",
        DiagnosticInterfaceLimit::StringLength => "string length",
        DiagnosticInterfaceLimit::BlobLength => "blob length",
        DiagnosticInterfaceLimit::DecodedAllocation => "decoded allocation",
        DiagnosticInterfaceLimit::SemanticTypeDepth => "semantic type depth",
        DiagnosticInterfaceLimit::TemplateGraphSize => "template graph size",
        DiagnosticInterfaceLimit::ExternalReferenceCount => "external reference count",
    }
}

pub(crate) const fn format_english_interface_section(section: DiagnosticInterfaceSection) -> &'static str {
    match section {
        DiagnosticInterfaceSection::Strings => "strings",
        DiagnosticInterfaceSection::PackageMetadata => "package metadata",
        DiagnosticInterfaceSection::Dependencies => "dependencies",
        DiagnosticInterfaceSection::SymbolIdentities => "symbol identities",
        DiagnosticInterfaceSection::Relationships => "relationships",
        DiagnosticInterfaceSection::ExportedLookup => "exported lookup",
        DiagnosticInterfaceSection::SymbolDirectory => "symbol directory",
        DiagnosticInterfaceSection::SemanticTypes => "semantic types",
        DiagnosticInterfaceSection::Constants => "constants",
        DiagnosticInterfaceSection::Contracts => "contracts",
        DiagnosticInterfaceSection::Declarations => "declarations",
        DiagnosticInterfaceSection::DeclarationTemplates => "declaration templates",
        DiagnosticInterfaceSection::Implementations => "implementations",
        DiagnosticInterfaceSection::TargetDependencies => "target dependencies",
        DiagnosticInterfaceSection::SourceProvenance => "source provenance",
    }
}

/// Names a semantic record category as it appears before "semantic record".
pub(super) const fn format_english_semantic_record_kind(
    kind: bray_diagnostics::DiagnosticInterfaceSemanticRecordKind,
) -> &'static str {
    use bray_diagnostics::DiagnosticInterfaceSemanticRecordKind as Kind;

    match kind {
        Kind::CallableSignature => "callable signature",
        Kind::GenericDeclaration => "generic declaration",
        Kind::CallableParameterDefault => "callable parameter default",
        Kind::PredicateDefinition => "predicate definition",
        Kind::DeclaredType => "declared type",
        Kind::TypeRepresentation => "type representation",
        Kind::GenericConstraint => "generic constraint",
        Kind::CallableContracts => "callable contracts",
        Kind::CallFacts => "call guarantees",
        Kind::TypeRequirements => "type requirements",
        Kind::TraitRefinement => "trait refinement",
        Kind::GenericNeeds => "needs of a generic body",
        Kind::DeclarationTemplate => "declaration template",
        Kind::Implementation => "implementation",
        Kind::TargetProperty => "target property",
        Kind::Abi => "ABI",
        Kind::Runtime => "runtime",
    }
}
