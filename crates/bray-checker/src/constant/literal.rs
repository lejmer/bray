use std::num::NonZeroU16;

use rustc_apfloat::Float;
use rustc_apfloat::ieee::{Double, Half, Quad, Single};

use bray_bound_tree::BoundLiteralKind;
use bray_compiler_known::RepresentationRole;
use bray_diagnostics::DiagnosticKind;
use bray_symbols::{
    ConstantValueData, ConstantValueKind, IntegerConstant, IntegerSign, RealConstantBits, SemanticValueStore,
    SemanticValueStoreError, TypeData, TypeId,
};

use super::integer::fits_integer_representation;
use super::integer::integer_to_usize;

/// Why a source literal cannot become a constant value of its selected representation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConstantLiteralError {
    /// The literal category or spelling does not match the selected representation.
    Invalid,
    /// The normalized value is outside the selected representation's range.
    NotRepresentable,
    /// The source literal exceeds the deterministic literal-size ceiling.
    SizeLimitExceeded {
        /// Literal bytes that would be retained.
        actual: u64,
        /// Maximum accepted literal bytes.
        maximum: u64,
    },
}

pub(crate) const fn literal_diagnostic_kind(error: ConstantLiteralError) -> DiagnosticKind {
    match error {
        ConstantLiteralError::Invalid => DiagnosticKind::CheckingInvalidConstantExpression,
        ConstantLiteralError::NotRepresentable => DiagnosticKind::CheckingConstantLiteralNotRepresentable,
        ConstantLiteralError::SizeLimitExceeded { .. } => DiagnosticKind::CheckingConstantLiteralSizeLimitExceeded,
    }
}

const MAX_INTEGER_LITERAL_BYTES: usize = 4 * 1024;

fn literal_size_error(actual: usize) -> ConstantLiteralError {
    ConstantLiteralError::SizeLimitExceeded {
        actual: u64::try_from(actual).unwrap_or(u64::MAX),
        maximum: u64::try_from(MAX_INTEGER_LITERAL_BYTES).unwrap_or(u64::MAX),
    }
}

/// Checks and normalizes one source literal for an exact selected representation.
pub fn check_constant_literal(
    kind: BoundLiteralKind,
    text: &str,
    representation: RepresentationRole,
    target_integer_width_bits: impl FnOnce() -> NonZeroU16,
) -> Result<ConstantValueKind, ConstantLiteralError> {
    match kind {
        BoundLiteralKind::Integer => parse_integer(text, representation, target_integer_width_bits),
        BoundLiteralKind::Real => parse_real(text, representation).map(ConstantValueKind::Real),
        BoundLiteralKind::Imaginary => parse_imaginary(text, representation),
        BoundLiteralKind::Boolean => parse_boolean(text),
        BoundLiteralKind::Character => parse_character(text),
        BoundLiteralKind::String => parse_string(text),
        BoundLiteralKind::ByteString => Err(ConstantLiteralError::Invalid),
    }
}

pub(crate) fn check_negated_integer_operand_literal(
    text: &str,
    representation: RepresentationRole,
    target_integer_width_bits: impl FnOnce() -> NonZeroU16,
) -> Result<ConstantValueKind, ConstantLiteralError> {
    if text.len() > MAX_INTEGER_LITERAL_BYTES {
        return Err(literal_size_error(text.len()));
    }

    let Some(integer_representation) = representation.integer_representation() else {
        return Err(ConstantLiteralError::Invalid);
    };

    let (radix, digits) = integer_digits(text)?;

    let operand = IntegerConstant::new(IntegerSign::NonNegative, parse_unsigned_magnitude(digits, radix)?);

    if !fits_integer_representation(&operand.negated(), integer_representation, target_integer_width_bits) {
        return Err(ConstantLiteralError::NotRepresentable);
    }

    Ok(ConstantValueKind::Integer(operand))
}

pub(super) fn parse_literal(
    kind: BoundLiteralKind,
    text: &str,
    representation: RepresentationRole,
    target_integer_width_bits: impl FnOnce() -> NonZeroU16,
) -> Result<ConstantValueKind, ConstantLiteralError> {
    check_constant_literal(kind, text, representation, target_integer_width_bits)
}

/// Normalizes an integer literal without assuming a target-selected integer width.
pub fn normalize_integer_literal(text: &str) -> Result<IntegerConstant, ConstantLiteralError> {
    if text.len() > MAX_INTEGER_LITERAL_BYTES {
        return Err(literal_size_error(text.len()));
    }

    let (radix, digits) = integer_digits(text)?;

    let magnitude = parse_unsigned_magnitude(digits, radix)?;

    Ok(IntegerConstant::new(IntegerSign::NonNegative, magnitude))
}

fn parse_integer(
    text: &str,
    representation: RepresentationRole,
    target_integer_width_bits: impl FnOnce() -> NonZeroU16,
) -> Result<ConstantValueKind, ConstantLiteralError> {
    if text.len() > MAX_INTEGER_LITERAL_BYTES {
        return Err(literal_size_error(text.len()));
    }

    let Some(integer_representation) = representation.integer_representation() else {
        return Err(ConstantLiteralError::Invalid);
    };

    let (radix, digits) = integer_digits(text)?;

    let magnitude = parse_unsigned_magnitude(digits, radix)?;

    let integer = IntegerConstant::new(IntegerSign::NonNegative, magnitude);

    if !fits_integer_representation(&integer, integer_representation, target_integer_width_bits) {
        return Err(ConstantLiteralError::NotRepresentable);
    }

    Ok(ConstantValueKind::Integer(integer))
}

fn integer_digits(text: &str) -> Result<(u8, &str), ConstantLiteralError> {
    if let Some(digits) = text.strip_prefix("0b").or_else(|| text.strip_prefix("0B")) {
        Ok((2, digits))
    } else if let Some(digits) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Ok((16, digits))
    } else {
        Ok((10, text))
    }
}

fn parse_unsigned_magnitude(text: &str, radix: u8) -> Result<Vec<u8>, ConstantLiteralError> {
    let mut magnitude = Vec::new();
    let mut saw_digit = false;

    for character in text.chars() {
        if character == '_' {
            continue;
        }

        let Some(digit) = character.to_digit(u32::from(radix)) else {
            return Err(ConstantLiteralError::Invalid);
        };

        let digit = u8::try_from(digit).map_err(|_| ConstantLiteralError::Invalid)?;

        saw_digit = true;

        multiply_add_magnitude(&mut magnitude, radix, digit);
    }

    if !saw_digit {
        return Err(ConstantLiteralError::Invalid);
    }

    Ok(magnitude)
}

fn multiply_add_magnitude(magnitude: &mut Vec<u8>, multiplier: u8, addend: u8) {
    let mut carry = u16::from(addend);

    for byte in magnitude.iter_mut().rev() {
        let value = u16::from(*byte) * u16::from(multiplier) + carry;

        let [high, low] = value.to_be_bytes();

        *byte = low;
        carry = u16::from(high);
    }

    if carry != 0 {
        magnitude.insert(0, carry.to_be_bytes()[1]);
    }
}

fn parse_real(text: &str, representation: RepresentationRole) -> Result<RealConstantBits, ConstantLiteralError> {
    let text = decimal_real_spelling(text)?;

    match representation {
        RepresentationRole::ScalarR16 => parse_float_bits::<Half, u16>(&text).map(RealConstantBits::Binary16),
        RepresentationRole::ScalarR32 => parse_float_bits::<Single, u32>(&text).map(RealConstantBits::Binary32),
        RepresentationRole::ScalarR64 => parse_float_bits::<Double, u64>(&text).map(RealConstantBits::Binary64),
        RepresentationRole::ScalarR128 => {
            parse_float::<Quad>(&text).map(|value| RealConstantBits::Binary128(value.to_bits().to_be_bytes()))
        }
        _ => Err(ConstantLiteralError::Invalid),
    }
}

/// Returns the decimal spelling of a real or integer literal body, which the binary format parser reads.
///
/// An imaginary literal can wrap a binary or hexadecimal integer literal, whose value is spelled out in decimal.
fn decimal_real_spelling(text: &str) -> Result<String, ConstantLiteralError> {
    match integer_digits(text)? {
        (10, digits) => Ok(digits.replace('_', "")),
        (radix, digits) => {
            if text.len() > MAX_INTEGER_LITERAL_BYTES {
                return Err(literal_size_error(text.len()));
            }

            let magnitude = parse_unsigned_magnitude(digits, radix)?;

            Ok(num_bigint::BigUint::from_bytes_be(&magnitude).to_string())
        }
    }
}

fn parse_float_bits<F, B>(text: &str) -> Result<B, ConstantLiteralError>
where
    F: Float,
    B: TryFrom<u128>,
{
    let value = parse_float::<F>(text)?;

    Ok(B::try_from(value.to_bits())
        .unwrap_or_else(|_| panic!("the bits of a {}-bit binary format fit its storage type", F::BITS)))
}

fn parse_float<F>(text: &str) -> Result<F, ConstantLiteralError>
where
    F: Float,
{
    // The lexer accepts only decimal digits here, and radix integer bodies are spelled out in decimal first.
    let value = text
        .parse::<F>()
        .unwrap_or_else(|error| panic!("lexer-validated real literal `{text}` must parse: {error:?}"));

    if !value.is_finite() {
        return Err(ConstantLiteralError::NotRepresentable);
    }

    Ok(value)
}

fn parse_imaginary(text: &str, representation: RepresentationRole) -> Result<ConstantValueKind, ConstantLiteralError> {
    let Some(text) = text.strip_suffix('i') else {
        return Err(ConstantLiteralError::Invalid);
    };

    if representation.numeric_kind() == Some(bray_compiler_known::NumericRepresentationKind::Real) {
        return parse_real(text, representation).map(ConstantValueKind::Real);
    }

    let Some(component) = representation.complex_component() else {
        return Err(ConstantLiteralError::Invalid);
    };

    let imaginary = parse_real(text, component)?;
    let real = zero_like(imaginary);

    Ok(ConstantValueKind::Complex { real, imaginary })
}

fn zero_like(value: RealConstantBits) -> RealConstantBits {
    match value {
        RealConstantBits::Binary16(_) => RealConstantBits::Binary16(0),
        RealConstantBits::Binary32(_) => RealConstantBits::Binary32(0),
        RealConstantBits::Binary64(_) => RealConstantBits::Binary64(0),
        RealConstantBits::Binary128(_) => RealConstantBits::Binary128([0; 16]),
    }
}

fn parse_boolean(text: &str) -> Result<ConstantValueKind, ConstantLiteralError> {
    match text {
        "true" => Ok(ConstantValueKind::Boolean(true)),
        "false" => Ok(ConstantValueKind::Boolean(false)),
        _ => Err(ConstantLiteralError::Invalid),
    }
}

fn parse_character(text: &str) -> Result<ConstantValueKind, ConstantLiteralError> {
    let Some(content) = text.strip_prefix('\'').and_then(|text| text.strip_suffix('\'')) else {
        return Err(ConstantLiteralError::Invalid);
    };

    let decoded = decode_quoted_bytes(content, BoundLiteralKind::Character)?;

    // Only byte-string literals accept `\x` escapes, so every other escape decodes to UTF-8.
    let decoded = String::from_utf8(decoded)
        .unwrap_or_else(|error| panic!("decoded text literal escapes must form UTF-8: {error}"));

    let mut characters = decoded.chars();

    let Some(character) = characters.next() else {
        return Err(ConstantLiteralError::Invalid);
    };

    if characters.next().is_some() {
        return Err(ConstantLiteralError::Invalid);
    }

    Ok(ConstantValueKind::Character(character))
}

fn parse_string(text: &str) -> Result<ConstantValueKind, ConstantLiteralError> {
    let Some(content) = text.strip_prefix('"').and_then(|text| text.strip_suffix('"')) else {
        return Err(ConstantLiteralError::Invalid);
    };

    let decoded = decode_quoted_bytes(content, BoundLiteralKind::String)?;

    // Only byte-string literals accept `\x` escapes, so every other escape decodes to UTF-8.
    let decoded = String::from_utf8(decoded)
        .unwrap_or_else(|error| panic!("decoded text literal escapes must form UTF-8: {error}"));

    Ok(ConstantValueKind::string(decoded))
}

/// Decodes a byte string; ordinary source scalars and Unicode escapes use UTF-8.
pub(crate) fn parse_byte_string(text: &str) -> Result<Vec<u8>, ConstantLiteralError> {
    let Some(content) = text.strip_prefix("b\"").and_then(|text| text.strip_suffix('"')) else {
        return Err(ConstantLiteralError::Invalid);
    };

    decode_quoted_bytes(content, BoundLiteralKind::ByteString)
}

pub(crate) fn check_byte_string_literal(
    values: &SemanticValueStore,
    ty: TypeId,
    text: &str,
) -> Result<Result<ConstantValueKind, ConstantLiteralError>, SemanticValueStoreError> {
    let bytes = match parse_byte_string(text) {
        Ok(bytes) => bytes,
        Err(error) => return Ok(Err(error)),
    };

    let TypeData::Array { element, length } = *values.type_data(ty) else {
        return Ok(Err(ConstantLiteralError::Invalid));
    };

    if values.constant_term_integer(length).as_ref().and_then(integer_to_usize) != Some(bytes.len()) {
        return Ok(Err(ConstantLiteralError::Invalid));
    }

    let elements = bytes
        .into_iter()
        .map(|byte| {
            values.intern_constant_value(ConstantValueData::new(
                element,
                ConstantValueKind::Integer(IntegerConstant::from_u64(u64::from(byte))),
            ))
        })
        .collect::<Result<Vec<_>, _>>()?;

    Ok(Ok(ConstantValueKind::array(elements)))
}

fn decode_quoted_bytes(content: &str, kind: BoundLiteralKind) -> Result<Vec<u8>, ConstantLiteralError> {
    let mut decoded = Vec::new();

    decode_quoted_units(content, kind, |_, bytes| decoded.extend_from_slice(bytes))?;

    Ok(decoded)
}

/// Maps byte ranges of a string literal's decoded value back to the source text of the literal.
///
/// Each decoded byte maps to its whole source unit, a plain character or an escape, so a mapped range never splits a
/// unit. Building the map decodes the literal once.
pub(crate) struct StringLiteralSourceMap {
    /// Start and end of the source unit of each decoded byte, measured from the opening quote.
    units: Vec<(usize, usize)>,
    /// Offset of the closing quote.
    closing_quote: usize,
}

impl StringLiteralSourceMap {
    /// Maps `literal`, the complete source spelling of a checked string literal, quotes included.
    pub(crate) fn new(literal: &str) -> Self {
        let content = literal
            .strip_prefix('"')
            .and_then(|text| text.strip_suffix('"'))
            .unwrap_or_else(|| panic!("checked string literal {literal:?} must be quoted"));

        let mut units = Vec::new();

        decode_quoted_units(content, BoundLiteralKind::String, |source, bytes| {
            // The opening quote precedes the content.
            units.extend(bytes.iter().map(|_| (source.start + 1, source.end + 1)));
        })
        .unwrap_or_else(|error| panic!("checked string literal {literal:?} must decode: {error:?}"));

        Self { units, closing_quote: content.len() + 1 }
    }

    /// Returns the source start and length that spell the decoded bytes `start..start + length`.
    ///
    /// An empty range maps to the empty source range where the unit of its decoded position starts, or to the closing
    /// quote at the end of the value.
    pub(crate) fn range(&self, (start, length): (usize, usize)) -> (usize, usize) {
        assert!(
            start + length <= self.units.len(),
            "decoded range {start}+{length} must lie within the {} decoded bytes",
            self.units.len()
        );

        let source_start = self.units.get(start).map_or(self.closing_quote, |unit| unit.0);

        let source_end = match length {
            0 => source_start,
            _ => self.units[start + length - 1].1,
        };

        (source_start, source_end - source_start)
    }
}

/// Decodes a quoted literal body and passes each source unit, a plain character or a whole escape, with the bytes it
/// decodes to.
fn decode_quoted_units(
    content: &str,
    kind: BoundLiteralKind,
    mut unit: impl FnMut(std::ops::Range<usize>, &[u8]),
) -> Result<(), ConstantLiteralError> {
    let mut characters = content.char_indices().peekable();

    while let Some((start, character)) = characters.next() {
        let mut bytes = [0_u8; 4];

        if character != '\\' {
            unit(
                start..start + character.len_utf8(),
                character.encode_utf8(&mut bytes).as_bytes(),
            );

            continue;
        }

        let Some((_, escaped)) = characters.next() else {
            return Err(ConstantLiteralError::Invalid);
        };

        let decoded: &[u8] = match escaped {
            '"' => b"\"",
            '\'' if kind == BoundLiteralKind::Character => b"'",
            '\\' => b"\\",
            'n' => b"\n",
            'r' => b"\r",
            't' => b"\t",
            '0' => b"\0",
            'u' => decode_unicode_escape(&mut characters.by_ref().map(|(_, character)| character))?
                .encode_utf8(&mut bytes)
                .as_bytes(),
            'x' if kind == BoundLiteralKind::ByteString => {
                let mut digit = || {
                    characters
                        .next()
                        .and_then(|(_, digit)| digit.to_digit(16))
                        .ok_or(ConstantLiteralError::Invalid)
                };

                let high = digit()?;
                let low = digit()?;

                bytes[0] = u8::try_from(high * 16 + low).expect("two hex digits fit in u8");

                &bytes[..1]
            }
            _ => return Err(ConstantLiteralError::Invalid),
        };

        let end = characters.peek().map_or(content.len(), |&(index, _)| index);

        unit(start..end, decoded);
    }

    Ok(())
}

fn decode_unicode_escape(characters: &mut impl Iterator<Item = char>) -> Result<char, ConstantLiteralError> {
    if characters.next() != Some('{') {
        return Err(ConstantLiteralError::Invalid);
    }

    let mut value = 0_u32;
    let mut digits = 0_u8;

    loop {
        let Some(character) = characters.next() else {
            return Err(ConstantLiteralError::Invalid);
        };

        if character == '}' {
            break;
        }

        if digits == 6 {
            return Err(ConstantLiteralError::Invalid);
        }

        let Some(digit) = character.to_digit(16) else {
            return Err(ConstantLiteralError::Invalid);
        };

        value = value * 16 + digit;

        digits += 1;
    }

    if digits == 0 {
        return Err(ConstantLiteralError::Invalid);
    }

    char::from_u32(value).ok_or(ConstantLiteralError::Invalid)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::num::NonZeroU16;

    use bray_bound_tree::BoundLiteralKind;
    use bray_compiler_known::RepresentationRole;
    use bray_symbols::{ConstantValueKind, IntegerSign, RealConstantBits};

    use super::{ConstantLiteralError, MAX_INTEGER_LITERAL_BYTES, StringLiteralSourceMap, parse_literal};

    #[test]
    fn decoded_string_ranges_map_to_whole_source_escapes() {
        // Decoded "a\n{é}" has bytes a, newline, '{', é (two bytes), '}'.
        let map = StringLiteralSourceMap::new(r#""a\n{\u{e9}}""#);

        assert_eq!(map.range((0, 1)), (1, 1));
        assert_eq!(map.range((1, 1)), (2, 2));
        assert_eq!(map.range((2, 4)), (4, 8));
        assert_eq!(map.range((3, 1)), (5, 6));
        assert_eq!(map.range((1, 0)), (2, 0));
        assert_eq!(map.range((6, 0)), (12, 0));
    }

    #[test]
    fn source_literals_are_canonicalized_for_their_selected_types() {
        let target_width = target_width();

        let integer = parse_literal(BoundLiteralKind::Integer, "0X00_ff", RepresentationRole::ScalarU16, || {
            target_width
        });

        let string = parse_literal(BoundLiteralKind::String, r#""a\n\u{62}""#, RepresentationRole::String, || {
            target_width
        });

        let real = parse_literal(BoundLiteralKind::Real, "1.5", RepresentationRole::ScalarR32, || target_width);

        let Ok(ConstantValueKind::Integer(integer)) = integer else {
            panic!("integer literal must parse");
        };

        assert_eq!(integer.sign(), IntegerSign::NonNegative);
        assert_eq!(integer.magnitude(), &[0xff]);
        assert_eq!(string, Ok(ConstantValueKind::string("a\nb")));

        assert_eq!(
            parse_literal(BoundLiteralKind::String, r#""\'""#, RepresentationRole::String, || target_width,),
            Err(ConstantLiteralError::Invalid)
        );

        assert_eq!(real, Ok(ConstantValueKind::Real(RealConstantBits::Binary32(0x3fc0_0000))));
    }

    #[test]
    fn imaginary_literals_accept_every_integer_radix() {
        let target_width = target_width();

        for (text, bits) in [
            ("0xFi", 0x402e_0000_0000_0000),
            ("0b1i", 0x3ff0_0000_0000_0000),
            ("2i", 0x4000_0000_0000_0000),
        ] {
            assert_eq!(
                parse_literal(BoundLiteralKind::Imaginary, text, RepresentationRole::ScalarR64, || {
                    target_width
                }),
                Ok(ConstantValueKind::Real(RealConstantBits::Binary64(bits))),
                "{text}"
            );

            assert_eq!(
                parse_literal(BoundLiteralKind::Imaginary, text, RepresentationRole::ScalarC128, || {
                    target_width
                }),
                Ok(ConstantValueKind::Complex {
                    real: RealConstantBits::Binary64(0),
                    imaginary: RealConstantBits::Binary64(bits),
                }),
                "{text}"
            );
        }

        // A value beyond the binary format is not representable, whatever its radix.
        let oversized = format!("0x1{}i", "0".repeat(300));

        assert_eq!(
            parse_literal(BoundLiteralKind::Imaginary, &oversized, RepresentationRole::ScalarR64, || {
                target_width
            }),
            Err(ConstantLiteralError::NotRepresentable)
        );
    }

    #[test]
    fn real_literals_with_extreme_exponents_are_values_or_unrepresentable() {
        let target_width = target_width();

        assert_eq!(
            parse_literal(
                BoundLiteralKind::Real,
                "1e99999999999999999999",
                RepresentationRole::ScalarR64,
                || { target_width }
            ),
            Err(ConstantLiteralError::NotRepresentable)
        );

        assert_eq!(
            parse_literal(
                BoundLiteralKind::Real,
                "1e-99999999999999999999",
                RepresentationRole::ScalarR64,
                || { target_width }
            ),
            Ok(ConstantValueKind::Real(RealConstantBits::Binary64(0)))
        );
    }

    #[test]
    fn fixed_width_integer_literals_reject_unrepresentable_values() {
        let target_width = target_width();

        assert_eq!(
            parse_literal(BoundLiteralKind::Integer, "128", RepresentationRole::ScalarI8, || target_width,),
            Err(ConstantLiteralError::NotRepresentable)
        );

        assert_eq!(
            parse_literal(BoundLiteralKind::Integer, "256", RepresentationRole::ScalarU8, || target_width,),
            Err(ConstantLiteralError::NotRepresentable)
        );
    }

    #[test]
    fn target_sized_and_oversized_integer_literals_are_bounded() {
        let width32 = NonZeroU16::new(32).unwrap_or(NonZeroU16::MIN);
        let width64 = NonZeroU16::new(64).unwrap_or(NonZeroU16::MIN);

        assert_eq!(
            parse_literal(BoundLiteralKind::Integer, "4294967296", RepresentationRole::ScalarUsize, || {
                width32
            },),
            Err(ConstantLiteralError::NotRepresentable)
        );

        assert!(
            parse_literal(BoundLiteralKind::Integer, "4294967296", RepresentationRole::ScalarUsize, || {
                width64
            },)
            .is_ok()
        );

        assert_eq!(
            parse_literal(BoundLiteralKind::Integer, "2147483648", RepresentationRole::ScalarIsize, || {
                width32
            },),
            Err(ConstantLiteralError::NotRepresentable)
        );

        assert!(
            parse_literal(BoundLiteralKind::Integer, "2147483648", RepresentationRole::ScalarIsize, || {
                width64
            },)
            .is_ok()
        );

        assert_eq!(
            parse_literal(
                BoundLiteralKind::Integer,
                &"1".repeat(MAX_INTEGER_LITERAL_BYTES + 1),
                RepresentationRole::ScalarI128,
                || width64,
            ),
            Err(ConstantLiteralError::SizeLimitExceeded { actual: 4_097, maximum: 4_096 })
        );
    }

    #[test]
    fn only_target_sized_integer_literals_request_the_target_width() {
        let observations = Cell::new(0);

        let observe_width = || {
            observations.set(observations.get() + 1);

            target_width()
        };

        assert!(parse_literal(BoundLiteralKind::Integer, "1", RepresentationRole::ScalarU16, observe_width,).is_ok());

        assert_eq!(observations.get(), 0);

        assert!(parse_literal(BoundLiteralKind::Integer, "1", RepresentationRole::ScalarUsize, observe_width,).is_ok());

        assert_eq!(observations.get(), 1);
    }

    fn target_width() -> NonZeroU16 {
        NonZeroU16::new(64).unwrap_or(NonZeroU16::MIN)
    }
}
