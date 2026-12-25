//! Python/Rust parser, chunker and evaluation parity harness.
//!
//! The harness implements the report contract from
//! `04-specs/parity-evaluation.md`: pinned manifests feed the same golden
//! fixtures through the Python differential oracle and the Rust parsers, then
//! produce a machine-readable report that classifies every difference as
//! `exact`, `expected_change`, `regression`, `uncomparable` or `missing_input`.

pub mod capture;
pub mod compare;
pub mod manifest;

use std::path::PathBuf;

use thiserror::Error;

pub use capture::{
    CAPTURE_SCHEMA_VERSION, Capture, CapturedArtifact, CapturedChunk, CapturedDocument,
    CapturedUnit, CapturedWarning, capture_rust,
};
pub use compare::{
    CATEGORY_IDS, CaptureSummary, CategoryReport, CategoryStatus, Classification,
    CompatibilityIssue, CompatibilityReport, DiffClass, DiffSummary, ExpectedChangeRef,
    ExpectedChangeSummary, GateStatus, ParityDiff, ParityReport, REPORT_SCHEMA_VERSION,
    build_report, classify_diff, render_summary,
};
pub use manifest::{
    ExpectedChange, ExpectedChangeRegister, ManifestMember, ParityManifest, ParitySettings,
};

#[derive(Debug, Error)]
pub enum ParityError {
    #[error("failed to read {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse parity manifest {path}: {source}")]
    ManifestToml {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },
    #[error("failed to parse expected-change register {path}: {source}")]
    RegisterToml {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },
    #[error("invalid expected-change register: {0}")]
    InvalidRegister(String),
    #[error("failed to parse capture {path}: {source}")]
    CaptureJson {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("invalid capture: {0}")]
    InvalidCapture(String),
    #[error("failed to parse {source_path}: {message}")]
    Parse {
        source_path: String,
        message: String,
    },
    #[error("failed to write report {path}: {source}")]
    ReportWrite {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid manifest: {0}")]
    InvalidManifest(String),
}

/// Run `eval capture`: parse every manifest member with the Rust adapters and
/// write a normalized capture JSON file.
pub fn run_capture(
    manifest: &std::path::Path,
    out: &std::path::Path,
) -> Result<Capture, ParityError> {
    let capture = capture_rust(manifest)?;
    write_capture(&capture, out)?;
    Ok(capture)
}

/// Serialize a capture to `out`.
pub fn write_capture(capture: &Capture, out: &std::path::Path) -> Result<(), ParityError> {
    let json = serde_json::to_vec_pretty(capture).map_err(|error| {
        ParityError::InvalidCapture(format!("failed to serialize capture: {error}"))
    })?;
    write_bytes(out, &json)
}

/// Run `eval parity`: compare Python and Rust captures against the manifest and
/// optional expected-change register, then write the JSON report.
pub fn run_parity(
    manifest_path: &std::path::Path,
    python_capture_path: &std::path::Path,
    rust_capture_path: &std::path::Path,
    out: &std::path::Path,
) -> Result<ParityReport, ParityError> {
    let manifest = ParityManifest::load(manifest_path)?;
    let python = Capture::load(python_capture_path)?;
    let rust = Capture::load(rust_capture_path)?;
    let register = manifest.load_expected_changes(manifest_path)?;
    let report = build_report(manifest_path, &manifest, &python, &rust, &register)?;
    write_report(&report, out)?;
    Ok(report)
}

/// Serialize a parity report to `out`.
pub fn write_report(report: &ParityReport, out: &std::path::Path) -> Result<(), ParityError> {
    let json = serde_json::to_vec_pretty(report).map_err(|error| {
        ParityError::InvalidCapture(format!("failed to serialize parity report: {error}"))
    })?;
    write_bytes(out, &json)
}

fn write_bytes(out: &std::path::Path, bytes: &[u8]) -> Result<(), ParityError> {
    if let Some(parent) = out.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|source| ParityError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    std::fs::write(out, bytes).map_err(|source| ParityError::Io {
        path: out.to_path_buf(),
        source,
    })
}
