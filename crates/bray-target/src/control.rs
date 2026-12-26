use crate::{BuildTarget, NativeTarget, TargetArchitecture, TargetCpu, TargetProfile};

/// Validated option bits controlling one trusted inline-assembly operation.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct InlineAssemblyOptions {
    bits: u64,
}

impl InlineAssemblyOptions {
    const PURE: u64 = 1;
    const ALIGNED_STACK: u64 = 1 << 1;
    const INTEL_DIALECT: u64 = 1 << 2;
    const MAY_UNWIND: u64 = 1 << 3;
    const SUPPORTED: u64 = Self::PURE | Self::ALIGNED_STACK | Self::INTEL_DIALECT | Self::MAY_UNWIND;

    /// Validates and retains a complete inline-assembly option bit set.
    ///
    /// On failure the error holds the value, with the bits that name no option.
    pub const fn try_new(bits: u64) -> Result<Self, InlineAssemblyUnknownOptions> {
        if bits & !Self::SUPPORTED == 0 {
            Ok(Self { bits })
        } else {
            Err(InlineAssemblyUnknownOptions { value: bits })
        }
    }

    /// Returns whether the assembly has no effects outside its typed output.
    pub const fn pure(self) -> bool {
        self.bits & Self::PURE != 0
    }

    /// Returns whether the assembly requires stack realignment.
    pub const fn aligned_stack(self) -> bool {
        self.bits & Self::ALIGNED_STACK != 0
    }

    /// Returns whether the assembly uses Intel syntax.
    pub const fn intel_dialect(self) -> bool {
        self.bits & Self::INTEL_DIALECT != 0
    }

    /// Returns whether the assembly may unwind through its caller.
    pub const fn may_unwind(self) -> bool {
        self.bits & Self::MAY_UNWIND != 0
    }
}

/// An inline-assembly option value with bits that name no option.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct InlineAssemblyUnknownOptions {
    value: u64,
}

impl InlineAssemblyUnknownOptions {
    /// Returns the whole rejected option value.
    pub const fn value(self) -> u64 {
        self.value
    }

    /// Returns the nonzero set of bits that name no option.
    pub const fn unknown_bits(self) -> u64 {
        self.value & !InlineAssemblyOptions::SUPPORTED
    }
}

/// Target instruction, register, feature, and inline-assembly properties.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct TargetControlSupport {
    architecture: TargetArchitecture,
    cpu: TargetCpu,
    native_target: Option<NativeTarget>,
}

impl TargetControlSupport {
    /// Returns the complete target-control properties for one machine architecture.
    pub const fn for_architecture(architecture: TargetArchitecture) -> Self {
        Self {
            architecture,
            cpu: TargetCpu::oldest(architecture),
            native_target: None,
        }
    }

    /// Returns the complete target-control properties for one exact target profile.
    pub fn for_profile(profile: &TargetProfile) -> Self {
        Self {
            architecture: profile.machine().architecture(),
            cpu: profile.cpu(),
            native_target: BuildTarget::for_profile(profile).map(BuildTarget::native),
        }
    }

    /// Returns the instruction-set spelling accepted by target-gated code.
    pub const fn instruction_set(self) -> &'static str {
        self.architecture.as_str()
    }

    /// Returns whether trusted inline assembly is available.
    pub const fn inline_assembly(self) -> bool {
        !matches!(self.architecture, TargetArchitecture::Wasm32 | TargetArchitecture::Wasm64)
    }

    /// Returns whether LLVM's Intel assembly dialect is valid for this target.
    pub const fn intel_assembly_dialect(self) -> bool {
        matches!(self.architecture, TargetArchitecture::X86 | TargetArchitecture::X86_64)
    }

    /// Returns the oldest CPU of the native target that has a property.
    pub fn oldest_cpu_with(self, has_property: impl Fn(Self) -> bool) -> Option<TargetCpu> {
        self.native_target?
            .cpus()
            .iter()
            .copied()
            .find(|cpu| has_property(Self { cpu: *cpu, ..self }))
    }

    /// Returns whether a target instruction feature is guaranteed by the profile.
    pub fn supports_feature(self, feature: &str) -> bool {
        architecture_features(self.architecture).contains(&feature) || self.cpu.adds_feature(feature)
    }

    /// Returns whether the name identifies one exact physical register that an operand can select.
    pub fn supports_physical_register(self, register: &str) -> bool {
        architecture_registers(self.architecture).contains(&register)
            || (self.supports_feature("avx512f") && AVX512_XMM_REGISTERS.contains(&register))
    }

    /// Returns whether assembly on this target can declare the named clobber.
    pub fn supports_clobber(self, clobber: &str) -> bool {
        match clobber {
            "memory" => true,
            "cc" => self.inline_assembly(),
            "flags" | "dirflag" => self.intel_assembly_dialect(),
            "fpsr" => matches!(
                self.architecture,
                TargetArchitecture::X86
                    | TargetArchitecture::X86_64
                    | TargetArchitecture::Arm
                    | TargetArchitecture::Aarch64
                    | TargetArchitecture::PowerPc64
            ),
            _ => {
                self.supports_physical_register(clobber)
                    || (self.supports_feature("avx") && AVX_REGISTERS.contains(&clobber))
                    || (self.supports_feature("avx512f")
                        && (AVX512_REGISTERS.contains(&clobber) || AVX512_MASK_REGISTERS.contains(&clobber)))
            }
        }
    }

    /// Returns the LLVM constraint spelling for one target register class.
    pub fn register_constraint(self, register_class: &str) -> Option<&'static str> {
        let constraint = match self.architecture {
            TargetArchitecture::X86 | TargetArchitecture::X86_64 => match register_class {
                "reg" => "r",
                "reg_byte" => "q",
                "xmm" if self.supports_feature("sse") => "x",
                "ymm" if self.supports_feature("avx") => "x",
                "zmm" if self.supports_feature("avx512f") => "x",
                _ => return None,
            },
            TargetArchitecture::Arm => match register_class {
                "reg" => "r",
                "sreg" | "dreg" | "qreg" => "w",
                _ => return None,
            },
            TargetArchitecture::Aarch64 => match register_class {
                "reg" => "r",
                "vreg" => "w",
                _ => return None,
            },
            TargetArchitecture::Riscv32 | TargetArchitecture::Riscv64 => match register_class {
                "reg" => "r",
                "freg" => "f",
                _ => return None,
            },
            TargetArchitecture::PowerPc64 => match register_class {
                "reg" => "r",
                "freg" => "f",
                "vreg" => "v",
                _ => return None,
            },
            TargetArchitecture::Wasm32 | TargetArchitecture::Wasm64 => return None,
        };

        Some(constraint)
    }

    /// Returns whether the target accepts a named assembly ABI clobber set.
    pub fn supports_clobber_abi(self, abi: &str) -> bool {
        self.native_target.is_some() && (abi == "C" || abi == "system")
    }

    /// Returns the exact caller-saved register set for a supported assembly ABI.
    pub fn abi_clobbers(self, abi: &str) -> Option<impl Iterator<Item = &'static str>> {
        if !self.supports_clobber_abi(abi) {
            return None;
        }

        let native_target = self.native_target?;

        let registers: &[_] = match native_target {
            NativeTarget::X86_64LinuxGnu | NativeTarget::X86_64MacOs => &[
                "rax", "rcx", "rdx", "rsi", "rdi", "r8", "r9", "r10", "r11", "xmm0", "xmm1", "xmm2", "xmm3", "xmm4",
                "xmm5", "xmm6", "xmm7", "xmm8", "xmm9", "xmm10", "xmm11", "xmm12", "xmm13", "xmm14", "xmm15",
            ],
            NativeTarget::X86_64WindowsMsvc => &[
                "rax", "rcx", "rdx", "r8", "r9", "r10", "r11", "xmm0", "xmm1", "xmm2", "xmm3", "xmm4", "xmm5",
            ],
            NativeTarget::Aarch64LinuxGnu | NativeTarget::Aarch64WindowsMsvc | NativeTarget::Aarch64MacOs => &[
                "x0", "x1", "x2", "x3", "x4", "x5", "x6", "x7", "x8", "x9", "x10", "x11", "x12", "x13", "x14", "x15",
                "x16", "x17", "x30", "v0", "v1", "v2", "v3", "v4", "v5", "v6", "v7", "v16", "v17", "v18", "v19", "v20",
                "v21", "v22", "v23", "v24", "v25", "v26", "v27", "v28", "v29", "v30", "v31",
            ],
        };

        // Windows preserves only the lower halves of these registers across a call.
        let avx: &[_] = if native_target == NativeTarget::X86_64WindowsMsvc && self.supports_feature("avx") {
            &AVX_REGISTERS[6..]
        } else {
            &[]
        };

        let avx512: [&[_]; 2] = if self.supports_feature("avx512f") {
            [
                &AVX512_REGISTERS[..AVX512_ONLY_REGISTER_COUNT],
                &AVX512_MASK_REGISTERS,
            ]
        } else {
            [&[], &[]]
        };

        Some([registers, avx].into_iter().chain(avx512).flatten().copied())
    }
}

/// The 32-byte registers, in number order.
const AVX_REGISTERS: [&str; 16] = [
    "ymm0", "ymm1", "ymm2", "ymm3", "ymm4", "ymm5", "ymm6", "ymm7", "ymm8", "ymm9", "ymm10", "ymm11", "ymm12", "ymm13",
    "ymm14", "ymm15",
];

/// The 128-bit registers that only AVX-512 names.
const AVX512_XMM_REGISTERS: [&str; 16] = [
    "xmm16", "xmm17", "xmm18", "xmm19", "xmm20", "xmm21", "xmm22", "xmm23", "xmm24", "xmm25", "xmm26", "xmm27",
    "xmm28", "xmm29", "xmm30", "xmm31",
];

/// The wider registers that only AVX-512 names. The first ones do not overlap a register of an older CPU.
const AVX512_REGISTERS: [&str; 48] = [
    "zmm16", "zmm17", "zmm18", "zmm19", "zmm20", "zmm21", "zmm22", "zmm23", "zmm24", "zmm25", "zmm26", "zmm27",
    "zmm28", "zmm29", "zmm30", "zmm31", "ymm16", "ymm17", "ymm18", "ymm19", "ymm20", "ymm21", "ymm22", "ymm23",
    "ymm24", "ymm25", "ymm26", "ymm27", "ymm28", "ymm29", "ymm30", "ymm31", "zmm0", "zmm1", "zmm2", "zmm3", "zmm4",
    "zmm5", "zmm6", "zmm7", "zmm8", "zmm9", "zmm10", "zmm11", "zmm12", "zmm13", "zmm14", "zmm15",
];

/// How many of [`AVX512_REGISTERS`] cover every register that no older CPU has.
const AVX512_ONLY_REGISTER_COUNT: usize = 16;

/// Registers that hold no operand value, so assembly can only declare them as clobbers.
const AVX512_MASK_REGISTERS: [&str; 8] = ["k0", "k1", "k2", "k3", "k4", "k5", "k6", "k7"];

/// Returns the features of every CPU of the architecture.
const fn architecture_features(architecture: TargetArchitecture) -> &'static [&'static str] {
    match architecture {
        TargetArchitecture::X86 => &["x87"],
        TargetArchitecture::X86_64 => &["cmov", "cx8", "fxsr", "mmx", "sse", "sse2", "x87"],
        TargetArchitecture::Arm => &[],
        TargetArchitecture::Aarch64 => &["fp-armv8", "neon"],
        TargetArchitecture::Riscv32 | TargetArchitecture::Riscv64 => &["i"],
        TargetArchitecture::PowerPc64 => &[],
        TargetArchitecture::Wasm32 | TargetArchitecture::Wasm64 => &[],
    }
}

const fn architecture_registers(architecture: TargetArchitecture) -> &'static [&'static str] {
    match architecture {
        TargetArchitecture::X86 => &["eax", "ebx", "ecx", "edx", "esi", "edi"],
        TargetArchitecture::X86_64 => &[
            "rax", "rbx", "rcx", "rdx", "rsi", "rdi", "r8", "r9", "r10", "r11", "r12", "r13", "r14", "r15", "xmm0",
            "xmm1", "xmm2", "xmm3", "xmm4", "xmm5", "xmm6", "xmm7", "xmm8", "xmm9", "xmm10", "xmm11", "xmm12", "xmm13",
            "xmm14", "xmm15",
        ],
        TargetArchitecture::Arm => &[
            "r0", "r1", "r2", "r3", "r4", "r5", "r6", "r7", "r8", "r9", "r10", "r11", "r12", "lr",
        ],
        TargetArchitecture::Aarch64 => &[
            "x0", "x1", "x2", "x3", "x4", "x5", "x6", "x7", "x8", "x9", "x10", "x11", "x12", "x13", "x14", "x15",
            "x16", "x17", "x19", "x20", "x21", "x22", "x23", "x24", "x25", "x26", "x27", "x28", "x29", "x30", "v0",
            "v1", "v2", "v3", "v4", "v5", "v6", "v7", "v8", "v9", "v10", "v11", "v12", "v13", "v14", "v15", "v16",
            "v17", "v18", "v19", "v20", "v21", "v22", "v23", "v24", "v25", "v26", "v27", "v28", "v29", "v30", "v31",
        ],
        TargetArchitecture::Riscv32 | TargetArchitecture::Riscv64 => &[
            "x1", "x3", "x4", "x5", "x6", "x7", "x8", "x9", "x10", "x11", "x12", "x13", "x14", "x15", "x16", "x17",
            "x18", "x19", "x20", "x21", "x22", "x23", "x24", "x25", "x26", "x27", "x28", "x29", "x30", "x31",
        ],
        TargetArchitecture::PowerPc64 => &[
            "r0", "r1", "r2", "r3", "r4", "r5", "r6", "r7", "r8", "r9", "r10", "r11", "r12", "r13", "r14", "r15",
            "r16", "r17", "r18", "r19", "r20", "r21", "r22", "r23", "r24", "r25", "r26", "r27", "r28", "r29", "r30",
            "r31",
        ],
        TargetArchitecture::Wasm32 | TargetArchitecture::Wasm64 => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::{InlineAssemblyOptions, TargetControlSupport};
    use crate::{BuildTarget, NativeTarget, TargetArchitecture, TargetCpu};

    #[test]
    fn profiles_publish_exact_architecture_control_properties() {
        let x86_profile = NativeTarget::X86_64WindowsMsvc.profile();
        let x86 = TargetControlSupport::for_profile(&x86_profile);
        let wasm = TargetControlSupport::for_architecture(TargetArchitecture::Wasm32);

        assert!(x86.inline_assembly());
        assert!(x86.intel_assembly_dialect());
        assert!(x86.supports_feature("sse2"));
        assert!(!x86.supports_physical_register("reg"));
        assert!(x86.supports_physical_register("rax"));
        assert!(x86.supports_clobber("dirflag"));
        assert_eq!(x86.register_constraint("reg"), Some("r"));
        assert!(x86.supports_clobber_abi("system"));

        assert_eq!(
            abi_clobbers(x86),
            [
                "rax", "rcx", "rdx", "r8", "r9", "r10", "r11", "xmm0", "xmm1", "xmm2", "xmm3", "xmm4", "xmm5",
            ]
        );

        let system_v_profile = NativeTarget::X86_64LinuxGnu.profile();
        let system_v = TargetControlSupport::for_profile(&system_v_profile);

        assert!(abi_clobbers(system_v).contains(&"rsi"));
        assert!(abi_clobbers(system_v).contains(&"xmm15"));

        assert!(!TargetControlSupport::for_architecture(TargetArchitecture::X86_64).supports_clobber_abi("C"));

        assert!(!wasm.inline_assembly());
        assert!(!wasm.intel_assembly_dialect());
        assert!(!wasm.supports_clobber("cc"));
    }

    #[test]
    fn newer_cpus_add_their_registers() {
        let control = |native, cpu| {
            let target = BuildTarget::try_new(native, cpu).expect("x86 CPUs must be selectable");

            TargetControlSupport::for_profile(&target.profile())
        };

        let windows = NativeTarget::X86_64WindowsMsvc;
        let linux = NativeTarget::X86_64LinuxGnu;
        let oldest = control(linux, TargetCpu::X86_64);
        let avx = control(linux, TargetCpu::X86_64V3);
        let avx512 = control(linux, TargetCpu::X86_64V4);

        assert_eq!(oldest.register_constraint("ymm"), None);
        assert_eq!(avx.register_constraint("ymm"), Some("x"));
        assert_eq!(avx.register_constraint("zmm"), None);
        assert_eq!(avx512.register_constraint("zmm"), Some("x"));

        assert!(!oldest.supports_clobber("ymm0"));
        assert!(avx.supports_clobber("ymm0"));
        assert!(!avx512.supports_physical_register("ymm0"));
        assert!(!avx512.supports_physical_register("zmm0"));
        assert!(!avx.supports_physical_register("xmm16"));
        assert!(avx512.supports_physical_register("xmm16"));
        assert!(!avx.supports_clobber("ymm16"));
        assert!(avx512.supports_clobber("ymm16"));
        assert!(!avx.supports_clobber("k1"));
        assert!(avx512.supports_clobber("k1"));
        assert!(!avx512.supports_physical_register("k1"));

        assert_eq!(abi_clobbers(avx), abi_clobbers(oldest));

        // Windows keeps xmm6 to xmm15 across calls, but not the upper halves of ymm6 to ymm15.
        assert!(!abi_clobbers(control(windows, TargetCpu::X86_64V2)).contains(&"ymm6"));
        assert!(abi_clobbers(control(windows, TargetCpu::X86_64V3)).contains(&"ymm6"));
        assert!(!abi_clobbers(control(windows, TargetCpu::X86_64V3)).contains(&"ymm5"));

        for native in [linux, windows] {
            let registers = abi_clobbers(control(native, TargetCpu::X86_64V4));

            assert!(registers.contains(&"zmm16"));
            assert!(registers.contains(&"zmm31"));
            assert!(registers.contains(&"k7"));
            assert!(!registers.contains(&"zmm15"));
        }
    }

    fn abi_clobbers(control: TargetControlSupport) -> Vec<&'static str> {
        control
            .abi_clobbers("C")
            .expect("native targets must define the C ABI")
            .collect()
    }

    #[test]
    fn inline_assembly_options_reject_unknown_bits() {
        let options =
            InlineAssemblyOptions::try_new(0b1111).expect("all declared inline assembly options must be valid");

        assert!(options.pure());
        assert!(options.aligned_stack());
        assert!(options.intel_dialect());
        assert!(options.may_unwind());

        assert_eq!(
            InlineAssemblyOptions::try_new(0b11_0001).map_err(|unknown| (unknown.value(), unknown.unknown_bits())),
            Err((0b11_0001, 0b11_0000))
        );
    }
}
