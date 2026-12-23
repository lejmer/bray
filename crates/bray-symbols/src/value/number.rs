use std::sync::Arc;

use bray_base::shared_slice;
use bray_symbols_derive::SemanticValue;

/// Sign retained by an arbitrary-width normalized integer constant.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum IntegerSign {
    /// Zero or a positive integer.
    NonNegative,
    /// A negative non-zero integer.
    Negative,
}

/// A language-defined integer type whose width comes from the selected target.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum TargetSizedIntegerType {
    /// The signed machine-sized integer type.
    #[semantic(tag = 1)]
    Isize,
    /// The unsigned machine-sized integer type.
    #[semantic(tag = 2)]
    Usize,
}

/// A host-independent arbitrary-width normalized integer constant.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct IntegerConstant {
    sign: IntegerSign,
    magnitude: Arc<[u8]>,
}

impl IntegerConstant {
    /// Returns the number of significant bits in the unsigned magnitude, or zero for zero.
    pub fn magnitude_bits(&self) -> usize {
        self.magnitude.first().map_or(0, |first| {
            self.magnitude.len() * 8
                - usize::try_from(first.leading_zeros()).expect("one byte's bit count fits the host")
        })
    }

    /// Creates a nonnegative integer from an unsigned 64-bit value.
    pub fn from_u64(value: u64) -> Self {
        Self::new(IntegerSign::NonNegative, value.to_be_bytes())
    }

    /// Creates a canonical integer from a sign and big-endian unsigned magnitude.
    pub fn new(sign: IntegerSign, magnitude: impl IntoIterator<Item = u8>) -> Self {
        let magnitude: Vec<_> = magnitude.into_iter().skip_while(|byte| *byte == 0).collect();

        let sign = if magnitude.is_empty() {
            IntegerSign::NonNegative
        } else {
            sign
        };

        Self { sign, magnitude: shared_slice(magnitude) }
    }

    /// Reads a canonical sign and magnitude, rejecting leading zero bytes and negative zero.
    pub(super) fn from_canonical(
        negative: bool,
        magnitude: Arc<[u8]>,
    ) -> Result<Self, bray_diagnostics::DiagnosticSemanticValueDefect> {
        match magnitude.first() {
            Some(0) => return Err(bray_diagnostics::DiagnosticSemanticValueDefect::IntegerLeadingZero),
            None if negative => return Err(bray_diagnostics::DiagnosticSemanticValueDefect::IntegerNegativeZero),
            Some(_) | None => {}
        }

        Ok(Self {
            sign: if negative {
                IntegerSign::Negative
            } else {
                IntegerSign::NonNegative
            },
            magnitude,
        })
    }

    /// Returns the exact additive inverse, preserving canonical zero.
    pub fn negated(&self) -> Self {
        let sign = if self.is_zero() || self.sign == IntegerSign::Negative {
            IntegerSign::NonNegative
        } else {
            IntegerSign::Negative
        };

        Self { sign, magnitude: Arc::clone(&self.magnitude) }
    }

    /// Returns this integer's canonical sign.
    pub const fn sign(&self) -> IntegerSign {
        self.sign
    }

    /// Returns the canonical big-endian unsigned magnitude without leading zero bytes.
    pub fn magnitude(&self) -> &[u8] {
        &self.magnitude
    }

    /// Returns whether this integer is zero.
    pub fn is_zero(&self) -> bool {
        self.magnitude.is_empty()
    }

    /// Returns whether this integer is greater than zero.
    pub fn is_positive(&self) -> bool {
        self.sign == IntegerSign::NonNegative && !self.is_zero()
    }

    /// Converts this value to an unsigned 64-bit integer when representable.
    pub fn to_u64(&self) -> Option<u64> {
        self.to_u128().and_then(|value| u64::try_from(value).ok())
    }

    /// Converts this value to an unsigned 128-bit integer when representable.
    pub fn to_u128(&self) -> Option<u128> {
        if self.sign != IntegerSign::NonNegative {
            return None;
        }

        self.magnitude
            .iter()
            .try_fold(0_u128, |value, byte| value.checked_mul(256)?.checked_add(u128::from(*byte)))
    }
}

/// Exact selected runtime-format bits for a real constant.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum RealConstantBits {
    /// IEEE binary16 bits.
    Binary16(u16),
    /// IEEE binary32 bits.
    Binary32(u32),
    /// IEEE binary64 bits.
    Binary64(u64),
    /// IEEE binary128 bits in canonical big-endian byte order.
    Binary128([u8; 16]),
}

impl RealConstantBits {
    /// Returns the value with the other sign.
    pub fn negated(self) -> Self {
        match self {
            Self::Binary16(bits) => Self::Binary16(bits ^ (1 << 15)),
            Self::Binary32(bits) => Self::Binary32(bits ^ (1 << 31)),
            Self::Binary64(bits) => Self::Binary64(bits ^ (1 << 63)),
            Self::Binary128(mut bytes) => {
                bytes[0] ^= 1 << 7;

                Self::Binary128(bytes)
            }
        }
    }

    /// Returns the bits in big-endian byte order. Their length identifies the format.
    pub fn to_be_bytes(self) -> Vec<u8> {
        match self {
            Self::Binary16(bits) => bits.to_be_bytes().to_vec(),
            Self::Binary32(bits) => bits.to_be_bytes().to_vec(),
            Self::Binary64(bits) => bits.to_be_bytes().to_vec(),
            Self::Binary128(bits) => bits.to_vec(),
        }
    }

    /// Reads bits that [`Self::to_be_bytes`] wrote.
    pub(super) fn from_be_bytes(bytes: &[u8]) -> Option<Self> {
        if let Ok(bits) = bytes.try_into() {
            Some(Self::Binary16(u16::from_be_bytes(bits)))
        } else if let Ok(bits) = bytes.try_into() {
            Some(Self::Binary32(u32::from_be_bytes(bits)))
        } else if let Ok(bits) = bytes.try_into() {
            Some(Self::Binary64(u64::from_be_bytes(bits)))
        } else {
            bytes.try_into().ok().map(Self::Binary128)
        }
    }

    /// Encodes raw IEEE bits for the selected real representation, rejecting excess bits.
    pub fn from_bits(role: bray_compiler_known::RepresentationRole, bits: u128) -> Option<Self> {
        use bray_compiler_known::RepresentationRole;

        match role {
            RepresentationRole::ScalarR16 => u16::try_from(bits).ok().map(Self::Binary16),
            RepresentationRole::ScalarR32 => u32::try_from(bits).ok().map(Self::Binary32),
            RepresentationRole::ScalarR64 => u64::try_from(bits).ok().map(Self::Binary64),
            RepresentationRole::ScalarR128 => Some(Self::Binary128(bits.to_be_bytes())),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{IntegerConstant, IntegerSign};

    #[test]
    fn integer_constants_normalize_leading_zeroes_and_negative_zero() {
        let zero = IntegerConstant::new(IntegerSign::Negative, [0, 0]);

        let positive = IntegerConstant::new(IntegerSign::NonNegative, [0, 0, 5]);

        assert_eq!(zero.sign(), IntegerSign::NonNegative);
        assert!(zero.is_zero());

        assert_eq!(positive.magnitude(), &[5]);
        assert_eq!(zero.negated(), zero);
        assert_eq!(positive.negated().negated(), positive);
        assert_eq!(positive.negated().sign(), IntegerSign::Negative);
    }

    #[test]
    fn integer_constants_convert_to_u64_only_when_representable() {
        let maximum = IntegerConstant::new(IntegerSign::NonNegative, [0xff; 8]);
        let overflow = IntegerConstant::new(IntegerSign::NonNegative, [1, 0, 0, 0, 0, 0, 0, 0, 0]);
        let maximum_u128 = IntegerConstant::new(IntegerSign::NonNegative, [0xff; 16]);

        let overflow_u128 =
            IntegerConstant::new(IntegerSign::NonNegative, [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);

        let negative = IntegerConstant::new(IntegerSign::Negative, [1]);

        assert_eq!(maximum.to_u64(), Some(u64::MAX));
        assert_eq!(overflow.to_u64(), None);
        assert_eq!(maximum_u128.to_u128(), Some(u128::MAX));
        assert_eq!(overflow_u128.to_u128(), None);
        assert_eq!(negative.to_u64(), None);
        assert_eq!(negative.to_u128(), None);
    }

    #[test]
    fn integer_constants_construct_from_unsigned_values() {
        assert!(IntegerConstant::from_u64(0).magnitude().is_empty());
        assert_eq!(IntegerConstant::from_u64(256).magnitude(), [1, 0]);
    }
}
