use std::hash::{Hash, Hasher};
use std::sync::Arc;

use bray_base::StableDigestHasher;
use bray_diagnostics::{DiagnosticArtifactDigest, DiagnosticArtifactDigestAlgorithm};

/// Immutable bytes of one artifact with their length and digest.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ArtifactContent {
    bytes: Arc<[u8]>,
    byte_len: u64,
    digest: ArtifactDigest,
}

impl ArtifactContent {
    /// Creates content when its byte length is representable by the contract.
    pub fn try_new(bytes: impl Into<Arc<[u8]>>) -> Result<Self, ArtifactContentBuildError> {
        let bytes = bytes.into();

        let Ok(byte_len) = u64::try_from(bytes.len()) else {
            return Err(ArtifactContentBuildError::LengthExceeded);
        };

        Ok(Self { digest: blake3_digest(&bytes), bytes, byte_len })
    }

    /// Returns the exact artifact byte length.
    pub const fn byte_len(&self) -> u64 {
        self.byte_len
    }

    /// Returns the BLAKE3 digest of the bytes.
    pub const fn digest(&self) -> &ArtifactDigest {
        &self.digest
    }

    /// Returns the complete immutable bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Returns shared ownership of the complete immutable bytes without copying them.
    pub fn shared_bytes(&self) -> Arc<[u8]> {
        Arc::clone(&self.bytes)
    }
}

impl Hash for ArtifactContent {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.byte_len.hash(state);
        self.digest.hash(state);
    }
}

fn blake3_digest(bytes: &[u8]) -> ArtifactDigest {
    let mut hasher = StableDigestHasher::new();

    hasher.write(bytes);

    ArtifactDigest {
        algorithm: ArtifactDigestAlgorithm::Blake3,
        bytes: hasher.finalize(),
    }
}

/// A contract violation that prevents immutable artifact content construction.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ArtifactContentBuildError {
    /// The content length exceeds the contract's compact length field.
    LengthExceeded,
}

impl ArtifactContentBuildError {
    /// Returns the locale-neutral problem this construction failure reports.
    pub const fn diagnostic_problem(self) -> bray_diagnostics::DiagnosticArtifactContentProblem {
        match self {
            Self::LengthExceeded => bray_diagnostics::DiagnosticArtifactContentProblem::LengthExceeded,
        }
    }
}

/// Hash algorithm used by an optional deterministic artifact digest.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ArtifactDigestAlgorithm {
    /// BLAKE3 with its standard 256-bit output.
    Blake3,
    /// SHA-256.
    Sha256,
}

impl ArtifactDigestAlgorithm {
    const fn byte_len(self) -> usize {
        match self {
            Self::Blake3 | Self::Sha256 => 32,
        }
    }
}

/// Optional deterministic digest of one complete artifact contribution.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct ArtifactDigest {
    algorithm: ArtifactDigestAlgorithm,
    bytes: [u8; 32],
}

impl ArtifactDigest {
    /// Creates a digest when its byte length matches the selected algorithm.
    pub fn try_new(algorithm: ArtifactDigestAlgorithm, bytes: impl AsRef<[u8]>) -> Option<Self> {
        let bytes = bytes.as_ref();

        if bytes.len() != algorithm.byte_len() {
            return None;
        }

        let mut digest = [0_u8; 32];

        digest.copy_from_slice(bytes);

        Some(Self { algorithm, bytes: digest })
    }

    /// Returns the digest algorithm.
    pub const fn algorithm(&self) -> ArtifactDigestAlgorithm {
        self.algorithm
    }

    /// Returns the exact digest bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Returns the exact digest bytes by value.
    pub const fn into_bytes(self) -> [u8; 32] {
        self.bytes
    }

    /// Returns the locale-neutral diagnostic representation of this digest.
    pub const fn diagnostic_digest(&self) -> DiagnosticArtifactDigest {
        let algorithm = match self.algorithm {
            ArtifactDigestAlgorithm::Blake3 => DiagnosticArtifactDigestAlgorithm::Blake3,
            ArtifactDigestAlgorithm::Sha256 => DiagnosticArtifactDigestAlgorithm::Sha256,
        };

        DiagnosticArtifactDigest::new(algorithm, self.bytes)
    }
}
