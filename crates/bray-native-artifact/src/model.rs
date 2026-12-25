use std::fmt;
use std::sync::Arc;

use bray_base::sorted_unique_shared_slice;
use bray_symbols::{NativeLinkRequirement, NativeSymbolContract, NativeSymbolIdentity};
use bray_target::{NativeTarget, TargetOutputKind, TargetOutputName};

/// SHA-256 digest of exact artifact bytes or serialized producer configuration.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct NativeContentDigest([u8; 32]);

impl NativeContentDigest {
    /// Creates a digest from its exact bytes.
    pub const fn new(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Returns its exact bytes.
    pub const fn bytes(self) -> [u8; 32] {
        self.0
    }

    /// Parses one lowercase hexadecimal digest.
    pub fn from_hex(value: &str) -> Option<Self> {
        bray_base::decode_lowercase_hex(value).map(Self)
    }

    /// Returns the lowercase hexadecimal digest used by artifact metadata.
    pub fn to_hex(self) -> String {
        self.to_string()
    }
}

impl fmt::Display for NativeContentDigest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            write!(formatter, "{byte:02x}")?;
        }

        Ok(())
    }
}

/// Physical native payload representation.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum NativeUnitKind {
    /// A target object file.
    Object,
    /// Target-specific LLVM bitcode.
    Bitcode,
    /// An opaque external library, retained as one indivisible input.
    OpaqueArchive,
}

impl NativeUnitKind {
    /// Content-addressed file name relative to an artifact's native payload directory.
    pub fn file_name(self, digest: NativeContentDigest, target: NativeTarget) -> String {
        let kind = match self {
            Self::Object => TargetOutputKind::RelocatableObject,
            Self::Bitcode => TargetOutputKind::BackendBitcode,
            Self::OpaqueArchive => TargetOutputKind::StaticLibrary,
        };

        TargetOutputName::for_native(target.object_format(), kind)
            .file_name(&digest.to_string())
            .expect("a lowercase content digest is a valid output name stem")
    }
}

/// Why an exact native unit is mandatory without a symbol reference.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum NativeRoot {
    /// Native initialization runs before the product entry.
    Initialization,
    /// Native finalization runs after the product entry.
    Finalization,
}

/// Additional native definition selection beyond the symbol's strong or weak binding.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum NativeComdatSelection {
    /// An arbitrary provider may win.
    Any,
    /// Providers must have equal size.
    SameSize,
    /// Providers must have identical contents.
    ExactMatch,
    /// The largest provider wins.
    Largest,
    /// More than one provider is an error.
    NoDuplicates,
}

/// Additional native definition selection beyond the symbol's strong or weak binding.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum NativeDefinitionSelection {
    /// Ordinary strong or weak definition.
    Ordinary,
    /// Used only after ordinary providers fail to resolve the symbol.
    Fallback,
    /// A COMDAT definition, optionally retained with its parent definition.
    Comdat {
        /// Exact target COMDAT group identity.
        group: NativeSymbolIdentity,
        /// Native duplicate-provider selection rule.
        rule: NativeComdatSelection,
        /// An associative parent's exact symbol identity, when present.
        associative_with: Option<NativeSymbolIdentity>,
    },
}

/// Native definition with target name or ordinal, version, binding, and selection semantics.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct NativeDefinition {
    symbol: NativeSymbolContract,
    selection: NativeDefinitionSelection,
}

impl NativeDefinition {
    /// Creates a definition from a validated native symbol contract.
    pub const fn new(symbol: NativeSymbolContract, selection: NativeDefinitionSelection) -> Self {
        Self { symbol, selection }
    }

    /// Returns its native symbol contract.
    pub const fn symbol(&self) -> &NativeSymbolContract {
        &self.symbol
    }

    /// Returns its target-specific selection behavior.
    pub const fn selection(&self) -> &NativeDefinitionSelection {
        &self.selection
    }
}

/// The known native symbol and retention behavior of an indivisible unit.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum NativeUnitSummary {
    /// All definitions, references, and native roots are represented.
    Exact {
        /// Symbols provided by this unit. Different units may provide the same symbol.
        definitions: Arc<[NativeDefinition]>,
        /// Native references with required or optional presence and strong or weak binding.
        references: Arc<[NativeSymbolContract]>,
        /// Mandatory native lifecycle roots.
        roots: Arc<[NativeRoot]>,
    },
    /// The payload remains conservative while its known external references close normally.
    Opaque {
        /// Known symbols provided by the payload, without exact selection or retention claims.
        provided: Arc<[NativeSymbolIdentity]>,
        /// Known references outside this physical payload. This inventory may be incomplete.
        references: Arc<[NativeSymbolContract]>,
    },
    /// A lazy static archive whose members the linker extracts only for demanded symbols.
    /// Selecting an export retains the physical archive and closes only the selecting member.
    LazyArchive {
        /// Object members in archive order.
        members: Arc<[NativeArchiveMember]>,
        /// Symbols that short import records bind to dynamic library exports.
        imports: Arc<[NativeSymbolIdentity]>,
        /// Every externally selectable symbol in the physical archive.
        provided: Arc<[NativeSymbolIdentity]>,
        /// Every member reference that leaves the physical archive.
        references: Arc<[NativeSymbolContract]>,
    },
}

impl NativeUnitSummary {
    /// Creates a conservative summary without discarding known external dependencies.
    pub fn opaque(references: impl IntoIterator<Item = NativeSymbolContract>) -> Self {
        Self::opaque_with_providers([], references)
    }

    /// Creates conservative retention with stable unique provider and external reference inventories.
    pub fn opaque_with_providers(
        provided: impl IntoIterator<Item = NativeSymbolIdentity>,
        references: impl IntoIterator<Item = NativeSymbolContract>,
    ) -> Self {
        Self::Opaque {
            provided: sorted_unique_shared_slice(provided),
            references: sorted_unique_shared_slice(references),
        }
    }

    /// Iterates known physical definitions, excluding deferred fallback-provider names.
    pub fn defined_symbols(&self) -> impl Iterator<Item = &NativeSymbolIdentity> {
        let (exact, opaque) = match self {
            Self::Exact { definitions, .. } => (definitions.as_ref(), &[][..]),
            Self::Opaque { provided, .. } | Self::LazyArchive { provided, .. } => (&[][..], provided.as_ref()),
        };

        exact
            .iter()
            .filter(|definition| definition.selection() != &NativeDefinitionSelection::Fallback)
            .map(|definition| definition.symbol().identity())
            .chain(opaque)
    }

    /// Iterates deferred fallback-provider definitions, which the link keeps only without another provider.
    pub fn fallback_symbols(&self) -> impl Iterator<Item = &NativeSymbolIdentity> {
        let definitions = match self {
            Self::Exact { definitions, .. } => definitions.as_ref(),
            Self::Opaque { .. } | Self::LazyArchive { .. } => &[][..],
        };

        definitions
            .iter()
            .filter(|definition| definition.selection() == &NativeDefinitionSelection::Fallback)
            .map(|definition| definition.symbol().identity())
    }

    /// Combines known member symbols while retaining an archive as an opaque linker input.
    pub fn opaque_archive(
        provided: impl IntoIterator<Item = NativeSymbolIdentity>,
        references: impl IntoIterator<Item = NativeSymbolContract>,
    ) -> Self {
        let provided = provided.into_iter().collect::<std::collections::BTreeSet<_>>();

        let references = references
            .into_iter()
            .filter(|reference| !provided.contains(reference.identity()));

        // Reference filtering borrows the provider set until both inventories are collected.
        Self::opaque_with_providers(provided.iter().cloned(), references)
    }

    /// Creates a lazy archive after the producer establishes every member's exports.
    pub fn lazy_archive(
        members: impl IntoIterator<Item = NativeArchiveMember>,
        imports: impl IntoIterator<Item = NativeSymbolIdentity>,
    ) -> Self {
        let members = members.into_iter().collect::<Arc<[_]>>();
        let imports = sorted_unique_shared_slice(imports);

        let provided = members
            .iter()
            .flat_map(|member| member.provided.iter().cloned())
            .chain(imports.iter().cloned())
            .collect::<std::collections::BTreeSet<_>>();

        let references = members
            .iter()
            .flat_map(|member| member.references.iter())
            .filter(|reference| !provided.contains(reference.identity()))
            .cloned();

        Self::LazyArchive {
            references: sorted_unique_shared_slice(references),
            provided: provided.into_iter().collect::<Vec<_>>().into(),
            members,
            imports,
        }
    }

    /// Returns native references known to leave this physical payload.
    pub fn references(&self) -> &[NativeSymbolContract] {
        match self {
            Self::Exact { references, .. } | Self::Opaque { references, .. } | Self::LazyArchive { references, .. } => {
                references
            }
        }
    }
}

/// One linker-extractable member of a lazy static archive.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct NativeArchiveMember {
    provided: Arc<[NativeSymbolIdentity]>,
    references: Arc<[NativeSymbolContract]>,
}

impl NativeArchiveMember {
    /// Creates a member from its exports and its references to other definitions.
    pub fn new(
        provided: impl IntoIterator<Item = NativeSymbolIdentity>,
        references: impl IntoIterator<Item = NativeSymbolContract>,
    ) -> Self {
        let provided = sorted_unique_shared_slice(provided);

        let references = references
            .into_iter()
            .filter(|reference| provided.binary_search(reference.identity()).is_err());

        Self {
            references: sorted_unique_shared_slice(references),
            provided,
        }
    }

    /// Returns the symbols whose demand makes the linker extract this member.
    pub fn provided(&self) -> &[NativeSymbolIdentity] {
        &self.provided
    }

    /// Returns the references that an extracted member imposes.
    pub fn references(&self) -> &[NativeSymbolContract] {
        &self.references
    }
}

/// An unordered set of native units that must be retained together.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct NativeCoRetentionGroup(Arc<[NativeContentDigest]>);

impl NativeCoRetentionGroup {
    /// Creates a group with at least two distinct content identities.
    pub fn try_new(members: impl IntoIterator<Item = NativeContentDigest>) -> Option<Self> {
        let mut members = members.into_iter().collect::<Vec<_>>();

        members.sort_unstable();
        members.dedup();

        (members.len() >= 2).then(|| Self(members.into()))
    }

    /// Returns the group's members in stable content-identity order.
    pub fn members(&self) -> &[NativeContentDigest] {
        &self.0
    }
}

/// One indivisible content-addressed native payload and its link requirements.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct NativeUnit {
    digest: NativeContentDigest,
    kind: NativeUnitKind,
    summary: NativeUnitSummary,
    native_links: Arc<[NativeLinkRequirement]>,
    statics: Arc<[crate::NativeStatic]>,
}

impl NativeUnit {
    /// Creates one unit. The index validates all cross-unit references.
    pub fn new(
        digest: NativeContentDigest,
        kind: NativeUnitKind,
        summary: NativeUnitSummary,
        native_links: impl IntoIterator<Item = NativeLinkRequirement>,
    ) -> Self {
        let summary = match summary {
            NativeUnitSummary::Exact { definitions, references, roots } => NativeUnitSummary::Exact {
                definitions: sorted(definitions),
                references: sorted(references),
                roots: sorted(roots),
            },
            NativeUnitSummary::Opaque { provided, references } => NativeUnitSummary::Opaque {
                provided: sorted(provided),
                references: sorted(references),
            },
            // The constructor already establishes canonical member and union order.
            archive @ NativeUnitSummary::LazyArchive { .. } => archive,
        };

        let mut native_links = native_links.into_iter().collect::<Vec<_>>();

        native_links.sort_unstable();
        native_links.dedup();

        Self {
            digest,
            kind,
            summary,
            native_links: native_links.into(),
            statics: Arc::from([]),
        }
    }

    /// Attaches lifecycle records contributed by this unit when retained.
    pub fn with_statics(mut self, statics: impl IntoIterator<Item = crate::NativeStatic>) -> Self {
        let mut statics = statics.into_iter().collect::<Vec<_>>();

        statics.sort_unstable();
        statics.dedup();

        self.statics = statics.into();

        self
    }

    /// Returns lifecycle obligations of retaining this native unit.
    pub fn statics(&self) -> &[crate::NativeStatic] {
        &self.statics
    }

    /// Returns the payload's content identity.
    pub const fn digest(&self) -> NativeContentDigest {
        self.digest
    }

    /// Returns the physical payload kind.
    pub const fn kind(&self) -> NativeUnitKind {
        self.kind
    }

    /// Returns the exact summary or explicit opaque marker.
    pub const fn summary(&self) -> &NativeUnitSummary {
        &self.summary
    }

    /// Returns native library and framework requirements.
    pub fn native_links(&self) -> &[NativeLinkRequirement] {
        &self.native_links
    }
}

fn sorted<T: Clone + Ord>(items: Arc<[T]>) -> Arc<[T]> {
    // A decoded summary is already in order.
    if items.is_sorted() {
        return items;
    }

    // Summary construction is a one-time publication boundary. Sorting a copy leaves shared
    // inputs immutable and makes the index independent of producer traversal order.
    let mut items = items.to_vec();

    items.sort_unstable();

    items.into()
}

#[cfg(test)]
mod tests {
    use super::{
        NativeContentDigest, NativeDefinition, NativeDefinitionSelection, NativeSymbolContract, NativeSymbolIdentity,
        NativeUnitKind, NativeUnitSummary,
    };
    use bray_symbols::{NativeSymbolBinding, NativeSymbolPresence};
    use bray_target::NativeTarget;

    #[test]
    fn fallback_definitions_are_listed_apart_from_physical_definitions() {
        let definition = |name: &str, selection| {
            NativeDefinition::new(
                NativeSymbolContract::new(
                    NativeSymbolIdentity::Name(
                        bray_base::NonEmptySharedStr::try_new(name).expect("fixture symbol name is nonempty"),
                    ),
                    None,
                    NativeSymbolBinding::Strong,
                    NativeSymbolPresence::Required,
                ),
                selection,
            )
        };

        let summary = NativeUnitSummary::Exact {
            definitions: [
                definition("physical", NativeDefinitionSelection::Ordinary),
                definition("provider", NativeDefinitionSelection::Fallback),
            ]
            .into(),
            references: [].into(),
            roots: [].into(),
        };

        let defined = summary
            .defined_symbols()
            .filter_map(NativeSymbolIdentity::name)
            .collect::<Vec<_>>();

        let fallback = summary
            .fallback_symbols()
            .filter_map(NativeSymbolIdentity::name)
            .collect::<Vec<_>>();

        assert_eq!(defined, ["physical"]);
        assert_eq!(fallback, ["provider"]);
    }

    #[test]
    fn payload_names_follow_target_object_and_archive_formats() {
        let id = NativeContentDigest::new([7; 32]);

        assert_eq!(
            NativeUnitKind::Object.file_name(id, NativeTarget::X86_64WindowsMsvc),
            format!("{id}.obj")
        );

        assert_eq!(
            NativeUnitKind::Object.file_name(id, NativeTarget::X86_64LinuxGnu),
            format!("{id}.o")
        );

        assert_eq!(
            NativeUnitKind::OpaqueArchive.file_name(id, NativeTarget::X86_64WindowsMsvc),
            format!("{id}.lib")
        );

        assert_eq!(
            NativeUnitKind::OpaqueArchive.file_name(id, NativeTarget::X86_64LinuxGnu),
            format!("lib{id}.a")
        );
    }
}
