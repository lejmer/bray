use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;

use bray_base::Cancellation;
use bray_codegen::{ArtifactContent, ArtifactDigest, ArtifactDigestAlgorithm};
use sha2::{Digest as _, Sha256};

const COPY_BUFFER_LEN: usize = 64 * 1024;

#[derive(Debug)]
pub(crate) enum ContentCopyError {
    Cancelled,
    Read(io::ErrorKind),
    Write(io::ErrorKind),
}

pub(crate) fn copy_reader(
    reader: &mut impl Read,
    writer: &mut (impl Write + ?Sized),
    cancellation: &dyn Cancellation,
) -> Result<(), ContentCopyError> {
    let mut buffer = [0_u8; COPY_BUFFER_LEN];

    loop {
        if cancellation.is_cancelled() {
            return Err(ContentCopyError::Cancelled);
        }

        let count = reader.read(&mut buffer).map_err(|error| ContentCopyError::Read(error.kind()))?;

        if count == 0 {
            return Ok(());
        }

        if cancellation.is_cancelled() {
            return Err(ContentCopyError::Cancelled);
        }

        writer
            .write_all(&buffer[..count])
            .map_err(|error| ContentCopyError::Write(error.kind()))?;
    }
}

pub(crate) fn validate_content(
    content: &ArtifactContent,
    expected: Option<&ArtifactDigest>,
    cancellation: &dyn Cancellation,
) -> Result<ArtifactDigest, ContentValidationError> {
    if cancellation.is_cancelled() {
        return Err(ContentValidationError::Cancelled);
    }

    if let Some(expected) = expected {
        match expected.algorithm() {
            ArtifactDigestAlgorithm::Blake3 => expect_digest(expected, content.digest().bytes())?,
            ArtifactDigestAlgorithm::Sha256 => expect_digest(expected, &Sha256::digest(content.bytes()))?,
        }
    }

    // The digest outlives the borrowed content.
    Ok(content.digest().clone())
}

pub(crate) fn validate_staged_content(
    path: &Path,
    expected_byte_len: u64,
    expected_digest: Option<&ArtifactDigest>,
    cancellation: &dyn Cancellation,
) -> Result<ArtifactDigest, ContentValidationError> {
    if cancellation.is_cancelled() {
        return Err(ContentValidationError::Cancelled);
    }

    let mut reader = File::open(path).map_err(|error| ContentValidationError::Read(error.kind()))?;
    let mut canonical = blake3::Hasher::new();

    let mut sha256 = expected_digest
        .is_some_and(|digest| digest.algorithm() == ArtifactDigestAlgorithm::Sha256)
        .then(Sha256::new);

    let mut byte_len = 0_u64;
    let mut buffer = [0_u8; COPY_BUFFER_LEN];

    loop {
        if cancellation.is_cancelled() {
            return Err(ContentValidationError::Cancelled);
        }

        let read = reader
            .read(&mut buffer)
            .map_err(|error| ContentValidationError::Read(error.kind()))?;

        if read == 0 {
            break;
        }

        let bytes = &buffer[..read];

        canonical.update(bytes);

        if let Some(hasher) = &mut sha256 {
            hasher.update(bytes);
        }

        let Ok(read) = u64::try_from(read) else {
            return Err(ContentValidationError::LengthOverflow);
        };

        let Some(next_byte_len) = byte_len.checked_add(read) else {
            return Err(ContentValidationError::LengthOverflow);
        };

        byte_len = next_byte_len;
    }

    if byte_len != expected_byte_len {
        return Err(ContentValidationError::LengthMismatch { expected: expected_byte_len, actual: byte_len });
    }

    let canonical = *canonical.finalize().as_bytes();

    if let Some(expected) = expected_digest {
        let actual = sha256.map_or(canonical, |hasher| hasher.finalize().into());

        expect_digest(expected, &actual)?;
    }

    ArtifactDigest::try_new(ArtifactDigestAlgorithm::Blake3, canonical)
        .ok_or(ContentValidationError::DigestConstruction)
}

fn expect_digest(expected: &ArtifactDigest, actual: &[u8]) -> Result<(), ContentValidationError> {
    if actual == expected.bytes() {
        return Ok(());
    }

    let Some(actual) = ArtifactDigest::try_new(expected.algorithm(), actual) else {
        return Err(ContentValidationError::DigestConstruction);
    };

    Err(ContentValidationError::DigestMismatch {
        // The error must own the declared digest after the contribution borrow ends.
        expected: expected.clone(),
        actual,
    })
}

#[derive(Debug)]
pub(crate) enum ContentValidationError {
    Cancelled,
    Read(io::ErrorKind),
    LengthMismatch {
        expected: u64,
        actual: u64,
    },
    DigestMismatch {
        expected: ArtifactDigest,
        actual: ArtifactDigest,
    },
    LengthOverflow,
    DigestConstruction,
}

#[cfg(test)]
mod tests {
    use bray_codegen::{ArtifactContent, ArtifactDigest, ArtifactDigestAlgorithm};
    use sha2::{Digest as _, Sha256};

    use super::validate_content;

    #[test]
    fn validation_accepts_sha256_and_records_canonical_blake3() {
        let bytes = b"artifact content";

        let Ok(content) = ArtifactContent::try_new(bytes.as_slice()) else {
            panic!("test artifact content must be valid");
        };

        let Some(expected) = ArtifactDigest::try_new(ArtifactDigestAlgorithm::Sha256, Sha256::digest(bytes)) else {
            panic!("test SHA-256 digest must be valid");
        };

        let Ok(actual) = validate_content(&content, Some(&expected), &never_cancelled) else {
            panic!("matching content digest must validate");
        };

        assert_eq!(actual.algorithm(), ArtifactDigestAlgorithm::Blake3);
        assert_eq!(actual.bytes(), blake3::hash(bytes).as_bytes());
    }

    fn never_cancelled() -> bool {
        false
    }
}
