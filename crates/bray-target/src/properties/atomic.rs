use std::num::NonZeroU64;

const ATOMIC_REPRESENTATION_COUNT: usize = 6;

/// A target atomic representation understood independently of source signedness.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum TargetAtomicRepresentation {
    /// An 8-bit integer or Boolean representation.
    U8,
    /// A 16-bit integer representation.
    U16,
    /// A 32-bit integer representation.
    U32,
    /// A 64-bit integer representation.
    U64,
    /// A 128-bit integer representation.
    U128,
    /// A raw-pointer representation.
    Pointer,
}

impl TargetAtomicRepresentation {
    /// Every atomic representation in stable language order.
    pub const ALL: [Self; ATOMIC_REPRESENTATION_COUNT] = [
        Self::U8,
        Self::U16,
        Self::U32,
        Self::U64,
        Self::U128,
        Self::Pointer,
    ];

    /// Returns the integer atomic representation for one exact plain-storage size.
    pub const fn for_storage_size(size_bytes: u64) -> Option<Self> {
        match size_bytes {
            1 => Some(Self::U8),
            2 => Some(Self::U16),
            4 => Some(Self::U32),
            8 => Some(Self::U64),
            16 => Some(Self::U128),
            _ => None,
        }
    }

    /// Returns the stable target-property spelling for this representation.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::U8 => "u8",
            Self::U16 => "u16",
            Self::U32 => "u32",
            Self::U64 => "u64",
            Self::U128 => "u128",
            Self::Pointer => "pointer",
        }
    }

    const fn index(self) -> usize {
        match self {
            Self::U8 => 0,
            Self::U16 => 1,
            Self::U32 => 2,
            Self::U64 => 3,
            Self::U128 => 4,
            Self::Pointer => 5,
        }
    }
}

/// Availability and guarantees for one atomic representation.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct TargetAtomicRepresentationSupport {
    is_available: bool,
    required_alignment: NonZeroU64,
    always_lock_free: bool,
    wait_notify: bool,
    cross_process: bool,
}

impl TargetAtomicRepresentationSupport {
    /// Creates the properties of a representation that the target can read, write and replace in one atomic step.
    pub const fn available(
        required_alignment: NonZeroU64,
        always_lock_free: bool,
        wait_notify: bool,
        cross_process: bool,
    ) -> Self {
        assert!(required_alignment.is_power_of_two(), "an atomic alignment is a power of two");

        Self {
            is_available: true,
            required_alignment,
            always_lock_free,
            wait_notify,
            cross_process,
        }
    }

    /// Creates an unavailable representation with its natural alignment.
    pub const fn unavailable(required_alignment: NonZeroU64) -> Self {
        Self {
            is_available: false,
            required_alignment,
            always_lock_free: false,
            wait_notify: false,
            cross_process: false,
        }
    }

    /// Returns whether the target has atomic operations for the representation.
    pub const fn is_available(self) -> bool {
        self.is_available
    }

    /// Returns the alignment required for protected atomic storage.
    pub const fn required_alignment(self) -> NonZeroU64 {
        self.required_alignment
    }

    /// Returns whether every available operation is natively lock-free.
    pub const fn always_lock_free(self) -> bool {
        self.always_lock_free
    }

    /// Returns whether wait and notification are available.
    pub const fn wait_notify(self) -> bool {
        self.wait_notify
    }

    /// Returns whether operations may address shared cross-process storage.
    pub const fn cross_process(self) -> bool {
        self.cross_process
    }
}

/// Atomic representation and operation properties for one target.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct TargetAtomicSupport {
    representations: [TargetAtomicRepresentationSupport; ATOMIC_REPRESENTATION_COUNT],
}

impl TargetAtomicSupport {
    /// Creates complete per-representation target properties.
    pub const fn new(
        u8: TargetAtomicRepresentationSupport,
        u16: TargetAtomicRepresentationSupport,
        u32: TargetAtomicRepresentationSupport,
        u64: TargetAtomicRepresentationSupport,
        u128: TargetAtomicRepresentationSupport,
        pointer: TargetAtomicRepresentationSupport,
    ) -> Self {
        Self {
            representations: [u8, u16, u32, u64, u128, pointer],
        }
    }

    /// Returns whether any atomic representation is available.
    pub const fn any(self) -> bool {
        self.u8() || self.u16() || self.u32() || self.u64() || self.u128() || self.pointer()
    }

    /// Returns properties for one representation.
    pub const fn representation(self, representation: TargetAtomicRepresentation) -> TargetAtomicRepresentationSupport {
        self.representations[representation.index()]
    }

    /// Returns whether atomic `u8` operations are available.
    pub const fn u8(self) -> bool {
        self.representation(TargetAtomicRepresentation::U8).is_available()
    }

    /// Returns whether atomic `u16` operations are available.
    pub const fn u16(self) -> bool {
        self.representation(TargetAtomicRepresentation::U16).is_available()
    }

    /// Returns whether atomic `u32` operations are available.
    pub const fn u32(self) -> bool {
        self.representation(TargetAtomicRepresentation::U32).is_available()
    }

    /// Returns whether atomic `u64` operations are available.
    pub const fn u64(self) -> bool {
        self.representation(TargetAtomicRepresentation::U64).is_available()
    }

    /// Returns whether atomic `u128` operations are available.
    pub const fn u128(self) -> bool {
        self.representation(TargetAtomicRepresentation::U128).is_available()
    }

    /// Returns whether atomic pointer operations are available.
    pub const fn pointer(self) -> bool {
        self.representation(TargetAtomicRepresentation::Pointer).is_available()
    }
}

impl Default for TargetAtomicSupport {
    fn default() -> Self {
        Self::new(
            unavailable(1),
            unavailable(2),
            unavailable(4),
            unavailable(8),
            unavailable(16),
            unavailable(8),
        )
    }
}

const fn unavailable(alignment: u64) -> TargetAtomicRepresentationSupport {
    let Some(alignment) = NonZeroU64::new(alignment) else {
        panic!("atomic alignment must be nonzero");
    };

    TargetAtomicRepresentationSupport::unavailable(alignment)
}

#[cfg(test)]
mod tests {
    use super::TargetAtomicRepresentation;

    #[test]
    fn plain_storage_sizes_map_only_to_supported_integer_representations() {
        assert_eq!(
            TargetAtomicRepresentation::for_storage_size(4),
            Some(TargetAtomicRepresentation::U32)
        );

        assert_eq!(TargetAtomicRepresentation::for_storage_size(3), None);
        assert_eq!(TargetAtomicRepresentation::for_storage_size(0), None);
    }
}
