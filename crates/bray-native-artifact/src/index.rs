use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bray_target::{NativeTarget, ObjectFormat};

use crate::model::{
    NativeCoRetentionGroup, NativeContentDigest, NativeDefinitionSelection, NativeUnit,
    NativeUnitKind, NativeUnitSummary,
};
use crate::wire::{IndexWire, WireError};

/// Immutable, target-specific description of independently selectable native units.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct NativeArtifactIndex {
    target: NativeTarget,
    producer: NativeContentDigest,
    bitcode_toolchain: Option<Arc<str>>,
    units: Arc<[NativeUnit]>,
    co_retention_groups: Arc<[NativeCoRetentionGroup]>,
}

impl NativeArtifactIndex {
    /// Maximum encoded native metadata size accepted by this format.
    pub const MAXIMUM_BYTES: usize = 256 * 1024 * 1024;

    /// Validates a published unit set without inspecting its payload files.
    ///
    /// The producer digest must commit to the toolchain/backend revision and all effective
    /// native-generation options, including optimization, size, debug, and observation policy.
    /// Reusable source templates have a separate identity in their owning package interface.
    pub fn try_new(
        target: NativeTarget,
        producer: NativeContentDigest,
        units: impl IntoIterator<Item = NativeUnit>,
        co_retention_groups: impl IntoIterator<Item = NativeCoRetentionGroup>,
    ) -> Result<Self, NativeIndexError> {
        let mut units: Vec<_> = units.into_iter().collect();

        units.sort_by_key(NativeUnit::digest);

        let mut previous = None;
        let mut static_records = std::collections::BTreeMap::new();

        for unit in &units {
            if previous == Some(unit.digest()) {
                return Err(NativeIndexError::DuplicateUnit(unit.digest()));
            }

            previous = Some(unit.digest());

            for entry in unit.statics() {
                if entry.order_key().is_empty() || entry.dependencies().contains(&entry.identity())
                {
                    return Err(NativeIndexError::InvalidSummary(unit.digest()));
                }

                if let Some(previous) = static_records.insert(entry.identity(), entry)
                    && previous != entry
                {
                    return Err(NativeIndexError::InvalidSummary(unit.digest()));
                }
            }

            if matches!(unit.kind(), NativeUnitKind::OpaqueArchive)
                && !matches!(
                    unit.summary(),
                    NativeUnitSummary::Opaque { .. } | NativeUnitSummary::LazyArchive { .. }
                )
            {
                return Err(NativeIndexError::InvalidSummary(unit.digest()));
            }

            if !strictly_sorted(unit.summary().references()) {
                return Err(NativeIndexError::NoncanonicalSummary(unit.digest()));
            }

            if let NativeUnitSummary::Opaque { provided, .. }
            | NativeUnitSummary::LazyArchive { provided, .. } = unit.summary()
                && !strictly_sorted(provided)
            {
                return Err(NativeIndexError::NoncanonicalSummary(unit.digest()));
            }

            if matches!(unit.summary(), NativeUnitSummary::LazyArchive { .. })
                && unit.kind() != NativeUnitKind::OpaqueArchive
            {
                return Err(NativeIndexError::InvalidSummary(unit.digest()));
            }

            if let NativeUnitSummary::Exact {
                definitions, roots, ..
            } = unit.summary()
            {
                if !strictly_sorted(definitions) || !strictly_sorted(roots) {
                    return Err(NativeIndexError::NoncanonicalSummary(unit.digest()));
                }

                if definitions.iter().any(|definition| {
                    definition.symbol().presence() != bray_symbols::NativeSymbolPresence::Required
                }) {
                    return Err(NativeIndexError::InvalidSummary(unit.digest()));
                }

                if definitions.windows(2).any(|pair| {
                    pair[0].symbol().identity() == pair[1].symbol().identity()
                        && pair[0].symbol().version() == pair[1].symbol().version()
                }) {
                    return Err(NativeIndexError::DuplicateDefinition(unit.digest()));
                }

                if definitions.iter().any(|definition| {
                    matches!(
                        definition.selection(),
                        NativeDefinitionSelection::Comdat {
                            associative_with: Some(parent),
                            ..
                        } if !definitions.iter().any(|candidate| candidate.symbol().identity() == parent)
                    )
                }) {
                    return Err(NativeIndexError::InvalidAssociation(unit.digest()));
                }
            }
        }

        let mut co_retention_groups = co_retention_groups.into_iter().collect::<Vec<_>>();

        co_retention_groups.sort_unstable();

        for group in &co_retention_groups {
            for member in group.members().iter().copied() {
                if units
                    .binary_search_by_key(&member, NativeUnit::digest)
                    .is_err()
                {
                    return Err(NativeIndexError::MissingCoRetentionMember(member));
                }
            }
        }

        if !strictly_sorted(&co_retention_groups) {
            return Err(NativeIndexError::DuplicateCoRetentionGroup);
        }

        Ok(Self {
            target,
            producer,
            bitcode_toolchain: None,
            units: units.into(),
            co_retention_groups: co_retention_groups.into(),
        })
    }

    /// Encodes the validated index in stable unit order.
    pub fn encode(&self) -> Result<Vec<u8>, NativeIndexError> {
        let mut bytes = serde_json::to_vec(&IndexWire::from_index(self))
            .map_err(|_| NativeIndexError::Malformed)?;

        bytes.push(b'\n');

        if bytes.len() > Self::MAXIMUM_BYTES {
            return Err(NativeIndexError::SizeLimitExceeded);
        }

        Ok(bytes)
    }

    /// Decodes and authenticates index bytes for one selected target.
    pub fn decode(
        bytes: &[u8],
        expected_digest: NativeContentDigest,
        expected_target: NativeTarget,
    ) -> Result<Self, NativeIndexError> {
        if bytes.len() > Self::MAXIMUM_BYTES {
            return Err(NativeIndexError::SizeLimitExceeded);
        }

        let digest = bray_base::sha256_reader(bytes)
            .expect("reading an in-memory index byte slice cannot fail");

        if NativeContentDigest::new(digest) != expected_digest {
            return Err(NativeIndexError::IndexDigestMismatch {
                expected: expected_digest,
                actual: NativeContentDigest::new(digest),
            });
        }

        Self::decode_authenticated(bytes, expected_target)
    }

    /// Decodes bounded index bytes already authenticated by their enclosing package container.
    /// The caller must verify the container commitment before supplying these bytes.
    pub fn decode_authenticated(
        bytes: &[u8],
        expected_target: NativeTarget,
    ) -> Result<Self, NativeIndexError> {
        if bytes.len() > Self::MAXIMUM_BYTES {
            return Err(NativeIndexError::SizeLimitExceeded);
        }

        let wire: IndexWire =
            serde_json::from_slice(bytes).map_err(|_| NativeIndexError::Malformed)?;

        let index = wire.into_index()?;

        if index.target != expected_target {
            return Err(NativeIndexError::WrongTarget {
                expected: expected_target,
                actual: index.target,
            });
        }

        Ok(index)
    }

    /// Authenticates a bounded index at an artifact import boundary. Each payload
    /// is authenticated when a consumer first demands it.
    pub fn import(
        bytes: &[u8],
        expected_digest: NativeContentDigest,
        expected_target: NativeTarget,
        expected_producer: NativeContentDigest,
        payload_directory: &Path,
    ) -> Result<ValidatedNativeArtifact, NativeIndexError> {
        let index = Self::decode(bytes, expected_digest, expected_target)?;

        if index.producer != expected_producer {
            return Err(NativeIndexError::WrongProducer {
                expected: expected_producer,
                actual: index.producer,
            });
        }

        Ok(ValidatedNativeArtifact::new(index, payload_directory))
    }

    /// Returns the compilation target of these units.
    pub const fn target(&self) -> NativeTarget {
        self.target
    }

    /// Returns the producer's exact code-generation policy identity.
    pub const fn producer(&self) -> NativeContentDigest {
        self.producer
    }

    /// Records the toolchain revision that serialized the bitcode.
    pub fn with_bitcode_toolchain(mut self, revision: impl Into<Arc<str>>) -> Self {
        self.bitcode_toolchain = Some(revision.into());

        self
    }

    /// Returns the bitcode toolchain revision independently of the producer build policy.
    pub fn bitcode_toolchain(&self) -> Option<&str> {
        self.bitcode_toolchain.as_deref()
    }

    /// Returns the target object format.
    pub const fn object_format(&self) -> ObjectFormat {
        self.target.object_format()
    }

    /// Returns units ordered by content identity.
    pub fn units(&self) -> &[NativeUnit] {
        &self.units
    }

    /// Returns unordered co-retention sets in stable group order.
    pub fn co_retention_groups(&self) -> &[NativeCoRetentionGroup] {
        &self.co_retention_groups
    }
}

fn authenticate_payload(
    unit: &NativeUnit,
    target: NativeTarget,
    payload_directory: &Path,
) -> Result<PathBuf, NativeIndexError> {
    let path = payload_directory.join(unit.kind().file_name(unit.digest(), target));

    let actual = bray_base::sha256_file(&path).map_err(|error| NativeIndexError::Read {
        path: path.clone(),
        kind: error.kind(),
    })?;

    if NativeContentDigest::new(actual) != unit.digest() {
        return Err(NativeIndexError::PayloadDigestMismatch {
            expected: unit.digest(),
            actual: NativeContentDigest::new(actual),
        });
    }

    Ok(path)
}

/// An authenticated index whose payloads are authenticated on first demand.
#[derive(Clone, Debug)]
pub struct ValidatedNativeArtifact {
    index: NativeArtifactIndex,
    payload_directory: Arc<Path>,
    // Clones share one authentication result per unit, in the index's stable order.
    payloads: Arc<[std::sync::OnceLock<Result<PathBuf, NativeIndexError>>]>,
}

impl ValidatedNativeArtifact {
    /// Binds an authenticated index to its payload directory. Each payload is
    /// authenticated when a consumer first demands it.
    pub fn new(index: NativeArtifactIndex, payload_directory: &Path) -> Self {
        let payloads = index.units.iter().map(|_| std::sync::OnceLock::new()).collect();

        Self {
            index,
            payload_directory: payload_directory.into(),
            payloads,
        }
    }

    /// Returns the validated unit contract.
    pub const fn index(&self) -> &NativeArtifactIndex {
        &self.index
    }

    /// Returns the directory that holds this artifact's content-addressed payloads.
    pub fn payload_directory(&self) -> &Path {
        &self.payload_directory
    }

    /// Returns the authenticated path of the exact content-addressed unit, or why
    /// its payload cannot be used. Returns `None` for a unit absent from the index.
    pub fn payload(
        &self,
        identity: NativeContentDigest,
    ) -> Option<Result<&Path, NativeIndexError>> {
        let index = self
            .index
            .units()
            .binary_search_by_key(&identity, NativeUnit::digest)
            .ok()?;

        let payload = self.payloads[index].get_or_init(|| {
            authenticate_payload(&self.index.units()[index], self.index.target(), &self.payload_directory)
        });

        Some(payload.as_deref().map_err(Clone::clone))
    }
}

impl ValidatedNativeArtifact {
    /// Authenticates demanded payloads concurrently. Later `payload` calls reuse
    /// each result, so callers can still report failures in their own order.
    pub fn authenticate(&self, identities: &[NativeContentDigest]) {
        const PARALLEL_THRESHOLD: usize = 16;

        let workers = std::thread::available_parallelism().map_or(1, usize::from).min(12);

        if identities.len() < PARALLEL_THRESHOLD || workers == 1 {
            return;
        }

        std::thread::scope(|scope| {
            let workers = identities
                .chunks(identities.len().div_ceil(workers))
                .map(|chunk| {
                    scope.spawn(move || {
                        for identity in chunk {
                            self.payload(*identity);
                        }
                    })
                })
                .collect::<Vec<_>>();

            // The scope alone does not wait for its threads to exit. On Windows, a process with LLVM loaded can hang if
            // it exits while another thread is still exiting.
            for worker in workers {
                worker
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
            }
        });
    }
}

impl PartialEq for ValidatedNativeArtifact {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index && self.payload_directory == other.payload_directory
    }
}

impl Eq for ValidatedNativeArtifact {}

impl std::hash::Hash for ValidatedNativeArtifact {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.index.hash(state);
        self.payload_directory.hash(state);
    }
}

/// Typed native artifact import or construction failure.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum NativeIndexError {
    /// Index exceeds its bounded wire limit.
    SizeLimitExceeded,
    /// Invalid or truncated index encoding.
    Malformed,
    /// Index wire value is unsupported or invalid.
    Wire(WireError),
    /// Index bytes do not match the external artifact commitment.
    IndexDigestMismatch {
        /// Committed index digest.
        expected: NativeContentDigest,
        /// Digest of the supplied index bytes.
        actual: NativeContentDigest,
    },
    /// A payload differs from its content-addressed identity.
    PayloadDigestMismatch {
        /// Unit's content identity.
        expected: NativeContentDigest,
        /// Digest of the supplied payload.
        actual: NativeContentDigest,
    },
    /// The index is for another compilation target.
    WrongTarget {
        /// Target requested at import.
        expected: NativeTarget,
        /// Target recorded by the producer.
        actual: NativeTarget,
    },
    /// The index was produced with another native code-generation policy.
    WrongProducer {
        /// Producer identity requested at import.
        expected: NativeContentDigest,
        /// Producer identity recorded by the index.
        actual: NativeContentDigest,
    },
    /// Payload could not be read.
    Read {
        /// Exact content-addressed payload path.
        path: PathBuf,
        /// Filesystem failure.
        kind: io::ErrorKind,
    },
    /// Two payloads have the same content identity.
    DuplicateUnit(NativeContentDigest),
    /// A unit kind and summary disagree.
    InvalidSummary(NativeContentDigest),
    /// A unit defines the same native symbol more than once.
    DuplicateDefinition(NativeContentDigest),
    /// An associative COMDAT has no parent definition in its unit.
    InvalidAssociation(NativeContentDigest),
    /// Exact summary sets are not in stable unique order.
    NoncanonicalSummary(NativeContentDigest),
    /// A group refers to a unit absent from the index.
    MissingCoRetentionMember(NativeContentDigest),
    /// More than one identical group was published.
    DuplicateCoRetentionGroup,
    /// A group has fewer than two distinct unit identities.
    InvalidCoRetentionGroup,
}

fn strictly_sorted<T: Ord>(values: &[T]) -> bool {
    values.windows(2).all(|pair| pair[0] < pair[1])
}

#[cfg(test)]
mod tests {

    use bray_base::NonEmptySharedStr;
    use bray_symbols::{
        NativeLinkKind, NativeLinkRequirement, NativeSymbolBinding, NativeSymbolContract,
        NativeSymbolIdentity, NativeSymbolPresence,
    };
    use bray_target::NativeTarget;

    use crate::{
        NativeArtifactIndex, NativeCoRetentionGroup, NativeComdatSelection, NativeContentDigest,
        NativeDefinition, NativeDefinitionSelection, NativeIndexError, NativeRoot, NativeUnit,
        NativeUnitKind, NativeUnitSummary,
    };

    fn digest(bytes: &[u8]) -> NativeContentDigest {
        NativeContentDigest::new(
            bray_base::sha256_reader(bytes)
                .unwrap_or_else(|error| panic!("test content must hash: {error}")),
        )
    }

    fn name(value: &str) -> NonEmptySharedStr {
        NonEmptySharedStr::try_new(value).unwrap_or_else(|| panic!("test symbol must be nonempty"))
    }

    fn symbol(
        identity: NativeSymbolIdentity,
        version: Option<&str>,
        binding: NativeSymbolBinding,
        presence: NativeSymbolPresence,
    ) -> NativeSymbolContract {
        NativeSymbolContract::new(identity, version.map(name), binding, presence)
    }

    fn exact(
        digest: NativeContentDigest,
        definitions: Vec<NativeDefinition>,
        references: Vec<NativeSymbolContract>,
        roots: Vec<NativeRoot>,
    ) -> NativeUnit {
        NativeUnit::new(
            digest,
            NativeUnitKind::Object,
            NativeUnitSummary::Exact {
                definitions: definitions.into(),
                references: references.into(),
                roots: roots.into(),
            },
            [NativeLinkRequirement::new(
                name("pthread"),
                NativeLinkKind::System,
            )],
        )
    }

    fn index() -> (NativeArtifactIndex, Vec<(NativeContentDigest, Vec<u8>)>) {
        let first = b"first object".to_vec();
        let second = b"second object".to_vec();
        let archive = b"opaque native library".to_vec();
        let first_id = digest(&first);
        let second_id = digest(&second);
        let archive_id = digest(&archive);

        let definition = symbol(
            NativeSymbolIdentity::Name(name("entry")),
            Some("VERSION_2"),
            NativeSymbolBinding::Strong,
            NativeSymbolPresence::Required,
        );

        let first_unit = exact(
            first_id,
            vec![
                NativeDefinition::new(
                    definition.clone(),
                    NativeDefinitionSelection::Comdat {
                        group: NativeSymbolIdentity::Name(name("group")),
                        rule: NativeComdatSelection::ExactMatch,
                        associative_with: Some(NativeSymbolIdentity::Ordinal(17)),
                    },
                ),
                NativeDefinition::new(
                    symbol(
                        NativeSymbolIdentity::Ordinal(17),
                        None,
                        NativeSymbolBinding::Weak,
                        NativeSymbolPresence::Required,
                    ),
                    NativeDefinitionSelection::Fallback,
                ),
            ],
            vec![symbol(
                NativeSymbolIdentity::Ordinal(23),
                None,
                NativeSymbolBinding::Weak,
                NativeSymbolPresence::Optional,
            )],
            vec![NativeRoot::Initialization, NativeRoot::Finalization],
        );

        let second_unit = exact(
            second_id,
            vec![NativeDefinition::new(
                definition,
                NativeDefinitionSelection::Ordinary,
            )],
            Vec::new(),
            Vec::new(),
        );

        let archive_unit = NativeUnit::new(
            archive_id,
            NativeUnitKind::OpaqueArchive,
            NativeUnitSummary::opaque([symbol(
                NativeSymbolIdentity::Name(name("external_boundary")),
                None,
                NativeSymbolBinding::Strong,
                NativeSymbolPresence::Required,
            )]),
            [],
        );

        let index = NativeArtifactIndex::try_new(
            NativeTarget::X86_64LinuxGnu,
            digest(b"producer policy"),
            [second_unit, archive_unit, first_unit],
            [
                NativeCoRetentionGroup::try_new([first_id, second_id])
                    .unwrap_or_else(|| panic!("test group must be valid")),
                NativeCoRetentionGroup::try_new([second_id, archive_id])
                    .unwrap_or_else(|| panic!("test group must be valid")),
                NativeCoRetentionGroup::try_new([archive_id, first_id])
                    .unwrap_or_else(|| panic!("test group must be valid")),
            ],
        )
        .unwrap_or_else(|error| panic!("test index must validate: {error:?}"));

        (
            index,
            vec![
                (first_id, first),
                (second_id, second),
                (archive_id, archive),
            ],
        )
    }

    #[test]
    fn opaque_member_inventory_roundtrips_without_suppressing_deferred_providers() {
        use bray_base::NonEmptySharedStr;
        use bray_symbols::{NativeSymbolContract, NativeSymbolIdentity};

        let name = |value: &str| {
            NativeSymbolIdentity::Name(
                NonEmptySharedStr::try_new(value)
                    .expect("fixture non empty shared str must be valid"),
            )
        };

        let required = |value: &str| {
            NativeSymbolContract::required_name(
                NonEmptySharedStr::try_new(value)
                    .expect("fixture non empty shared str must be valid"),
            )
        };

        let optional = symbol(
            name("public_provider"),
            Some("VERSION_1"),
            NativeSymbolBinding::Weak,
            NativeSymbolPresence::Optional,
        );

        let summary = NativeUnitSummary::opaque_archive(
            [name("internal"), name("internal")],
            [
                required("internal"),
                required("public_provider"),
                optional.clone(),
                required("public_provider"),
                optional.clone(),
            ],
        );

        let unit = NativeUnit::new(
            NativeContentDigest::new([1; 32]),
            NativeUnitKind::OpaqueArchive,
            summary,
            [],
        );

        let index = NativeArtifactIndex::try_new(
            bray_target::NativeTarget::X86_64WindowsMsvc,
            NativeContentDigest::new([2; 32]),
            [unit],
            [],
        )
        .expect("fixture native artifact index must be valid");

        let encoded = index.encode().expect("fixture artifact must encode");

        let decoded = NativeArtifactIndex::decode_authenticated(
            &encoded,
            bray_target::NativeTarget::X86_64WindowsMsvc,
        )
        .expect("fixture `NativeArtifactIndex::decode_authenticated` call must succeed");

        assert_eq!(index, decoded);

        assert_eq!(
            decoded.units()[0].summary().references(),
            [required("public_provider"), optional]
        );

        assert_eq!(
            decoded.units()[0]
                .summary()
                .defined_symbols()
                .cloned()
                .collect::<Vec<_>>(),
            [name("internal")]
        );

        assert!(matches!(
            decoded.units()[0].summary(),
            NativeUnitSummary::Opaque { .. }
        ));
    }

    #[test]
    fn opaque_constructors_publish_unique_provider_and_reference_sets() {
        let provider = NativeSymbolIdentity::Name(name("provided"));
        let reference = NativeSymbolContract::required_name(name("external"));

        for summary in [
            NativeUnitSummary::opaque([reference.clone(), reference.clone()]),
            NativeUnitSummary::opaque_with_providers(
                [provider.clone(), provider.clone()],
                [reference.clone(), reference.clone()],
            ),
        ] {
            let unit = NativeUnit::new(
                NativeContentDigest::new([1; 32]),
                NativeUnitKind::Object,
                summary,
                [],
            );

            let index = NativeArtifactIndex::try_new(
                NativeTarget::X86_64WindowsMsvc,
                NativeContentDigest::new([2; 32]),
                [unit],
                [],
            )
            .expect("fixture native artifact index must be valid");

            assert_eq!(
                index.units()[0].summary().references(),
                std::slice::from_ref(&reference)
            );
        }
    }

    #[test]
    fn lifecycle_metadata_round_trips_and_rejects_conflicting_instances() {
        let contribution = crate::NativeStatic::new(
            name("static_host"),
            [1; 32],
            vec![2, 1, 0].into(),
            bray_symbols::StaticStorageDuration::ExactThread,
            [[2; 32]],
            Some(bray_symbols::CallableExecution::Asynchronous),
            [
                bray_runtime_model::ExecutionLaneRequirement::MainThread,
                bray_runtime_model::ExecutionLaneRequirement::Blocking,
            ],
        );

        let unit = NativeUnit::new(
            digest(b"object"),
            NativeUnitKind::Object,
            NativeUnitSummary::opaque([]),
            [],
        )
        .with_statics([contribution.clone()]);

        let index = NativeArtifactIndex::try_new(
            NativeTarget::X86_64LinuxGnu,
            digest(b"producer"),
            [unit.clone()],
            [],
        )
        .expect("fixture native artifact index must be valid");

        let bytes = index.encode().expect("fixture artifact must encode");

        let decoded = NativeArtifactIndex::decode(&bytes, digest(&bytes), index.target())
            .expect("fixture `NativeArtifactIndex::decode` call must succeed");

        assert_eq!(
            decoded.units()[0].statics(),
            std::slice::from_ref(&contribution)
        );

        let conflicting = crate::NativeStatic::new(
            name("different_host"),
            contribution.identity(),
            contribution.order_key().into(),
            contribution.duration(),
            contribution.dependencies().iter().copied(),
            contribution.cleanup_execution(),
            contribution.cleanup_lanes().iter().copied(),
        );

        let second = NativeUnit::new(
            digest(b"second"),
            NativeUnitKind::Object,
            NativeUnitSummary::opaque([]),
            [],
        )
        .with_statics([conflicting]);

        assert!(matches!(
            NativeArtifactIndex::try_new(index.target(), index.producer(), [unit, second], []),
            Err(NativeIndexError::InvalidSummary(_))
        ));
    }

    #[test]
    fn payloads_authenticate_on_first_demand() {
        let target = NativeTarget::X86_64LinuxGnu;
        let producer = digest(b"test producer");

        let payloads = (0..20)
            .map(|index| {
                let bytes = format!("native unit {index}").into_bytes();

                (digest(&bytes), bytes)
            })
            .collect::<Vec<_>>();

        let units = payloads.iter().map(|(digest, _)| {
            NativeUnit::new(
                *digest,
                NativeUnitKind::Object,
                NativeUnitSummary::Exact {
                    definitions: [].into(),
                    references: [].into(),
                    roots: [].into(),
                },
                [],
            )
        });

        let index = NativeArtifactIndex::try_new(target, producer, units, [])
            .expect("test index must validate");

        let bytes = index.encode().expect("test index must encode");
        let index_digest = digest(&bytes);
        let directory = bray_testing::temporary_directory();

        for (digest, bytes) in &payloads {
            std::fs::write(
                directory
                    .path()
                    .join(NativeUnitKind::Object.file_name(*digest, target)),
                bytes,
            )
            .expect("test payload must be written");
        }

        let imported =
            NativeArtifactIndex::import(&bytes, index_digest, target, producer, directory.path())
                .expect("test index must import");

        assert_eq!(imported.index().units().len(), 20);

        let first = index.units()[0].digest();
        let middle = index.units()[10].digest();
        let last = index.units()[19].digest();

        assert!(matches!(imported.payload(first), Some(Ok(_))));

        for digest in [first, last] {
            std::fs::write(
                directory
                    .path()
                    .join(NativeUnitKind::Object.file_name(digest, target)),
                b"corrupted",
            )
            .expect("test payload must be changed");
        }

        let clone = imported.clone();

        assert!(matches!(clone.payload(first), Some(Ok(_))), "clones share an earlier authentication");

        let reimported =
            NativeArtifactIndex::import(&bytes, index_digest, target, producer, directory.path())
                .expect("corrupt payloads are not read at import");

        assert!(matches!(reimported.payload(middle), Some(Ok(_))));

        for digest in [first, last] {
            assert!(matches!(
                reimported.payload(digest),
                Some(Err(NativeIndexError::PayloadDigestMismatch { expected, .. })) if expected == digest,
            ));
        }
    }

    #[test]
    fn round_trip_duplicate_providers_cycles_roots_and_opaque_units() {
        let (index, payloads) = index();

        let index = index.with_bitcode_toolchain("llvm-test-revision");

        let bytes = index
            .encode()
            .unwrap_or_else(|error| panic!("index must encode: {error:?}"));

        let directory = bray_testing::temporary_directory();

        for (digest, bytes) in &payloads {
            let kind = index
                .units()
                .iter()
                .find(|unit| unit.digest() == *digest)
                .unwrap_or_else(|| panic!("test unit must exist"))
                .kind();

            std::fs::write(
                directory
                    .path()
                    .join(kind.file_name(*digest, index.target())),
                bytes,
            )
            .unwrap_or_else(|error| panic!("test payload must be written: {error}"));
        }

        let imported = NativeArtifactIndex::import(
            &bytes,
            digest(&bytes),
            index.target(),
            index.producer(),
            directory.path(),
        )
        .unwrap_or_else(|error| panic!("test index must import: {error:?}"));

        assert_eq!(imported.index(), &index);
        assert_eq!(imported.index().units().len(), 3);
        assert_eq!(imported.index().co_retention_groups().len(), 3);
        assert!(matches!(imported.payload(payloads[0].0), Some(Ok(_))));
        assert!(imported.payload(digest(b"absent unit")).is_none());

        let reversed = NativeArtifactIndex::try_new(
            index.target(),
            index.producer(),
            index.units().iter().cloned().rev(),
            index.co_retention_groups().iter().cloned().rev(),
        )
        .unwrap_or_else(|error| panic!("reordered units must validate: {error:?}"))
        .with_bitcode_toolchain(index.bitcode_toolchain().expect("test toolchain revision"));

        assert_eq!(reversed.encode().ok().as_deref(), Some(bytes.as_slice()));

        let reordered = index.units().iter().map(|unit| {
            let NativeUnitSummary::Exact {
                definitions,
                references,
                roots,
            } = unit.summary()
            else {
                return unit.clone();
            };

            NativeUnit::new(
                unit.digest(),
                unit.kind(),
                NativeUnitSummary::Exact {
                    definitions: definitions.iter().rev().cloned().collect(),
                    references: references.iter().rev().cloned().collect(),
                    roots: roots.iter().rev().copied().collect(),
                },
                unit.native_links().iter().cloned().rev(),
            )
        });

        let reordered = NativeArtifactIndex::try_new(
            index.target(),
            index.producer(),
            reordered,
            index.co_retention_groups().iter().cloned(),
        )
        .unwrap_or_else(|error| panic!("reordered symbols must validate: {error:?}"))
        .with_bitcode_toolchain(index.bitcode_toolchain().expect("test toolchain revision"));

        assert_eq!(reordered.encode().ok().as_deref(), Some(bytes.as_slice()));
    }

    #[test]
    fn import_rejects_index_failures_and_demanded_payload_mismatch() {
        let (index, _) = index();

        let bytes = index
            .encode()
            .unwrap_or_else(|error| panic!("index must encode: {error:?}"));

        let directory = bray_testing::temporary_directory();

        assert!(matches!(
            NativeArtifactIndex::import(
                &bytes[..bytes.len() / 2],
                digest(&bytes[..bytes.len() / 2]),
                index.target(),
                index.producer(),
                directory.path(),
            ),
            Err(NativeIndexError::Malformed)
        ));

        assert!(matches!(
            NativeArtifactIndex::import(
                &bytes,
                digest(b"wrong"),
                index.target(),
                index.producer(),
                directory.path(),
            ),
            Err(NativeIndexError::IndexDigestMismatch { .. })
        ));

        assert!(matches!(
            NativeArtifactIndex::import(
                &bytes,
                digest(&bytes),
                NativeTarget::X86_64WindowsMsvc,
                index.producer(),
                directory.path(),
            ),
            Err(NativeIndexError::WrongTarget { .. })
        ));

        assert!(matches!(
            NativeArtifactIndex::import(
                &bytes,
                digest(&bytes),
                index.target(),
                digest(b"different policy"),
                directory.path(),
            ),
            Err(NativeIndexError::WrongProducer { .. })
        ));

        let missing = NativeArtifactIndex::import(
            &bytes,
            digest(&bytes),
            index.target(),
            index.producer(),
            directory.path(),
        )
        .unwrap_or_else(|error| panic!("missing payloads are not read at import: {error:?}"));

        assert!(matches!(
            missing.payload(index.units()[0].digest()),
            Some(Err(NativeIndexError::Read { path, kind }))
                if path.parent() == Some(directory.path())
                    && kind == std::io::ErrorKind::NotFound
        ));

        for unit in index.units() {
            std::fs::write(
                directory
                    .path()
                    .join(unit.kind().file_name(unit.digest(), index.target())),
                b"corrupt",
            )
            .unwrap_or_else(|error| panic!("test payload must be written: {error}"));
        }

        let corrupt = NativeArtifactIndex::import(
            &bytes,
            digest(&bytes),
            index.target(),
            index.producer(),
            directory.path(),
        )
        .unwrap_or_else(|error| panic!("corrupt payloads are not read at import: {error:?}"));

        assert!(matches!(
            corrupt.payload(index.units()[0].digest()),
            Some(Err(NativeIndexError::PayloadDigestMismatch { .. }))
        ));
    }

    #[test]
    fn import_rejects_malformed_ids_and_cross_unit_edges() {
        let (index, _) = index();

        let bytes = index
            .encode()
            .unwrap_or_else(|error| panic!("index must encode: {error:?}"));

        let mut wire: serde_json::Value = serde_json::from_slice(&bytes)
            .unwrap_or_else(|error| panic!("index must be JSON: {error}"));

        wire["units"][0]["digest"] = serde_json::Value::String("not-a-digest".to_owned());

        let malformed = serde_json::to_vec(&wire)
            .unwrap_or_else(|error| panic!("test JSON must encode: {error}"));

        assert!(matches!(
            NativeArtifactIndex::import(
                &malformed,
                digest(&malformed),
                index.target(),
                index.producer(),
                bray_testing::temporary_directory()
                    .path(),
            ),
            Err(NativeIndexError::Wire(
                crate::wire::WireError::InvalidDigest
            ))
        ));

        wire["units"][0]["digest"] =
            serde_json::Value::String(index.units()[0].digest().to_string());

        wire["object_format"] = serde_json::Value::String("coff".to_owned());

        let wrong_format = serde_json::to_vec(&wire)
            .unwrap_or_else(|error| panic!("test JSON must encode: {error}"));

        assert!(matches!(
            NativeArtifactIndex::import(
                &wrong_format,
                digest(&wrong_format),
                index.target(),
                index.producer(),
                bray_testing::temporary_directory()
                    .path(),
            ),
            Err(NativeIndexError::Wire(
                crate::wire::WireError::InvalidTarget
            ))
        ));

        let absent = digest(b"absent unit");
        let unit = exact(digest(b"unit"), Vec::new(), Vec::new(), Vec::new());

        let group = NativeCoRetentionGroup::try_new([unit.digest(), absent])
            .unwrap_or_else(|| panic!("test group must be valid"));

        assert!(matches!(
            NativeArtifactIndex::try_new(index.target(), index.producer(), [unit], [group]),
            Err(NativeIndexError::MissingCoRetentionMember(member)) if member == absent
        ));

        let opaque_object = NativeUnit::new(
            digest(b"object with unknown retention"),
            NativeUnitKind::Object,
            NativeUnitSummary::opaque([]),
            [],
        );

        assert!(
            NativeArtifactIndex::try_new(index.target(), index.producer(), [opaque_object], [])
                .is_ok()
        );

        let orphan = exact(
            digest(b"orphan association"),
            vec![NativeDefinition::new(
                symbol(
                    NativeSymbolIdentity::Name(name("child")),
                    None,
                    NativeSymbolBinding::Strong,
                    NativeSymbolPresence::Required,
                ),
                NativeDefinitionSelection::Comdat {
                    group: NativeSymbolIdentity::Name(name("group")),
                    rule: NativeComdatSelection::Any,
                    associative_with: Some(NativeSymbolIdentity::Name(name("missing_parent"))),
                },
            )],
            Vec::new(),
            Vec::new(),
        );

        assert!(matches!(
            NativeArtifactIndex::try_new(index.target(), index.producer(), [orphan], []),
            Err(NativeIndexError::InvalidAssociation(_))
        ));
    }

    #[test]
    fn construction_rejects_duplicate_units_and_invalid_groups() {
        let (index, _) = index();

        let duplicate = index.units()[0].clone();

        assert!(matches!(
            NativeArtifactIndex::try_new(
                index.target(),
                index.producer(),
                [duplicate.clone(), duplicate],
                [],
            ),
            Err(NativeIndexError::DuplicateUnit(_))
        ));

        assert!(NativeCoRetentionGroup::try_new([index.units()[0].digest()]).is_none());

        let group = index.co_retention_groups()[0].clone();

        assert!(matches!(
            NativeArtifactIndex::try_new(
                index.target(),
                index.producer(),
                index.units().iter().cloned(),
                [group.clone(), group],
            ),
            Err(NativeIndexError::DuplicateCoRetentionGroup)
        ));
    }

    #[test]
    fn import_rejects_unsupported_schema_without_loading_payloads() {
        let (index, _) = index();

        let bytes = index
            .encode()
            .unwrap_or_else(|error| panic!("index must encode: {error:?}"));

        let mut wire: serde_json::Value = serde_json::from_slice(&bytes)
            .unwrap_or_else(|error| panic!("index must be JSON: {error}"));

        wire["revision"] = serde_json::Value::from(2);

        let bytes = serde_json::to_vec(&wire)
            .unwrap_or_else(|error| panic!("test JSON must encode: {error}"));

        assert!(matches!(
            NativeArtifactIndex::import(
                &bytes,
                digest(&bytes),
                index.target(),
                index.producer(),
                bray_testing::temporary_directory()
                    .path(),
            ),
            Err(NativeIndexError::Wire(
                crate::wire::WireError::UnsupportedSchema
            ))
        ));
    }

    #[test]
    fn comdat_selection_rules_round_trip() {
        let directory = bray_testing::temporary_directory();

        for rule in [
            NativeComdatSelection::Any,
            NativeComdatSelection::SameSize,
            NativeComdatSelection::ExactMatch,
            NativeComdatSelection::Largest,
            NativeComdatSelection::NoDuplicates,
        ] {
            let payload = format!("object with {rule:?}");
            let id = digest(payload.as_bytes());

            let unit = exact(
                id,
                vec![NativeDefinition::new(
                    symbol(
                        NativeSymbolIdentity::Name(name("entry")),
                        None,
                        NativeSymbolBinding::Strong,
                        NativeSymbolPresence::Required,
                    ),
                    NativeDefinitionSelection::Comdat {
                        group: NativeSymbolIdentity::Name(name("group")),
                        rule,
                        associative_with: None,
                    },
                )],
                Vec::new(),
                Vec::new(),
            );

            let index = NativeArtifactIndex::try_new(
                NativeTarget::X86_64LinuxGnu,
                digest(b"producer"),
                [unit],
                [],
            )
            .unwrap_or_else(|error| panic!("COMDAT index must validate: {error:?}"));

            std::fs::write(
                directory
                    .path()
                    .join(NativeUnitKind::Object.file_name(id, index.target())),
                payload,
            )
            .unwrap_or_else(|error| panic!("test payload must be written: {error}"));

            let bytes = index
                .encode()
                .unwrap_or_else(|error| panic!("index must encode: {error:?}"));

            let imported = NativeArtifactIndex::import(
                &bytes,
                digest(&bytes),
                index.target(),
                index.producer(),
                directory.path(),
            )
            .unwrap_or_else(|error| panic!("COMDAT index must import: {error:?}"));

            assert_eq!(imported.index(), &index);
        }
    }
}

#[cfg(test)]
mod large_metadata_tests {
    use super::NativeArtifactIndex;
    use crate::{NativeContentDigest, NativeUnit, NativeUnitKind, NativeUnitSummary};
    use crate::{NativeDefinition, NativeDefinitionSelection};
    use bray_base::NonEmptySharedStr;
    use bray_symbols::{
        NativeSymbolBinding, NativeSymbolContract, NativeSymbolIdentity, NativeSymbolPresence,
    };
    use bray_target::NativeTarget;

    #[test]
    fn ten_thousand_units_round_trip_above_the_old_sixteen_mib_ceiling() {
        let definitions = (0..10_000u32).map(|number| {
            let mut digest = [0; 32];

            digest[..4].copy_from_slice(&number.to_be_bytes());

            let symbol =
                NonEmptySharedStr::try_new(format!("entry_{number:05}_{}", "x".repeat(1700)))
                    .expect("fixture non empty shared str must be valid");

            NativeUnit::new(
                NativeContentDigest::new(digest),
                NativeUnitKind::Object,
                NativeUnitSummary::Exact {
                    definitions: vec![NativeDefinition::new(
                        NativeSymbolContract::new(
                            NativeSymbolIdentity::Name(symbol),
                            None,
                            NativeSymbolBinding::Strong,
                            NativeSymbolPresence::Required,
                        ),
                        NativeDefinitionSelection::Ordinary,
                    )]
                    .into(),
                    references: [].into(),
                    roots: [].into(),
                },
                [],
            )
        });

        let index = NativeArtifactIndex::try_new(
            NativeTarget::X86_64LinuxGnu,
            NativeContentDigest::new([1; 32]),
            definitions,
            [],
        )
        .expect("fixture native artifact index must be valid");

        let bytes = index.encode().expect("fixture artifact must encode");

        assert!(bytes.len() > 16 * 1024 * 1024);

        let digest = NativeContentDigest::new(
            bray_base::sha256_reader(bytes.as_slice())
                .expect("fixture contents must have a complete SHA-256 digest"),
        );

        assert_eq!(
            NativeArtifactIndex::decode(&bytes, digest, index.target())
                .expect("fixture `NativeArtifactIndex::decode` call must succeed"),
            index
        );
    }
}
