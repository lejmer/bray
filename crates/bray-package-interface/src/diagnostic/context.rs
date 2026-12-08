use crate::InterfaceSemanticRecordKind;
use crate::section::InterfaceSectionTag;

/// Exact package-interface region being decoded or validated.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum InterfaceValidationContext {
    /// Complete package-interface artifact.
    Artifact,
    /// Fixed artifact header.
    Header,
    /// Section directory as a whole.
    Directory,
    /// One section-directory entry.
    DirectoryEntry {
        /// Zero-based directory index.
        index: u64,
        /// Raw section tag stored by the entry.
        raw_tag: u32,
    },
    /// One package implementation artifact directory entry.
    ImplementationEntry {
        /// Zero-based implementation directory index.
        index: u64,
        /// Open payload-kind byte stored by the entry.
        raw_kind: u8,
    },
    /// One known section payload.
    Section(InterfaceSectionTag),
    /// One indexed record in a known section.
    Record {
        /// Section containing the record.
        section: InterfaceSectionTag,
        /// Zero-based record index.
        index: u64,
    },
    /// One indexed semantic record of a known kind.
    SemanticRecord {
        /// Semantic record category.
        kind: InterfaceSemanticRecordKind,
        /// Zero-based semantic record index.
        index: u64,
    },
    /// One dependency contract in the semantic value tables.
    DependencyContract {
        /// Zero-based dependency contract table slot.
        index: u64,
    },
    /// Payload of one imported executable template.
    ExecutableTemplate,
    /// One component of a length-delimited external symbol key.
    ExternalSymbolKey {
        /// Zero-based component index.
        component: u64,
    },
}
