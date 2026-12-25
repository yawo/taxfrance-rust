//! Optional, explicit, offline-safe public open-data delta fetcher.
//!
//! Fetches ONLY from official allowlisted French public-data hosts when explicitly invoked:
//! - `dila-deltas` (`echanges.dila.gouv.fr` — no API key)
//! - `bofip` (`data.economie.gouv.fr` / `bofip.impots.gouv.fr` — no API key)
//! - `judilibre` (`api.piste.gouv.fr` — requires `PISTE_API_KEY` env var; never fakes data)
//!
//! Uses atomic `.part` → rename, enforces a hard byte cap, computes SHA-256, rejects mismatches,
//! and writes a `.sha256` sidecar manifest alongside each downloaded artifact.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use frenchadmin_domain::Sha256Digest;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const DEFAULT_MAX_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024; // 512 MiB

const ALLOWED_HOSTS: &[&str] = &[
    "echanges.dila.gouv.fr",
    "data.economie.gouv.fr",
    "bofip.impots.gouv.fr",
    "api.piste.gouv.fr",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FetchSource {
    DilaDeltas,
    Bofip,
    Judilibre,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FetchManifest {
    pub source: FetchSource,
    pub url: String,
    pub file_path: String,
    pub byte_length: u64,
    pub sha256: String,
}

#[derive(Debug, thiserror::Error)]
pub enum FetchError {
    #[error("disallowed host or non-HTTPS URL: {0}")]
    DisallowedUrl(String),
    #[error("missing required credential: {0}")]
    MissingCredential(String),
    #[error("downloaded file exceeds max size ({size} > {max} bytes)")]
    TooLarge { size: u64, max: u64 },
    #[error("SHA-256 mismatch: expected {expected}, got {actual}")]
    ChecksumMismatch { expected: String, actual: String },
    #[error("download command failed: {0}")]
    CommandFailed(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

pub fn validate_official_url(url: &str) -> Result<(), FetchError> {
    let Some(rest) = url.strip_prefix("https://") else {
        return Err(FetchError::DisallowedUrl(url.to_owned()));
    };
    let host = rest.split('/').next().unwrap_or("");
    let host_no_port = host.split(':').next().unwrap_or("");
    if !ALLOWED_HOSTS
        .iter()
        .any(|allowed| host_no_port.eq_ignore_ascii_case(allowed))
    {
        return Err(FetchError::DisallowedUrl(url.to_owned()));
    }
    Ok(())
}

pub fn sha256_file(path: &Path) -> Result<(u64, String), FetchError> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        hasher.update(&buf[..n]);
    }
    let hex = Sha256Digest::from_bytes(hasher.finalize().into()).to_hex();
    Ok((total, hex))
}

/// Verify a `.part` file's size and optional expected SHA-256, atomically rename it to `dest`,
/// and write `<dest>.sha256`.
pub fn verify_and_commit_download(
    source: FetchSource,
    url: &str,
    part_path: &Path,
    dest_path: &Path,
    expected_sha256: Option<&str>,
    max_bytes: u64,
) -> Result<FetchManifest, FetchError> {
    let (size, actual_sha) = sha256_file(part_path)?;
    if size > max_bytes {
        let _ = fs::remove_file(part_path);
        return Err(FetchError::TooLarge {
            size,
            max: max_bytes,
        });
    }
    if let Some(exp) = expected_sha256 {
        let exp_norm = exp.trim().to_ascii_lowercase();
        if !exp_norm.is_empty() && actual_sha != exp_norm {
            let _ = fs::remove_file(part_path);
            return Err(FetchError::ChecksumMismatch {
                expected: exp_norm,
                actual: actual_sha,
            });
        }
    }
    if let Some(parent) = dest_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    fs::rename(part_path, dest_path)?;
    let sidecar = PathBuf::from(format!("{}.sha256", dest_path.display()));
    let file_name = dest_path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "artifact".to_owned());
    fs::write(&sidecar, format!("{actual_sha}  {file_name}\n"))?;
    Ok(FetchManifest {
        source,
        url: url.to_owned(),
        file_path: dest_path.display().to_string(),
        byte_length: size,
        sha256: actual_sha,
    })
}

/// Check credential requirement for `judilibre` without making any network call.
pub fn check_judilibre_credential() -> Result<String, FetchError> {
    std::env::var("PISTE_API_KEY")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            FetchError::MissingCredential(
                "PISTE_API_KEY is not set; obtain a free key from piste.gouv.fr before fetching Judilibre".to_owned(),
            )
        })
}

/// Download an allowlisted official HTTPS URL atomically into `out_dir/<filename>` via `curl`.
pub fn fetch_official_artifact(
    source: FetchSource,
    url: &str,
    out_dir: &Path,
    filename: &str,
    expected_sha256: Option<&str>,
    max_bytes: u64,
) -> Result<FetchManifest, FetchError> {
    validate_official_url(url)?;
    let bearer = if source == FetchSource::Judilibre {
        Some(check_judilibre_credential()?)
    } else {
        None
    };
    fs::create_dir_all(out_dir)?;
    let dest = out_dir.join(filename);
    let part = out_dir.join(format!("{filename}.part"));
    let mut cmd = Command::new("curl");
    cmd.args([
        "--fail",
        "--silent",
        "--show-error",
        "--location",
        "--retry",
        "2",
        "--retry-delay",
        "2",
        "--proto",
        "=https",
        "--max-filesize",
        &max_bytes.to_string(),
        "--output",
    ])
    .arg(&part);
    if let Some(key) = bearer {
        cmd.args(["--header", &format!("KeyId: {key}")]);
    }
    cmd.arg(url);
    let output = cmd.output().map_err(|e| {
        let _ = fs::remove_file(&part);
        FetchError::CommandFailed(format!("failed to execute curl: {e}"))
    })?;
    if !output.status.success() {
        let _ = fs::remove_file(&part);
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(FetchError::CommandFailed(stderr.trim().to_owned()));
    }
    verify_and_commit_download(source, url, &part, &dest, expected_sha256, max_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn validates_allowlist_and_commits_verified_download() {
        assert!(validate_official_url("https://echanges.dila.gouv.fr/OPENDATA/LEGI/").is_ok());
        assert!(validate_official_url("http://echanges.dila.gouv.fr/foo").is_err());
        assert!(validate_official_url("https://evil.example.com/archive.tgz").is_err());

        let dir = tempdir().unwrap();
        let part = dir.path().join("delta.tar.gz.part");
        let dest = dir.path().join("delta.tar.gz");
        fs::write(&part, b"official-bytes").unwrap();
        let (_, expected) = sha256_file(&part).unwrap();

        let manifest = verify_and_commit_download(
            FetchSource::DilaDeltas,
            "https://echanges.dila.gouv.fr/OPENDATA/LEGI/delta.tar.gz",
            &part,
            &dest,
            Some(&expected),
            1024,
        )
        .unwrap();
        assert_eq!(manifest.sha256, expected);
        assert!(dest.exists());
        assert!(!part.exists());
        assert!(dir.path().join("delta.tar.gz.sha256").exists());

        // Mismatch removes .part file and rejects.
        fs::write(&part, b"tampered").unwrap();
        let err = verify_and_commit_download(
            FetchSource::DilaDeltas,
            "https://echanges.dila.gouv.fr/OPENDATA/LEGI/delta.tar.gz",
            &part,
            &dest,
            Some(&expected),
            1024,
        );
        assert!(matches!(err, Err(FetchError::ChecksumMismatch { .. })));
        assert!(!part.exists());

        // Size limit guard.
        fs::write(&part, b"0123456789").unwrap();
        let err = verify_and_commit_download(
            FetchSource::Bofip,
            "https://data.economie.gouv.fr/file.tgz",
            &part,
            &dest,
            None,
            4,
        );
        assert!(matches!(err, Err(FetchError::TooLarge { .. })));
    }
}
