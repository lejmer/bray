use std::collections::HashMap;

use bray_base::{NonEmptySharedStr, WireDecodeError, WireEncoder, WireReader};
use bray_symbols::{
    NativeLinkKind, NativeLinkRequirement, NativeSymbolBinding, NativeSymbolContract, NativeSymbolIdentity,
    NativeSymbolPresence, StaticStorageDuration,
};
use bray_target::NativeTarget;

use crate::index::{NativeArtifactIndex, NativeIndexError};
use crate::lifecycle::NativeStatic;
use crate::model::{
    NativeArchiveMember, NativeCoRetentionGroup, NativeComdatSelection, NativeContentDigest, NativeDefinition,
    NativeDefinitionSelection, NativeRoot, NativeUnit, NativeUnitKind, NativeUnitSummary,
};

pub(super) const MAGIC: [u8; 8] = *b"BRAYUNIT";
pub(super) const REVISION: u16 = 1;

// A choice is written as its position in one of these lists.
const FLAGS: [bool; 2] = [false, true];

const UNIT_KINDS: [NativeUnitKind; 3] = [
    NativeUnitKind::Object,
    NativeUnitKind::Bitcode,
    NativeUnitKind::OpaqueArchive,
];

const ROOTS: [NativeRoot; 2] = [NativeRoot::Initialization, NativeRoot::Finalization];

const COMDAT_RULES: [NativeComdatSelection; 5] = [
    NativeComdatSelection::Any,
    NativeComdatSelection::SameSize,
    NativeComdatSelection::ExactMatch,
    NativeComdatSelection::Largest,
    NativeComdatSelection::NoDuplicates,
];

const BINDINGS: [NativeSymbolBinding; 2] = [NativeSymbolBinding::Strong, NativeSymbolBinding::Weak];
const PRESENCES: [NativeSymbolPresence; 2] = [
    NativeSymbolPresence::Required,
    NativeSymbolPresence::Optional,
];
const DURATIONS: [StaticStorageDuration; 2] = [
    StaticStorageDuration::Product,
    StaticStorageDuration::ExactThread,
];

const LINK_KINDS: [NativeLinkKind; 4] = [
    NativeLinkKind::Dynamic,
    NativeLinkKind::Static,
    NativeLinkKind::System,
    NativeLinkKind::Framework,
];

const EXACT_SUMMARY: u8 = 0;
const OPAQUE_SUMMARY: u8 = 1;
const LAZY_ARCHIVE_SUMMARY: u8 = 2;

const ORDINARY_SELECTION: u8 = 0;
const FALLBACK_SELECTION: u8 = 1;
const COMDAT_SELECTION: u8 = 2;

const NAME_IDENTITY: u8 = 0;
const ORDINAL_IDENTITY: u8 = 1;

/// Invalid or unsupported native index encoding.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum WireError {
    /// The bytes are not a native index of this revision.
    UnsupportedSchema,
    /// The bytes end within a value.
    Truncated,
    /// A value is outside its allowed range, or bytes follow the last value.
    InvalidValue,
    /// A text is not valid UTF-8.
    InvalidText {
        /// Number of valid bytes at the start of the text.
        valid_bytes: usize,
    },
    /// Target is unknown.
    InvalidTarget,
    /// A name is empty or contains a character that native names can't have.
    InvalidSymbol,
}

impl From<WireDecodeError> for WireError {
    fn from(error: WireDecodeError) -> Self {
        match error {
            WireDecodeError::Truncated { .. } => Self::Truncated,
            WireDecodeError::TrailingBytes { .. } => Self::InvalidValue,
        }
    }
}

/// Encodes an index. Every name is written once, before the units that use it.
pub(super) fn encode(index: &NativeArtifactIndex) -> Vec<u8> {
    let mut units = Encoder { wire: WireEncoder::new(), names: Names::default() };

    units.items(index.units(), Encoder::unit);

    units.items(index.co_retention_groups(), |encoder, group| {
        encoder.items(group.members(), |encoder, member| encoder.wire.write_bytes(&member.bytes()));
    });

    let mut wire = WireEncoder::new();

    wire.write_bytes(&MAGIC);
    wire.write_u16(REVISION);
    write_text(&mut wire, index.target().as_str());
    wire.write_bytes(&index.producer().bytes());
    write_text(&mut wire, index.bitcode_toolchain().unwrap_or_default());
    wire.write_count(units.names.ordered.len());

    for name in units.names.ordered {
        write_text(&mut wire, name);
    }

    wire.write_bytes(units.wire.bytes());

    wire.into_bytes()
}

pub(super) fn decode(bytes: &[u8]) -> Result<NativeArtifactIndex, NativeIndexError> {
    let mut wire = WireReader::new(bytes);

    if wire.read_array() != Ok(MAGIC) || wire.read_u16() != Ok(REVISION) {
        return Err(WireError::UnsupportedSchema.into());
    }

    let target = read_text(&mut wire)?;

    let target = NativeTarget::ALL
        .into_iter()
        .find(|known| known.as_str() == target)
        .ok_or(WireError::InvalidTarget)?;

    let producer = NativeContentDigest::new(wire.read_array().map_err(WireError::from)?);
    let bitcode_toolchain = read_text(&mut wire)?;

    let mut decoder = Decoder { wire, names: Vec::new() };

    decoder.names = decoder.items(|decoder| {
        NonEmptySharedStr::try_new(read_text(&mut decoder.wire)?)
            .filter(|name| !name.as_str().contains('\0'))
            .ok_or(WireError::InvalidSymbol)
    })?;

    let units: Vec<_> = decoder.items(Decoder::unit)?;
    let groups: Vec<Vec<_>> = decoder.items(|decoder| decoder.items(Decoder::digest))?;

    decoder.wire.finish().map_err(WireError::from)?;

    let groups = groups
        .into_iter()
        .map(|members| NativeCoRetentionGroup::try_new(members).ok_or(NativeIndexError::InvalidCoRetentionGroup))
        .collect::<Result<Vec<_>, _>>()?;

    let index = NativeArtifactIndex::try_new(target, producer, units, groups)?;

    Ok(if bitcode_toolchain.is_empty() {
        index
    } else {
        index.with_bitcode_toolchain(bitcode_toolchain)
    })
}

fn write_text(wire: &mut WireEncoder, text: &str) {
    wire.write_count(text.len());
    wire.write_bytes(text.as_bytes());
}

fn read_text<'bytes>(wire: &mut WireReader<'bytes>) -> Result<&'bytes str, WireError> {
    let length = usize::try_from(wire.read_u32()?).expect("supported hosts address 32-bit lengths");

    std::str::from_utf8(wire.read_bytes(length)?)
        .map_err(|error| WireError::InvalidText { valid_bytes: error.valid_up_to() })
}

/// The names of an index in the order of their first use.
#[derive(Default)]
struct Names<'index> {
    positions: HashMap<&'index str, usize>,
    ordered: Vec<&'index str>,
}

struct Encoder<'index> {
    wire: WireEncoder,
    names: Names<'index>,
}

impl<'index> Encoder<'index> {
    fn items<T>(&mut self, items: &'index [T], mut item: impl FnMut(&mut Self, &'index T)) {
        self.wire.write_count(items.len());

        for value in items {
            item(self, value);
        }
    }

    fn choice<T: PartialEq>(&mut self, choices: &[T], value: &T) {
        let position = choices
            .iter()
            .position(|choice| choice == value)
            .and_then(|position| u8::try_from(position).ok())
            .expect("every native index choice has a position");

        self.wire.write_u8(position);
    }

    /// Writes the position of a name, counted from one. Zero stands for no name.
    fn name(&mut self, name: Option<&'index str>) {
        let position = name.map_or(0, |name| {
            *self.names.positions.entry(name).or_insert_with(|| {
                self.names.ordered.push(name);

                self.names.ordered.len()
            })
        });

        self.wire.write_count(position);
    }

    fn unit(&mut self, unit: &'index NativeUnit) {
        self.wire.write_bytes(&unit.digest().bytes());
        self.choice(&UNIT_KINDS, &unit.kind());
        self.summary(unit.summary());

        self.items(unit.native_links(), |encoder, link| {
            encoder.name(Some(link.name()));
            encoder.choice(&LINK_KINDS, &link.kind());
        });

        self.items(unit.statics(), Self::static_record);
    }

    fn static_record(&mut self, value: &'index NativeStatic) {
        self.name(Some(value.symbol()));
        self.wire.write_bytes(&value.identity());
        self.wire.write_count(value.order_key().len());
        self.wire.write_bytes(value.order_key());
        self.choice(&DURATIONS, &value.duration());
        self.items(value.dependencies(), |encoder, dependency| encoder.wire.write_bytes(dependency));
        self.choice(&FLAGS, &value.has_cleanup());
    }

    fn summary(&mut self, summary: &'index NativeUnitSummary) {
        match summary {
            NativeUnitSummary::Exact { definitions, references, roots } => {
                self.wire.write_u8(EXACT_SUMMARY);

                self.items(definitions, |encoder, definition| {
                    encoder.symbol(definition.symbol());
                    encoder.selection(definition.selection());
                });

                self.items(references, Self::symbol);
                self.items(roots, |encoder, root| encoder.choice(&ROOTS, root));
            }
            NativeUnitSummary::Opaque { provided, references } => {
                self.wire.write_u8(OPAQUE_SUMMARY);
                self.items(provided, Self::identity);
                self.items(references, Self::symbol);
            }
            NativeUnitSummary::LazyArchive { members, imports, .. } => {
                self.wire.write_u8(LAZY_ARCHIVE_SUMMARY);

                self.items(members, |encoder, member| {
                    encoder.items(member.provided(), Self::identity);
                    encoder.items(member.references(), Self::symbol);
                });

                self.items(imports, Self::identity);
            }
        }
    }

    fn selection(&mut self, selection: &'index NativeDefinitionSelection) {
        match selection {
            NativeDefinitionSelection::Ordinary => self.wire.write_u8(ORDINARY_SELECTION),
            NativeDefinitionSelection::Fallback => self.wire.write_u8(FALLBACK_SELECTION),
            NativeDefinitionSelection::Comdat { group, rule, associative_with } => {
                self.wire.write_u8(COMDAT_SELECTION);
                self.identity(group);
                self.choice(&COMDAT_RULES, rule);
                self.items(associative_with.as_slice(), Self::identity);
            }
        }
    }

    fn symbol(&mut self, symbol: &'index NativeSymbolContract) {
        self.identity(symbol.identity());
        self.name(symbol.version());
        self.choice(&BINDINGS, &symbol.binding());
        self.choice(&PRESENCES, &symbol.presence());
    }

    fn identity(&mut self, identity: &'index NativeSymbolIdentity) {
        match identity {
            NativeSymbolIdentity::Name(name) => {
                self.wire.write_u8(NAME_IDENTITY);
                self.name(Some(name.as_str()));
            }
            NativeSymbolIdentity::Ordinal(ordinal) => {
                self.wire.write_u8(ORDINAL_IDENTITY);
                self.wire.write_u64(*ordinal);
            }
        }
    }
}

struct Decoder<'bytes> {
    wire: WireReader<'bytes>,
    names: Vec<NonEmptySharedStr>,
}

impl Decoder<'_> {
    fn items<T, C: FromIterator<T>>(
        &mut self,
        mut item: impl FnMut(&mut Self) -> Result<T, WireError>,
    ) -> Result<C, WireError> {
        let count = self.wire.read_u32()?;

        (0..count).map(|_| item(self)).collect()
    }

    fn choice<T: Copy>(&mut self, choices: &[T]) -> Result<T, WireError> {
        choices
            .get(usize::from(self.wire.read_u8()?))
            .copied()
            .ok_or(WireError::InvalidValue)
    }

    fn optional_name(&mut self) -> Result<Option<NonEmptySharedStr>, WireError> {
        let position = usize::try_from(self.wire.read_u32()?).expect("supported hosts address 32-bit positions");

        position
            .checked_sub(1)
            .map(|position| self.names.get(position).cloned().ok_or(WireError::InvalidValue))
            .transpose()
    }

    fn name(&mut self) -> Result<NonEmptySharedStr, WireError> {
        self.optional_name()?.ok_or(WireError::InvalidSymbol)
    }

    fn digest(&mut self) -> Result<NativeContentDigest, WireError> {
        Ok(NativeContentDigest::new(self.wire.read_array()?))
    }

    fn unit(&mut self) -> Result<NativeUnit, WireError> {
        let digest = self.digest()?;
        let kind = self.choice(&UNIT_KINDS)?;
        let summary = self.summary()?;

        let links: Vec<_> = self.items(|decoder| {
            let name = decoder.name()?;

            Ok(NativeLinkRequirement::new(name, decoder.choice(&LINK_KINDS)?))
        })?;

        let statics: Vec<_> = self.items(Self::static_record)?;

        Ok(NativeUnit::new(digest, kind, summary, links).with_statics(statics))
    }

    fn static_record(&mut self) -> Result<NativeStatic, WireError> {
        let symbol = self.name()?;
        let identity = self.wire.read_array()?;
        let length = usize::try_from(self.wire.read_u32()?).expect("supported hosts address 32-bit lengths");
        let order_key = self.wire.read_bytes(length)?.into();
        let duration = self.choice(&DURATIONS)?;
        let dependencies: Vec<_> = self.items(|decoder| Ok(decoder.wire.read_array()?))?;
        let has_cleanup = self.choice(&FLAGS)?;

        Ok(NativeStatic::new(
            symbol,
            identity,
            order_key,
            duration,
            dependencies,
            has_cleanup,
        ))
    }

    fn summary(&mut self) -> Result<NativeUnitSummary, WireError> {
        match self.wire.read_u8()? {
            EXACT_SUMMARY => Ok(NativeUnitSummary::Exact {
                definitions: self.items(|decoder| {
                    let symbol = decoder.symbol()?;

                    Ok(NativeDefinition::new(symbol, decoder.selection()?))
                })?,
                references: self.items(Self::symbol)?,
                roots: self.items(|decoder| decoder.choice(&ROOTS))?,
            }),
            OPAQUE_SUMMARY => Ok(NativeUnitSummary::Opaque {
                provided: self.items(Self::identity)?,
                references: self.items(Self::symbol)?,
            }),
            LAZY_ARCHIVE_SUMMARY => {
                let members: Vec<_> = self.items(|decoder| {
                    let provided: Vec<_> = decoder.items(Self::identity)?;
                    let references: Vec<_> = decoder.items(Self::symbol)?;

                    Ok(NativeArchiveMember::new(provided, references))
                })?;

                let imports: Vec<_> = self.items(Self::identity)?;

                Ok(NativeUnitSummary::lazy_archive(members, imports))
            }
            _ => Err(WireError::InvalidValue),
        }
    }

    fn selection(&mut self) -> Result<NativeDefinitionSelection, WireError> {
        match self.wire.read_u8()? {
            ORDINARY_SELECTION => Ok(NativeDefinitionSelection::Ordinary),
            FALLBACK_SELECTION => Ok(NativeDefinitionSelection::Fallback),
            COMDAT_SELECTION => {
                let group = self.identity()?;
                let rule = self.choice(&COMDAT_RULES)?;
                let mut parents: Vec<_> = self.items(Self::identity)?;
                let associative_with = parents.pop();

                if !parents.is_empty() {
                    return Err(WireError::InvalidValue);
                }

                Ok(NativeDefinitionSelection::Comdat { group, rule, associative_with })
            }
            _ => Err(WireError::InvalidValue),
        }
    }

    fn symbol(&mut self) -> Result<NativeSymbolContract, WireError> {
        let identity = self.identity()?;
        let version = self.optional_name()?;
        let binding = self.choice(&BINDINGS)?;

        Ok(NativeSymbolContract::new(identity, version, binding, self.choice(&PRESENCES)?))
    }

    fn identity(&mut self) -> Result<NativeSymbolIdentity, WireError> {
        match self.wire.read_u8()? {
            NAME_IDENTITY => Ok(NativeSymbolIdentity::Name(self.name()?)),
            ORDINAL_IDENTITY => Ok(NativeSymbolIdentity::Ordinal(self.wire.read_u64()?)),
            _ => Err(WireError::InvalidValue),
        }
    }
}
