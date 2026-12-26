//! Content-addressed ingest orchestration.
//!
//! M1 adds verified raw-artifact storage, bounded archive extraction, an
//! artifact DAG and per-member quarantine. The node-key contract remains
//! `(input_digest, transform, transform_version, config_digest,
//! dependency_fingerprint)`; `source_key` is part of the dependency
//! fingerprint because it is embedded in normalized text-unit identity.
//!
//! Canonical rows and nodes are written to a staging generation and promoted
//! atomically only after the whole source is accepted. Rejected archives leave
//! no canonical documents or member artifact records behind.

pub mod fetch;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use frenchadmin_corpus_dila::{
    ArchiveError, ArchiveLimits, ArtifactError, ArtifactStore, ChecksumError,
    archive_format_from_path, extract_archive_with_format, md5_file, read_file_limited,
    verify_sha256_bytes,
};
use frenchadmin_domain::{ArtifactId, CanonicalHasher, Corpus, Sha256Digest, SourceArtifact};
use frenchadmin_parser::{
    BOFIP_NORMALIZER_VERSION, JADE_NORMALIZER_VERSION, LEGI_NORMALIZER_VERSION, ParseError,
    ParseLimits, ParseReport, ParseWarning, ParsedDocument, parse_bofip_member, parse_member,
};
use frenchadmin_store_sqlite::{
    ArtifactEdgeRecord, GenerationBundle, IngestRun, NodeClaim, NodeCompletion, PipelineNode,
    QuarantineRecord, SqliteStore, StoreError,
};
use serde::{Deserialize, Serialize};
// Re-exported for embedders that construct requests directly.
pub use frenchadmin_parser::ChunkSpec;
use thiserror::Error;
use uuid::Uuid;

pub const TRANSFORM_NAME: &str = "parse-legi";
pub const TRANSFORM_VERSION: &str = "m1.1";
pub const JADE_TRANSFORM_NAME: &str = "parse-jade";
pub const JADE_TRANSFORM_VERSION: &str = "m2.0";
pub const BOFIP_TRANSFORM_NAME: &str = "parse-bofip";
pub const BOFIP_TRANSFORM_VERSION: &str = "m2.0";
/// File names of the BOFiP document pair inside a feed directory.
const BOFIP_DOCUMENT_XML: &str = "document.xml";
const BOFIP_DATA_HTML: &str = "data.html";
pub const EXTRACT_TRANSFORM_NAME: &str = "extract-archive";
pub const EXTRACT_TRANSFORM_VERSION: &str = "m1.2";

/// Parse-transform identity for a corpus: (name, version, normalizer
/// version). The transform name is part of the node key and config digest,
/// so each corpus has independent node identities.
fn parse_transform(
    corpus: Corpus,
) -> Result<(&'static str, &'static str, &'static str), IngestError> {
    match corpus {
        Corpus::Legi => Ok((TRANSFORM_NAME, TRANSFORM_VERSION, LEGI_NORMALIZER_VERSION)),
        Corpus::Jade => Ok((
            JADE_TRANSFORM_NAME,
            JADE_TRANSFORM_VERSION,
            JADE_NORMALIZER_VERSION,
        )),
        Corpus::Bofip => Ok((
            BOFIP_TRANSFORM_NAME,
            BOFIP_TRANSFORM_VERSION,
            BOFIP_NORMALIZER_VERSION,
        )),
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct IngestSettings {
    pub archive_limits: ArchiveLimits,
    pub parse_limits: ParseLimits,
    pub allow_partial_generation: bool,
    pub require_checksum: bool,
    #[serde(default)]
    pub tax_only: bool,
}

#[derive(Clone, Debug)]
pub struct IngestRequest {
    pub corpus: Corpus,
    pub path: PathBuf,
    pub source_url: Option<String>,
    pub license_id: String,
    pub source_key: Option<String>,
    pub expected_sha256: Option<Sha256Digest>,
    pub expected_md5: Option<String>,
    pub source_published_at: Option<DateTime<Utc>>,
    pub artifact_dir: PathBuf,
    pub resume: bool,
    pub chunk_spec: ChunkSpec,
    pub settings: IngestSettings,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IngestReport {
    pub run_id: String,
    pub node_key: String,
    pub artifact_id: String,
    pub artifact_sha256: String,
    pub source_key: String,
    pub document_ids: Vec<String>,
    pub version_ids: Vec<String>,
    pub fingerprint: String,
    pub documents: usize,
    pub versions: usize,
    pub units: usize,
    pub chunks: usize,
    pub skipped: bool,
    pub warnings: Vec<ParseWarning>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MemberFailure {
    pub path: String,
    pub artifact_id: String,
    pub error_code: String,
    pub message: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ArchiveIngestReport {
    pub run_id: String,
    pub archive_artifact_id: String,
    pub archive_sha256: String,
    pub source_key: String,
    pub archive_byte_length: u64,
    pub extract_node_key: String,
    pub manifest_digest: String,
    pub fingerprint: String,
    pub state: String,
    pub accepted: bool,
    pub skipped: bool,
    pub documents: usize,
    pub versions: usize,
    pub units: usize,
    pub chunks: usize,
    pub ignored_members: usize,
    pub members: Vec<IngestReport>,
    pub failures: Vec<MemberFailure>,
}

#[derive(Debug, Error)]
pub enum IngestError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("store error: {0}")]
    Store(#[from] StoreError),
    #[error("parse error: {0}")]
    Parse(#[from] ParseError),
    #[error("archive error: {0}")]
    Archive(#[from] ArchiveError),
    #[error("artifact error: {0}")]
    Artifact(#[from] ArtifactError),
    #[error("checksum error: {0}")]
    Checksum(#[from] ChecksumError),
    #[error("checksum mismatch: expected {expected}, got {actual}")]
    ChecksumMismatch { expected: String, actual: String },
    #[error("MD5 checksum mismatch: expected {expected}, got {actual}")]
    Md5Mismatch { expected: String, actual: String },
    #[error("configuration requires a source SHA-256 checksum")]
    ChecksumRequired,
    #[error("ingest node is already running until {lease_until}; retry later or pass --resume")]
    InProgress { lease_until: String },
    #[error("unsupported corpus for ingest: {0}")]
    UnsupportedCorpus(Corpus),
    #[error("invalid ingest request: {0}")]
    InvalidRequest(String),
}

impl IngestError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Io(_) => "IO_ERROR",
            Self::Store(_) => "STORE_ERROR",
            Self::Parse(_) => "PARSE_ERROR",
            Self::Archive(_) => "ARCHIVE_ERROR",
            Self::Artifact(_) => "ARTIFACT_ERROR",
            Self::Checksum(_) | Self::ChecksumMismatch { .. } => "CHECKSUM_ERROR",
            Self::Md5Mismatch { .. } => "MD5_CHECKSUM_ERROR",
            Self::ChecksumRequired => "CHECKSUM_REQUIRED",
            Self::InProgress { .. } => "IN_PROGRESS",
            Self::UnsupportedCorpus(_) => "UNSUPPORTED_CORPUS",
            Self::InvalidRequest(_) => "INVALID_REQUEST",
        }
    }
}

enum MemberRun {
    Skipped(IngestReport),
    Started(MemberStarted),
}

struct MemberStarted {
    report: IngestReport,
    documents: Vec<ParsedDocument>,
    completion: NodeCompletion,
}

#[derive(Clone)]
pub struct IngestService {
    store: SqliteStore,
}

impl IngestService {
    pub fn new(store: SqliteStore) -> Self {
        Self { store }
    }

    pub fn store(&self) -> &SqliteStore {
        &self.store
    }

    pub fn ingest_file(&self, request: &IngestRequest) -> Result<IngestReport, IngestError> {
        if !matches!(request.corpus, Corpus::Legi | Corpus::Jade | Corpus::Bofip) {
            return Err(IngestError::UnsupportedCorpus(request.corpus));
        }
        let (transform_name, transform_version, _) = parse_transform(request.corpus)?;
        let bofip_html = if request.corpus == Corpus::Bofip {
            Some(load_bofip_data_html(request)?)
        } else {
            None
        };

        let max_bytes = request
            .settings
            .parse_limits
            .max_member_bytes
            .min(request.settings.archive_limits.max_member_bytes);
        let artifact_store = ArtifactStore::new(&request.artifact_dir);
        let (blob, source_digest) = self.receive_source(request, &artifact_store, max_bytes)?;
        let source_key = request
            .source_key
            .clone()
            .unwrap_or_else(|| default_source_key(&request.path, blob.digest));
        let source_url = request
            .source_url
            .clone()
            .unwrap_or_else(|| format!("file://{}", request.path.display()));
        let artifact = make_artifact(
            request,
            source_key,
            source_url,
            blob.digest,
            blob.byte_length,
            blob.path.display().to_string(),
            Utc::now(),
            source_digest,
        );
        // Raw source provenance survives aborted parse nodes.
        self.store.put_source(&artifact)?;

        let node_key_seed = parse_config_digest(request)?;
        let node_key = node_key(
            transform_name,
            transform_version,
            artifact.sha256,
            &artifact.source_key,
            node_key_seed,
        );
        let run_id = Uuid::new_v4().to_string();
        let started_at = Utc::now().to_rfc3339();
        let lease_until = (Utc::now() + Duration::seconds(300)).to_rfc3339();
        let lease_node = PipelineNode {
            node_key: node_key.clone(),
            run_id: run_id.clone(),
            stage: "parse".to_owned(),
            input_digest: artifact.sha256.to_hex(),
            transform_version: transform_version.to_owned(),
            config_digest: node_key_seed.to_hex(),
            dependency_fingerprint: artifact.source_key.clone(),
            state: "running".to_owned(),
            output_digest: None,
            attempt: 0,
            lease_until: Some(lease_until),
            error_code: None,
            started_at: Some(started_at.clone()),
            finished_at: None,
        };

        match self
            .store
            .claim_node(&lease_node, request.resume)
            .map_err(map_claim_error)?
        {
            NodeClaim::AlreadySucceeded(existing) => self.skipped_report(&artifact, &existing),
            NodeClaim::Started(claimed) => {
                let attempt = claimed.attempt;
                let run_id = claimed.run_id.clone();
                let outcome = (|| -> Result<IngestReport, IngestError> {
                    let started = match self.run_member_node(
                        &artifact,
                        None,
                        request,
                        &run_id,
                        &node_key_seed,
                        Some(claimed.clone()),
                        bofip_html.as_deref(),
                    )? {
                        MemberRun::Skipped(report) => return Ok(report),
                        MemberRun::Started(started) => started,
                    };

                    test_crash("before_success");
                    let generation_id = Uuid::new_v4().to_string();
                    let manifest_digest = artifact.sha256.to_hex();
                    let completion = started.completion.clone();
                    let run = IngestRun {
                        run_id: run_id.clone(),
                        corpus: request.corpus,
                        started_at: started_at.clone(),
                        finished_at: Some(Utc::now().to_rfc3339()),
                        state: "succeeded".to_owned(),
                        fingerprint: Some(started.report.fingerprint.clone()),
                        documents: started.report.documents as i64,
                        versions: started.report.versions as i64,
                        units: started.report.units as i64,
                        chunks: started.report.chunks as i64,
                    };
                    self.promote(
                        &generation_id,
                        request.corpus,
                        &manifest_digest,
                        std::slice::from_ref(&artifact),
                        &[],
                        &started.documents,
                        std::slice::from_ref(&completion),
                        Some(&run),
                    )?;
                    Ok(started.report)
                })();

                match outcome {
                    Ok(report) => Ok(report),
                    Err(error) => {
                        let _ = self
                            .store
                            .fail_node_attempt(&node_key, attempt, error.code());
                        Err(error)
                    }
                }
            }
        }
    }

    pub fn ingest_archive(
        &self,
        request: &IngestRequest,
    ) -> Result<ArchiveIngestReport, IngestError> {
        if !matches!(request.corpus, Corpus::Legi | Corpus::Jade | Corpus::Bofip) {
            return Err(IngestError::UnsupportedCorpus(request.corpus));
        }

        let artifact_store = ArtifactStore::new(&request.artifact_dir);
        let (blob, source_digest) = self.receive_source(
            request,
            &artifact_store,
            request.settings.archive_limits.max_archive_bytes,
        )?;
        let source_key = request
            .source_key
            .clone()
            .unwrap_or_else(|| default_source_key(&request.path, blob.digest));
        let source_url = request
            .source_url
            .clone()
            .unwrap_or_else(|| format!("file://{}", request.path.display()));
        let archive_artifact = make_artifact(
            request,
            source_key.clone(),
            source_url.clone(),
            blob.digest,
            blob.byte_length,
            blob.path.display().to_string(),
            Utc::now(),
            source_digest,
        );
        let archive_format = archive_format_from_path(&request.path);
        // Raw source provenance survives aborted extraction nodes.
        self.store.put_source(&archive_artifact)?;

        let extract_config = extract_config_digest(request);
        let extract_node_key = node_key(
            EXTRACT_TRANSFORM_NAME,
            EXTRACT_TRANSFORM_VERSION,
            archive_artifact.sha256,
            &archive_artifact.source_key,
            extract_config,
        );

        let run_id = Uuid::new_v4().to_string();
        let started_at = Utc::now().to_rfc3339();
        let lease_until = (Utc::now() + Duration::seconds(300)).to_rfc3339();
        let lease_node = PipelineNode {
            node_key: extract_node_key.clone(),
            run_id: run_id.clone(),
            stage: "extract".to_owned(),
            input_digest: archive_artifact.sha256.to_hex(),
            transform_version: EXTRACT_TRANSFORM_VERSION.to_owned(),
            config_digest: extract_config.to_hex(),
            dependency_fingerprint: archive_artifact.source_key.clone(),
            state: "running".to_owned(),
            output_digest: None,
            attempt: 0,
            lease_until: Some(lease_until),
            error_code: None,
            started_at: Some(started_at.clone()),
            finished_at: None,
        };

        match self
            .store
            .claim_node(&lease_node, request.resume)
            .map_err(map_claim_error)?
        {
            NodeClaim::AlreadySucceeded(existing) => {
                match self.archive_skip_report(
                    request,
                    &archive_artifact,
                    &extract_node_key,
                    &existing,
                )? {
                    Some(report) => Ok(report),
                    None => Err(IngestError::Store(StoreError::InvalidMetadata(
                        "succeeded extract node is missing member state".to_owned(),
                    ))),
                }
            }
            NodeClaim::Started(claimed) => {
                let attempt = claimed.attempt;
                let run_id = claimed.run_id.clone();
                let mut pending = Vec::<NodeCompletion>::new();
                let result = self.run_archive_claimed(
                    request,
                    &artifact_store,
                    &archive_artifact,
                    source_key,
                    source_url,
                    &extract_node_key,
                    &run_id,
                    &started_at,
                    attempt,
                    extract_config,
                    archive_format,
                    &mut pending,
                );
                match result {
                    Ok(report) => {
                        if report.accepted {
                            Ok(report)
                        } else {
                            for completion in &pending {
                                let _ = self.store.fail_node_attempt(
                                    &completion.node_key,
                                    completion.attempt,
                                    "GENERATION_REJECTED",
                                );
                            }
                            let _ = self.store.fail_node_attempt(
                                &extract_node_key,
                                attempt,
                                "GENERATION_REJECTED",
                            );
                            Ok(report)
                        }
                    }
                    Err(error) => {
                        for completion in &pending {
                            let _ = self.store.fail_node_attempt(
                                &completion.node_key,
                                completion.attempt,
                                error.code(),
                            );
                        }
                        let _ =
                            self.store
                                .fail_node_attempt(&extract_node_key, attempt, error.code());
                        Err(error)
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn run_archive_claimed(
        &self,
        request: &IngestRequest,
        artifact_store: &ArtifactStore,
        archive_artifact: &SourceArtifact,
        source_key: String,
        source_url: String,
        extract_node_key: &str,
        run_id: &str,
        started_at: &str,
        attempt: i64,
        extract_config: Sha256Digest,
        archive_format: Option<frenchadmin_corpus_dila::ArchiveFormat>,
        pending: &mut Vec<NodeCompletion>,
    ) -> Result<ArchiveIngestReport, IngestError> {
        let _ = extract_config;
        let Some(format) = archive_format else {
            return Err(IngestError::Archive(ArchiveError::UnsupportedArchive {
                path: request.path.display().to_string(),
            }));
        };
        let extraction = extract_archive_with_format(
            Path::new(&archive_artifact.local_path),
            format,
            &request.settings.archive_limits,
            artifact_store,
        )?;

        test_crash("extract");

        let mut member_artifacts = Vec::with_capacity(extraction.members.len());
        for member in &extraction.members {
            let member_url = format!("{}!/{}", source_url, member.logical_path);
            member_artifacts.push(make_artifact(
                request,
                member.logical_path.clone(),
                member_url,
                member.digest,
                member.byte_length,
                member.local_path.display().to_string(),
                archive_artifact.retrieved_at,
                None,
            ));
        }

        let mut edges = Vec::with_capacity(member_artifacts.len());
        for (index, member) in extraction.members.iter().enumerate() {
            let parent = match member.parent {
                Some(parent_index) => &member_artifacts[parent_index],
                None => archive_artifact,
            };
            edges.push(ArtifactEdgeRecord {
                parent_artifact_id: parent.artifact_id.clone(),
                child_artifact_id: member_artifacts[index].artifact_id.clone(),
                relation: "contains".to_owned(),
            });
        }
        let mut artifacts = Vec::with_capacity(member_artifacts.len() + 1);
        artifacts.push(archive_artifact.clone());
        artifacts.extend(member_artifacts.iter().cloned());

        let mut reports = Vec::new();
        let mut failures = Vec::new();
        let mut ignored_members = 0usize;
        let mut parsed_documents = Vec::new();

        // BOFiP documents pair each document.xml with a data.html sibling in
        // the same archive directory, exactly like the Python pair dispatch.
        let bofip_data_html: HashMap<String, PathBuf> = if request.corpus == Corpus::Bofip {
            extraction
                .members
                .iter()
                .filter_map(|member| {
                    let path = Path::new(&member.logical_path);
                    if path.file_name()?.to_str()? != BOFIP_DATA_HTML {
                        return None;
                    }
                    let parent = path.parent()?.to_string_lossy().into_owned();
                    Some((parent, member.local_path.clone()))
                })
                .collect()
        } else {
            HashMap::new()
        };

        for (member, artifact) in extraction.members.iter().zip(&member_artifacts) {
            if member.is_archive {
                continue;
            }
            if !is_xml(&member.logical_path) {
                ignored_members += 1;
                continue;
            }
            if request.settings.tax_only
                && request.corpus == Corpus::Legi
                && !frenchadmin_parser::is_tax_legi_archive_path(&member.logical_path)
            {
                ignored_members += 1;
                continue;
            }
            if request.corpus == Corpus::Bofip
                && Path::new(&member.logical_path)
                    .file_name()
                    .and_then(|name| name.to_str())
                    != Some(BOFIP_DOCUMENT_XML)
            {
                ignored_members += 1;
                continue;
            }

            let bofip_html = if request.corpus == Corpus::Bofip {
                let parent = Path::new(&member.logical_path)
                    .parent()
                    .map(|parent| parent.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let Some(html_path) = bofip_data_html.get(&parent) else {
                    let failure = self.quarantine_failure(
                        artifact,
                        "BOFIP_MISSING_DATA_HTML",
                        "document directory has no data.html part",
                    )?;
                    failures.push(failure);
                    continue;
                };
                match read_file_limited(html_path, request.settings.parse_limits.max_member_bytes) {
                    Ok(bytes) => Some(bytes),
                    Err(error) => {
                        let failure = self.quarantine_failure(
                            artifact,
                            "BOFIP_DATA_HTML_READ_ERROR",
                            &error.to_string(),
                        )?;
                        failures.push(failure);
                        continue;
                    }
                }
            } else {
                None
            };

            let bytes = match read_file_limited(
                Path::new(&artifact.local_path),
                request.settings.parse_limits.max_member_bytes,
            ) {
                Ok(bytes) => bytes,
                Err(error) => {
                    let failure =
                        self.quarantine_failure(artifact, "MEMBER_READ_ERROR", &error.to_string())?;
                    failures.push(failure);
                    continue;
                }
            };
            if let Err(error) = verify_sha256_bytes(&bytes, artifact.sha256) {
                let failure =
                    self.quarantine_failure(artifact, "MEMBER_CHECKSUM_ERROR", &error.to_string())?;
                failures.push(failure);
                continue;
            }

            if request.settings.tax_only
                && request.corpus == Corpus::Jade
                && !frenchadmin_parser::is_tax_jade_xml(&bytes)
            {
                ignored_members += 1;
                continue;
            }

            let config_digest = parse_config_digest(request)?;
            match self.run_member_node(
                artifact,
                Some(&bytes),
                request,
                run_id,
                &config_digest,
                None,
                bofip_html.as_deref(),
            ) {
                Ok(MemberRun::Skipped(report)) => reports.push(report),
                Ok(MemberRun::Started(started)) => {
                    parsed_documents.extend(started.documents);
                    pending.push(started.completion);
                    reports.push(started.report);
                }
                Err(IngestError::Parse(error)) => {
                    // run_member_node already failed the attempt and wrote quarantine.
                    failures.push(MemberFailure {
                        path: artifact.source_key.clone(),
                        artifact_id: artifact.artifact_id.0.clone(),
                        error_code: error.code().to_owned(),
                        message: error.to_string(),
                    });
                }
                Err(other) => return Err(other),
            }
        }

        reports.sort_by(|left, right| {
            left.source_key
                .cmp(&right.source_key)
                .then_with(|| left.artifact_id.cmp(&right.artifact_id))
        });
        failures.sort_by(|left, right| {
            left.path
                .cmp(&right.path)
                .then_with(|| left.artifact_id.cmp(&right.artifact_id))
                .then_with(|| left.error_code.cmp(&right.error_code))
        });

        let accepted = failures.is_empty() || request.settings.allow_partial_generation;
        let state = if failures.is_empty() {
            "succeeded"
        } else if accepted {
            "partial"
        } else {
            "failed"
        };
        let fingerprint = archive_fingerprint(
            archive_artifact.sha256,
            extraction
                .members
                .iter()
                .zip(&member_artifacts)
                .map(|(member, artifact)| {
                    let report = reports.iter().find(|report| {
                        report.artifact_id == artifact.artifact_id.0
                            && report.source_key == artifact.source_key
                    });
                    (
                        member.logical_path.clone(),
                        member.digest,
                        report.map(|report| report.fingerprint.as_str()),
                    )
                }),
        );

        let documents = reports.iter().map(|report| report.documents).sum();
        let versions = reports.iter().map(|report| report.versions).sum();
        let units = reports.iter().map(|report| report.units).sum();
        let chunks = reports.iter().map(|report| report.chunks).sum();
        let manifest_digest = extraction.manifest_digest.to_hex();
        let run = IngestRun {
            run_id: run_id.to_owned(),
            corpus: request.corpus,
            started_at: started_at.to_owned(),
            finished_at: Some(Utc::now().to_rfc3339()),
            state: state.to_owned(),
            fingerprint: Some(fingerprint.to_hex()),
            documents: documents as i64,
            versions: versions as i64,
            units: units as i64,
            chunks: chunks as i64,
        };

        if accepted {
            let generation_id = Uuid::new_v4().to_string();
            let mut nodes = Vec::with_capacity(pending.len() + 1);
            nodes.push(NodeCompletion {
                node_key: extract_node_key.to_owned(),
                attempt,
                output_digest: manifest_digest.clone(),
            });
            nodes.extend(pending.iter().cloned());
            self.promote(
                &generation_id,
                request.corpus,
                &manifest_digest,
                &artifacts,
                &edges,
                &parsed_documents,
                &nodes,
                Some(&run),
            )?;
        } else {
            self.store.record_ingest_run(&run)?;
        }

        Ok(ArchiveIngestReport {
            run_id: run_id.to_owned(),
            archive_artifact_id: archive_artifact.artifact_id.0.clone(),
            archive_sha256: archive_artifact.sha256.to_hex(),
            source_key,
            archive_byte_length: archive_artifact.byte_length,
            extract_node_key: extract_node_key.to_owned(),
            manifest_digest,
            fingerprint: fingerprint.to_hex(),
            state: state.to_owned(),
            accepted,
            skipped: false,
            documents,
            versions,
            units,
            chunks,
            ignored_members,
            members: reports,
            failures,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn run_member_node(
        &self,
        artifact: &SourceArtifact,
        preloaded: Option<&[u8]>,
        request: &IngestRequest,
        run_id: &str,
        config_digest: &Sha256Digest,
        claimed_node: Option<PipelineNode>,
        bofip_html: Option<&[u8]>,
    ) -> Result<MemberRun, IngestError> {
        let (transform_name, transform_version, _) = parse_transform(request.corpus)?;
        let node_key = node_key(
            transform_name,
            transform_version,
            artifact.sha256,
            &artifact.source_key,
            *config_digest,
        );
        let claimed = match claimed_node {
            Some(node) => node,
            None => {
                let lease_until = (Utc::now() + Duration::seconds(300)).to_rfc3339();
                let started_at = Utc::now().to_rfc3339();
                let lease_node = PipelineNode {
                    node_key: node_key.clone(),
                    run_id: run_id.to_owned(),
                    stage: "parse".to_owned(),
                    input_digest: artifact.sha256.to_hex(),
                    transform_version: transform_version.to_owned(),
                    config_digest: config_digest.to_hex(),
                    dependency_fingerprint: artifact.source_key.clone(),
                    state: "running".to_owned(),
                    output_digest: None,
                    attempt: 0,
                    lease_until: Some(lease_until),
                    error_code: None,
                    started_at: Some(started_at),
                    finished_at: None,
                };
                match self
                    .store
                    .claim_node(&lease_node, request.resume)
                    .map_err(map_claim_error)?
                {
                    NodeClaim::AlreadySucceeded(existing) => {
                        return Ok(MemberRun::Skipped(
                            self.skipped_report(artifact, &existing)?,
                        ));
                    }
                    NodeClaim::Started(claimed) => claimed,
                }
            }
        };

        let attempt = claimed.attempt;
        test_crash("node_started");

        let owned;
        let bytes: &[u8] = match preloaded {
            Some(bytes) => bytes,
            None => {
                match read_file_limited(
                    Path::new(&artifact.local_path),
                    request.settings.parse_limits.max_member_bytes,
                ) {
                    Ok(bytes) => {
                        owned = bytes;
                        &owned
                    }
                    Err(error) => {
                        let code = "MEMBER_READ_ERROR";
                        self.store.fail_node_attempt(&node_key, attempt, code)?;
                        self.record_quarantine_for(artifact, code, &error.to_string())?;
                        return Err(IngestError::Artifact(error));
                    }
                }
            }
        };

        let parsed_result: Result<ParseReport, ParseError> = if request.corpus == Corpus::Bofip {
            match bofip_html {
                Some(html) => parse_bofip_member(
                    bytes,
                    html,
                    &artifact.source_key,
                    artifact,
                    artifact.retrieved_at,
                    &request.chunk_spec,
                    &request.settings.parse_limits,
                ),
                None => Err(ParseError::MissingField("data.html")),
            }
        } else {
            parse_member(
                request.corpus,
                bytes,
                &artifact.source_key,
                artifact,
                artifact.retrieved_at,
                &request.chunk_spec,
                &request.settings.parse_limits,
            )
        };
        let mut parsed = match parsed_result {
            Ok(parsed) => parsed,
            Err(error) => {
                let code = error.code();
                self.store.fail_node_attempt(&node_key, attempt, code)?;
                self.record_quarantine_for(artifact, code, &error.to_string())?;
                return Err(IngestError::Parse(error));
            }
        };
        if request.settings.tax_only && request.corpus == Corpus::Legi {
            parsed.documents.retain(|d| {
                frenchadmin_parser::is_tax_legi_parent(d.document.parent_source_id.as_deref())
            });
        }

        test_crash("parse");

        let mut document_ids = Vec::new();
        let mut version_ids = Vec::new();
        let mut units = 0usize;
        let mut chunks = 0usize;
        let mut fingerprint_hasher = CanonicalHasher::new("frenchadmin.ingest_fingerprint/v1");
        for document in &parsed.documents {
            document_ids.push(document.document.document_id.to_string());
            version_ids.push(document.version.version_id.to_string());
            units += document.units.len();
            chunks += document.chunks.len();
            feed_fingerprint(&mut fingerprint_hasher, document);
        }
        let fingerprint = fingerprint_hasher.finish().to_hex();
        let report = IngestReport {
            run_id: run_id.to_owned(),
            node_key: node_key.clone(),
            artifact_id: artifact.artifact_id.0.clone(),
            artifact_sha256: artifact.sha256.to_hex(),
            source_key: artifact.source_key.clone(),
            document_ids,
            version_ids,
            fingerprint: fingerprint.clone(),
            documents: parsed.documents.len(),
            versions: parsed.documents.len(),
            units,
            chunks,
            skipped: false,
            warnings: parsed.warnings,
        };
        let completion = NodeCompletion {
            node_key,
            attempt,
            output_digest: fingerprint,
        };
        Ok(MemberRun::Started(MemberStarted {
            report,
            documents: parsed.documents,
            completion,
        }))
    }

    #[allow(clippy::too_many_arguments)]
    fn promote(
        &self,
        generation_id: &str,
        corpus: Corpus,
        manifest_digest: &str,
        artifacts: &[SourceArtifact],
        edges: &[ArtifactEdgeRecord],
        documents: &[ParsedDocument],
        nodes: &[NodeCompletion],
        ingest_run: Option<&IngestRun>,
    ) -> Result<(), IngestError> {
        self.store
            .begin_generation(generation_id, corpus, manifest_digest)?;
        let bundle = GenerationBundle {
            generation_id,
            corpus,
            manifest_digest,
            artifacts,
            edges,
            documents,
            nodes,
            ingest_run,
        };
        if let Err(error) = self.store.publish_generation(&bundle) {
            let _ = self.store.fail_generation(generation_id);
            return Err(IngestError::Store(error));
        }
        Ok(())
    }

    fn skipped_report(
        &self,
        artifact: &SourceArtifact,
        node: &PipelineNode,
    ) -> Result<IngestReport, IngestError> {
        let records = self.store.provenance_records(
            &artifact.artifact_id,
            artifact.corpus,
            &artifact.source_key,
        )?;
        Ok(IngestReport {
            run_id: node.run_id.clone(),
            node_key: node.node_key.clone(),
            artifact_id: artifact.artifact_id.0.clone(),
            artifact_sha256: artifact.sha256.to_hex(),
            source_key: artifact.source_key.clone(),
            documents: records.document_ids.len(),
            versions: records.version_ids.len(),
            units: records.units as usize,
            chunks: records.chunks as usize,
            document_ids: records.document_ids,
            version_ids: records.version_ids,
            fingerprint: node.output_digest.clone().unwrap_or_default(),
            skipped: true,
            warnings: Vec::new(),
        })
    }

    fn archive_skip_report(
        &self,
        request: &IngestRequest,
        archive: &SourceArtifact,
        extract_node_key: &str,
        extract_node: &PipelineNode,
    ) -> Result<Option<ArchiveIngestReport>, IngestError> {
        let descendants =
            self.collect_descendants(&archive.artifact_id, &archive.source_url, archive.corpus)?;
        let quarantine: HashMap<(String, String), QuarantineRecord> = self
            .store
            .quarantine_records()?
            .into_iter()
            .map(|record| {
                (
                    (record.artifact_id.clone(), record.source_path.clone()),
                    record,
                )
            })
            .collect();

        let mut reports = Vec::new();
        let mut failures = Vec::new();
        let mut ignored_members = 0usize;
        let config_digest = parse_config_digest(request)?;
        for artifact in &descendants {
            if archive_format_from_path(Path::new(&artifact.source_key)).is_some() {
                continue;
            }
            if !is_xml(&artifact.source_key) {
                ignored_members += 1;
                continue;
            }
            if request.settings.tax_only
                && request.corpus == Corpus::Legi
                && !frenchadmin_parser::is_tax_legi_archive_path(&artifact.source_key)
            {
                ignored_members += 1;
                continue;
            }
            if request.corpus == Corpus::Bofip
                && Path::new(&artifact.source_key)
                    .file_name()
                    .and_then(|name| name.to_str())
                    != Some(BOFIP_DOCUMENT_XML)
            {
                ignored_members += 1;
                continue;
            }
            let (transform_name, transform_version, _) = parse_transform(request.corpus)?;
            let member_node_key = node_key(
                transform_name,
                transform_version,
                artifact.sha256,
                &artifact.source_key,
                config_digest,
            );
            match self.store.get_node(&member_node_key)? {
                Some(node) if node.state == "succeeded" => {
                    reports.push(self.skipped_report(artifact, &node)?);
                }
                node => {
                    let key = (artifact.artifact_id.0.clone(), artifact.source_key.clone());
                    if let Some(record) = quarantine.get(&key) {
                        failures.push(MemberFailure {
                            path: artifact.source_key.clone(),
                            artifact_id: artifact.artifact_id.0.clone(),
                            error_code: record.error_code.clone(),
                            message: record.message.clone(),
                        });
                    } else if let Some(node) = node {
                        failures.push(MemberFailure {
                            path: artifact.source_key.clone(),
                            artifact_id: artifact.artifact_id.0.clone(),
                            error_code: node
                                .error_code
                                .unwrap_or_else(|| "MEMBER_FAILED".to_owned()),
                            message: format!("member node is in state {}", node.state),
                        });
                    } else {
                        failures.push(MemberFailure {
                            path: artifact.source_key.clone(),
                            artifact_id: artifact.artifact_id.0.clone(),
                            error_code: "MEMBER_INCOMPLETE".to_owned(),
                            message: "member has no recorded pipeline node or quarantine"
                                .to_owned(),
                        });
                    }
                }
            }
        }

        let accepted = failures.is_empty() || request.settings.allow_partial_generation;
        let state = if failures.is_empty() {
            "succeeded"
        } else if accepted {
            "partial"
        } else {
            "failed"
        };
        let fingerprint = archive_fingerprint(
            archive.sha256,
            descendants.iter().map(|artifact| {
                let report = reports.iter().find(|report| {
                    report.artifact_id == artifact.artifact_id.0
                        && report.source_key == artifact.source_key
                });
                (
                    artifact.source_key.clone(),
                    artifact.sha256,
                    report.map(|report| report.fingerprint.as_str()),
                )
            }),
        );

        let documents = reports.iter().map(|report| report.documents).sum();
        let versions = reports.iter().map(|report| report.versions).sum();
        let units = reports.iter().map(|report| report.units).sum();
        let chunks = reports.iter().map(|report| report.chunks).sum();

        Ok(Some(ArchiveIngestReport {
            run_id: extract_node.run_id.clone(),
            archive_artifact_id: archive.artifact_id.0.clone(),
            archive_sha256: archive.sha256.to_hex(),
            source_key: archive.source_key.clone(),
            archive_byte_length: archive.byte_length,
            extract_node_key: extract_node_key.to_owned(),
            manifest_digest: extract_node.output_digest.clone().unwrap_or_default(),
            fingerprint: fingerprint.to_hex(),
            state: state.to_owned(),
            accepted,
            skipped: true,
            documents,
            versions,
            units,
            chunks,
            ignored_members,
            members: reports,
            failures,
        }))
    }

    fn collect_descendants(
        &self,
        root: &ArtifactId,
        root_source_url: &str,
        corpus: Corpus,
    ) -> Result<Vec<SourceArtifact>, StoreError> {
        let member_url_prefix = format!("{root_source_url}!/");
        let mut seen = HashSet::new();
        let mut expanded = HashSet::new();
        let mut ordered = Vec::new();
        let mut stack = vec![root.clone()];
        while let Some(parent) = stack.pop() {
            if !expanded.insert(parent.clone()) {
                continue;
            }
            for child in self.store.artifact_children(&parent)? {
                if child.corpus != corpus || !child.source_url.starts_with(&member_url_prefix) {
                    continue;
                }
                let key = (
                    child.artifact_id.0.clone(),
                    child.corpus,
                    child.source_key.clone(),
                );
                if !seen.insert(key) {
                    continue;
                }
                stack.push(child.artifact_id.clone());
                ordered.push(child);
            }
        }
        ordered.sort_by(|left, right| {
            left.source_key
                .cmp(&right.source_key)
                .then_with(|| left.corpus.cmp(&right.corpus))
                .then_with(|| left.source_url.cmp(&right.source_url))
        });
        Ok(ordered)
    }

    fn quarantine_failure(
        &self,
        artifact: &SourceArtifact,
        error_code: &str,
        message: &str,
    ) -> Result<MemberFailure, StoreError> {
        self.record_quarantine_for(artifact, error_code, message)?;
        Ok(MemberFailure {
            path: artifact.source_key.clone(),
            artifact_id: artifact.artifact_id.0.clone(),
            error_code: error_code.to_owned(),
            message: message.to_owned(),
        })
    }

    fn record_quarantine_for(
        &self,
        artifact: &SourceArtifact,
        error_code: &str,
        message: &str,
    ) -> Result<(), StoreError> {
        self.store.record_quarantine(&QuarantineRecord {
            member_id: format!("{}:{}", artifact.artifact_id.0, artifact.source_key),
            artifact_id: artifact.artifact_id.0.clone(),
            source_path: artifact.source_key.clone(),
            member_digest: Some(artifact.sha256.to_hex()),
            error_code: error_code.to_owned(),
            message: message.to_owned(),
            created_at: Utc::now().to_rfc3339(),
        })
    }

    fn receive_source(
        &self,
        request: &IngestRequest,
        artifact_store: &ArtifactStore,
        max_bytes: u64,
    ) -> Result<(frenchadmin_corpus_dila::StoredBlob, Option<String>), IngestError> {
        if request.settings.require_checksum && request.expected_sha256.is_none() {
            return Err(IngestError::ChecksumRequired);
        }
        let staged = artifact_store.stage_file(&request.path, max_bytes)?;
        let actual_md5 = md5_file(staged.path())?;
        if let Some(expected_md5) = request.expected_md5.as_deref() {
            let expected = expected_md5
                .strip_prefix("md5:")
                .unwrap_or(expected_md5)
                .trim()
                .to_ascii_lowercase();
            if expected != actual_md5 {
                let source_key = request
                    .source_key
                    .clone()
                    .unwrap_or_else(|| default_source_key(&request.path, staged.digest));
                let message =
                    format!("MD5 checksum mismatch: expected {expected}, got {actual_md5}");
                self.store.record_quarantine(&QuarantineRecord {
                    member_id: format!("sha256:{}:{source_key}", staged.digest.to_hex()),
                    artifact_id: ArtifactId::from_digest(staged.digest).0,
                    source_path: source_key,
                    member_digest: Some(staged.digest.to_hex()),
                    error_code: "MD5_CHECKSUM_ERROR".to_owned(),
                    message,
                    created_at: Utc::now().to_rfc3339(),
                })?;
                return Err(IngestError::Md5Mismatch {
                    expected,
                    actual: actual_md5,
                });
            }
        }
        if let Some(expected) = request.expected_sha256
            && staged.digest != expected
        {
            let source_key = request
                .source_key
                .clone()
                .unwrap_or_else(|| default_source_key(&request.path, staged.digest));
            let message = format!(
                "checksum mismatch: expected {}, got {}",
                expected.to_hex(),
                staged.digest.to_hex()
            );
            self.store.record_quarantine(&QuarantineRecord {
                member_id: format!("sha256:{}:{source_key}", staged.digest.to_hex()),
                artifact_id: ArtifactId::from_digest(staged.digest).0,
                source_path: source_key,
                member_digest: Some(staged.digest.to_hex()),
                error_code: "CHECKSUM_ERROR".to_owned(),
                message,
                created_at: Utc::now().to_rfc3339(),
            })?;
            return Err(IngestError::ChecksumMismatch {
                expected: expected.to_hex(),
                actual: staged.digest.to_hex(),
            });
        }
        let blob = artifact_store.persist_staged(staged)?;
        Ok((blob, Some(format!("md5:{actual_md5}"))))
    }
}

fn map_claim_error(error: StoreError) -> IngestError {
    match error {
        StoreError::NodeLeaseActive { lease_until } => IngestError::InProgress { lease_until },
        other => IngestError::Store(other),
    }
}

/// Load the `data.html` sibling of a BOFiP `document.xml` request path.
fn load_bofip_data_html(request: &IngestRequest) -> Result<Vec<u8>, IngestError> {
    if request.path.file_name().and_then(|name| name.to_str()) != Some(BOFIP_DOCUMENT_XML) {
        return Err(IngestError::InvalidRequest(
            "BOFiP ingest expects the document.xml of a document pair".to_owned(),
        ));
    }
    let html_path = request
        .path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(BOFIP_DATA_HTML);
    if !html_path.is_file() {
        return Err(IngestError::Parse(ParseError::MissingField("data.html")));
    }
    Ok(read_file_limited(
        &html_path,
        request.settings.parse_limits.max_member_bytes,
    )?)
}

fn default_source_key(path: &Path, digest: Sha256Digest) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| digest.to_hex())
}

#[allow(clippy::too_many_arguments)]
fn make_artifact(
    request: &IngestRequest,
    source_key: String,
    source_url: String,
    digest: Sha256Digest,
    byte_length: u64,
    local_path: String,
    retrieved_at: DateTime<Utc>,
    source_digest: Option<String>,
) -> SourceArtifact {
    SourceArtifact {
        artifact_id: ArtifactId::from_digest(digest),
        corpus: request.corpus,
        source_key,
        source_url,
        source_digest,
        sha256: digest,
        byte_length,
        retrieved_at,
        source_published_at: request.source_published_at,
        license_id: request.license_id.clone(),
        local_path,
    }
}

fn parse_config_digest(request: &IngestRequest) -> Result<Sha256Digest, IngestError> {
    let (transform_name, transform_version, normalizer_version) = parse_transform(request.corpus)?;
    let mut hasher = CanonicalHasher::new("frenchadmin.parse_config/v1");
    hasher
        .field_str("transform", transform_name)
        .field_str("transform_version", transform_version)
        .field_str("normalizer", normalizer_version)
        .field_str("chunker", &request.chunk_spec.chunker_version)
        .field_u64("chunk_max_chars", request.chunk_spec.max_chars as u64)
        .field_u64(
            "chunk_overlap_chars",
            request.chunk_spec.overlap_chars as u64,
        )
        .field_u64("chunk_min_chars", request.chunk_spec.min_chars as u64)
        .field_u64(
            "max_member_bytes",
            request.settings.parse_limits.max_member_bytes,
        )
        .field_u64("max_depth", request.settings.parse_limits.max_depth as u64)
        .field_u64(
            "max_text_node_bytes",
            request.settings.parse_limits.max_text_node_bytes as u64,
        )
        .field_u64(
            "max_total_text_bytes",
            request.settings.parse_limits.max_total_text_bytes as u64,
        )
        .field_u64(
            "max_attribute_bytes",
            request.settings.parse_limits.max_attribute_bytes as u64,
        )
        .field_u64(
            "max_documents",
            request.settings.parse_limits.max_documents as u64,
        )
        .field_u64(
            "max_wall_time_ms",
            request.settings.parse_limits.max_wall_time_ms,
        );
    Ok(hasher.finish())
}

fn extract_config_digest(request: &IngestRequest) -> Sha256Digest {
    let mut hasher = CanonicalHasher::new("frenchadmin.extract_config/v1");
    hasher
        .field_str("transform", EXTRACT_TRANSFORM_NAME)
        .field_str("transform_version", EXTRACT_TRANSFORM_VERSION)
        .field_u64(
            "max_archive_bytes",
            request.settings.archive_limits.max_archive_bytes,
        )
        .field_u64(
            "max_member_bytes",
            request.settings.archive_limits.max_member_bytes,
        )
        .field_u64(
            "max_total_bytes",
            request.settings.archive_limits.max_total_bytes,
        )
        .field_u64(
            "max_entries",
            request.settings.archive_limits.max_entries as u64,
        )
        .field_u64(
            "max_compression_ratio",
            request.settings.archive_limits.max_compression_ratio,
        )
        .field_u64(
            "max_path_bytes",
            request.settings.archive_limits.max_path_bytes as u64,
        )
        .field_u64(
            "max_path_depth",
            request.settings.archive_limits.max_path_depth as u64,
        )
        .field_u64(
            "max_nesting",
            request.settings.archive_limits.max_nesting as u64,
        );
    hasher.finish()
}

fn node_key(
    transform: &str,
    transform_version: &str,
    input_digest: Sha256Digest,
    source_key: &str,
    config_digest: Sha256Digest,
) -> String {
    let mut hasher = CanonicalHasher::new("frenchadmin.pipeline_node/v1");
    hasher
        .field_str("input_digest", &input_digest.to_hex())
        .field_str("transform", transform)
        .field_str("transform_version", transform_version)
        .field_str("config_digest", &config_digest.to_hex())
        .field_str("dependency_fingerprint", source_key);
    hasher.finish().to_hex()
}

fn archive_fingerprint<'a>(
    archive_sha256: Sha256Digest,
    members: impl Iterator<Item = (String, Sha256Digest, Option<&'a str>)>,
) -> Sha256Digest {
    let mut ordered: Vec<_> = members.collect();
    ordered.sort_by(|left, right| left.0.cmp(&right.0));
    let mut hasher = CanonicalHasher::new("frenchadmin.archive_fingerprint/v1");
    hasher.field_str("archive_sha256", &archive_sha256.to_hex());
    for (path, digest, fingerprint) in ordered {
        hasher
            .field_str("path", &path)
            .field_str("sha256", &digest.to_hex())
            .field_str("fingerprint", fingerprint.unwrap_or(""));
    }
    hasher.finish()
}

fn is_xml(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".xml")
}

fn feed_fingerprint(hasher: &mut CanonicalHasher, parsed: &ParsedDocument) {
    hasher
        .field_str(
            "document",
            &format!(
                "{}:{}",
                parsed.document.document_id,
                parsed.document.content_digest.to_hex()
            ),
        )
        .field_str(
            "version",
            &format!(
                "{}:{}",
                parsed.version.version_id,
                parsed.version.content_digest.to_hex()
            ),
        );
    for unit in &parsed.units {
        hasher.field_str(
            "unit",
            &format!("{}:{}", unit.unit_id, unit.content_digest.to_hex()),
        );
    }
    for chunk in &parsed.chunks {
        hasher.field_str(
            "chunk",
            &format!("{}:{}", chunk.chunk_id, chunk.content_digest.to_hex()),
        );
    }
}

#[cfg(debug_assertions)]
fn test_crash(point: &str) {
    if std::env::var("FRENCHADMIN_TEST_CRASH_AFTER")
        .ok()
        .as_deref()
        == Some(point)
    {
        std::process::abort();
    }
}

#[cfg(not(debug_assertions))]
fn test_crash(_point: &str) {}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use std::io::Write;
    use std::path::PathBuf;
    use tar::{Builder, EntryType, Header};

    fn fixture(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/legi")
            .join(name)
    }

    fn request(path: PathBuf, artifact_dir: PathBuf) -> IngestRequest {
        IngestRequest {
            corpus: Corpus::Legi,
            path,
            source_url: None,
            license_id: "Open Licence 2.0".to_owned(),
            source_key: None,
            expected_sha256: None,
            expected_md5: None,
            source_published_at: None,
            artifact_dir,
            resume: false,
            chunk_spec: ChunkSpec::default(),
            settings: IngestSettings::default(),
        }
    }

    #[test]
    fn repeated_ingest_is_stable_and_skips() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteStore::open_in_memory().unwrap();
        store.migrate().unwrap();
        let service = IngestService::new(store);
        let request = request(
            fixture("LEGIARTI000020194702.xml"),
            dir.path().join("artifacts"),
        );

        let first = service.ingest_file(&request).unwrap();
        assert!(!first.skipped);
        assert_eq!(first.documents, 1);
        assert_eq!(first.versions, 1);
        assert!(first.chunks >= 1);

        let second = service.ingest_file(&request).unwrap();
        assert!(second.skipped);
        assert_eq!(first.fingerprint, second.fingerprint);

        let status = service.store().database_status().unwrap();
        assert_eq!(status.documents, 1);
        assert_eq!(status.versions, 1);
        assert_eq!(status.chunks, first.chunks as i64);
    }

    fn archive_bytes(fixtures: &[(&str, &[u8])]) -> Vec<u8> {
        let mut builder = Builder::new(Vec::new());
        for (path, bytes) in fixtures {
            let mut header = Header::new_gnu();
            header.set_path(path).unwrap();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o644);
            header.set_entry_type(EntryType::Regular);
            header.set_cksum();
            builder.append(&header, *bytes).unwrap();
        }
        let tar = builder.into_inner().unwrap();
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&tar).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn ingests_archive_members_and_builds_artifact_edges() {
        let dir = tempfile::tempdir().unwrap();
        let first = std::fs::read(fixture("LEGIARTI000020194702.xml")).unwrap();
        let second = std::fs::read(fixture("LEGIARTI000006304057.xml")).unwrap();
        let bytes = archive_bytes(&[
            ("LEGIARTI000020194702.xml", &first),
            ("LEGIARTI000006304057.xml", &second),
        ]);
        let archive_path = dir.path().join("legi.tar.gz");
        std::fs::write(&archive_path, &bytes).unwrap();

        let store = SqliteStore::open_in_memory().unwrap();
        store.migrate().unwrap();
        let service = IngestService::new(store);
        let request = request(archive_path, dir.path().join("artifacts"));

        let first_run = service.ingest_archive(&request).unwrap();
        assert_eq!(first_run.state, "succeeded");
        assert!(first_run.accepted);
        assert_eq!(first_run.documents, 2);
        assert_eq!(first_run.members.len(), 2);
        assert_eq!(first_run.failures.len(), 0);
        assert_eq!(first_run.ignored_members, 0);

        let status = service.store().database_status().unwrap();
        assert_eq!(status.documents, 2);
        assert_eq!(status.artifacts, 3);
        assert_eq!(status.artifact_edges, 2);

        let second_run = service.ingest_archive(&request).unwrap();
        assert!(second_run.skipped);
        assert_eq!(second_run.fingerprint, first_run.fingerprint);
        assert_eq!(second_run.documents, 2);

        let status = service.store().database_status().unwrap();
        assert_eq!(status.documents, 2);
        assert_eq!(status.artifacts, 3);
        assert_eq!(status.artifact_edges, 2);
    }

    #[test]
    fn rejects_a_checksum_mismatch_before_registering_an_artifact() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteStore::open_in_memory().unwrap();
        store.migrate().unwrap();
        let service = IngestService::new(store);
        let mut request = request(
            fixture("LEGIARTI000020194702.xml"),
            dir.path().join("artifacts"),
        );
        request.expected_sha256 = Some(Sha256Digest::of_bytes(b"wrong"));

        let error = service.ingest_file(&request).unwrap_err();
        assert!(
            matches!(error, IngestError::ChecksumMismatch { .. }),
            "{error}"
        );
        let status = service.store().database_status().unwrap();
        assert_eq!(status.artifacts, 0);
        assert_eq!(status.documents, 0);
        assert_eq!(service.store().quarantine_count().unwrap(), 1);
    }

    #[test]
    fn requires_checksum_when_configured() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteStore::open_in_memory().unwrap();
        store.migrate().unwrap();
        let service = IngestService::new(store);
        let mut request = request(
            fixture("LEGIARTI000020194702.xml"),
            dir.path().join("artifacts"),
        );
        request.settings.require_checksum = true;
        let error = service.ingest_file(&request).unwrap_err();
        assert!(matches!(error, IngestError::ChecksumRequired), "{error}");
        assert_eq!(service.store().quarantine_count().unwrap(), 0);
        assert_eq!(service.store().database_status().unwrap().artifacts, 0);
    }

    #[test]
    fn captures_and_verifies_source_md5_provenance() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteStore::open_in_memory().unwrap();
        store.migrate().unwrap();
        let service = IngestService::new(store);
        let path = fixture("LEGIARTI000020194702.xml");
        let md5 = frenchadmin_corpus_dila::md5_file(&path).unwrap();

        let mut request = request(path.clone(), dir.path().join("artifacts"));
        request.expected_md5 = Some(format!("md5:{md5}"));
        let report = service.ingest_file(&request).unwrap();
        let artifact = service
            .store()
            .get_source_artifact(&ArtifactId(report.artifact_id.clone()))
            .unwrap()
            .unwrap();
        assert_eq!(
            artifact.source_digest.as_deref(),
            Some(format!("md5:{md5}").as_str())
        );

        let mut wrong = request.clone();
        wrong.source_key = Some("wrong-md5.xml".to_owned());
        wrong.expected_md5 = Some("00000000000000000000000000000000".to_owned());
        // Use a different file name/key so the persisted node does not skip.
        let copy = dir.path().join("copy.xml");
        std::fs::copy(&path, &copy).unwrap();
        wrong.path = copy;
        let error = service.ingest_file(&wrong).unwrap_err();
        assert!(matches!(error, IngestError::Md5Mismatch { .. }), "{error}");
    }

    #[test]
    fn rejected_archive_does_not_publish_member_rows_and_partial_rerun_skips() {
        let dir = tempfile::tempdir().unwrap();
        let good = std::fs::read(fixture("LEGIARTI000020194702.xml")).unwrap();
        let bytes = archive_bytes(&[("good.xml", &good), ("bad.xml", b"<ARTICLE>not valid")]);
        let archive_path = dir.path().join("mixed.tar.gz");
        std::fs::write(&archive_path, &bytes).unwrap();
        let store = SqliteStore::open_in_memory().unwrap();
        store.migrate().unwrap();
        let service = IngestService::new(store);
        let request = request(archive_path, dir.path().join("artifacts"));

        let rejected = service.ingest_archive(&request).unwrap();
        assert!(!rejected.accepted);
        assert_eq!(rejected.state, "failed");
        assert_eq!(rejected.failures.len(), 1);
        let status = service.store().database_status().unwrap();
        assert_eq!(status.documents, 0);
        assert_eq!(status.versions, 0);
        assert_eq!(status.chunks, 0);
        assert_eq!(status.artifacts, 1);
        assert_eq!(status.artifact_edges, 0);
        assert_eq!(service.store().quarantine_count().unwrap(), 1);
        let extract_node = service
            .store()
            .get_node(&rejected.extract_node_key)
            .unwrap()
            .unwrap();
        assert_eq!(extract_node.state, "failed");

        let mut partial_request = request.clone();
        partial_request.settings.allow_partial_generation = true;
        let partial = service.ingest_archive(&partial_request).unwrap();
        assert!(partial.accepted);
        assert_eq!(partial.state, "partial");
        assert!(!partial.skipped);
        let status = service.store().database_status().unwrap();
        assert_eq!(status.documents, 1);
        assert_eq!(status.artifacts, 3);
        assert_eq!(status.artifact_edges, 2);

        let rerun = service.ingest_archive(&partial_request).unwrap();
        assert!(rerun.skipped);
        assert_eq!(rerun.state, "partial");
        assert_eq!(rerun.documents, partial.documents);
        assert_eq!(rerun.fingerprint, partial.fingerprint);
        assert_eq!(rerun.failures.len(), 1);
        assert_eq!(service.store().database_status().unwrap().documents, 1);
    }

    #[test]
    fn ingests_zip_archives() {
        use zip::write::SimpleFileOptions;
        let dir = tempfile::tempdir().unwrap();
        let good = std::fs::read(fixture("LEGIARTI000020194702.xml")).unwrap();
        let zip_path = dir.path().join("legi.zip");
        let file = std::fs::File::create(&zip_path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        writer
            .start_file("LEGIARTI000020194702.xml", SimpleFileOptions::default())
            .unwrap();
        writer.write_all(&good).unwrap();
        writer.finish().unwrap();

        let store = SqliteStore::open_in_memory().unwrap();
        store.migrate().unwrap();
        let service = IngestService::new(store);
        let request = request(zip_path, dir.path().join("artifacts"));
        let report = service.ingest_archive(&request).unwrap();
        assert!(report.accepted);
        assert_eq!(report.documents, 1);
        assert_eq!(service.store().database_status().unwrap().documents, 1);
    }

    #[test]
    fn duplicate_content_preserves_provenance() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteStore::open_in_memory().unwrap();
        store.migrate().unwrap();
        let service = IngestService::new(store);
        let path = fixture("LEGIARTI000020194702.xml");
        let mut first = request(path.clone(), dir.path().join("artifacts"));
        first.source_key = Some("first.xml".to_owned());
        let first_report = service.ingest_file(&first).unwrap();
        let mut second = request(path, dir.path().join("artifacts"));
        second.source_key = Some("second.xml".to_owned());
        let second_report = service.ingest_file(&second).unwrap();
        assert_eq!(first_report.artifact_id, second_report.artifact_id);
        assert_eq!(first_report.document_ids, second_report.document_ids);
        assert_ne!(first_report.version_ids, second_report.version_ids);
        assert_ne!(first_report.fingerprint, second_report.fingerprint);
        assert_eq!(first_report.documents, 1);
        assert_eq!(second_report.documents, 1);

        let status = service.store().database_status().unwrap();
        assert_eq!(status.documents, 1);
        assert_eq!(status.versions, 2);
        assert_eq!(
            status.units,
            (first_report.units + second_report.units) as i64
        );
        assert_eq!(
            status.chunks,
            (first_report.chunks + second_report.chunks) as i64
        );
        assert_eq!(status.artifacts, 1);

        for (key, report) in [("first.xml", &first_report), ("second.xml", &second_report)] {
            let records = service
                .store()
                .provenance_records(
                    &ArtifactId(first_report.artifact_id.clone()),
                    Corpus::Legi,
                    key,
                )
                .unwrap();
            assert_eq!(records.document_ids, report.document_ids, "{key}");
            assert_eq!(records.version_ids, report.version_ids, "{key}");
            assert_eq!(records.units as usize, report.units, "{key}");
            assert_eq!(records.chunks as usize, report.chunks, "{key}");
            let rerun = service
                .ingest_file(if key == "first.xml" { &first } else { &second })
                .unwrap();
            assert!(rerun.skipped, "{key}");
            assert_eq!(rerun.fingerprint, report.fingerprint, "{key}");
            assert_eq!(rerun.document_ids, report.document_ids, "{key}");
            assert_eq!(rerun.version_ids, report.version_ids, "{key}");
            assert_eq!(rerun.documents, 1, "{key}");
        }

        let provenance = service
            .store()
            .source_provenance(&ArtifactId(first_report.artifact_id.clone()))
            .unwrap();
        assert_eq!(provenance.len(), 2);
        assert_eq!(service.store().database_status().unwrap().documents, 1);
    }

    #[test]
    fn duplicate_member_bytes_in_one_archive_preserve_both_provenance_paths() {
        let dir = tempfile::tempdir().unwrap();
        let good = std::fs::read(fixture("LEGIARTI000020194702.xml")).unwrap();
        let bytes = archive_bytes(&[("a.xml", &good), ("b.xml", &good)]);
        let archive_path = dir.path().join("duplicates.tar.gz");
        std::fs::write(&archive_path, &bytes).unwrap();
        let store = SqliteStore::open_in_memory().unwrap();
        store.migrate().unwrap();
        let service = IngestService::new(store);
        let request = request(archive_path, dir.path().join("artifacts"));

        let first = service.ingest_archive(&request).unwrap();
        assert!(first.accepted);
        assert_eq!(first.state, "succeeded");
        assert!(!first.skipped);
        assert_eq!(first.documents, 2);
        assert_eq!(first.versions, 2);
        assert_eq!(first.members.len(), 2);
        assert_eq!(first.failures.len(), 0);
        assert_eq!(first.ignored_members, 0);
        let a = first
            .members
            .iter()
            .find(|report| report.source_key == "a.xml")
            .unwrap();
        let b = first
            .members
            .iter()
            .find(|report| report.source_key == "b.xml")
            .unwrap();
        assert_eq!(a.artifact_id, b.artifact_id);
        assert_eq!(a.document_ids, b.document_ids);
        assert_ne!(a.version_ids, b.version_ids);
        assert_ne!(a.fingerprint, b.fingerprint);

        let status = service.store().database_status().unwrap();
        assert_eq!(status.documents, 1);
        assert_eq!(status.versions, 2);
        assert_eq!(status.units, 2 * a.units as i64);
        assert_eq!(status.artifacts, 2);
        assert_eq!(status.artifact_edges, 1);
        let children = service
            .store()
            .artifact_children(&ArtifactId(first.archive_artifact_id.clone()))
            .unwrap();
        let mut child_keys: Vec<&str> = children
            .iter()
            .map(|artifact| artifact.source_key.as_str())
            .collect();
        child_keys.sort();
        assert_eq!(child_keys, vec!["a.xml", "b.xml"]);
        for (key, report) in [("a.xml", a), ("b.xml", b)] {
            let records = service
                .store()
                .provenance_records(&ArtifactId(report.artifact_id.clone()), Corpus::Legi, key)
                .unwrap();
            assert_eq!(records.document_ids, report.document_ids, "{key}");
            assert_eq!(records.version_ids, report.version_ids, "{key}");
            assert_eq!(records.units as usize, report.units, "{key}");
            assert_eq!(records.chunks as usize, report.chunks, "{key}");
        }

        let rerun = service.ingest_archive(&request).unwrap();
        assert!(rerun.skipped);
        assert_eq!(rerun.state, "succeeded");
        assert_eq!(rerun.fingerprint, first.fingerprint);
        assert_eq!(rerun.documents, first.documents);
        assert_eq!(rerun.versions, first.versions);
        assert_eq!(rerun.units, first.units);
        assert_eq!(rerun.chunks, first.chunks);
        assert_eq!(rerun.members.len(), first.members.len());
        assert_eq!(rerun.ignored_members, 0);
        assert_eq!(rerun.failures.len(), 0);
        for skip in &rerun.members {
            assert!(skip.skipped);
            let live = first
                .members
                .iter()
                .find(|report| report.source_key == skip.source_key)
                .unwrap();
            assert_eq!(skip.artifact_id, live.artifact_id);
            assert_eq!(skip.document_ids, live.document_ids);
            assert_eq!(skip.version_ids, live.version_ids);
            assert_eq!(skip.fingerprint, live.fingerprint);
        }
        let after = service.store().database_status().unwrap();
        assert_eq!(after.versions, 2);
        assert_eq!(after.documents, 1);
        assert_eq!(after.artifacts, 2);
        assert_eq!(after.artifact_edges, 1);
    }

    #[test]
    fn archive_skip_report_matches_live_for_ignored_gz_and_nested_members() {
        let dir = tempfile::tempdir().unwrap();
        let first = std::fs::read(fixture("LEGIARTI000020194702.xml")).unwrap();
        let second = std::fs::read(fixture("LEGIARTI000006304057.xml")).unwrap();
        let inner = archive_bytes(&[("inner.xml", &second)]);
        let bytes = archive_bytes(&[
            ("a.xml", &first),
            ("b.xml", &first),
            ("notes.txt", b"notes"),
            ("compressed.xml.gz", b"not a gzip archive"),
            ("inner.tar.gz", &inner),
        ]);
        let archive_path = dir.path().join("mixed.tar.gz");
        std::fs::write(&archive_path, &bytes).unwrap();
        let store = SqliteStore::open_in_memory().unwrap();
        store.migrate().unwrap();
        let service = IngestService::new(store);
        let mut request = request(archive_path, dir.path().join("artifacts"));
        request.settings.archive_limits.max_nesting = 1;

        let live = service.ingest_archive(&request).unwrap();
        assert!(live.accepted);
        assert_eq!(live.state, "succeeded");
        assert!(!live.skipped);
        assert_eq!(live.documents, 3);
        assert_eq!(live.ignored_members, 2);
        assert_eq!(live.failures.len(), 0);
        assert_eq!(
            live.members
                .iter()
                .map(|report| report.source_key.as_str())
                .collect::<Vec<_>>(),
            vec!["a.xml", "b.xml", "inner.tar.gz!/inner.xml"]
        );

        let rerun = service.ingest_archive(&request).unwrap();
        assert!(rerun.skipped);
        assert_eq!(rerun.state, live.state);
        assert_eq!(rerun.accepted, live.accepted);
        assert_eq!(rerun.fingerprint, live.fingerprint);
        assert_eq!(rerun.documents, live.documents);
        assert_eq!(rerun.versions, live.versions);
        assert_eq!(rerun.units, live.units);
        assert_eq!(rerun.chunks, live.chunks);
        assert_eq!(rerun.ignored_members, live.ignored_members);
        assert_eq!(rerun.ignored_members, 2);
        assert_eq!(rerun.failures.len(), 0);
        assert_eq!(rerun.members.len(), live.members.len());
        for (skip, live_member) in rerun.members.iter().zip(&live.members) {
            assert!(skip.skipped);
            assert_eq!(skip.source_key, live_member.source_key);
            assert_eq!(skip.artifact_id, live_member.artifact_id);
            assert_eq!(skip.document_ids, live_member.document_ids);
            assert_eq!(skip.version_ids, live_member.version_ids);
            assert_eq!(skip.fingerprint, live_member.fingerprint);
            assert_eq!(skip.units, live_member.units);
            assert_eq!(skip.chunks, live_member.chunks);
        }
        let status = service.store().database_status().unwrap();
        assert_eq!(status.documents, 2);
        assert_eq!(status.versions, 3);
    }

    fn fixture_jade(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/jade")
            .join(name)
    }

    #[test]
    fn ingests_jade_decisions_with_independent_abstract_and_body() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteStore::open_in_memory().unwrap();
        store.migrate().unwrap();
        let service = IngestService::new(store);
        let mut jade_request = request(
            fixture_jade("CETATEXT000054993130.xml"),
            dir.path().join("artifacts"),
        );
        jade_request.corpus = Corpus::Jade;

        let first = service.ingest_file(&jade_request).unwrap();
        assert!(!first.skipped);
        assert_eq!(first.documents, 1);
        assert_eq!(first.versions, 1);
        assert_eq!(first.units, 2);
        assert!(first.chunks >= 2);
        assert!(first.warnings.is_empty(), "{:?}", first.warnings);

        let status = service.store().database_status().unwrap();
        assert_eq!(status.documents, 1);
        assert_eq!(status.versions, 1);
        assert_eq!(status.units, 2);
        let corpora = service.store().corpus_status().unwrap();
        let jade = corpora
            .iter()
            .find(|entry| entry.corpus == Corpus::Jade)
            .unwrap();
        assert_eq!(jade.documents, 1);
        assert_eq!(jade.units, 2);
        assert_eq!(jade.chunks, first.chunks as i64);

        let second = service.ingest_file(&jade_request).unwrap();
        assert!(second.skipped);
        assert_eq!(second.fingerprint, first.fingerprint);
        assert_eq!(second.units, first.units);
        assert_eq!(
            service.store().database_status().unwrap().units,
            2,
            "re-ingest duplicated JADE units"
        );

        // A body-only JADE member stores the body as its single unit.
        let mut body_only_request = request(
            fixture_jade("CETATEXT000054987858.xml"),
            dir.path().join("artifacts"),
        );
        body_only_request.corpus = Corpus::Jade;
        let report = service.ingest_file(&body_only_request).unwrap();
        assert_eq!(report.documents, 1);
        assert_eq!(report.units, 1);
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        assert_eq!(service.store().database_status().unwrap().documents, 2);
    }

    #[test]
    fn jade_versions_keep_unknown_validity_with_decision_dates() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteStore::open_in_memory().unwrap();
        store.migrate().unwrap();
        let service = IngestService::new(store);
        let mut request = request(
            fixture_jade("CETATEXT000054993130.xml"),
            dir.path().join("artifacts"),
        );
        request.corpus = Corpus::Jade;
        let report = service.ingest_file(&request).unwrap();

        let view = service
            .store()
            .get_document(Corpus::Jade, "CETATEXT000054993130")
            .unwrap()
            .unwrap();
        assert_eq!(view.document.document_kind, "Texte");
        let version = &view.versions[0];
        assert_eq!(
            version.validity_state,
            frenchadmin_domain::ValidityState::Unknown
        );
        assert_eq!(
            version.publication_date.map(|d| d.to_string()),
            Some("2026-10-16".to_owned())
        );
        assert_eq!(version.status, "Rejet");
        // The abstract and body are distinct immutable text units.
        let kinds: Vec<&str> = view
            .units
            .iter()
            .map(|e| e.unit.unit_kind.as_str())
            .collect();
        assert_eq!(kinds, vec!["jade_abstract", "jade_body"]);
        assert_eq!(report.document_ids.len(), 1);
    }

    fn fixture_bofip(number: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/bofip")
            .join(number)
    }

    const BOFIP_PAIR_DIR_3891: &str = "BOFiP/documents/Contenu/Commentaire/IF/3891-PGP/2026-12-09";

    fn bofip_file_request(dir: &Path, number: &str) -> IngestRequest {
        let mut request = request(
            fixture_bofip(number).join("document.xml"),
            dir.join("artifacts"),
        );
        request.corpus = Corpus::Bofip;
        // The archive-relative path is the canonical source path.
        request.source_key = Some(format!("{BOFIP_PAIR_DIR_3891}/document.xml"));
        request
    }

    #[test]
    fn ingests_bofip_document_pairs_and_skips_reingest() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteStore::open_in_memory().unwrap();
        store.migrate().unwrap();
        let service = IngestService::new(store);
        let request = bofip_file_request(dir.path(), "3891-PGP");

        let first = service.ingest_file(&request).unwrap();
        assert!(!first.skipped);
        assert_eq!(first.documents, 1);
        assert_eq!(first.versions, 1);
        assert_eq!(first.units, 1);
        assert!(first.chunks > 1);
        assert!(first.warnings.is_empty(), "{:#?}", first.warnings);

        let view = service
            .store()
            .get_document(Corpus::Bofip, "3891-PGP")
            .unwrap()
            .unwrap();
        assert_eq!(view.document.document_kind, "Commentaire");
        assert_eq!(
            view.document
                .canonical_uri
                .as_deref()
                .and_then(|uri| uri.contains("/bofip/3891-PGP").then_some(true)),
            Some(true)
        );
        let version = &view.versions[0];
        assert_eq!(
            version.validity_state,
            frenchadmin_domain::ValidityState::Unknown
        );
        assert_eq!(
            version.publication_date.map(|d| d.to_string()),
            Some("2026-12-09".to_owned())
        );
        assert_eq!(view.units.len(), 1);
        assert_eq!(view.units[0].unit.unit_kind, "bofip_body");
        let corpora = service.store().corpus_status().unwrap();
        let bofip = corpora
            .iter()
            .find(|entry| entry.corpus == Corpus::Bofip)
            .unwrap();
        assert_eq!(bofip.documents, 1);
        assert_eq!(bofip.chunks, first.chunks as i64);

        let second = service.ingest_file(&request).unwrap();
        assert!(second.skipped);
        assert_eq!(second.fingerprint, first.fingerprint);
        assert_eq!(
            service.store().database_status().unwrap().units,
            1,
            "re-ingest duplicated BOFiP units"
        );
    }

    #[test]
    fn bofip_file_ingest_requires_the_document_pair() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteStore::open_in_memory().unwrap();
        store.migrate().unwrap();
        let service = IngestService::new(store);

        // Passing data.html instead of document.xml is rejected up front.
        let mut wrong_file = request(
            fixture_bofip("3891-PGP").join("data.html"),
            dir.path().join("artifacts"),
        );
        wrong_file.corpus = Corpus::Bofip;
        let error = service.ingest_file(&wrong_file).unwrap_err();
        assert!(matches!(error, IngestError::InvalidRequest(_)), "{error}");

        // A document.xml without its data.html sibling is rejected before
        // any artifact is registered.
        let orphan_dir = dir.path().join("orphan");
        std::fs::create_dir_all(&orphan_dir).unwrap();
        std::fs::copy(
            fixture_bofip("3891-PGP").join("document.xml"),
            orphan_dir.join("document.xml"),
        )
        .unwrap();
        let mut orphan = request(
            orphan_dir.join("document.xml"),
            dir.path().join("artifacts"),
        );
        orphan.corpus = Corpus::Bofip;
        let error = service.ingest_file(&orphan).unwrap_err();
        assert!(
            matches!(
                error,
                IngestError::Parse(ParseError::MissingField("data.html"))
            ),
            "{error}"
        );
        assert_eq!(service.store().database_status().unwrap().artifacts, 0);
        assert_eq!(service.store().quarantine_count().unwrap(), 0);
    }

    fn bofip_archive_bytes(pairs: &[(&str, &str)]) -> Vec<u8> {
        // pairs: (archive-relative dir, fixture number); include only pairs
        // with both parts present.
        let mut builder = tar::Builder::new(Vec::new());
        for (dir, number) in pairs {
            for (name, file) in [("document.xml", "document.xml"), ("data.html", "data.html")] {
                let bytes = std::fs::read(fixture_bofip(number).join(file)).unwrap();
                let mut header = tar::Header::new_gnu();
                header.set_path(format!("{dir}/{name}")).unwrap();
                header.set_size(bytes.len() as u64);
                header.set_mode(0o644);
                header.set_entry_type(tar::EntryType::Regular);
                header.set_cksum();
                builder.append(&header, &*bytes).unwrap();
            }
        }
        let tar = builder.into_inner().unwrap();
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        use std::io::Write;
        encoder.write_all(&tar).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn ingests_bofip_archive_pairs_with_artifact_edges() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = bofip_archive_bytes(&[
            (
                "BOFiP/documents/Contenu/Commentaire/IF/3891-PGP/2026-12-09",
                "3891-PGP",
            ),
            (
                "BOFiP/documents/Contenu/Commentaire/IF/117-PGP/2026-12-09",
                "117-PGP",
            ),
        ]);
        let archive_path = dir.path().join("bofip-flux.tar.gz");
        std::fs::write(&archive_path, &bytes).unwrap();
        let store = SqliteStore::open_in_memory().unwrap();
        store.migrate().unwrap();
        let service = IngestService::new(store);
        let mut request = request(archive_path, dir.path().join("artifacts"));
        request.corpus = Corpus::Bofip;

        let report = service.ingest_archive(&request).unwrap();
        assert!(report.accepted);
        assert_eq!(report.state, "succeeded");
        assert_eq!(report.documents, 2);
        assert_eq!(report.failures.len(), 0);
        assert_eq!(
            report.ignored_members, 2,
            "data.html parts are ignored, not parsed"
        );
        assert_eq!(report.members.len(), 2);

        let status = service.store().database_status().unwrap();
        assert_eq!(status.documents, 2);
        assert_eq!(status.artifacts, 5, "archive + 4 pair members");
        assert_eq!(status.artifact_edges, 4);

        // Rerun skips and reports the same fingerprint.
        let rerun = service.ingest_archive(&request).unwrap();
        assert!(rerun.skipped);
        assert_eq!(rerun.documents, 2);
        assert_eq!(rerun.fingerprint, report.fingerprint);
    }

    #[test]
    fn bofip_archive_member_without_data_html_is_quarantined() {
        let dir = tempfile::tempdir().unwrap();
        // Build the tar stream with only the document.xml entry, so the
        // pair has no data.html sibling.
        let mut builder = tar::Builder::new(Vec::new());
        let xml = std::fs::read(fixture_bofip("3891-PGP").join("document.xml")).unwrap();
        let mut header = tar::Header::new_gnu();
        header
            .set_path("BOFiP/documents/Contenu/Commentaire/IF/3891-PGP/2026-12-09/document.xml")
            .unwrap();
        header.set_size(xml.len() as u64);
        header.set_mode(0o644);
        header.set_entry_type(tar::EntryType::Regular);
        header.set_cksum();
        builder.append(&header, &*xml).unwrap();
        let tar = builder.into_inner().unwrap();
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        use std::io::Write;
        encoder.write_all(&tar).unwrap();
        let bytes = encoder.finish().unwrap();

        let archive_path = dir.path().join("bofip-orphan.tar.gz");
        std::fs::write(&archive_path, &bytes).unwrap();
        let store = SqliteStore::open_in_memory().unwrap();
        store.migrate().unwrap();
        let service = IngestService::new(store);
        let mut request = request(archive_path, dir.path().join("artifacts"));
        request.corpus = Corpus::Bofip;

        let rejected = service.ingest_archive(&request).unwrap();
        assert!(!rejected.accepted);
        assert_eq!(rejected.state, "failed");
        assert_eq!(rejected.failures.len(), 1);
        assert_eq!(rejected.failures[0].error_code, "BOFIP_MISSING_DATA_HTML");
        assert_eq!(service.store().database_status().unwrap().documents, 0);
        assert_eq!(service.store().quarantine_count().unwrap(), 1);

        // Opting into partial generations accepts the archive with the
        // failure reported.
        let mut partial = request.clone();
        partial.settings.allow_partial_generation = true;
        let accepted = service.ingest_archive(&partial).unwrap();
        assert!(accepted.accepted);
        assert_eq!(accepted.state, "partial");
        assert_eq!(accepted.failures.len(), 1);
        assert_eq!(accepted.documents, 0);
    }
}
