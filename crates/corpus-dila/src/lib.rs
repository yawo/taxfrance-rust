//! Safe DILA corpus acquisition primitives.
//!
//! This crate deliberately contains no network or database code. It owns the
//! security boundary between untrusted source bytes and the canonical store:
//! checksum verification, content-addressed blob writes and bounded archive
//! extraction.

pub mod archive;
pub mod artifact;

pub use archive::{
    ArchiveError, ArchiveFormat, ArchiveLimits, ArchiveReport, ExtractedMember,
    archive_format_from_path, extract_archive, extract_archive_with_format, extract_tar_gz,
    normalize_member_path,
};
pub use artifact::{
    ArtifactError, ArtifactStore, ChecksumError, StagedBlob, StoredBlob, digest_file, md5_file,
    read_file_limited, verify_sha256_bytes, verify_sha256_file,
};
