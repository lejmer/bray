use std::io::{Read, Write};

use bray_diagnostics::{
    DiagnosticTestProtocolContext as Context, DiagnosticTestProtocolField as Field,
    DiagnosticTestProtocolLimit as Limit, DiagnosticTestProtocolLimitExceeded, DiagnosticTestProtocolMalformed,
    DiagnosticTestProtocolMalformedCause as Cause, DiagnosticTestProtocolPart as Part,
};
use bray_source::{SourceId, SourceSpan, SourceVersion, TextRange, TextSize};

use crate::{TestErrorTypeIdentity, TestSourceAnchor};

pub(super) const PROTOCOL_VERSION: u32 = 1;
pub(super) const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
pub(super) const MAX_COLLECTION_ITEMS: usize = 1_000_000;
pub(super) const MAX_STRING_BYTES: usize = 1024 * 1024;

/// Returns the wire revision shared by test catalogs and runner messages.
pub const fn protocol_version() -> u32 {
    PROTOCOL_VERSION
}

/// Failure to encode or decode a bounded test protocol record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TestProtocolError {
    /// The underlying protocol stream rejected an operation.
    Io(std::io::ErrorKind),
    /// The record does not follow the protocol encoding.
    Malformed(DiagnosticTestProtocolMalformed),
    /// The record uses an unsupported protocol format version.
    UnsupportedVersion(u32),
    /// A declared or accumulated size exceeds a protocol bound.
    ResourceLimit(DiagnosticTestProtocolLimitExceeded),
}

impl TestProtocolError {
    fn limit(context: Context, limit: Limit, actual: usize, maximum: usize) -> Self {
        Self::ResourceLimit(DiagnosticTestProtocolLimitExceeded {
            context,
            limit,
            actual: actual as u64,
            maximum: maximum as u64,
        })
    }
}

pub(super) struct Encoder {
    bytes: Vec<u8>,
    /// Part of the record that the next fields belong to.
    pub(super) context: Context,
}

impl Encoder {
    pub(super) fn new(magic: &[u8; 8]) -> Self {
        let mut bytes = Vec::with_capacity(128);

        bytes.extend_from_slice(magic);
        bytes.extend_from_slice(&PROTOCOL_VERSION.to_le_bytes());

        Self { bytes, context: Context::Record }
    }

    pub(super) fn u8(&mut self, value: u8) {
        self.bytes.push(value);
    }

    pub(super) fn u32(&mut self, value: u32) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub(super) fn u64(&mut self, value: u64) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub(super) fn bytes(&mut self, field: Field, value: &[u8]) -> Result<(), TestProtocolError> {
        self.bounded_length(Limit::Bytes(field), value.len(), MAX_FRAME_BYTES)?;
        self.bytes.extend_from_slice(value);

        Ok(())
    }

    pub(super) fn string(&mut self, field: Field, value: &str) -> Result<(), TestProtocolError> {
        self.bounded_length(Limit::Bytes(field), value.len(), MAX_STRING_BYTES)?;
        self.bytes.extend_from_slice(value.as_bytes());

        Ok(())
    }

    pub(super) fn count(&mut self, field: Field, value: usize) -> Result<(), TestProtocolError> {
        self.bounded_length(Limit::Items(field), value, MAX_COLLECTION_ITEMS)
    }

    pub(super) fn finish(self) -> Result<Vec<u8>, TestProtocolError> {
        if self.bytes.len() > MAX_FRAME_BYTES {
            return Err(TestProtocolError::limit(
                Context::Record,
                Limit::RecordBytes,
                self.bytes.len(),
                MAX_FRAME_BYTES,
            ));
        }

        Ok(self.bytes)
    }

    fn bounded_length(&mut self, limit: Limit, value: usize, maximum: usize) -> Result<(), TestProtocolError> {
        if value > maximum {
            return Err(TestProtocolError::limit(self.context, limit, value, maximum));
        }

        self.u32(u32::try_from(value).expect("every protocol bound fits a 32-bit length"));

        Ok(())
    }
}

pub(super) struct Decoder<'bytes> {
    bytes: &'bytes [u8],
    position: usize,
    /// Part of the record that the next fields belong to.
    pub(super) context: Context,
}

impl<'bytes> Decoder<'bytes> {
    pub(super) fn new(bytes: &'bytes [u8], magic: &[u8; 8]) -> Result<Self, TestProtocolError> {
        if bytes.len() > MAX_FRAME_BYTES {
            return Err(TestProtocolError::limit(
                Context::Record,
                Limit::RecordBytes,
                bytes.len(),
                MAX_FRAME_BYTES,
            ));
        }

        let mut decoder = Self { bytes, position: 0, context: Context::Record };
        let actual: [u8; 8] = decoder.array(Field::Magic, Part::Value)?;

        if actual != *magic {
            return Err(decoder.malformed(Cause::UnexpectedMagic { expected: *magic, actual }));
        }

        let version = decoder.u32(Field::ProtocolVersion)?;

        if version != PROTOCOL_VERSION {
            return Err(TestProtocolError::UnsupportedVersion(version));
        }

        Ok(decoder)
    }

    pub(super) fn u8(&mut self, field: Field) -> Result<u8, TestProtocolError> {
        Ok(self.array::<1>(field, Part::Value)?[0])
    }

    pub(super) fn u32(&mut self, field: Field) -> Result<u32, TestProtocolError> {
        Ok(u32::from_le_bytes(self.array(field, Part::Value)?))
    }

    pub(super) fn u64(&mut self, field: Field) -> Result<u64, TestProtocolError> {
        Ok(u64::from_le_bytes(self.array(field, Part::Value)?))
    }

    /// Reads the marker of an optional field and reports whether the field follows.
    pub(super) fn present(&mut self, field: Field) -> Result<bool, TestProtocolError> {
        match self.array::<1>(field, Part::PresenceMarker)?[0] {
            0 => Ok(false),
            1 => Ok(true),
            actual => Err(self.malformed(Cause::InvalidPresence { field, actual: u64::from(actual) })),
        }
    }

    pub(super) fn count(&mut self, field: Field) -> Result<usize, TestProtocolError> {
        let count = self.prefix(field, Part::ItemCount)?;

        if count > MAX_COLLECTION_ITEMS {
            return Err(TestProtocolError::limit(
                self.context,
                Limit::Items(field),
                count,
                MAX_COLLECTION_ITEMS,
            ));
        }

        Ok(count)
    }

    /// Reads a length-prefixed byte field. The record bound already limits its length.
    pub(super) fn bytes(&mut self, field: Field) -> Result<&'bytes [u8], TestProtocolError> {
        let length = self.prefix(field, Part::Length)?;

        self.take(field, Part::Value, length)
    }

    pub(super) fn digest(&mut self, field: Field) -> Result<[u8; 32], TestProtocolError> {
        let length = self.prefix(field, Part::Length)?;

        if length != 32 {
            return Err(self.malformed(Cause::LengthMismatch { field, expected: 32, actual: length as u64 }));
        }

        self.array(field, Part::Value)
    }

    pub(super) fn string(&mut self, field: Field) -> Result<&'bytes str, TestProtocolError> {
        let length = self.prefix(field, Part::Length)?;

        if length > MAX_STRING_BYTES {
            return Err(TestProtocolError::limit(
                self.context,
                Limit::Bytes(field),
                length,
                MAX_STRING_BYTES,
            ));
        }

        let bytes = self.take(field, Part::Value, length)?;

        std::str::from_utf8(bytes)
            .map_err(|error| self.malformed(Cause::InvalidUtf8 { field, offset: error.valid_up_to() as u64 }))
    }

    pub(super) fn finish(self) -> Result<(), TestProtocolError> {
        match self.bytes.len() - self.position {
            0 => Ok(()),
            count => Err(self.malformed(Cause::TrailingBytes { count: count as u64 })),
        }
    }

    pub(super) const fn malformed(&self, cause: Cause) -> TestProtocolError {
        TestProtocolError::Malformed(DiagnosticTestProtocolMalformed { context: self.context, cause })
    }

    fn prefix(&mut self, field: Field, part: Part) -> Result<usize, TestProtocolError> {
        let prefix = u32::from_le_bytes(self.array(field, part)?);

        Ok(usize::try_from(prefix).expect("supported hosts address 32-bit lengths"))
    }

    fn array<const N: usize>(&mut self, field: Field, part: Part) -> Result<[u8; N], TestProtocolError> {
        Ok(self
            .take(field, part, N)?
            .try_into()
            .expect("take returns exactly the requested length"))
    }

    fn take(&mut self, field: Field, part: Part, length: usize) -> Result<&'bytes [u8], TestProtocolError> {
        let remaining = self.bytes.len() - self.position;

        if length > remaining {
            return Err(self.malformed(Cause::Truncated {
                field,
                part,
                required: length as u64,
                remaining: remaining as u64,
            }));
        }

        let bytes = &self.bytes[self.position..self.position + length];

        self.position += length;

        Ok(bytes)
    }
}

pub(super) fn encode_optional_error_type(
    encoder: &mut Encoder,
    error_type: Option<&TestErrorTypeIdentity>,
) -> Result<(), TestProtocolError> {
    match error_type {
        Some(error_type) => {
            encoder.u8(1);
            encoder.string(Field::ErrorType, error_type.as_str())?;
        }
        None => encoder.u8(0),
    }

    Ok(())
}

pub(super) fn decode_optional_error_type(
    decoder: &mut Decoder<'_>,
) -> Result<Option<TestErrorTypeIdentity>, TestProtocolError> {
    if !decoder.present(Field::ErrorType)? {
        return Ok(None);
    }

    decode_error_type(decoder).map(Some)
}

pub(super) fn decode_error_type(decoder: &mut Decoder<'_>) -> Result<TestErrorTypeIdentity, TestProtocolError> {
    let field = Field::ErrorType;

    TestErrorTypeIdentity::try_new(decoder.string(field)?).ok_or_else(|| decoder.malformed(Cause::Empty { field }))
}

pub(super) fn encode_source(encoder: &mut Encoder, source: TestSourceAnchor) -> Result<(), TestProtocolError> {
    let span = source.span();

    encoder.bytes(Field::SourcePackage, &source.package())?;
    encoder.u32(span.source_id().raw());
    encoder.u32(span.start().bytes());
    encoder.u32(span.end().bytes());
    encoder.u64(source.version().raw());

    Ok(())
}

pub(super) fn decode_source(decoder: &mut Decoder<'_>) -> Result<TestSourceAnchor, TestProtocolError> {
    let package = decoder.digest(Field::SourcePackage)?;
    let raw = decoder.u32(Field::SourceFile)?;

    let source = SourceId::stored(raw).ok_or_else(|| decoder.malformed(Cause::GeneratedSourceFile { actual: raw }))?;

    let start = decoder.u32(Field::SourceStart)?;
    let end = decoder.u32(Field::SourceEnd)?;

    if start > end {
        return Err(decoder.malformed(Cause::ReversedSourceRange { start, end }));
    }

    let range = TextRange::new(TextSize::new(start), TextSize::new(end));

    Ok(TestSourceAnchor::new(
        package,
        SourceSpan::new(source, range),
        SourceVersion::new(decoder.u64(Field::SourceVersion)?),
    ))
}

pub(super) fn write_frame(writer: &mut impl Write, payload: &[u8]) -> Result<(), TestProtocolError> {
    let length = u32::try_from(payload.len()).expect("Encoder::finish bounds every payload by the frame limit");

    writer
        .write_all(&length.to_le_bytes())
        .and_then(|()| writer.write_all(payload))
        .map_err(|error| TestProtocolError::Io(error.kind()))
}

pub(super) fn read_frame(reader: &mut impl Read) -> Result<Vec<u8>, TestProtocolError> {
    let mut length = [0; 4];

    reader
        .read_exact(&mut length)
        .map_err(|error| TestProtocolError::Io(error.kind()))?;

    let length = usize::try_from(u32::from_le_bytes(length)).expect("supported hosts address 32-bit lengths");

    if length > MAX_FRAME_BYTES {
        return Err(TestProtocolError::limit(
            Context::Record,
            Limit::RecordBytes,
            length,
            MAX_FRAME_BYTES,
        ));
    }

    let mut payload = vec![0; length];

    reader
        .read_exact(&mut payload)
        .map_err(|error| TestProtocolError::Io(error.kind()))?;

    Ok(payload)
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::{
        DiagnosticTestProtocolContext as Context, DiagnosticTestProtocolField as Field,
        DiagnosticTestProtocolLimit as Limit, DiagnosticTestProtocolLimitExceeded, DiagnosticTestProtocolMalformed,
        DiagnosticTestProtocolMalformedCause as Cause, DiagnosticTestProtocolPart as Part,
    };

    use super::{Decoder, MAX_STRING_BYTES, TestProtocolError};

    const MAGIC: &[u8; 8] = b"BRAYTEST";

    fn record(body: &[u8]) -> Vec<u8> {
        let mut bytes = MAGIC.to_vec();

        bytes.extend_from_slice(&super::PROTOCOL_VERSION.to_le_bytes());
        bytes.extend_from_slice(body);

        bytes
    }

    fn prefixed(prefix: u32, value: &[u8]) -> Vec<u8> {
        let mut bytes = prefix.to_le_bytes().to_vec();

        bytes.extend_from_slice(value);

        bytes
    }

    fn malformed(cause: Cause) -> TestProtocolError {
        TestProtocolError::Malformed(DiagnosticTestProtocolMalformed { context: Context::Record, cause })
    }

    fn truncated(field: Field, part: Part, required: u64, remaining: u64) -> TestProtocolError {
        malformed(Cause::Truncated { field, part, required, remaining })
    }

    #[test]
    fn digests_check_their_declared_length_before_reading_the_value() {
        let field = Field::CatalogDigest;

        for (body, expected) in [
            (
                prefixed(1000, &[0; 50]),
                malformed(Cause::LengthMismatch { field, expected: 32, actual: 1000 }),
            ),
            (
                prefixed(u32::MAX, &[]),
                malformed(Cause::LengthMismatch { field, expected: 32, actual: u64::from(u32::MAX) }),
            ),
            (prefixed(32, &[0; 5]), truncated(field, Part::Value, 32, 5)),
            (vec![32, 0], truncated(field, Part::Length, 4, 2)),
        ] {
            let bytes = record(&body);
            let mut decoder = Decoder::new(&bytes, MAGIC).expect("valid header");

            assert_eq!(decoder.digest(field), Err(expected));
        }
    }

    #[test]
    fn byte_fields_report_a_declared_length_past_the_record_as_truncation() {
        let bytes = record(&prefixed(u32::MAX, b"abc"));
        let mut decoder = Decoder::new(&bytes, MAGIC).expect("valid header");

        assert_eq!(
            decoder.bytes(Field::CapturedBytes),
            Err(truncated(Field::CapturedBytes, Part::Value, u64::from(u32::MAX), 3))
        );
    }

    #[test]
    fn prefixes_and_markers_report_the_part_the_record_ends_inside() {
        let bytes = record(&[]);

        assert_eq!(
            Decoder::new(&bytes, MAGIC).expect("valid header").present(Field::Source),
            Err(truncated(Field::Source, Part::PresenceMarker, 1, 0))
        );

        let bytes = record(&[1]);

        assert_eq!(
            Decoder::new(&bytes, MAGIC).expect("valid header").count(Field::Entries),
            Err(truncated(Field::Entries, Part::ItemCount, 4, 1))
        );
    }

    #[test]
    fn strings_over_the_text_bound_report_the_bound_and_both_sizes() {
        let length = MAX_STRING_BYTES + 1;
        let bytes = record(&prefixed(u32::try_from(length).expect("small bound"), &[]));
        let mut decoder = Decoder::new(&bytes, MAGIC).expect("valid header");

        assert_eq!(
            decoder.string(Field::PanicMessage),
            Err(TestProtocolError::ResourceLimit(DiagnosticTestProtocolLimitExceeded {
                context: Context::Record,
                limit: Limit::Bytes(Field::PanicMessage),
                actual: length as u64,
                maximum: MAX_STRING_BYTES as u64,
            }))
        );
    }

    #[test]
    fn records_report_bytes_after_their_last_field() {
        let bytes = record(&[0, 7, 7]);
        let mut decoder = Decoder::new(&bytes, MAGIC).expect("valid header");

        decoder.u8(Field::ControlKind).expect("control kind");

        assert_eq!(decoder.finish(), Err(malformed(Cause::TrailingBytes { count: 2 })));
    }
}
