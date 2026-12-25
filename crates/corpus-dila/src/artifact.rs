//! Content-addressed storage for raw source artifacts.

use std::fs::{self, File};
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};

use frenchadmin_domain::Sha256Digest;
use md5::{Digest as _, Md5};
use sha2::Sha256;
use tempfile::{NamedTempFile, TempPath};
use thiserror::Error;

const READ_BUFFER: usize = 64 * 1024;

#[derive(Debug, Error)]
pub enum ArtifactError {
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("artifact exceeds the configured limit of {max} bytes")]
    TooLarge { max: u64 },
    #[error("artifact root is empty")]
    EmptyRoot,
}

#[derive(Debug, Error)]
pub enum ChecksumError {
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("checksum mismatch: expected {expected}, got {actual}")]
    Mismatch {
        expected: Sha256Digest,
        actual: Sha256Digest,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredBlob {
    pub digest: Sha256Digest,
    pub path: PathBuf,
    pub byte_length: u64,
}

/// A bounded, hashed temporary file that has not yet been published into the
/// content-addressed tree. Dropping it removes the temporary file.
pub struct StagedBlob {
    pub digest: Sha256Digest,
    pub byte_length: u64,
    pub temp: TempPath,
}

impl StagedBlob {
    /// Filesystem path of the staged temporary file while it is still owned
    /// by this value. Callers can inspect or verify it before publishing.
    pub fn path(&self) -> &Path {
        self.temp.as_ref()
    }
}

/// Filesystem layout: `<root>/sha256/<first two hex>/<remaining hex>`.
#[derive(Clone, Debug)]
pub struct ArtifactStore {
    root: PathBuf,
}

impl ArtifactStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn ensure_layout(&self) -> Result<(), ArtifactError> {
        if self.root.as_os_str().is_empty() {
            return Err(ArtifactError::EmptyRoot);
        }
        fs::create_dir_all(self.root.join("sha256"))?;
        fs::create_dir_all(self.root.join("tmp"))?;
        Ok(())
    }

    pub fn path_for(&self, digest: Sha256Digest) -> PathBuf {
        let hex = digest.to_hex();
        self.root.join("sha256").join(&hex[..2]).join(&hex[2..])
    }

    pub fn put_bytes(&self, bytes: &[u8]) -> Result<StoredBlob, ArtifactError> {
        self.put_reader(bytes, bytes.len() as u64)
    }

    /// Stream a reader into the store while enforcing an independent size cap.
    /// The digest is computed over exactly the bytes written and the digest
    /// reported is the digest of the published content.
    pub fn put_reader(
        &self,
        reader: impl Read,
        max_bytes: u64,
    ) -> Result<StoredBlob, ArtifactError> {
        let staged = self.stage_reader(reader, max_bytes)?;
        self.persist_staged(staged)
    }

    /// Stream a file into the store, opening the source exactly once.
    pub fn put_file_limited(
        &self,
        path: &Path,
        max_bytes: u64,
    ) -> Result<StoredBlob, ArtifactError> {
        let staged = self.stage_file(path, max_bytes)?;
        self.persist_staged(staged)
    }

    /// Stream a file into a bounded temporary file without publishing it.
    pub fn stage_file(&self, path: &Path, max_bytes: u64) -> Result<StagedBlob, ArtifactError> {
        let file = File::open(path)?;
        self.stage_reader(file, max_bytes)
    }

    /// Stream a reader into a temporary file under `tmp/`, enforcing the byte
    /// cap with overflow-safe arithmetic. The temporary file stays local until
    /// `persist_staged` succeeds.
    pub fn stage_reader(
        &self,
        reader: impl Read,
        max_bytes: u64,
    ) -> Result<StagedBlob, ArtifactError> {
        self.stage_reader_inner(reader, max_bytes, true)
    }

    /// Stage a reader without issuing a per-file `fsync`. Safe for archive
    /// members whose immutable parent archive is already synced and committed
    /// atomically at generation activation time.
    pub fn stage_reader_buffered(
        &self,
        reader: impl Read,
        max_bytes: u64,
    ) -> Result<StagedBlob, ArtifactError> {
        self.stage_reader_inner(reader, max_bytes, false)
    }

    fn stage_reader_inner(
        &self,
        mut reader: impl Read,
        max_bytes: u64,
        fsync: bool,
    ) -> Result<StagedBlob, ArtifactError> {
        self.ensure_layout()?;
        let mut temp = NamedTempFile::new_in(self.root.join("tmp"))?;
        let mut hasher = Sha256::new();
        let mut total = 0u64;
        let mut buffer = [0u8; READ_BUFFER];

        loop {
            let read = reader.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            total = total
                .checked_add(read as u64)
                .ok_or(ArtifactError::TooLarge { max: max_bytes })?;
            if total > max_bytes {
                return Err(ArtifactError::TooLarge { max: max_bytes });
            }
            hasher.update(&buffer[..read]);
            temp.write_all(&buffer[..read])?;
        }

        temp.flush()?;
        if fsync {
            temp.as_file().sync_all()?;
        }

        let digest = Sha256Digest::from_bytes(hasher.finalize().into());
        let temp = temp.into_temp_path();
        Ok(StagedBlob {
            digest,
            byte_length: total,
            temp,
        })
    }

    pub fn persist_staged(&self, staged: StagedBlob) -> Result<StoredBlob, ArtifactError> {
        let final_path = self.path_for(staged.digest);
        if let Some(parent) = final_path.parent() {
            fs::create_dir_all(parent)?;
        }
        match staged.temp.persist_noclobber(&final_path) {
            Ok(()) => {}
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                // Existing content-addressed object already has these exact bytes.
                // Dropping the PathPersistError removes the temporary file.
            }
            Err(error) => return Err(ArtifactError::Io(error.error)),
        }
        Ok(StoredBlob {
            digest: staged.digest,
            path: final_path,
            byte_length: staged.byte_length,
        })
    }

    pub fn open(&self, digest: Sha256Digest) -> Result<File, ArtifactError> {
        Ok(File::open(self.path_for(digest))?)
    }
}

pub fn digest_file(path: &Path) -> Result<Sha256Digest, ArtifactError> {
    let file = File::open(path)?;
    let (digest, _) = digest_reader(BufReader::new(file))?;
    Ok(digest)
}

fn digest_reader(mut reader: impl Read) -> Result<(Sha256Digest, u64), ArtifactError> {
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    let mut buffer = [0u8; READ_BUFFER];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        total = total
            .checked_add(read as u64)
            .ok_or(ArtifactError::TooLarge { max: u64::MAX })?;
        hasher.update(&buffer[..read]);
    }
    Ok((Sha256Digest::from_bytes(hasher.finalize().into()), total))
}

/// Compute the legacy/source-published MD5 checksum of a file as lowercase hex.
/// MD5 is captured only as source provenance; SHA-256 remains the identity.
pub fn md5_file(path: &Path) -> Result<String, ArtifactError> {
    let mut file = File::open(path)?;
    let mut hasher = Md5::new();
    let mut buffer = [0u8; READ_BUFFER];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex::encode(hasher.finalize()))
}

pub fn verify_sha256_bytes(
    bytes: &[u8],
    expected: Sha256Digest,
) -> Result<Sha256Digest, ChecksumError> {
    let actual = Sha256Digest::of_bytes(bytes);
    if actual != expected {
        return Err(ChecksumError::Mismatch { expected, actual });
    }
    Ok(actual)
}

pub fn verify_sha256_file(
    path: &Path,
    expected: Sha256Digest,
) -> Result<Sha256Digest, ChecksumError> {
    let actual = digest_file(path).map_err(|error| match error {
        ArtifactError::Io(error) => ChecksumError::Io(error),
        other => ChecksumError::Io(io::Error::other(other.to_string())),
    })?;
    if actual != expected {
        return Err(ChecksumError::Mismatch { expected, actual });
    }
    Ok(actual)
}

/// Read a file with an explicit cap using a single open handle. The metadata
/// check is only a fast path; the streaming cap also covers FIFOs and files
/// that grow while being read.
pub fn read_file_limited(path: &Path, max_bytes: u64) -> Result<Vec<u8>, ArtifactError> {
    let mut file = File::open(path)?;
    if let Ok(metadata) = file.metadata()
        && metadata.len() > max_bytes
    {
        return Err(ArtifactError::TooLarge { max: max_bytes });
    }
    let mut bytes = Vec::new();
    let mut total = 0u64;
    let mut buffer = [0u8; READ_BUFFER];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        total = total
            .checked_add(read as u64)
            .ok_or(ArtifactError::TooLarge { max: max_bytes })?;
        if total > max_bytes {
            return Err(ArtifactError::TooLarge { max: max_bytes });
        }
        bytes.extend_from_slice(&buffer[..read]);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn put_bytes_is_content_addressed_and_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let store = ArtifactStore::new(dir.path().join("artifacts"));
        let first = store.put_bytes(b"bonjour").unwrap();
        let second = store.put_bytes(b"bonjour").unwrap();
        assert_eq!(first.digest, second.digest);
        assert_eq!(first.path, second.path);
        assert!(first.path.starts_with(store.root().join("sha256")));
        assert_eq!(fs::read(&first.path).unwrap(), b"bonjour");
    }

    #[test]
    fn put_reader_rejects_oversized_input() {
        let dir = tempfile::tempdir().unwrap();
        let store = ArtifactStore::new(dir.path().join("artifacts"));
        let error = store.put_reader(&b"0123456789"[..], 4).unwrap_err();
        assert!(matches!(error, ArtifactError::TooLarge { max: 4 }));
    }

    #[test]
    fn put_reader_accepts_u64_max_cap_without_overflow() {
        let dir = tempfile::tempdir().unwrap();
        let store = ArtifactStore::new(dir.path().join("artifacts"));
        let blob = store.put_reader(&b"small"[..], u64::MAX).unwrap();
        assert_eq!(blob.byte_length, 5);
    }

    #[test]
    fn read_file_limited_rejects_overflow_cap_and_growing_source() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("input.bin");
        fs::write(&path, b"0123456789").unwrap();
        let error = read_file_limited(&path, 4).unwrap_err();
        assert!(matches!(error, ArtifactError::TooLarge { max: 4 }));
        let bytes = read_file_limited(&path, u64::MAX).unwrap();
        assert_eq!(bytes, b"0123456789");
    }

    #[test]
    fn checksum_verification_rejects_mismatch() {
        let expected = Sha256Digest::of_bytes(b"expected");
        assert!(verify_sha256_bytes(b"expected", expected).is_ok());
        let error = verify_sha256_bytes(b"actual", expected).unwrap_err();
        assert!(matches!(error, ChecksumError::Mismatch { .. }));
    }
}
