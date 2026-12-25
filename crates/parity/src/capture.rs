//! Normalized Python/Rust parity captures.
//!
//! Both the Python differential oracle (`parity/python_capture.py`) and
//! `frenchadmin eval capture` write this schema. It is deliberately limited to
//! public golden-fixture parsing/chunking data: query, user and answer fields
//! are not part of the capture contract.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::Path;

use chrono::{DateTime, Utc};
use frenchadmin_domain::{ArtifactId, Corpus, Sha256Digest, SourceArtifact, TextUnit, UnitId};
use frenchadmin_parser::{
    BOFIP_NORMALIZER_VERSION, ChunkSpec, JADE_NORMALIZER_VERSION, LEGI_NORMALIZER_VERSION,
    M0_CHUNKER_VERSION, ParseLimits, parse_bofip_member, parse_jade_member, parse_legi_member,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ParityError;
use crate::manifest::{ManifestMember, ParityManifest};

pub const CAPTURE_SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Capture {
    pub capture_version: u32,
    pub pipeline: String,
    pub pipeline_version: String,
    pub embedding_model: Option<String>,
    pub embedding_space: String,
    pub tokenizer: String,
    pub tokenizer_revision: String,
    pub chunker_version: String,
    pub chunk_size: usize,
    pub chunk_overlap: usize,
    pub min_fill_ratio: f64,
    pub length_function: String,
    pub source_snapshot: String,
    pub selected_files_produced_by_smart_process_tax: bool,
    #[serde(default)]
    pub stubbed_dependencies: Vec<String>,
    #[serde(default)]
    pub fixture_digests: BTreeMap<String, String>,
    #[serde(default)]
    pub privacy: CapturePrivacy,
    pub documents: Vec<CapturedDocument>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct CapturePrivacy {
    pub scope: String,
    pub contains_private_query_content: bool,
    pub outbound_answer_requests: u64,
}

impl Default for CapturePrivacy {
    fn default() -> Self {
        Self {
            scope: "public-golden-fixtures".to_owned(),
            contains_private_query_content: false,
            outbound_answer_requests: 0,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CapturedDocument {
    pub corpus: String,
    pub source_path: String,
    pub source_id: String,
    pub fields: BTreeMap<String, Value>,
    #[serde(default)]
    pub version: BTreeMap<String, Value>,
    #[serde(default)]
    pub units: Vec<CapturedUnit>,
    #[serde(default)]
    pub chunks: Vec<CapturedChunk>,
    #[serde(default)]
    pub warnings: Vec<CapturedWarning>,
    #[serde(default)]
    pub artifact: Option<CapturedArtifact>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CapturedUnit {
    pub unit_kind: String,
    pub ordinal: u32,
    pub text: String,
    pub title_context: Option<String>,
    pub source_element_path: String,
    pub normalizer_version: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CapturedChunk {
    pub ordinal: u32,
    pub unit_kind: Option<String>,
    pub unit_ordinal: Option<u32>,
    pub chunk_id: String,
    /// Exact splitter text (body slice), without any embedding-context prefix.
    pub text: String,
    /// Legacy Python enriched chunk text (context prefix + body), when captured.
    #[serde(default)]
    pub embedding_text: Option<String>,
    /// Context placed before the body text when producing embedding input.
    #[serde(default)]
    pub context_prefix: Option<String>,
    #[serde(default)]
    pub legacy_xxh64_seed_2025: Option<String>,
    #[serde(default)]
    pub content_digest: Option<String>,
    #[serde(default)]
    pub text_sha256: Option<String>,
    pub byte_start: Option<u32>,
    pub byte_end: Option<u32>,
    pub char_length: u32,
    #[serde(default)]
    pub token_count: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CapturedWarning {
    pub code: String,
    pub message: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CapturedArtifact {
    pub artifact_id: Option<String>,
    pub sha256: Option<String>,
    pub byte_length: Option<u64>,
    pub retention: String,
    #[serde(default)]
    pub member_digest: Option<String>,
}

impl Capture {
    pub fn load(path: &Path) -> Result<Self, ParityError> {
        let text = fs::read_to_string(path).map_err(|source| ParityError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        serde_json::from_str(&text).map_err(|source| ParityError::CaptureJson {
            path: path.to_path_buf(),
            source,
        })
    }

    pub fn validate(&self, label: &str) -> Result<(), ParityError> {
        if self.capture_version != CAPTURE_SCHEMA_VERSION {
            return Err(ParityError::InvalidCapture(format!(
                "{label} capture has unsupported capture_version {}",
                self.capture_version
            )));
        }
        if self.pipeline.trim().is_empty() || self.pipeline_version.trim().is_empty() {
            return Err(ParityError::InvalidCapture(format!(
                "{label} capture must record pipeline and pipeline_version"
            )));
        }
        if self.embedding_space.trim().is_empty() {
            return Err(ParityError::InvalidCapture(format!(
                "{label} capture must record embedding_space"
            )));
        }
        if self.chunker_version.trim().is_empty()
            || self.tokenizer.trim().is_empty()
            || self.tokenizer_revision.trim().is_empty()
        {
            return Err(ParityError::InvalidCapture(format!(
                "{label} capture must record chunker/tokenizer versions"
            )));
        }
        if self.source_snapshot.trim().is_empty() {
            return Err(ParityError::InvalidCapture(format!(
                "{label} capture must record source_snapshot"
            )));
        }
        if self.privacy.contains_private_query_content {
            return Err(ParityError::InvalidCapture(format!(
                "{label} capture contains private query content; parity comparisons may only use public fixtures"
            )));
        }
        if self.privacy.outbound_answer_requests > 0 {
            return Err(ParityError::InvalidCapture(format!(
                "{label} capture recorded outbound answer requests; remote-synthesis runs are not a parity oracle"
            )));
        }
        Ok(())
    }
}

/// SHA-256 fixture snapshot shared by both capture producers.
pub fn fixture_digests(
    manifest_path: &Path,
    manifest: &ParityManifest,
) -> Result<BTreeMap<String, String>, ParityError> {
    let mut digests = BTreeMap::new();
    for member in &manifest.member {
        let xml_path = ParityManifest::resolve_from(manifest_path, &member.file);
        let xml_bytes = read_bytes(&xml_path)?;
        digests.insert(
            member.source_path.clone(),
            Sha256Digest::of_bytes(&xml_bytes).to_hex(),
        );
        if let Some(html) = &member.html {
            let html_path = ParityManifest::resolve_from(manifest_path, html);
            let html_bytes = read_bytes(&html_path)?;
            digests.insert(
                format!("{}#data.html", member.source_path),
                Sha256Digest::of_bytes(&html_bytes).to_hex(),
            );
        }
    }
    Ok(digests)
}

fn read_bytes(path: &Path) -> Result<Vec<u8>, ParityError> {
    fs::read(path).map_err(|source| ParityError::Io {
        path: path.to_path_buf(),
        source,
    })
}

fn latency_fixed_retrieved_at() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-12-25T00:00:00Z")
        .expect("fixed timestamp parses")
        .with_timezone(&Utc)
}

/// Run the Rust parsers over the manifest members and emit a capture JSON
/// compatible with `parity/python_capture.py`.
pub fn capture_rust(manifest_path: &Path) -> Result<Capture, ParityError> {
    let manifest = ParityManifest::load(manifest_path)?;
    if manifest.parity.chunk_size == 0 {
        return Err(ParityError::InvalidCapture(
            "manifest chunk_size must be greater than zero".to_owned(),
        ));
    }
    let digests = fixture_digests(manifest_path, &manifest)?;
    let retrieved_at = latency_fixed_retrieved_at();
    let limits = ParseLimits::default();

    let mut chunker_version = M0_CHUNKER_VERSION.to_owned();
    let mut documents = Vec::new();

    for member in &manifest.member {
        let corpus = member.corpus.parse::<Corpus>().map_err(|error| {
            ParityError::InvalidCapture(format!(
                "member {:?} has unknown corpus: {error}",
                member.source_path
            ))
        })?;
        let xml_path = ParityManifest::resolve_from(manifest_path, &member.file);
        let xml_bytes = read_bytes(&xml_path)?;
        let sha256 = Sha256Digest::of_bytes(&xml_bytes);
        let artifact = SourceArtifact {
            artifact_id: ArtifactId::from_digest(sha256),
            corpus,
            source_key: member.source_path.clone(),
            source_url: format!("file://{}", xml_path.display()),
            source_digest: None,
            sha256,
            byte_length: xml_bytes.len() as u64,
            retrieved_at,
            source_published_at: None,
            license_id: "NOASSERTION".to_owned(),
            local_path: xml_path.to_string_lossy().into_owned(),
        };
        let chunk_spec = ChunkSpec {
            chunker_version: chunker_version.clone(),
            max_chars: manifest.parity.chunk_size,
            overlap_chars: manifest.parity.chunk_overlap,
            min_chars: 200,
        };

        let report = match corpus {
            Corpus::Legi => parse_legi_member(
                &xml_bytes,
                &member.source_path,
                &artifact,
                retrieved_at,
                &chunk_spec,
                &limits,
            ),
            Corpus::Jade => parse_jade_member(
                &xml_bytes,
                &member.source_path,
                &artifact,
                retrieved_at,
                &chunk_spec,
                &limits,
            ),
            Corpus::Bofip => {
                let html_path = match &member.html {
                    Some(path) => ParityManifest::resolve_from(manifest_path, path),
                    None => xml_path
                        .parent()
                        .unwrap_or_else(|| Path::new("."))
                        .join("data.html"),
                };
                let html_bytes = read_bytes(&html_path)?;
                parse_bofip_member(
                    &xml_bytes,
                    &html_bytes,
                    &member.source_path,
                    &artifact,
                    retrieved_at,
                    &chunk_spec,
                    &limits,
                )
            }
        }
        .map_err(|error| ParityError::Parse {
            source_path: member.source_path.clone(),
            message: error.to_string(),
        })?;

        let member_digest = report.member_digest.to_hex();
        let artifact_capture = CapturedArtifact {
            artifact_id: Some(artifact.artifact_id.0.clone()),
            sha256: Some(artifact.sha256.to_hex()),
            byte_length: Some(artifact.byte_length),
            retention: "retained".to_owned(),
            member_digest: Some(member_digest),
        };
        for parsed in &report.documents {
            documents.push(captured_document(
                member,
                corpus,
                parsed,
                &report.warnings,
                &artifact_capture,
                &manifest.parity.length_function,
            )?);
        }
        // The active chunker version is identical for every member.
        chunker_version = chunk_spec.chunker_version;
    }

    let capture = Capture {
        capture_version: CAPTURE_SCHEMA_VERSION,
        pipeline: "rust".to_owned(),
        pipeline_version: format!(
            "frenchadmin-parity@{} [legi={}, jade={}, bofip={}]",
            env!("CARGO_PKG_VERSION"),
            LEGI_NORMALIZER_VERSION,
            JADE_NORMALIZER_VERSION,
            BOFIP_NORMALIZER_VERSION
        ),
        embedding_model: None,
        embedding_space: "none".to_owned(),
        tokenizer: manifest.parity.length_function.clone(),
        tokenizer_revision: "rust-unicode-scalars-len".to_owned(),
        chunker_version,
        chunk_size: manifest.parity.chunk_size,
        chunk_overlap: manifest.parity.chunk_overlap,
        min_fill_ratio: manifest.parity.min_fill_ratio,
        length_function: manifest.parity.length_function.clone(),
        source_snapshot: manifest.parity.source_snapshot.clone(),
        selected_files_produced_by_smart_process_tax: false,
        stubbed_dependencies: Vec::new(),
        fixture_digests: digests,
        privacy: CapturePrivacy::default(),
        documents,
    };
    capture.validate("rust")?;
    Ok(capture)
}

fn captured_document(
    member: &ManifestMember,
    corpus: Corpus,
    parsed: &frenchadmin_parser::ParsedDocument,
    warnings: &[frenchadmin_parser::ParseWarning],
    artifact: &CapturedArtifact,
    length_function: &str,
) -> Result<CapturedDocument, ParityError> {
    let units_by_id: HashMap<UnitId, &TextUnit> = parsed
        .units
        .iter()
        .map(|unit| (unit.unit_id, unit))
        .collect();
    let fields = captured_fields(corpus, parsed);
    let version = captured_version(parsed);
    let units = parsed
        .units
        .iter()
        .map(|unit| CapturedUnit {
            unit_kind: unit.unit_kind.clone(),
            ordinal: unit.ordinal,
            text: unit.display_text.clone(),
            title_context: unit.title_context.clone(),
            source_element_path: unit.source_element_path.clone(),
            normalizer_version: unit.normalizer_version.clone(),
        })
        .collect();
    let chunks = parsed
        .chunks
        .iter()
        .map(|chunk| {
            let unit = units_by_id.get(&chunk.unit_id).copied();
            CapturedChunk {
                ordinal: chunk.ordinal,
                unit_kind: unit.map(|unit| unit.unit_kind.clone()),
                unit_ordinal: unit.map(|unit| unit.ordinal),
                chunk_id: chunk.chunk_id.to_string(),
                text: chunk.text.clone(),
                embedding_text: None,
                context_prefix: unit.and_then(|unit| unit.title_context.clone()),
                legacy_xxh64_seed_2025: None,
                content_digest: Some(chunk.content_digest.to_hex()),
                text_sha256: Some(Sha256Digest::of_bytes(chunk.text.as_bytes()).to_hex()),
                byte_start: Some(chunk.byte_start),
                byte_end: Some(chunk.byte_end),
                char_length: chunk.text.chars().count() as u32,
                token_count: (length_function == "len").then(|| chunk.text.chars().count() as u32),
            }
        })
        .collect();
    let captured_warnings = warnings
        .iter()
        .map(|warning| CapturedWarning {
            code: warning.code.clone(),
            message: warning.message.clone(),
        })
        .collect();

    Ok(CapturedDocument {
        corpus: corpus.as_str().to_owned(),
        source_path: member.source_path.clone(),
        source_id: parsed.document.source_id.clone(),
        fields,
        version,
        units,
        chunks,
        warnings: captured_warnings,
        artifact: Some(artifact.clone()),
    })
}

fn captured_fields(
    corpus: Corpus,
    parsed: &frenchadmin_parser::ParsedDocument,
) -> BTreeMap<String, Value> {
    let document = &parsed.document;
    let version = &parsed.version;
    let raw = &parsed.version.raw_metadata;
    let mut fields = BTreeMap::new();
    let mut insert = |key: &str, value: Value| {
        fields.insert(key.to_owned(), value);
    };
    insert("doc_id", Value::String(document.source_id.clone()));
    insert("nature", Value::String(document.document_kind.clone()));
    match corpus {
        Corpus::Legi => {
            insert("category", opt_string(document.parent_source_id.as_deref()));
            insert("ministry", json_path(raw, &["texte", "ministere"]));
            insert("status", Value::String(version.status.clone()));
            insert("title", opt_string(document.title.as_deref()));
            let body_context = parsed
                .units
                .iter()
                .find(|unit| unit.unit_kind == "article_body")
                .and_then(|unit| unit.title_context.clone());
            insert(
                "full_title",
                opt_string(body_context.as_deref().or(document.title.as_deref())),
            );
            let subtitles = raw
                .get("subtitles")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(" - ")
                })
                .filter(|value| !value.is_empty());
            insert("subtitles", opt_string(subtitles.as_deref()));
            insert("number", json_path(raw, &["meta_article", "num"]));
            insert(
                "start_date",
                json_path(raw, &["meta_article", "raw_date_debut"]),
            );
            insert(
                "end_date",
                json_path(raw, &["meta_article", "raw_date_fin"]),
            );
            insert("nota", json_path(raw, &["nota"]));
            insert("links", json_path(raw, &["links"]));
        }
        Corpus::Jade => {
            insert("solution", json_path(raw, &["meta_juri", "solution"]));
            insert("title", opt_string(document.title.as_deref()));
            insert("number", json_path(raw, &["meta_juri", "numero"]));
            let decision_date = version
                .publication_date
                .map(|date| Value::String(date.to_string()))
                .unwrap_or_else(|| json_path(raw, &["meta_juri", "date_dec"]));
            insert("decision_date", decision_date);
            insert(
                "jurisdiction",
                json_path(raw, &["meta_juri", "juridiction"]),
            );
            insert(
                "formation",
                json_path(raw, &["meta_juri_admin", "formation"]),
            );
        }
        Corpus::Bofip => {
            insert("title", opt_string(document.title.as_deref()));
            insert("contenu_id", json_path(raw, &["contenu_id"]));
            insert("contenu_type", json_path(raw, &["contenu_type"]));
            insert("document_number", json_path(raw, &["document_number"]));
            insert("url", json_path(raw, &["bofip_url"]));
            insert("publication_date", json_path(raw, &["publication_date"]));
            let subjects = raw.get("subjects").cloned().unwrap_or(Value::Null);
            insert(
                "subjects",
                match &subjects {
                    Value::Array(items) if items.is_empty() => Value::Null,
                    other => other.clone(),
                },
            );
            insert("category_path", json_path(raw, &["category_path"]));
            insert("relations", json_path(raw, &["relations"]));
        }
    }
    fields
}

fn captured_version(parsed: &frenchadmin_parser::ParsedDocument) -> BTreeMap<String, Value> {
    let version = &parsed.version;
    let mut map = BTreeMap::new();
    map.insert(
        "valid_from".to_owned(),
        opt_string(version.valid_from.map(|date| date.to_string()).as_deref()),
    );
    map.insert(
        "valid_to".to_owned(),
        opt_string(version.valid_to.map(|date| date.to_string()).as_deref()),
    );
    map.insert(
        "publication_date".to_owned(),
        opt_string(
            version
                .publication_date
                .map(|date| date.to_string())
                .as_deref(),
        ),
    );
    map.insert(
        "version_key".to_owned(),
        Value::String(version.version_key.clone()),
    );
    map.insert(
        "validity_state".to_owned(),
        Value::String(version.validity_state.as_str().to_owned()),
    );
    map.insert("status".to_owned(), Value::String(version.status.clone()));
    map
}

fn opt_string(value: Option<&str>) -> Value {
    value
        .map(|text| Value::String(text.to_owned()))
        .unwrap_or(Value::Null)
}

fn json_path(value: &Value, path: &[&str]) -> Value {
    let mut current = value;
    for key in path {
        let Some(next) = current.get(*key) else {
            return Value::Null;
        };
        current = next;
    }
    current.clone()
}
