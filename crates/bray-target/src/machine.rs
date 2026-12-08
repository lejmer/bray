use std::num::{NonZeroU16, NonZeroU32};

/// Processor architecture understood across backend-neutral native-output phases.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum TargetArchitecture {
    /// 32-bit x86.
    X86,
    /// 64-bit x86.
    X86_64,
    /// 32-bit Arm.
    Arm,
    /// 64-bit Arm.
    Aarch64,
    /// 32-bit RISC-V.
    Riscv32,
    /// 64-bit RISC-V.
    Riscv64,
    /// 64-bit PowerPC.
    PowerPc64,
    /// 32-bit WebAssembly.
    Wasm32,
    /// 64-bit WebAssembly.
    Wasm64,
}

impl TargetArchitecture {
    /// Returns the language-defined architecture spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::X86 => "x86",
            Self::X86_64 => "x86_64",
            Self::Arm => "arm",
            Self::Aarch64 => "aarch64",
            Self::Riscv32 => "riscv32",
            Self::Riscv64 => "riscv64",
            Self::PowerPc64 => "powerpc64",
            Self::Wasm32 => "wasm32",
            Self::Wasm64 => "wasm64",
        }
    }
}

/// Object format produced for one target platform.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ObjectFormat {
    /// Common Object File Format used by Windows targets.
    Coff,
    /// Executable and Linkable Format used by many Unix targets.
    Elf,
    /// Mach object format used by Apple targets.
    MachO,
    /// WebAssembly binary module format.
    WebAssembly,
    /// Extended Common Object File Format.
    Xcoff,
}

impl ObjectFormat {
    /// Returns the stable object-format spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Coff => "coff",
            Self::Elf => "elf",
            Self::MachO => "macho",
            Self::WebAssembly => "webassembly",
            Self::Xcoff => "xcoff",
        }
    }
}

/// Byte order used by a target machine.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Endianness {
    /// Least-significant byte first.
    Little,
    /// Most-significant byte first.
    Big,
}

/// Relocation policy used when producing or linking machine code.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum RelocationModel {
    /// Toolchain-selected target default.
    Default,
    /// Statically addressed code.
    Static,
    /// Position-independent code.
    PositionIndependent,
    /// Dynamic code without position-independent data.
    DynamicNoPic,
}

/// Addressing range policy used when producing or linking machine code.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum CodeModel {
    /// Toolchain-selected target default.
    Default,
    /// Smallest addressing range supported by the target.
    Tiny,
    /// Small addressing range.
    Small,
    /// Medium addressing range.
    Medium,
    /// Large addressing range.
    Large,
    /// Kernel-oriented addressing range.
    Kernel,
}

/// Why machine properties are not valid.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TargetMachinePropertiesError {
    /// The pointer width is not a whole number of bytes.
    PointerWidthNotWholeBytes,
    /// The pointer alignment is not a power of two.
    PointerAlignmentNotPowerOfTwo,
    /// The stack alignment is not a power of two.
    StackAlignmentNotPowerOfTwo,
}

/// Validated machine representation properties shared by backend-neutral compiler phases.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct TargetMachineProperties {
    architecture: TargetArchitecture,
    object_format: ObjectFormat,
    endianness: Endianness,
    pointer_width_bits: NonZeroU16,
    pointer_alignment_bytes: NonZeroU32,
    stack_alignment_bytes: NonZeroU32,
}

impl TargetMachineProperties {
    /// Creates machine properties when pointer and alignment values are valid.
    pub const fn try_new(
        architecture: TargetArchitecture,
        object_format: ObjectFormat,
        endianness: Endianness,
        pointer_width_bits: NonZeroU16,
        pointer_alignment_bytes: NonZeroU32,
        stack_alignment_bytes: NonZeroU32,
    ) -> Result<Self, TargetMachinePropertiesError> {
        if !pointer_width_bits.get().is_multiple_of(8) {
            return Err(TargetMachinePropertiesError::PointerWidthNotWholeBytes);
        }

        if !pointer_alignment_bytes.is_power_of_two() {
            return Err(TargetMachinePropertiesError::PointerAlignmentNotPowerOfTwo);
        }

        if !stack_alignment_bytes.is_power_of_two() {
            return Err(TargetMachinePropertiesError::StackAlignmentNotPowerOfTwo);
        }

        Ok(Self {
            architecture,
            object_format,
            endianness,
            pointer_width_bits,
            pointer_alignment_bytes,
            stack_alignment_bytes,
        })
    }

    /// Returns the target processor architecture.
    pub const fn architecture(&self) -> TargetArchitecture {
        self.architecture
    }

    /// Returns the target object format.
    pub const fn object_format(&self) -> ObjectFormat {
        self.object_format
    }

    /// Returns the target byte order.
    pub const fn endianness(&self) -> Endianness {
        self.endianness
    }

    /// Returns the target pointer width in bits.
    pub const fn pointer_width_bits(&self) -> NonZeroU16 {
        self.pointer_width_bits
    }

    /// Returns whether a nonnegative value is representable as a target-sized unsigned integer.
    pub const fn fits_usize(&self, value: u128) -> bool {
        let width = self.pointer_width_bits.get();

        width >= 128 || value < (1_u128 << width)
    }

    /// Returns the largest size in bytes or elements of one object, allocation or slice. It is the largest
    /// `isize` value, or the largest `u64` value when that is smaller.
    pub const fn size_limit(&self) -> u64 {
        match self.pointer_width_bits.get() {
            width @ 1..=64 => u64::MAX >> (65 - width),
            _ => u64::MAX,
        }
    }

    /// Returns the target pointer alignment in bytes.
    pub const fn pointer_alignment_bytes(&self) -> NonZeroU32 {
        self.pointer_alignment_bytes
    }

    /// Returns the minimum stack alignment in bytes.
    pub const fn stack_alignment_bytes(&self) -> NonZeroU32 {
        self.stack_alignment_bytes
    }
}

#[cfg(test)]
mod tests {
    use std::num::{NonZeroU16, NonZeroU32};

    use super::{Endianness, ObjectFormat, TargetArchitecture, TargetMachineProperties};

    #[test]
    fn target_usize_bounds_follow_the_pointer_width() {
        for width in [8, 32, 64, 128, 256] {
            let alignment = NonZeroU32::new(16).expect("fixture non zero u32 must be valid");

            let machine = TargetMachineProperties::try_new(
                TargetArchitecture::X86_64,
                ObjectFormat::Elf,
                Endianness::Little,
                NonZeroU16::new(width).expect("fixture non zero u16 must be valid"),
                alignment,
                alignment,
            )
            .expect("fixture target machine properties must be valid");

            assert!(machine.fits_usize(0));

            if width < 128 {
                let exclusive_bound = 1_u128 << width;

                assert!(machine.fits_usize(exclusive_bound - 1));
                assert!(!machine.fits_usize(exclusive_bound));
                assert!(!machine.fits_usize(u128::MAX));
            } else {
                assert!(machine.fits_usize(u128::MAX));
            }

            let size_limit = match width {
                8 => 127,
                32 => 2_147_483_647,
                64 => 9_223_372_036_854_775_807,
                _ => u64::MAX,
            };

            assert_eq!(machine.size_limit(), size_limit, "width={width}");
        }
    }

    #[test]
    fn machine_properties_reject_invalid_pointer_and_alignment_properties() {
        let non_byte_addressable_width = NonZeroU16::new(12).unwrap_or(NonZeroU16::MIN);
        let alignment = NonZeroU32::new(16).unwrap_or(NonZeroU32::MIN);

        assert_eq!(
            TargetMachineProperties::try_new(
                TargetArchitecture::X86_64,
                ObjectFormat::Elf,
                Endianness::Little,
                non_byte_addressable_width,
                alignment,
                alignment,
            ),
            Err(super::TargetMachinePropertiesError::PointerWidthNotWholeBytes)
        );

        let pointer_width = NonZeroU16::new(64).unwrap_or(NonZeroU16::MIN);
        let invalid_alignment = NonZeroU32::new(3).unwrap_or(NonZeroU32::MIN);

        assert_eq!(
            TargetMachineProperties::try_new(
                TargetArchitecture::X86_64,
                ObjectFormat::Elf,
                Endianness::Little,
                pointer_width,
                invalid_alignment,
                alignment,
            ),
            Err(super::TargetMachinePropertiesError::PointerAlignmentNotPowerOfTwo)
        );
    }
}
