use std::hash::{Hash, Hasher};

use bray_base::StableDigestHasher;
use bray_runtime_interface::RuntimeAbiVersion;
use bray_target::{TargetIdentity, TargetMachineProperties, TargetProfile};

/// Target contract that affects MIR representation and operation selection.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MirTargetContract {
    profile: TargetProfile,
    runtime_abi: RuntimeAbiVersion,
}

impl MirTargetContract {
    /// Creates the target contract for one MIR unit.
    pub const fn new(profile: TargetProfile, runtime_abi: RuntimeAbiVersion) -> Self {
        Self { profile, runtime_abi }
    }

    /// Returns the exact compilation target identity.
    pub const fn identity(&self) -> &TargetIdentity {
        self.profile.identity()
    }

    /// Returns the target machine properties used by lowering.
    pub const fn machine(&self) -> &TargetMachineProperties {
        self.profile.machine()
    }

    /// Returns the selected language-level target profile.
    pub const fn profile(&self) -> &TargetProfile {
        &self.profile
    }

    /// Returns the selected private runtime ABI version.
    pub const fn runtime_abi(&self) -> RuntimeAbiVersion {
        self.runtime_abi
    }

    /// Returns a stable identity for every target property that can affect MIR.
    ///
    /// The CPU is not one of them, so a package built for an older CPU keeps its identity.
    pub fn compatibility_digest(&self) -> [u8; 32] {
        let mut digest = StableDigestHasher::new();

        // Persisted MIR identity retains the original v1 domain separator.
        digest.write(b"bray.mir-target-facts.v1");
        self.profile.hash_platform(&mut digest);
        self.runtime_abi.hash(&mut digest);

        digest.finalize()
    }
}

#[cfg(test)]
mod tests {
    use bray_runtime_interface::RuntimeAbiVersion;
    use bray_target::{BuildTarget, NativeTarget, TargetCpu};

    use super::MirTargetContract;

    #[test]
    fn compatibility_identity_covers_target_profile_and_runtime_abi() {
        let profile = bray_target::test_support::test_target_profile();
        let baseline = MirTargetContract::new(profile.clone(), RuntimeAbiVersion::new(1, 0));
        let different_abi = MirTargetContract::new(profile, RuntimeAbiVersion::new(1, 1));

        let different_target =
            MirTargetContract::new(NativeTarget::X86_64WindowsMsvc.profile(), RuntimeAbiVersion::new(1, 0));

        assert_ne!(baseline.compatibility_digest(), different_abi.compatibility_digest());

        assert_ne!(baseline.compatibility_digest(), different_target.compatibility_digest());
    }

    #[test]
    fn compatibility_identity_is_equal_for_every_cpu_of_a_target() {
        let contract = |cpu| {
            let target = BuildTarget::try_new(NativeTarget::X86_64LinuxGnu, cpu).expect("x86 CPUs must be selectable");

            MirTargetContract::new(target.profile(), RuntimeAbiVersion::new(1, 0))
        };

        let oldest = contract(TargetCpu::X86_64);
        let newer = contract(TargetCpu::X86_64V3);

        assert_ne!(oldest, newer);
        assert_eq!(oldest.compatibility_digest(), newer.compatibility_digest());
    }
}
