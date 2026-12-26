//! Bounded, traversal-safe TAR/GZIP/ZIP extraction.

use std::collections::HashSet;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;
use frenchadmin_domain::{CanonicalHasher, Sha256Digest};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use tempfile::NamedTempFile;
use thiserror::Error;
use zip::CompressionMethod;

use crate::artifact::{ArtifactError, ArtifactStore, StagedBlob};

const DEFAULT_MAX_ARCHIVE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const DEFAULT_MAX_MEMBER_BYTES: u64 = 64 * 1024 * 1024;
const DEFAULT_MAX_TOTAL_BYTES: u64 = 1024 * 1024 * 1024;
const DEFAULT_MAX_ENTRIES: usize = 100_000;
const DEFAULT_MAX_COMPRESSION_RATIO: u64 = 200;
const DEFAULT_MAX_PATH_BYTES: usize = 1024;
const DEFAULT_MAX_PATH_DEPTH: usize = 32;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ArchiveLimits {
    pub max_archive_bytes: u64,
    pub max_member_bytes: u64,
    pub max_total_bytes: u64,
    pub max_entries: usize,
    pub max_compression_ratio: u64,
    pub max_path_bytes: usize,
    pub max_path_depth: usize,
    pub max_nesting: u32,
}

impl Default for ArchiveLimits {
    fn default() -> Self {
        Self {
            max_archive_bytes: DEFAULT_MAX_ARCHIVE_BYTES,
            max_member_bytes: DEFAULT_MAX_MEMBER_BYTES,
            max_total_bytes: DEFAULT_MAX_TOTAL_BYTES,
            max_entries: DEFAULT_MAX_ENTRIES,
            max_compression_ratio: DEFAULT_MAX_COMPRESSION_RATIO,
            max_path_bytes: DEFAULT_MAX_PATH_BYTES,
            max_path_depth: DEFAULT_MAX_PATH_DEPTH,
            max_nesting: 0,
        }
    }
}

impl ArchiveLimits {
    /// Return human-readable validation failures, keyed by config field.
    pub fn validate(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if self.max_archive_bytes == 0 {
            errors.push("max_archive_bytes must be greater than zero".to_owned());
        }
        if self.max_member_bytes == 0 {
            errors.push("max_member_bytes must be greater than zero".to_owned());
        }
        if self.max_total_bytes == 0 {
            errors.push("max_total_bytes must be greater than zero".to_owned());
        }
        if self.max_member_bytes > self.max_total_bytes {
            errors.push("max_member_bytes must not exceed max_total_bytes".to_owned());
        }
        if self.max_entries == 0 {
            errors.push("max_entries must be greater than zero".to_owned());
        }
        if self.max_compression_ratio == 0 {
            errors.push("max_compression_ratio must be greater than zero".to_owned());
        }
        if self.max_path_bytes < 16 {
            errors.push("max_path_bytes must be at least 16".to_owned());
        }
        if self.max_path_depth == 0 || self.max_path_depth > 128 {
            errors.push("max_path_depth must be between 1 and 128".to_owned());
        }
        if self.max_nesting > 4 {
            errors.push("max_nesting must not exceed 4".to_owned());
        }
        errors
    }
}

#[derive(Debug, Error)]
pub enum ArchiveError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("artifact store error: {0}")]
    Artifact(#[from] ArtifactError),
    #[error("archive exceeds the configured limit of {max} bytes")]
    ArchiveTooLarge { max: u64 },
    #[error("unsafe archive member path {path:?}: {reason}")]
    UnsafePath { path: String, reason: String },
    #[error("unsupported archive entry type {kind} for {path:?}")]
    UnsupportedEntryType { path: String, kind: String },
    #[error("archive contains too many entries (limit {max})")]
    EntryLimit { max: usize },
    #[error("archive member {path:?} exceeds the configured limit of {max} bytes")]
    MemberTooLarge { path: String, max: u64 },
    #[error("archive expands beyond the configured limit of {max} bytes")]
    TotalTooLarge { max: u64 },
    #[error(
        "archive compression ratio {total} bytes from {archive} compressed bytes exceeds limit {max}"
    )]
    CompressionRatio { total: u64, archive: u64, max: u64 },
    #[error("archive member {path:?} exceeds the configured nesting limit {max}")]
    NestingLimit { path: String, max: u32 },
    #[error("unsupported nested archive format for {path:?}")]
    UnsupportedArchive { path: String },
    #[error("duplicate archive member path {path:?}")]
    DuplicatePath { path: String },
    #[error("invalid ZIP archive: {0}")]
    InvalidZip(String),
    #[error("unsupported ZIP compression method {method} for {path:?}")]
    UnsupportedCompression { path: String, method: String },
    #[error("encrypted ZIP entry {path:?} is not supported")]
    EncryptedEntry { path: String },
}

impl ArchiveError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Io(_) => "ARCHIVE_IO_ERROR",
            Self::Artifact(_) => "ARCHIVE_ARTIFACT_ERROR",
            Self::ArchiveTooLarge { .. } => "ARCHIVE_TOO_LARGE",
            Self::UnsafePath { .. } => "UNSAFE_PATH",
            Self::UnsupportedEntryType { .. } => "UNSUPPORTED_ENTRY_TYPE",
            Self::EntryLimit { .. } => "ENTRY_LIMIT",
            Self::MemberTooLarge { .. } => "MEMBER_TOO_LARGE",
            Self::TotalTooLarge { .. } => "TOTAL_TOO_LARGE",
            Self::CompressionRatio { .. } => "COMPRESSION_RATIO",
            Self::NestingLimit { .. } => "NESTING_LIMIT",
            Self::UnsupportedArchive { .. } => "UNSUPPORTED_ARCHIVE",
            Self::DuplicatePath { .. } => "DUPLICATE_PATH",
            Self::InvalidZip(_) => "INVALID_ZIP",
            Self::UnsupportedCompression { .. } => "UNSUPPORTED_COMPRESSION",
            Self::EncryptedEntry { .. } => "ENCRYPTED_ENTRY",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExtractedMember {
    /// Path exactly as normalized inside its immediate archive.
    pub path: String,
    /// Stable logical path across nested archives (`outer.tar.gz!/inner.xml`).
    pub logical_path: String,
    pub parent: Option<usize>,
    pub depth: u32,
    pub is_archive: bool,
    pub digest: Sha256Digest,
    pub byte_length: u64,
    pub local_path: PathBuf,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ArchiveReport {
    pub archive_sha256: Sha256Digest,
    pub archive_byte_length: u64,
    pub manifest_digest: Sha256Digest,
    pub entries: usize,
    pub total_bytes: u64,
    pub max_depth: u32,
    pub members: Vec<ExtractedMember>,
}

/// Extract a gzip-compressed TAR archive into the content-addressed store.
pub fn extract_tar_gz(
    archive_path: &Path,
    limits: &ArchiveLimits,
    store: &ArtifactStore,
) -> Result<ArchiveReport, ArchiveError> {
    extract_with_format(archive_path, ArchiveFormat::TarGz, limits, store)
}

/// Detect the archive format from the original source filename.
///
/// Content-addressed blob paths have no extension, so callers must pass the
/// original source path or URL name when extracting a published blob.
pub fn archive_format_from_path(path: &Path) -> Option<ArchiveFormat> {
    let name = path.file_name()?.to_string_lossy();
    member_format(&name)
}

/// Extract an archive whose format is known explicitly.
pub fn extract_archive_with_format(
    archive_path: &Path,
    format: ArchiveFormat,
    limits: &ArchiveLimits,
    store: &ArtifactStore,
) -> Result<ArchiveReport, ArchiveError> {
    extract_with_format(archive_path, format, limits, store)
}

/// Extract a TAR.GZ, TAR or ZIP archive detected from its filename extension.
///
/// Unsupported compression formats are rejected explicitly instead of being
/// interpreted as raw text.
pub fn extract_archive(
    archive_path: &Path,
    limits: &ArchiveLimits,
    store: &ArtifactStore,
) -> Result<ArchiveReport, ArchiveError> {
    match archive_format_from_path(archive_path) {
        Some(format) => extract_with_format(archive_path, format, limits, store),
        None => Err(ArchiveError::UnsupportedArchive {
            path: archive_path.display().to_string(),
        }),
    }
}

/// Archive container format recognized from a source name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveFormat {
    TarGz,
    Tar,
    Zip,
}

fn extract_with_format(
    archive_path: &Path,
    format: ArchiveFormat,
    limits: &ArchiveLimits,
    store: &ArtifactStore,
) -> Result<ArchiveReport, ArchiveError> {
    let file = File::open(archive_path)?;
    if file.metadata()?.len() > limits.max_archive_bytes {
        return Err(ArchiveError::ArchiveTooLarge {
            max: limits.max_archive_bytes,
        });
    }

    let mut input = DigestingReader::new(file, limits.max_archive_bytes);
    let mut extractor = Extractor {
        limits,
        store,
        archive_bytes: 0,
        entries: 0,
        total_bytes: 0,
        max_depth: 0,
        logical_paths: HashSet::new(),
        directory_paths: HashSet::new(),
        members: Vec::new(),
    };

    let result = match format {
        ArchiveFormat::TarGz => {
            let decoder = GzDecoder::new(BufReader::new(&mut input));
            extractor.extract_tar(decoder, 0, None, "")
        }
        ArchiveFormat::Tar => {
            let reader = BufReader::new(&mut input);
            extractor.extract_tar(reader, 0, None, "")
        }
        ArchiveFormat::Zip => {
            store.ensure_layout()?;
            let mut copy = NamedTempFile::new_in(store.root().join("tmp"))?;
            let copy_result = io::copy(&mut input, &mut copy);
            if input.exceeded {
                return Err(ArchiveError::ArchiveTooLarge {
                    max: limits.max_archive_bytes,
                });
            }
            copy_result?;
            copy.as_file_mut().seek(SeekFrom::Start(0))?;
            extractor.extract_zip(copy, 0, None, "")
        }
    };

    if input.exceeded {
        return Err(ArchiveError::ArchiveTooLarge {
            max: limits.max_archive_bytes,
        });
    }
    result?;

    // Drain any bytes the decoder did not consume so the digest and length
    // cover the exact source file opened above.
    let drain = io::copy(&mut input, &mut io::sink());
    if input.exceeded {
        return Err(ArchiveError::ArchiveTooLarge {
            max: limits.max_archive_bytes,
        });
    }
    drain?;
    let archive_bytes = input.bytes;
    let archive_sha256 = input.finish();
    extractor.archive_bytes = archive_bytes;

    extractor.persist(archive_sha256, archive_bytes)
}

struct DigestingReader<R> {
    inner: R,
    hasher: Sha256,
    bytes: u64,
    max_bytes: u64,
    exceeded: bool,
}

impl<R: Read> DigestingReader<R> {
    fn new(inner: R, max_bytes: u64) -> Self {
        Self {
            inner,
            hasher: Sha256::new(),
            bytes: 0,
            max_bytes,
            exceeded: false,
        }
    }

    fn finish(self) -> Sha256Digest {
        Sha256Digest::from_bytes(self.hasher.finalize().into())
    }
}

impl<R: Read> Read for DigestingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buf)?;
        if read > 0 {
            let total = self.bytes.checked_add(read as u64);
            match total {
                Some(total) if total <= self.max_bytes => {
                    self.bytes = total;
                    self.hasher.update(&buf[..read]);
                }
                _ => {
                    self.exceeded = true;
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "archive byte limit exceeded",
                    ));
                }
            }
        }
        Ok(read)
    }
}

struct PendingMember {
    path: String,
    logical_path: String,
    parent: Option<usize>,
    depth: u32,
    is_archive: bool,
    digest: Sha256Digest,
    byte_length: u64,
    staged: StagedBlob,
}

struct Extractor<'a> {
    limits: &'a ArchiveLimits,
    store: &'a ArtifactStore,
    archive_bytes: u64,
    entries: usize,
    total_bytes: u64,
    max_depth: u32,
    logical_paths: HashSet<String>,
    directory_paths: HashSet<String>,
    members: Vec<PendingMember>,
}

impl Extractor<'_> {
    fn register_logical_path(&mut self, logical_path: &str) -> Result<(), ArchiveError> {
        if self.directory_paths.contains(logical_path) {
            return Err(ArchiveError::DuplicatePath {
                path: logical_path.to_owned(),
            });
        }
        if !self.logical_paths.insert(logical_path.to_owned()) {
            return Err(ArchiveError::DuplicatePath {
                path: logical_path.to_owned(),
            });
        }
        Ok(())
    }

    /// Register a directory entry. Real feeds (the official DILA/BOFiP tars)
    /// legitimately repeat parent-directory entries, so repeats are
    /// idempotent; only a collision with an extracted file path is ambiguous.
    fn register_directory_path(&mut self, logical_path: &str) -> Result<(), ArchiveError> {
        if self.logical_paths.contains(logical_path) {
            return Err(ArchiveError::DuplicatePath {
                path: logical_path.to_owned(),
            });
        }
        self.directory_paths.insert(logical_path.to_owned());
        Ok(())
    }

    fn extract_tar(
        &mut self,
        reader: impl Read,
        depth: u32,
        parent: Option<usize>,
        prefix: &str,
    ) -> Result<(), ArchiveError> {
        let mut archive = tar::Archive::new(reader);

        for entry in archive.entries()? {
            let mut entry = entry?;
            self.entries += 1;
            if self.entries > self.limits.max_entries {
                return Err(ArchiveError::EntryLimit {
                    max: self.limits.max_entries,
                });
            }

            let raw_path = entry.path()?;
            let raw_path = raw_path.to_str().ok_or_else(|| ArchiveError::UnsafePath {
                path: raw_path.to_string_lossy().into_owned(),
                reason: "path is not valid UTF-8".to_owned(),
            })?;
            let entry_type = entry.header().entry_type();
            if entry_type.is_dir() && is_archive_root_dir(raw_path) {
                continue;
            }
            let path = normalize_member_path(raw_path, self.limits)?;
            let logical_path = logical_path(prefix, &path);

            if entry_type.is_dir() {
                self.register_directory_path(&logical_path)?;
                continue;
            }
            if !entry_type.is_file() {
                return Err(ArchiveError::UnsupportedEntryType {
                    path,
                    kind: format!("{entry_type:?}"),
                });
            }
            self.register_logical_path(&logical_path)?;

            let header_size = entry.size();
            if header_size > self.limits.max_member_bytes {
                return Err(ArchiveError::MemberTooLarge {
                    path: logical_path,
                    max: self.limits.max_member_bytes,
                });
            }

            self.consume_member(&path, logical_path, &mut entry, header_size, depth, parent)?;
        }
        Ok(())
    }

    fn extract_zip(
        &mut self,
        reader: impl Read + Seek,
        depth: u32,
        parent: Option<usize>,
        prefix: &str,
    ) -> Result<(), ArchiveError> {
        let mut archive = zip::ZipArchive::new(reader).map_err(map_zip_error)?;
        for index in 0..archive.len() {
            self.entries += 1;
            if self.entries > self.limits.max_entries {
                return Err(ArchiveError::EntryLimit {
                    max: self.limits.max_entries,
                });
            }
            let mut entry = archive.by_index(index).map_err(map_zip_error)?;
            let raw_name =
                std::str::from_utf8(entry.name_raw()).map_err(|_| ArchiveError::UnsafePath {
                    path: String::from_utf8_lossy(entry.name_raw()).into_owned(),
                    reason: "path is not valid UTF-8".to_owned(),
                })?;
            if entry.is_dir() && is_archive_root_dir(raw_name) {
                continue;
            }
            let path = normalize_member_path(raw_name, self.limits)?;
            let logical_path = logical_path(prefix, &path);
            if entry.is_dir() {
                self.register_directory_path(&logical_path)?;
                continue;
            }
            if entry.is_symlink() {
                return Err(ArchiveError::UnsupportedEntryType {
                    path,
                    kind: "symlink".to_owned(),
                });
            }
            if !entry.is_file() {
                return Err(ArchiveError::UnsupportedEntryType {
                    path,
                    kind: "non-regular".to_owned(),
                });
            }
            self.register_logical_path(&logical_path)?;
            if entry.encrypted() {
                return Err(ArchiveError::EncryptedEntry { path: logical_path });
            }
            let compression = entry.compression();
            if !matches!(
                compression,
                CompressionMethod::Stored | CompressionMethod::Deflated
            ) {
                return Err(ArchiveError::UnsupportedCompression {
                    path: logical_path,
                    method: compression.to_string(),
                });
            }
            let declared_size = entry.size();
            if declared_size > self.limits.max_member_bytes {
                return Err(ArchiveError::MemberTooLarge {
                    path: logical_path,
                    max: self.limits.max_member_bytes,
                });
            }

            self.consume_member(
                &path,
                logical_path,
                &mut entry,
                declared_size,
                depth,
                parent,
            )?;
        }
        Ok(())
    }

    fn consume_member(
        &mut self,
        path: &str,
        logical_path: String,
        reader: &mut dyn Read,
        expected_size: u64,
        depth: u32,
        parent: Option<usize>,
    ) -> Result<(), ArchiveError> {
        let staged = self
            .store
            .stage_reader_buffered(reader, self.limits.max_member_bytes)
            .map_err(|error| match error {
                ArtifactError::TooLarge { max } => ArchiveError::MemberTooLarge {
                    path: logical_path.clone(),
                    max,
                },
                other => ArchiveError::Artifact(other),
            })?;
        if staged.byte_length != expected_size {
            return Err(ArchiveError::Io(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "archive member {logical_path:?} declared {expected_size} bytes but decoded {} bytes",
                    staged.byte_length
                ),
            )));
        }
        self.total_bytes = self.total_bytes.checked_add(staged.byte_length).ok_or(
            ArchiveError::TotalTooLarge {
                max: self.limits.max_total_bytes,
            },
        )?;
        if self.total_bytes > self.limits.max_total_bytes {
            return Err(ArchiveError::TotalTooLarge {
                max: self.limits.max_total_bytes,
            });
        }
        self.check_ratio()?;

        let format = member_format(path);
        let member_index = self.members.len();
        self.max_depth = self.max_depth.max(depth);
        let member = PendingMember {
            path: path.to_owned(),
            logical_path: logical_path.clone(),
            parent,
            depth,
            is_archive: format.is_some(),
            digest: staged.digest,
            byte_length: staged.byte_length,
            staged,
        };
        let staged_path = member.staged.temp.to_path_buf();
        self.members.push(member);

        if let Some(format) = format {
            if depth >= self.limits.max_nesting {
                return Err(ArchiveError::NestingLimit {
                    path: logical_path,
                    max: self.limits.max_nesting,
                });
            }
            let file = File::open(&staged_path)?;
            match format {
                ArchiveFormat::TarGz => {
                    let decoder = GzDecoder::new(BufReader::new(file));
                    self.extract_tar(decoder, depth + 1, Some(member_index), &logical_path)?;
                }
                ArchiveFormat::Tar => {
                    self.extract_tar(
                        BufReader::new(file),
                        depth + 1,
                        Some(member_index),
                        &logical_path,
                    )?;
                }
                ArchiveFormat::Zip => {
                    self.extract_zip(file, depth + 1, Some(member_index), &logical_path)?;
                }
            }
        }
        Ok(())
    }

    fn check_ratio(&self) -> Result<(), ArchiveError> {
        if self.archive_bytes == 0 {
            // The archive byte count is not known while the stream is still
            // being hashed. Rate limiting is applied after extraction using
            // the exact archive length, and the total byte cap above already
            // bounds expansion during extraction.
            return Ok(());
        }
        let within = u128::from(self.total_bytes)
            <= u128::from(self.archive_bytes) * u128::from(self.limits.max_compression_ratio);
        if within {
            Ok(())
        } else {
            Err(ArchiveError::CompressionRatio {
                total: self.total_bytes,
                archive: self.archive_bytes,
                max: self.limits.max_compression_ratio,
            })
        }
    }

    fn persist(
        self,
        archive_sha256: Sha256Digest,
        archive_byte_length: u64,
    ) -> Result<ArchiveReport, ArchiveError> {
        // The archive length is known now; enforce expansion ratio before any
        // blob becomes visible in the content-addressed store.
        if archive_byte_length == 0 {
            if self.total_bytes != 0 {
                return Err(ArchiveError::CompressionRatio {
                    total: self.total_bytes,
                    archive: 0,
                    max: self.limits.max_compression_ratio,
                });
            }
        } else if u128::from(self.total_bytes)
            > u128::from(archive_byte_length) * u128::from(self.limits.max_compression_ratio)
        {
            return Err(ArchiveError::CompressionRatio {
                total: self.total_bytes,
                archive: archive_byte_length,
                max: self.limits.max_compression_ratio,
            });
        }

        // Preflight every destination before publishing anything so a
        // non-file collision cannot leave a half-published member set.
        let existed: Vec<bool> = self
            .members
            .iter()
            .map(|member| {
                let destination = self.store.path_for(member.digest);
                if destination.exists() && !destination.is_file() {
                    return Err(ArchiveError::Io(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        format!(
                            "artifact destination {} is not a regular file",
                            destination.display()
                        ),
                    )));
                }
                Ok(destination.exists())
            })
            .collect::<Result<_, _>>()?;

        let mut members = Vec::with_capacity(self.members.len());
        let mut manifest_input = Vec::with_capacity(self.members.len());
        let mut published = HashSet::new();
        for (member, existed) in self.members.into_iter().zip(existed) {
            let path = member.path;
            let logical_path = member.logical_path;
            let parent = member.parent;
            let depth = member.depth;
            let is_archive = member.is_archive;
            let digest = member.digest;
            let byte_length = member.byte_length;
            let blob = match self.store.persist_staged(member.staged) {
                Ok(blob) => blob,
                Err(error) => {
                    for path in &published {
                        let _ = std::fs::remove_file(path);
                    }
                    return Err(ArchiveError::Artifact(error));
                }
            };
            if !existed {
                published.insert(blob.path.clone());
            }
            manifest_input.push((logical_path.clone(), digest, byte_length));
            members.push(ExtractedMember {
                path,
                logical_path,
                parent,
                depth,
                is_archive,
                digest,
                byte_length,
                local_path: blob.path,
            });
        }
        let manifest_digest = manifest_digest(&manifest_input);
        Ok(ArchiveReport {
            archive_sha256,
            archive_byte_length,
            manifest_digest,
            entries: self.entries,
            total_bytes: self.total_bytes,
            max_depth: self.max_depth,
            members,
        })
    }
}

fn logical_path(prefix: &str, path: &str) -> String {
    if prefix.is_empty() {
        path.to_owned()
    } else {
        format!("{prefix}!/{path}")
    }
}

fn manifest_digest(members: &[(String, Sha256Digest, u64)]) -> Sha256Digest {
    let mut ordered: Vec<&(String, Sha256Digest, u64)> = members.iter().collect();
    ordered.sort_by(|left, right| left.0.cmp(&right.0));
    let mut hasher = CanonicalHasher::new("frenchadmin.archive_manifest/v1");
    for (path, digest, byte_length) in ordered {
        hasher
            .field_str("path", path)
            .field_str("sha256", &digest.to_hex())
            .field_u64("byte_length", *byte_length);
    }
    hasher.finish()
}

fn member_format(path: &str) -> Option<ArchiveFormat> {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
        Some(ArchiveFormat::TarGz)
    } else if lower.ends_with(".tar") {
        Some(ArchiveFormat::Tar)
    } else if lower.ends_with(".zip") {
        Some(ArchiveFormat::Zip)
    } else {
        None
    }
}

fn map_zip_error(error: zip::result::ZipError) -> ArchiveError {
    match error {
        zip::result::ZipError::Io(error) => ArchiveError::Io(error),
        zip::result::ZipError::CompressionMethodNotSupported(method) => {
            ArchiveError::UnsupportedCompression {
                path: String::new(),
                method: format!("method {method}"),
            }
        }
        other => ArchiveError::InvalidZip(other.to_string()),
    }
}

fn is_archive_root_dir(raw: &str) -> bool {
    raw == "." || raw == "./"
}

/// Normalize an archive member path and reject traversal or ambiguous names.
pub fn normalize_member_path(raw: &str, limits: &ArchiveLimits) -> Result<String, ArchiveError> {
    let unsafe_path = |reason: &str| ArchiveError::UnsafePath {
        path: raw.to_owned(),
        reason: reason.to_owned(),
    };

    if raw.is_empty() {
        return Err(unsafe_path("empty path"));
    }
    if raw.starts_with('/') {
        return Err(unsafe_path("absolute paths are not allowed"));
    }
    if raw.contains('\\') {
        return Err(unsafe_path("backslashes are not allowed"));
    }
    if raw.contains('\0') {
        return Err(unsafe_path("NUL bytes are not allowed"));
    }

    let mut parts = Vec::new();
    for part in raw.split('/') {
        match part {
            "" | "." => continue,
            ".." => return Err(unsafe_path("parent directory traversal is not allowed")),
            _ => {
                if part.contains(':') {
                    return Err(unsafe_path(
                        "drive or alternate-stream prefixes are not allowed",
                    ));
                }
                if part.chars().any(char::is_control) {
                    return Err(unsafe_path("control characters are not allowed"));
                }
                parts.push(part);
            }
        }
    }

    if parts.is_empty() {
        return Err(unsafe_path("path has no file component"));
    }
    if parts.len() > limits.max_path_depth {
        return Err(unsafe_path("path depth exceeds the configured limit"));
    }

    let normalized = parts.join("/");
    if normalized.len() > limits.max_path_bytes {
        return Err(unsafe_path("path length exceeds the configured limit"));
    }
    Ok(normalized)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use std::io::Write;
    use tar::{Builder, EntryType, Header};
    use zip::write::SimpleFileOptions;

    fn tar_gz(entries: &[(&str, &[u8], EntryType)]) -> Vec<u8> {
        let mut builder = Builder::new(Vec::new());
        for (path, bytes, entry_type) in entries {
            let mut header = Header::new_gnu();
            header.set_path(path).unwrap();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o644);
            header.set_entry_type(*entry_type);
            header.set_cksum();
            builder.append(&header, *bytes).unwrap();
        }
        let tar = builder.into_inner().unwrap();
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&tar).unwrap();
        encoder.finish().unwrap()
    }

    fn tar_gz_with_raw_name(name: &str, bytes: &[u8]) -> Vec<u8> {
        let mut builder = Builder::new(Vec::new());
        let mut header = Header::new_gnu();
        header.set_path("safe.xml").unwrap();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o644);
        header.set_entry_type(EntryType::Regular);
        let raw = header.as_mut_bytes();
        raw[..100].fill(0);
        raw[..name.len()].copy_from_slice(name.as_bytes());
        header.set_cksum();
        builder.append(&header, bytes).unwrap();
        let tar = builder.into_inner().unwrap();
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&tar).unwrap();
        encoder.finish().unwrap()
    }

    fn zip_archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut cursor = std::io::Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            let options = SimpleFileOptions::default()
                .compression_method(CompressionMethod::Deflated)
                .unix_permissions(0o644);
            for (path, bytes) in entries {
                writer.start_file(*path, options).unwrap();
                writer.write_all(bytes).unwrap();
            }
            writer.finish().unwrap();
        }
        cursor.into_inner()
    }

    fn store(dir: &tempfile::TempDir) -> ArtifactStore {
        ArtifactStore::new(dir.path().join("artifacts"))
    }

    fn write_archive(dir: &tempfile::TempDir, name: &str, bytes: &[u8]) -> PathBuf {
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn blob_count(dir: &tempfile::TempDir) -> usize {
        fn count_files(path: &Path) -> usize {
            if !path.exists() {
                return 0;
            }
            let mut total = 0;
            for entry in std::fs::read_dir(path).unwrap() {
                let entry = entry.unwrap();
                let metadata = entry.metadata().unwrap();
                if metadata.is_dir() {
                    total += count_files(&entry.path());
                } else {
                    total += 1;
                }
            }
            total
        }
        count_files(&dir.path().join("artifacts").join("sha256"))
    }

    #[test]
    fn extracts_members_with_digests_and_paths() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = tar_gz(&[
            ("one.xml", b"<one/>", EntryType::Regular),
            ("nested/two.xml", b"<two/>", EntryType::Regular),
        ]);
        let path = write_archive(&dir, "fixture.tar.gz", &bytes);
        let report = extract_tar_gz(&path, &ArchiveLimits::default(), &store(&dir)).unwrap();
        assert_eq!(report.members.len(), 2);
        assert_eq!(report.members[0].logical_path, "one.xml");
        assert_eq!(report.members[1].logical_path, "nested/two.xml");
        assert_eq!(report.members[0].digest, Sha256Digest::of_bytes(b"<one/>"));
        assert_eq!(
            std::fs::read(&report.members[1].local_path).unwrap(),
            b"<two/>"
        );
        assert_eq!(report.max_depth, 0);
    }

    #[test]
    fn extracts_zip_members_and_rejects_unsupported_compression() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = zip_archive(&[("one.xml", b"<one/>"), ("two.xml", b"<two/>")]);
        let path = write_archive(&dir, "fixture.zip", &bytes);
        let report = extract_archive(&path, &ArchiveLimits::default(), &store(&dir)).unwrap();
        assert_eq!(report.members.len(), 2);
        assert_eq!(report.members[0].digest, Sha256Digest::of_bytes(b"<one/>"));

        // Build a ZIP entry using BZIP2 (method 12), which is outside the
        // pinned allowlist. Patch the compression method in both headers.
        let mut unsupported = zip_archive(&[("one.xml", b"<one/>")]);
        let needle = [0x00, 0x00]; // local header method at offset 8 is easier to patch explicitly
        let _ = needle;
        // Locate local file header 'PK\x03\x04' and central directory 'PK\x01\x02'
        // and set compression method (offset 8 and 10) to 12.
        let mut i = 0;
        while i + 4 <= unsupported.len() {
            if unsupported[i..i + 4] == *b"PK\x03\x04" {
                unsupported[i + 8] = 12;
                unsupported[i + 9] = 0;
            } else if unsupported[i..i + 4] == *b"PK\x01\x02" {
                unsupported[i + 10] = 12;
                unsupported[i + 11] = 0;
            }
            i += 1;
        }
        let path = write_archive(&dir, "bad.zip", &unsupported);
        let error = extract_archive(&path, &ArchiveLimits::default(), &store(&dir)).unwrap_err();
        assert!(
            matches!(error, ArchiveError::UnsupportedCompression { .. }),
            "{error}"
        );
        assert_eq!(error.code(), "UNSUPPORTED_COMPRESSION");
    }

    #[test]
    fn rejects_unknown_archive_extensions() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_archive(&dir, "fixture.bz2", b"not really bzip2");
        let error = extract_archive(&path, &ArchiveLimits::default(), &store(&dir)).unwrap_err();
        assert!(
            matches!(error, ArchiveError::UnsupportedArchive { .. }),
            "{error}"
        );
    }

    #[test]
    fn rejects_parent_traversal_without_leaving_member_blobs() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = tar_gz_with_raw_name("../evil.xml", b"evil");
        let path = write_archive(&dir, "fixture.tar.gz", &bytes);
        let error = extract_tar_gz(&path, &ArchiveLimits::default(), &store(&dir)).unwrap_err();
        assert!(matches!(error, ArchiveError::UnsafePath { .. }), "{error}");
        assert_eq!(blob_count(&dir), 0);
    }

    #[test]
    fn rejects_absolute_paths() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = tar_gz_with_raw_name("/tmp/evil.xml", b"evil");
        let path = write_archive(&dir, "fixture.tar.gz", &bytes);
        let error = extract_tar_gz(&path, &ArchiveLimits::default(), &store(&dir)).unwrap_err();
        assert!(matches!(error, ArchiveError::UnsafePath { .. }), "{error}");
    }

    #[test]
    fn rejects_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let mut builder = Builder::new(Vec::new());
        let mut header = Header::new_gnu();
        header.set_path("link.xml").unwrap();
        header.set_size(0);
        header.set_mode(0o777);
        header.set_entry_type(EntryType::Symlink);
        header.set_link_name("/etc/passwd").unwrap();
        header.set_cksum();
        builder.append(&header, &[][..]).unwrap();
        let tar = builder.into_inner().unwrap();
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&tar).unwrap();
        let bytes = encoder.finish().unwrap();
        let path = write_archive(&dir, "fixture.tar.gz", &bytes);
        let error = extract_tar_gz(&path, &ArchiveLimits::default(), &store(&dir)).unwrap_err();
        assert!(
            matches!(error, ArchiveError::UnsupportedEntryType { .. }),
            "{error}"
        );
    }

    #[test]
    fn enforces_entry_count() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = tar_gz(&[
            ("a.xml", b"a", EntryType::Regular),
            ("b.xml", b"b", EntryType::Regular),
        ]);
        let path = write_archive(&dir, "fixture.tar.gz", &bytes);
        let limits = ArchiveLimits {
            max_entries: 1,
            ..ArchiveLimits::default()
        };
        let error = extract_tar_gz(&path, &limits, &store(&dir)).unwrap_err();
        assert!(
            matches!(error, ArchiveError::EntryLimit { max: 1 }),
            "{error}"
        );
    }

    #[test]
    fn enforces_member_and_total_sizes_without_leaving_blobs() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = tar_gz(&[("a.xml", b"0123456789", EntryType::Regular)]);
        let path = write_archive(&dir, "fixture.tar.gz", &bytes);

        let limits = ArchiveLimits {
            max_member_bytes: 4,
            ..ArchiveLimits::default()
        };
        let error = extract_tar_gz(&path, &limits, &store(&dir)).unwrap_err();
        assert!(
            matches!(error, ArchiveError::MemberTooLarge { .. }),
            "{error}"
        );
        assert_eq!(blob_count(&dir), 0);

        let limits = ArchiveLimits {
            max_total_bytes: 4,
            ..ArchiveLimits::default()
        };
        let error = extract_tar_gz(&path, &limits, &store(&dir)).unwrap_err();
        assert!(
            matches!(error, ArchiveError::TotalTooLarge { max: 4 }),
            "{error}"
        );
        assert_eq!(blob_count(&dir), 0);
    }

    #[test]
    fn enforces_compression_ratio_without_leaving_blobs() {
        let dir = tempfile::tempdir().unwrap();
        let payload = vec![b'a'; 512 * 1024];
        let bytes = tar_gz(&[("large.xml", &payload, EntryType::Regular)]);
        let path = write_archive(&dir, "fixture.tar.gz", &bytes);
        let limits = ArchiveLimits {
            max_compression_ratio: 2,
            ..ArchiveLimits::default()
        };
        let error = extract_tar_gz(&path, &limits, &store(&dir)).unwrap_err();
        assert!(
            matches!(error, ArchiveError::CompressionRatio { .. }),
            "{error}"
        );
        assert_eq!(blob_count(&dir), 0);
    }

    #[test]
    fn accepts_u64_max_archive_and_member_limits_without_overflow() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = tar_gz(&[("a.xml", b"small", EntryType::Regular)]);
        let path = write_archive(&dir, "fixture.tar.gz", &bytes);
        let limits = ArchiveLimits {
            max_archive_bytes: u64::MAX,
            max_member_bytes: u64::MAX,
            max_total_bytes: u64::MAX,
            max_compression_ratio: u64::MAX,
            ..ArchiveLimits::default()
        };
        let report = extract_tar_gz(&path, &limits, &store(&dir)).unwrap();
        assert_eq!(report.members.len(), 1);
    }

    #[test]
    fn rejects_nested_archives_by_default_and_can_extract_one_level() {
        let dir = tempfile::tempdir().unwrap();
        let inner = tar_gz(&[("inner.xml", b"<inner/>", EntryType::Regular)]);
        let outer = tar_gz(&[("inner.tar.gz", &inner, EntryType::Regular)]);
        let path = write_archive(&dir, "fixture.tar.gz", &outer);

        let error = extract_tar_gz(&path, &ArchiveLimits::default(), &store(&dir)).unwrap_err();
        assert!(
            matches!(error, ArchiveError::NestingLimit { max: 0, .. }),
            "{error}"
        );

        let limits = ArchiveLimits {
            max_nesting: 1,
            ..ArchiveLimits::default()
        };
        let report = extract_tar_gz(&path, &limits, &store(&dir)).unwrap();
        assert_eq!(report.members.len(), 2);
        assert_eq!(report.members[0].logical_path, "inner.tar.gz");
        assert_eq!(report.members[1].logical_path, "inner.tar.gz!/inner.xml");
        assert_eq!(report.members[1].parent, Some(0));
        assert_eq!(report.max_depth, 1);
    }

    #[test]
    fn rejects_duplicate_paths() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = tar_gz(&[
            ("same.xml", b"one", EntryType::Regular),
            ("same.xml", b"two", EntryType::Regular),
        ]);
        let path = write_archive(&dir, "fixture.tar.gz", &bytes);
        let error = extract_tar_gz(&path, &ArchiveLimits::default(), &store(&dir)).unwrap_err();
        assert!(
            matches!(error, ArchiveError::DuplicatePath { .. }),
            "{error}"
        );
    }

    #[test]
    fn path_normalization_rejects_windows_and_control_names() {
        let limits = ArchiveLimits::default();
        assert!(normalize_member_path("a/../b", &limits).is_err());
        assert!(normalize_member_path("a\\b", &limits).is_err());
        assert!(normalize_member_path("C:/b", &limits).is_err());
        assert!(normalize_member_path("a/\u{0007}b", &limits).is_err());
        assert_eq!(normalize_member_path("./a//b", &limits).unwrap(), "a/b");
    }

    #[test]
    fn digesting_reader_bounds_unbounded_and_growing_streams() {
        let mut exact = DigestingReader::new(&b"12345678"[..], 8);
        let mut exact_bytes = Vec::new();
        exact.read_to_end(&mut exact_bytes).unwrap();
        assert_eq!(exact.bytes, 8);
        assert!(!exact.exceeded);
        assert_eq!(exact_bytes, b"12345678");
        assert_eq!(exact.finish(), Sha256Digest::of_bytes(b"12345678"));

        let mut unbounded = DigestingReader::new(io::repeat(b'x'), 8);
        let mut collected = Vec::new();
        let error = unbounded.read_to_end(&mut collected).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(unbounded.exceeded);
        assert!(unbounded.bytes <= 8);
        assert!(collected.len() <= 8);

        // A file that grows after an initial bounded read cannot bypass the cap.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("growing.bin");
        std::fs::write(&path, b"1234").unwrap();
        let file = File::open(&path).unwrap();
        let mut growing = DigestingReader::new(file, 8);
        let mut first = [0u8; 4];
        growing.read_exact(&mut first).unwrap();
        assert_eq!(&first, b"1234");
        assert_eq!(growing.bytes, 4);
        {
            let mut append = std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap();
            append.write_all(b"56789012").unwrap();
            append.sync_all().unwrap();
        }
        let mut rest = [0u8; 16];
        let error = growing.read(&mut rest).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(growing.exceeded);
        assert!(growing.bytes <= 8);
    }

    #[cfg(unix)]
    #[test]
    fn fifo_archive_stream_is_bounded_by_max_archive_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("stream.tar.gz");
        let status = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(status.success());

        let bytes = tar_gz(&[("a.xml", b"0123456789abcdef", EntryType::Regular)]);
        assert!(bytes.len() > 16, "test archive unexpectedly tiny");
        let writer_fifo = fifo.clone();
        let writer = std::thread::spawn(move || {
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .open(&writer_fifo)
                .unwrap();
            let _ = file.write_all(&bytes);
            let _ = file.flush();
        });

        let limits = ArchiveLimits {
            max_archive_bytes: 16,
            ..ArchiveLimits::default()
        };
        let error = extract_tar_gz(&fifo, &limits, &store(&dir)).unwrap_err();
        writer.join().unwrap();
        assert!(
            matches!(error, ArchiveError::ArchiveTooLarge { max: 16 }),
            "{error}"
        );
        assert_eq!(blob_count(&dir), 0);
    }

    #[test]
    fn rejects_global_logical_path_collisions_and_duplicate_entries() {
        let dir = tempfile::tempdir().unwrap();
        let inner = tar_gz(&[("member.xml", b"<inner/>", EntryType::Regular)]);
        let limits = ArchiveLimits {
            max_nesting: 1,
            ..ArchiveLimits::default()
        };
        for (name, entries) in [
            (
                "nested-first.tar.gz",
                vec![
                    ("inner.tar.gz", inner.as_slice()),
                    ("inner.tar.gz!/member.xml", b"<literal/>"),
                ],
            ),
            (
                "literal-first.tar.gz",
                vec![
                    ("inner.tar.gz!/member.xml", b"<literal/>"),
                    ("inner.tar.gz", inner.as_slice()),
                ],
            ),
        ] {
            let bytes = tar_gz(
                &entries
                    .iter()
                    .map(|(path, data)| (*path, *data, EntryType::Regular))
                    .collect::<Vec<_>>(),
            );
            let path = write_archive(&dir, name, &bytes);
            let error = extract_tar_gz(&path, &limits, &store(&dir)).unwrap_err();
            assert!(
                matches!(error, ArchiveError::DuplicatePath { .. }),
                "{name}: {error}"
            );
            assert_eq!(blob_count(&dir), 0, "{name}");
        }

        // A directory colliding with an extracted file path is ambiguous.
        let dir_then_file = vec![
            ("dir", b"".as_slice(), EntryType::Directory),
            ("dir", b"file".as_slice(), EntryType::Regular),
        ];
        let file_then_dir = vec![
            ("dir", b"file".as_slice(), EntryType::Regular),
            ("dir", b"".as_slice(), EntryType::Directory),
        ];
        for (name, entries) in [
            ("dir-then-file.tar.gz", dir_then_file),
            ("file-then-dir.tar.gz", file_then_dir),
        ] {
            let bytes = tar_gz(&entries);
            let path = write_archive(&dir, name, &bytes);
            let error = extract_tar_gz(&path, &ArchiveLimits::default(), &store(&dir)).unwrap_err();
            assert!(
                matches!(error, ArchiveError::DuplicatePath { .. }),
                "{name}: {error}"
            );
            assert_eq!(blob_count(&dir), 0, "{name}");
        }

        // Repeated parent-directory entries are normal tar practice (the
        // official DILA/BOFiP feeds repeat parents between subtrees) and
        // must be accepted idempotently.
        let bytes = tar_gz(&[
            ("./", b"", EntryType::Directory),
            (".", b"", EntryType::Directory),
            ("BOFiP/", b"", EntryType::Directory),
            ("BOFiP/a/", b"", EntryType::Directory),
            ("BOFiP/a/one.xml", b"<one/>", EntryType::Regular),
            ("BOFiP/", b"", EntryType::Directory),
            ("BOFiP/b/", b"", EntryType::Directory),
            ("BOFiP/b/two.xml", b"<two/>", EntryType::Regular),
        ]);
        let path = write_archive(&dir, "repeated-dirs.tar.gz", &bytes);
        let report = extract_tar_gz(&path, &ArchiveLimits::default(), &store(&dir)).unwrap();
        assert_eq!(report.members.len(), 2);

        // Non-directory root dot entries must still be rejected.
        let bad = tar_gz(&[("./", b"x", EntryType::Regular)]);
        let bad_path = write_archive(&dir, "bad-dot.tar.gz", &bad);
        assert!(matches!(
            extract_tar_gz(&bad_path, &ArchiveLimits::default(), &store(&dir)).unwrap_err(),
            ArchiveError::UnsafePath { .. }
        ));
        assert!(is_archive_root_dir("."));
        assert!(is_archive_root_dir("./"));
        assert!(!is_archive_root_dir(".//."));
        assert!(!is_archive_root_dir("././"));
    }

    #[test]
    fn persist_rolls_back_published_blobs_after_a_later_failure() {
        let dir = tempfile::tempdir().unwrap();
        let store = ArtifactStore::new(dir.path().join("artifacts"));
        store.ensure_layout().unwrap();

        let mut first_bytes = b"rollback-first".to_vec();
        let second_bytes = b"rollback-second".to_vec();
        loop {
            let first = Sha256Digest::of_bytes(&first_bytes);
            let second = Sha256Digest::of_bytes(&second_bytes);
            if first.to_hex()[..2] != second.to_hex()[..2] {
                break;
            }
            first_bytes.push(b'x');
        }
        let first = store.stage_reader(&first_bytes[..], 1024).unwrap();
        let second = store.stage_reader(&second_bytes[..], 1024).unwrap();
        let first_digest = first.digest;
        let first_path = store.path_for(first_digest);
        let second_path = store.path_for(second.digest);
        // Turn the second digest's prefix directory into a file so
        // create_dir_all fails after the first member has been published.
        std::fs::write(second_path.parent().unwrap(), b"not a directory").unwrap();

        let extractor = Extractor {
            limits: &ArchiveLimits::default(),
            store: &store,
            archive_bytes: 0,
            entries: 2,
            total_bytes: (first_bytes.len() + second_bytes.len()) as u64,
            max_depth: 0,
            logical_paths: HashSet::new(),
            directory_paths: HashSet::new(),
            members: vec![
                PendingMember {
                    path: "first.xml".to_owned(),
                    logical_path: "first.xml".to_owned(),
                    parent: None,
                    depth: 0,
                    is_archive: false,
                    digest: first.digest,
                    byte_length: first.byte_length,
                    staged: first,
                },
                PendingMember {
                    path: "second.xml".to_owned(),
                    logical_path: "second.xml".to_owned(),
                    parent: None,
                    depth: 0,
                    is_archive: false,
                    digest: second.digest,
                    byte_length: second.byte_length,
                    staged: second,
                },
            ],
        };
        let error = extractor
            .persist(Sha256Digest::of_bytes(b"archive"), 7)
            .unwrap_err();
        assert!(matches!(error, ArchiveError::Artifact(_)), "{error}");
        assert!(
            !first_path.exists(),
            "first published blob was not rolled back"
        );
        assert_eq!(
            std::fs::read_dir(store.root().join("tmp")).unwrap().count(),
            0,
            "staged temporary files were not cleaned up"
        );
    }

    #[cfg(unix)]
    #[test]
    fn fifo_zip_stream_reports_archive_too_large_and_cleans_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("stream.zip");
        let status = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(status.success());

        let bytes = zip_archive(&[("a.xml", b"0123456789abcdef")]);
        assert!(bytes.len() > 16, "test zip unexpectedly tiny");
        let writer_fifo = fifo.clone();
        let writer = std::thread::spawn(move || {
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .open(&writer_fifo)
                .unwrap();
            let _ = file.write_all(&bytes);
            let _ = file.flush();
        });

        let limits = ArchiveLimits {
            max_archive_bytes: 16,
            ..ArchiveLimits::default()
        };
        let error = extract_archive(&fifo, &limits, &store(&dir)).unwrap_err();
        writer.join().unwrap();
        assert!(
            matches!(error, ArchiveError::ArchiveTooLarge { max: 16 }),
            "{error}"
        );
        assert_eq!(blob_count(&dir), 0);
        let tmp = dir.path().join("artifacts").join("tmp");
        assert_eq!(std::fs::read_dir(tmp).unwrap().count(), 0);
    }
}
