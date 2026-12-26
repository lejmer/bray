use std::num::{NonZeroU16, NonZeroU64};

use crate::CodegenTarget;

/// The type of the scalar that holds a bit pattern.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum CodegenPatternScalar {
    /// A pointer.
    Pointer,
    /// The byte of a Boolean.
    Boolean,
    /// An integer with this many bits.
    Integer(NonZeroU16),
}

/// A bit pattern of one scalar in the representation of a type.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CodegenBitPattern {
    scalar: CodegenPatternScalar,
    offset_bytes: u64,
    value: u64,
}

impl CodegenBitPattern {
    /// Returns the type of the scalar.
    pub const fn scalar(self) -> CodegenPatternScalar {
        self.scalar
    }

    /// Returns the byte offset of the scalar from the start of the value.
    pub const fn offset_bytes(self) -> u64 {
        self.offset_bytes
    }

    /// Returns the bits of the scalar as an unsigned integer.
    pub const fn value(self) -> u64 {
        self.value
    }

    /// Returns how many bytes the scalar takes on a target.
    pub fn size_bytes(self, target: &CodegenTarget) -> u8 {
        let bits = match self.scalar {
            CodegenPatternScalar::Pointer => target.machine().pointer_width_bits().get(),
            CodegenPatternScalar::Boolean => 8,
            CodegenPatternScalar::Integer(width) => width.get(),
        };

        u8::try_from(bits.div_ceil(8)).expect("a bit pattern has at most 64 bits")
    }
}

/// Consecutive bit patterns of one scalar in the representation of a type that no initialized value of the type has.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CodegenUnusedPatterns {
    first: CodegenBitPattern,
    count: NonZeroU64,
}

impl CodegenUnusedPatterns {
    /// The null pointer, for a pointer that always has an address.
    pub const NULL: Self = Self {
        first: CodegenBitPattern {
            scalar: CodegenPatternScalar::Pointer,
            offset_bytes: 0,
            value: 0,
        },
        count: NonZeroU64::MIN,
    };

    /// Every value of a Boolean's byte that is neither `false` nor `true`.
    pub const NEITHER_BOOLEAN: Self = Self {
        first: CodegenBitPattern {
            scalar: CodegenPatternScalar::Boolean,
            offset_bytes: 0,
            value: 2,
        },
        count: NonZeroU64::new(254).expect("a byte has more than two values"),
    };

    /// Returns the values of an integer that are above `last`. An integer that is wider than 64 bits offers none.
    pub fn above(last: u64, width: NonZeroU16) -> Option<Self> {
        let maximum = u64::MAX >> 64_u16.checked_sub(width.get())?;

        Some(Self {
            count: NonZeroU64::new(maximum.checked_sub(last)?)?,
            first: CodegenBitPattern {
                scalar: CodegenPatternScalar::Integer(width),
                offset_bytes: 0,
                value: last + 1,
            },
        })
    }

    /// Returns how many patterns there are.
    pub const fn count(self) -> NonZeroU64 {
        self.count
    }

    /// Returns the same patterns of a value that starts `offset_bytes` inside another one.
    #[must_use]
    pub const fn inside(mut self, offset_bytes: u64) -> Self {
        self.first.offset_bytes += offset_bytes;

        self
    }

    /// Returns the first pattern and the ones that are left without it.
    pub fn split_first(self) -> (CodegenBitPattern, Option<Self>) {
        let rest = NonZeroU64::new(self.count.get() - 1).map(|count| Self {
            first: CodegenBitPattern { value: self.first.value + 1, ..self.first },
            count,
        });

        (self.first, rest)
    }
}

#[cfg(test)]
mod tests {
    use super::{CodegenPatternScalar, CodegenUnusedPatterns};
    use std::num::NonZeroU16;

    #[test]
    fn an_integer_offers_the_values_above_its_last_one() {
        let byte = NonZeroU16::new(8).expect("a byte has bits");
        let patterns = CodegenUnusedPatterns::above(253, byte).expect("a byte has values above 253");

        let (first, rest) = patterns.inside(16).split_first();

        let (second, rest) = rest.expect("a byte has two values above 253").split_first();

        assert_eq!((first.offset_bytes(), first.value()), (16, 254));
        assert_eq!((second.offset_bytes(), second.value()), (16, 255));
        assert_eq!(second.scalar(), CodegenPatternScalar::Integer(byte));
        assert_eq!(rest, None);
    }

    #[test]
    fn an_integer_without_free_values_offers_none() {
        let word = NonZeroU16::new(64).expect("a word has bits");
        let wide = NonZeroU16::new(128).expect("a wide integer has bits");

        assert_eq!(CodegenUnusedPatterns::above(u64::MAX, word), None);
        assert_eq!(CodegenUnusedPatterns::above(0, wide), None);
    }
}
