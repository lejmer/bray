use std::hash::Hasher;

use bray_base::StableDigestHasher;
use bray_diagnostics::{
    DiagnosticTestProtocolContext as Context, DiagnosticTestProtocolField as Field,
    DiagnosticTestProtocolMalformedCause as Cause,
};
use bray_symbols::{
    CallableExecution, ModulePathKey, ModulePathKeyError, PackageIdentity, ProductIdentity, SymbolName,
    TestExecutionConstraint, TestResultShape,
};

use crate::{TestCatalog, TestDeclarationPath, TestEntryMetadata, TestIdentity};

use super::support::{
    Decoder, Encoder, TestProtocolError, decode_optional_error_type, decode_source, encode_optional_error_type,
    encode_source,
};

const CATALOG_MAGIC: &[u8; 8] = b"BRAYTSTC";

/// Failure to decode a published catalog or establish its entry contracts.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TestCatalogDecodeError {
    /// The catalog bytes violate the bounded encoding contract.
    Protocol(TestProtocolError),
    /// Decoded entries violate their identity or result contract.
    Entries(crate::TestCatalogBuildError),
}

impl From<TestProtocolError> for TestCatalogDecodeError {
    fn from(error: TestProtocolError) -> Self {
        Self::Protocol(error)
    }
}

/// Stable digest of one canonical encoded test catalog.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct TestCatalogDigest([u8; 32]);

impl TestCatalogDigest {
    /// Creates a digest from its exact canonical bytes.
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Returns the exact 256-bit digest bytes.
    pub const fn bytes(self) -> [u8; 32] {
        self.0
    }
}

/// Encodes one validated product catalog in canonical entry order.
pub fn encode_test_catalog(catalog: &TestCatalog) -> Result<(Vec<u8>, TestCatalogDigest), TestProtocolError> {
    let mut encoder = Encoder::new(CATALOG_MAGIC);

    encode_product(&mut encoder, catalog.product())?;
    encoder.count(Field::Entries, catalog.entries().len())?;

    for (index, entry) in (0_u64..).zip(catalog.entries()) {
        encoder.context = Context::CatalogEntry { index };
        encode_entry(&mut encoder, entry, index)?;
    }

    let bytes = encoder.finish()?;
    let mut digest = StableDigestHasher::new();

    digest.write(&bytes);

    Ok((bytes, TestCatalogDigest(digest.finalize())))
}

/// Decodes and validates one bounded canonical product catalog.
pub fn decode_test_catalog(bytes: &[u8]) -> Result<(TestCatalog, TestCatalogDigest), TestCatalogDecodeError> {
    let mut decoder = Decoder::new(bytes, CATALOG_MAGIC)?;
    let product = decode_product(&mut decoder)?;
    let entry_count = decoder.count(Field::Entries)?;

    let entries = (0..entry_count as u64)
        .map(|index| {
            decoder.context = Context::CatalogEntry { index };

            decode_entry(&mut decoder, &product, index)
        })
        .collect::<Result<Vec<_>, _>>()?;

    decoder.context = Context::Record;
    decoder.finish()?;

    let catalog = TestCatalog::try_new(product, entries).map_err(|cause| match cause {
        crate::TestCatalogBuildError::ProductMismatch(identity) => {
            panic!("catalog decoder assigned an entry a different decoded product: {identity}")
        }
        cause => TestCatalogDecodeError::Entries(cause),
    })?;

    let mut digest = StableDigestHasher::new();

    digest.write(bytes);

    Ok((catalog, TestCatalogDigest(digest.finalize())))
}

fn encode_entry(encoder: &mut Encoder, entry: &TestEntryMetadata, index: u64) -> Result<(), TestProtocolError> {
    let path = entry.identity().declaration();
    let segments = path.module().segments().collect::<Vec<_>>();

    encoder.count(Field::ModulePath, segments.len())?;

    for (segment_index, segment) in (0_u64..).zip(segments) {
        encoder.context = Context::ModulePathSegment { entry: index, segment: segment_index };
        encoder.string(Field::ModulePathSegment, segment)?;
    }

    encoder.context = Context::CatalogEntry { index };

    encoder.string(Field::TestName, path.name().as_str())?;
    encode_source(encoder, entry.source())?;

    encoder.u8(match entry.execution() {
        CallableExecution::Synchronous => 0,
        CallableExecution::Asynchronous => 1,
    });

    encoder.u8(match entry.constraint() {
        TestExecutionConstraint::Parallel => 0,
        TestExecutionConstraint::Serial => 1,
    });

    encoder.u8(match entry.result() {
        TestResultShape::Unit => 0,
        TestResultShape::Recoverable => 1,
    });

    encode_optional_error_type(encoder, entry.error_type())?;

    Ok(())
}

fn decode_entry(
    decoder: &mut Decoder<'_>,
    product: &ProductIdentity,
    entry: u64,
) -> Result<TestEntryMetadata, TestProtocolError> {
    let segment_count = decoder.count(Field::ModulePath)?;

    let segments = (0..segment_count as u64)
        .map(|segment| {
            decoder.context = Context::ModulePathSegment { entry, segment };

            decoder.string(Field::ModulePathSegment).map(str::to_owned)
        })
        .collect::<Result<Vec<_>, _>>()?;

    decoder.context = Context::CatalogEntry { index: entry };

    let module = ModulePathKey::try_new(segments).map_err(|error| match error {
        ModulePathKeyError::NoSegments => decoder.malformed(Cause::Empty { field: Field::ModulePath }),
        ModulePathKeyError::InvalidSegment { index } => {
            decoder.context = Context::ModulePathSegment { entry, segment: index as u64 };

            decoder.malformed(Cause::InvalidName { field: Field::ModulePathSegment })
        }
    })?;

    let field = Field::TestName;

    let name =
        SymbolName::try_new(decoder.string(field)?).ok_or_else(|| decoder.malformed(Cause::InvalidName { field }))?;

    let source = decode_source(decoder)?;

    let execution = match decoder.u8(Field::Execution)? {
        0 => CallableExecution::Synchronous,
        1 => CallableExecution::Asynchronous,
        actual => return Err(unknown(decoder, Field::Execution, actual)),
    };

    let constraint = match decoder.u8(Field::ExecutionConstraint)? {
        0 => TestExecutionConstraint::Parallel,
        1 => TestExecutionConstraint::Serial,
        actual => return Err(unknown(decoder, Field::ExecutionConstraint, actual)),
    };

    let result = match decoder.u8(Field::ResultShape)? {
        0 => TestResultShape::Unit,
        1 => TestResultShape::Recoverable,
        actual => return Err(unknown(decoder, Field::ResultShape, actual)),
    };

    let error_type = decode_optional_error_type(decoder)?;

    let declaration = TestDeclarationPath::new(module, name);
    let identity = TestIdentity::new(product.clone(), declaration);

    Ok(TestEntryMetadata::new(
        identity, source, execution, constraint, result, error_type,
    ))
}

fn unknown(decoder: &Decoder<'_>, field: Field, actual: u8) -> TestProtocolError {
    decoder.malformed(Cause::InvalidDiscriminant { field, actual: u64::from(actual) })
}

fn encode_product(encoder: &mut Encoder, product: &ProductIdentity) -> Result<(), TestProtocolError> {
    encoder.string(Field::PackageName, product.package().as_str())?;

    encoder.string(Field::ProductName, product.name())
}

fn decode_product(decoder: &mut Decoder<'_>) -> Result<ProductIdentity, TestProtocolError> {
    let package = PackageIdentity::try_new(decoder.string(Field::PackageName)?)
        .ok_or_else(|| decoder.malformed(Cause::InvalidName { field: Field::PackageName }))?;

    ProductIdentity::try_new(package, decoder.string(Field::ProductName)?)
        .ok_or_else(|| decoder.malformed(Cause::Empty { field: Field::ProductName }))
}

#[cfg(test)]
mod tests {
    use bray_source::{SourceId, SourceSpan, SourceVersion, TextRange, TextSize};
    use bray_symbols::{
        CallableExecution, ModulePathKey, ProductIdentity, SymbolName, TestExecutionConstraint, TestResultShape,
    };

    use bray_diagnostics::{
        DiagnosticTestProtocolContext as Context, DiagnosticTestProtocolField as Field,
        DiagnosticTestProtocolMalformedCause as Cause, DiagnosticTestProtocolPart as Part,
    };

    use crate::test_support::product;
    use crate::{
        TestCatalog, TestDeclarationPath, TestEntryMetadata, TestErrorTypeIdentity, TestIdentity, TestSourceAnchor,
    };

    #[test]
    fn catalogs_round_trip_with_a_stable_digest() {
        let product = product();

        let catalog = TestCatalog::try_new(product.clone(), [entry(product)])
            .unwrap_or_else(|error| panic!("test catalog must be valid: {error:?}"));

        let (bytes, digest) =
            super::encode_test_catalog(&catalog).unwrap_or_else(|error| panic!("test catalog must encode: {error:?}"));

        let (decoded, decoded_digest) =
            super::decode_test_catalog(&bytes).unwrap_or_else(|error| panic!("test catalog must decode: {error:?}"));

        assert_eq!(decoded, catalog);
        assert_eq!(decoded_digest, digest);
    }

    fn entry(product: ProductIdentity) -> TestEntryMetadata {
        let module =
            ModulePathKey::try_new(["example", "tests"]).unwrap_or_else(|_| panic!("test module path must be valid"));

        let name = SymbolName::try_new("runs").unwrap_or_else(|| panic!("test function name must be valid"));

        let identity = TestIdentity::new(product, TestDeclarationPath::new(module, name));

        let source = TestSourceAnchor::new(
            [7; 32],
            SourceSpan::new(SourceId::new(2), TextRange::new(TextSize::new(3), TextSize::new(9))),
            SourceVersion::new(4),
        );

        TestEntryMetadata::new(
            identity,
            source,
            CallableExecution::Asynchronous,
            TestExecutionConstraint::Serial,
            TestResultShape::Recoverable,
            TestErrorTypeIdentity::try_new("example.tests.Error"),
        )
    }
    #[test]
    fn decoded_catalog_preserves_the_exact_duplicate_identity_cause() {
        let entry = entry(product());
        let mut encoder = super::Encoder::new(super::CATALOG_MAGIC);

        super::encode_product(&mut encoder, entry.identity().product()).expect("product encoding");
        encoder.count(super::Field::Entries, 2).expect("entry count");
        super::encode_entry(&mut encoder, &entry, 0).expect("first entry");
        super::encode_entry(&mut encoder, &entry, 1).expect("duplicate entry");

        assert_eq!(
            super::decode_test_catalog(&encoder.finish().expect("catalog encoding")),
            Err(crate::TestCatalogDecodeError::Entries(
                crate::TestCatalogBuildError::DuplicateIdentity(entry.identity().clone())
            ))
        );
    }

    #[test]
    fn decoded_catalog_preserves_result_metadata_failure_identity() {
        let valid = entry(product());

        let entry = TestEntryMetadata::new(
            valid.identity().clone(),
            valid.source(),
            valid.execution(),
            valid.constraint(),
            TestResultShape::Unit,
            valid.error_type().cloned(),
        );

        let mut encoder = super::Encoder::new(super::CATALOG_MAGIC);

        super::encode_product(&mut encoder, entry.identity().product()).expect("product encoding");
        encoder.count(super::Field::Entries, 1).expect("entry count");
        super::encode_entry(&mut encoder, &entry, 0).expect("inconsistent entry encoding");

        assert_eq!(
            super::decode_test_catalog(&encoder.finish().expect("catalog encoding")),
            Err(crate::TestCatalogDecodeError::Entries(
                crate::TestCatalogBuildError::InvalidResultMetadata(entry.identity().clone())
            ))
        );
    }

    /// Raw catalog fields that a test can set to values the encoder never writes.
    struct RawEntry<'a> {
        package: &'a str,
        product: &'a str,
        segments: &'a [&'a [u8]],
        name: &'a str,
        source_file: u32,
        start: u32,
        end: u32,
        execution: u8,
        error_type: Option<&'a str>,
    }

    const VALID: RawEntry<'static> = RawEntry {
        package: "example.tests",
        product: "tests",
        segments: &[b"example", b"tests"],
        name: "runs",
        source_file: 2,
        start: 3,
        end: 9,
        execution: 0,
        error_type: None,
    };

    fn raw_catalog(entry: &RawEntry<'_>) -> Vec<u8> {
        let mut encoder = super::Encoder::new(super::CATALOG_MAGIC);

        encoder.string(Field::PackageName, entry.package).expect("package");
        encoder.string(Field::ProductName, entry.product).expect("product");
        encoder.count(Field::Entries, 1).expect("entry count");
        encoder.count(Field::ModulePath, entry.segments.len()).expect("segment count");

        for segment in entry.segments {
            encoder.bytes(Field::ModulePathSegment, segment).expect("segment");
        }

        encoder.string(Field::TestName, entry.name).expect("name");
        encoder.bytes(Field::SourcePackage, &[7; 32]).expect("source package");
        encoder.u32(entry.source_file);
        encoder.u32(entry.start);
        encoder.u32(entry.end);
        encoder.u64(4);
        encoder.u8(entry.execution);
        encoder.u8(0);
        encoder.u8(u8::from(entry.error_type.is_some()));

        if let Some(error_type) = entry.error_type {
            encoder.u8(1);
            encoder.string(Field::ErrorType, error_type).expect("error type");
        } else {
            encoder.u8(0);
        }

        encoder.finish().expect("raw catalog")
    }

    fn malformed(context: Context, cause: Cause) -> Result<(), crate::TestCatalogDecodeError> {
        Err(crate::TestCatalogDecodeError::Protocol(super::TestProtocolError::Malformed(
            bray_diagnostics::DiagnosticTestProtocolMalformed { context, cause },
        )))
    }

    #[test]
    fn decoded_catalogs_name_the_exact_entry_defect() {
        let entry = Context::CatalogEntry { index: 0 };

        let cases = [
            (
                RawEntry { package: "", ..VALID },
                Context::Record,
                Cause::InvalidName { field: Field::PackageName },
            ),
            (
                RawEntry { product: "", ..VALID },
                Context::Record,
                Cause::Empty { field: Field::ProductName },
            ),
            (
                RawEntry { segments: &[], ..VALID },
                entry,
                Cause::Empty { field: Field::ModulePath },
            ),
            (
                RawEntry { segments: &[b"example", b""], ..VALID },
                Context::ModulePathSegment { entry: 0, segment: 1 },
                Cause::InvalidName { field: Field::ModulePathSegment },
            ),
            (
                RawEntry { segments: &[b"example", b"te\xffsts"], ..VALID },
                Context::ModulePathSegment { entry: 0, segment: 1 },
                Cause::InvalidUtf8 { field: Field::ModulePathSegment, offset: 2 },
            ),
            (
                RawEntry { name: "", ..VALID },
                entry,
                Cause::InvalidName { field: Field::TestName },
            ),
            (
                RawEntry { error_type: Some(""), ..VALID },
                entry,
                Cause::Empty { field: Field::ErrorType },
            ),
            (
                RawEntry { source_file: 1 << 31, ..VALID },
                entry,
                Cause::GeneratedSourceFile { actual: 1 << 31 },
            ),
            (
                RawEntry { start: 9, end: 3, ..VALID },
                entry,
                Cause::ReversedSourceRange { start: 9, end: 3 },
            ),
            (
                RawEntry { execution: 2, ..VALID },
                entry,
                Cause::InvalidDiscriminant { field: Field::Execution, actual: 2 },
            ),
        ];

        for (raw, context, cause) in cases {
            assert_eq!(
                super::decode_test_catalog(&raw_catalog(&raw)).map(|_| ()),
                malformed(context, cause)
            );
        }
    }

    #[test]
    fn decoded_catalogs_reject_names_that_are_not_valid_names() {
        let entry = Context::CatalogEntry { index: 0 };
        let segment = Context::ModulePathSegment { entry: 0, segment: 1 };

        for text in ["two words", "line\nbreak", "bell\u{7}", "tick`"] {
            let package = format!("example.{text}");
            let segments: [&[u8]; 2] = [b"example", text.as_bytes()];

            let cases = [
                (
                    RawEntry { package: &package, ..VALID },
                    Context::Record,
                    Cause::InvalidName { field: Field::PackageName },
                ),
                (
                    RawEntry { segments: &segments, ..VALID },
                    segment,
                    Cause::InvalidName { field: Field::ModulePathSegment },
                ),
                (
                    RawEntry { name: text, ..VALID },
                    entry,
                    Cause::InvalidName { field: Field::TestName },
                ),
            ];

            for (raw, context, cause) in cases {
                assert_eq!(
                    super::decode_test_catalog(&raw_catalog(&raw)).map(|_| ()),
                    malformed(context, cause),
                    "{text:?}"
                );
            }
        }
    }

    #[test]
    fn decoded_catalog_headers_and_ends_report_their_exact_defect() {
        let valid = raw_catalog(&VALID);

        let mut foreign = valid.clone();

        foreign[..8].copy_from_slice(b"BRAYTSRS");

        let mut trailing = valid.clone();

        trailing.extend_from_slice(&[0, 0]);

        let cases = [
            (
                valid[..5].to_vec(),
                Cause::Truncated {
                    field: Field::Magic,
                    part: Part::Value,
                    required: 8,
                    remaining: 5,
                },
            ),
            (
                valid[..10].to_vec(),
                Cause::Truncated {
                    field: Field::ProtocolVersion,
                    part: Part::Value,
                    required: 4,
                    remaining: 2,
                },
            ),
            (foreign, Cause::UnexpectedMagic { expected: *b"BRAYTSTC", actual: *b"BRAYTSRS" }),
            (trailing, Cause::TrailingBytes { count: 2 }),
        ];

        for (bytes, cause) in cases {
            assert_eq!(
                super::decode_test_catalog(&bytes).map(|_| ()),
                malformed(Context::Record, cause)
            );
        }
    }

    #[test]
    fn decoded_catalog_entry_counts_report_the_exact_bound() {
        let mut encoder = super::Encoder::new(super::CATALOG_MAGIC);

        encoder.string(Field::PackageName, VALID.package).expect("package");
        encoder.string(Field::ProductName, VALID.product).expect("product");
        encoder.u32(1_000_001);

        assert_eq!(
            super::decode_test_catalog(&encoder.finish().expect("raw catalog")).map(|_| ()),
            Err(crate::TestCatalogDecodeError::Protocol(
                super::TestProtocolError::ResourceLimit(bray_diagnostics::DiagnosticTestProtocolLimitExceeded {
                    context: Context::Record,
                    limit: bray_diagnostics::DiagnosticTestProtocolLimit::Items(Field::Entries),
                    actual: 1_000_001,
                    maximum: 1_000_000,
                })
            ))
        );
    }
}
