use bray_diagnostics::{DiagnosticName, DiagnosticSnippet, DiagnosticUnavailableCpu};

use crate::{NativeTarget, TargetArchitecture, TargetIdentity, TargetProfile};

/// The oldest CPU that a compiled program has to run on.
///
/// The names are a closed list, so every host builds the same program for the same name.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum TargetCpu {
    /// Every CPU of the selected architecture.
    Generic,
    /// Every 64-bit x86 CPU.
    X86_64,
    /// 64-bit x86 CPUs with SSE4.2 and the bit-count instruction.
    X86_64V2,
    /// 64-bit x86 CPUs with AVX2.
    X86_64V3,
    /// 64-bit x86 CPUs with the common AVX-512 instructions.
    X86_64V4,
    /// Apple M1 and later.
    AppleM1,
}

impl TargetCpu {
    /// Every selectable CPU in stable order.
    pub const ALL: [Self; 6] = [
        Self::Generic,
        Self::X86_64,
        Self::X86_64V2,
        Self::X86_64V3,
        Self::X86_64V4,
        Self::AppleM1,
    ];

    /// Returns the name that manifests, commands and the backend use.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Generic => "generic",
            Self::X86_64 => "x86-64",
            Self::X86_64V2 => "x86-64-v2",
            Self::X86_64V3 => "x86-64-v3",
            Self::X86_64V4 => "x86-64-v4",
            Self::AppleM1 => "apple-m1",
        }
    }

    /// Returns the CPU with the supplied name.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|cpu| cpu.as_str() == name)
    }

    /// Returns whether this CPU runs every program built for the other one.
    pub fn runs_code_for(self, other: Self) -> bool {
        self == other || self.extends().is_some_and(|base| base.runs_code_for(other))
    }

    /// Returns the CPU that covers a whole architecture.
    pub(crate) const fn oldest(architecture: TargetArchitecture) -> Self {
        match architecture {
            TargetArchitecture::X86_64 => Self::X86_64,
            _ => Self::Generic,
        }
    }

    /// Returns whether this CPU guarantees a feature that not every CPU of its architecture has.
    pub(crate) fn adds_feature(self, feature: &str) -> bool {
        self.added_features().contains(&feature) || self.extends().is_some_and(|base| base.adds_feature(feature))
    }

    const fn extends(self) -> Option<Self> {
        match self {
            Self::Generic | Self::X86_64 => None,
            Self::X86_64V2 => Some(Self::X86_64),
            Self::X86_64V3 => Some(Self::X86_64V2),
            Self::X86_64V4 => Some(Self::X86_64V3),
            Self::AppleM1 => Some(Self::Generic),
        }
    }

    /// Returns the features beyond [`Self::extends`], by their backend names.
    const fn added_features(self) -> &'static [&'static str] {
        match self {
            Self::Generic | Self::X86_64 => &[],
            Self::X86_64V2 => &[
                "crc32", "cx16", "popcnt", "sahf", "sse3", "ssse3", "sse4.1", "sse4.2",
            ],
            Self::X86_64V3 => &[
                "avx", "avx2", "bmi", "bmi2", "f16c", "fma", "lzcnt", "movbe", "xsave",
            ],
            Self::X86_64V4 => &["avx512bw", "avx512cd", "avx512dq", "avx512f", "avx512vl"],
            Self::AppleM1 => &[
                "aes",
                "altnzcv",
                "ccdp",
                "ccidx",
                "ccpp",
                "complxnum",
                "crc",
                "dit",
                "dotprod",
                "flagm",
                "fp16fml",
                "fptoint",
                "fullfp16",
                "jsconv",
                "lse",
                "lse2",
                "pauth",
                "perfmon",
                "predres",
                "ras",
                "rcpc",
                "rcpc-immo",
                "rdm",
                "sb",
                "sha2",
                "sha3",
                "specrestrict",
                "ssbs",
            ],
        }
    }
}

/// CPUs are named by their selectable name.
impl bray_diagnostics::DiagnosticNameSource for TargetCpu {
    fn diagnostic_name(&self) -> std::borrow::Cow<'_, str> {
        std::borrow::Cow::Borrowed(self.as_str())
    }
}

/// One native target together with the oldest CPU its programs have to run on.
///
/// Two selections of the same target for different CPUs are different builds.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct BuildTarget {
    native: NativeTarget,
    cpu: TargetCpu,
}

impl BuildTarget {
    /// Selects a CPU of the native target, or returns `None` when the target has no such CPU.
    pub fn try_new(native: NativeTarget, cpu: TargetCpu) -> Option<Self> {
        native.cpus().contains(&cpu).then_some(Self { native, cpu })
    }

    /// Selects a CPU of the native target by name.
    pub fn for_cpu_name(native: NativeTarget, cpu: &str) -> Option<Self> {
        TargetCpu::from_name(cpu).and_then(|cpu| Self::try_new(native, cpu))
    }

    /// Returns the native target.
    pub const fn native(self) -> NativeTarget {
        self.native
    }

    /// Returns the selected CPU.
    pub const fn cpu(self) -> TargetCpu {
        self.cpu
    }

    /// Returns the identity of the native target, which every CPU of the target shares.
    pub fn identity(self) -> TargetIdentity {
        self.native.identity()
    }

    /// Returns the complete language-level target profile.
    pub fn profile(self) -> TargetProfile {
        self.native.base_profile().with_cpu(self.cpu)
    }

    /// Returns the selection represented by an exact target profile.
    pub fn for_profile(profile: &TargetProfile) -> Option<Self> {
        NativeTarget::for_identity(profile.identity())
            .and_then(|native| Self::try_new(native, profile.cpu()))
            .filter(|target| target.profile() == *profile)
    }
}

impl NativeTarget {
    /// Describes a CPU name that this target does not offer, together with the names that it does.
    pub fn unavailable_cpu(self, cpu: DiagnosticSnippet) -> DiagnosticUnavailableCpu {
        DiagnosticUnavailableCpu {
            cpu,
            target: DiagnosticName::of(&self),
            available: self.cpus().iter().map(DiagnosticName::of).collect(),
        }
    }
}

/// Build targets are named by their target identity, with the CPU when it is not the default.
impl bray_diagnostics::DiagnosticNameSource for BuildTarget {
    fn diagnostic_name(&self) -> std::borrow::Cow<'_, str> {
        if *self == Self::from(self.native) {
            self.native.as_str().into()
        } else {
            format!("{} ({})", self.native.as_str(), self.cpu.as_str()).into()
        }
    }
}

/// A native target without a CPU selection supports its oldest CPU.
impl From<NativeTarget> for BuildTarget {
    fn from(native: NativeTarget) -> Self {
        Self { native, cpu: native.cpus()[0] }
    }
}

#[cfg(test)]
mod tests {
    use super::{BuildTarget, TargetCpu};
    use crate::{NativeTarget, TargetControlSupport};

    #[test]
    fn names_round_trip_and_reject_everything_else() {
        for cpu in TargetCpu::ALL {
            assert_eq!(TargetCpu::from_name(cpu.as_str()), Some(cpu));
        }

        for name in ["", "native", "x86-64-v5", "X86-64-V3", "haswell"] {
            assert_eq!(TargetCpu::from_name(name), None, "{name}");
        }
    }

    #[test]
    fn every_target_defaults_to_its_oldest_cpu() {
        for native in NativeTarget::ALL {
            let default = BuildTarget::from(native);

            assert_eq!(native.profile(), default.profile());

            for cpu in native.cpus() {
                assert!(cpu.runs_code_for(default.cpu()), "{cpu:?}");
            }
        }

        assert_eq!(BuildTarget::from(NativeTarget::Aarch64MacOs).cpu(), TargetCpu::AppleM1);
        assert_eq!(BuildTarget::from(NativeTarget::X86_64MacOs).cpu(), TargetCpu::X86_64);
        assert_eq!(BuildTarget::try_new(NativeTarget::Aarch64LinuxGnu, TargetCpu::X86_64V3), None);
    }

    #[test]
    fn profiles_of_different_cpus_differ_and_keep_their_selection() {
        for native in NativeTarget::ALL {
            for cpu in native.cpus() {
                let target = BuildTarget::try_new(native, *cpu).expect("a listed CPU must be selectable");

                assert_eq!(BuildTarget::for_profile(&target.profile()), Some(target));
                assert_eq!(target.profile() == native.profile(), target == BuildTarget::from(native));
            }
        }
    }

    #[test]
    fn newer_cpus_keep_the_features_of_older_ones() {
        let supports = |cpu, feature| {
            let target = BuildTarget::try_new(NativeTarget::X86_64LinuxGnu, cpu).expect("x86 CPUs must be selectable");

            TargetControlSupport::for_profile(&target.profile()).supports_feature(feature)
        };

        assert!(supports(TargetCpu::X86_64V4, "sse2"));
        assert!(supports(TargetCpu::X86_64V4, "popcnt"));
        assert!(supports(TargetCpu::X86_64V3, "avx2"));
        assert!(!supports(TargetCpu::X86_64V3, "avx512f"));
        assert!(!supports(TargetCpu::X86_64V2, "avx"));
        assert!(!supports(TargetCpu::X86_64, "popcnt"));

        assert!(TargetCpu::X86_64V3.runs_code_for(TargetCpu::X86_64));
        assert!(!TargetCpu::X86_64.runs_code_for(TargetCpu::X86_64V3));
        assert!(!TargetCpu::AppleM1.runs_code_for(TargetCpu::X86_64));
    }
}
