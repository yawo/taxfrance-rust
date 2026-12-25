//! SQLite storage adapter for the dev profile.

pub mod crossref_index;
pub mod dossiers;
pub mod extensions;
pub mod practitioner;
pub mod schema;

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, NaiveDate, Utc};
use frenchadmin_domain::{
    Applicability, ArtifactId, Chunk, Corpus, DocumentId, DocumentView, LegalDocument,
    LegalVersion, Sha256Digest, SourceArtifact, TemporalSelection, TextUnit, TextUnitWithChunks,
    UnitId, ValidityState, VersionId, WriteOutcome, applicability, chunk_content_digest, chunk_id,
    document_content_digest, document_id, select_as_of as domain_select_as_of,
    select_period as domain_select_period, unit_content_digest, unit_id, version_content_digest,
    version_id,
};
use frenchadmin_parser::ParsedDocument;
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Row, Transaction, TransactionBehavior, params,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use thiserror::Error;

use crate::schema::{SCHEMA_SQL, SCHEMA_VERSION};

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("database has not been initialized; run `frenchadmin init`")]
    NotMigrated,
    #[error("invalid stored date {value:?} in column {column}")]
    InvalidDate { column: &'static str, value: String },
    #[error("invalid stored digest {value:?} in column {column}")]
    InvalidDigest { column: &'static str, value: String },
    #[error("invalid stored validity state {0:?}")]
    InvalidValidity(String),
    #[error("invalid stored corpus {0:?}")]
    InvalidCorpus(String),
    #[error("store lock poisoned")]
    Lock,
    #[error("document identity conflict for {corpus}/{source_id}")]
    DocumentIdentityConflict { corpus: Corpus, source_id: String },
    #[error("record not found")]
    NotFound,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid backup {path:?}: {reason}")]
    InvalidBackup { path: String, reason: String },
    #[error("checksum mismatch: expected {expected}, got {actual}")]
    ChecksumMismatch { expected: String, actual: String },
    #[error("backup source and destination must differ")]
    BackupPathConflict,
    #[error("schema version mismatch: found {found:?}, expected {expected}")]
    SchemaVersionMismatch { found: Option<i64>, expected: i64 },
    #[error("invalid stored metadata: {0}")]
    InvalidMetadata(String),
    #[error("invalid {entity} record {id}: {reason}")]
    InvalidRecord {
        entity: &'static str,
        id: String,
        reason: String,
    },
    #[error("artifact identity conflict for {artifact_id}")]
    ArtifactConflict { artifact_id: String },
    #[error("document metadata conflict for {document_id}: {reason}")]
    DocumentConflict { document_id: String, reason: String },
    #[error("version metadata conflict for {version_id}: {reason}")]
    VersionConflict { version_id: String, reason: String },
    #[error("unit metadata conflict for {unit_id}: {reason}")]
    UnitConflict { unit_id: String, reason: String },
    #[error("chunk metadata conflict for {chunk_id}: {reason}")]
    ChunkConflict { chunk_id: String, reason: String },
    #[error("artifact edge would introduce a cycle")]
    ArtifactCycle,
    #[error("invalid chunk bounds: start {start}, end {end}, display_text length {len}")]
    InvalidChunkBounds { start: u64, end: u64, len: usize },
    #[error("invalid chunk text or digest for chunk {chunk_id}")]
    InvalidChunkContent { chunk_id: String },
    #[error("restore requires the expected backup SHA-256 checksum")]
    ChecksumRequired,
    #[error("pipeline node is already leased until {lease_until}")]
    NodeLeaseActive { lease_until: String },
    #[error("pipeline node {node_key} is in state {state}")]
    NodeStateConflict { node_key: String, state: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NodeClaim {
    Started(PipelineNode),
    AlreadySucceeded(PipelineNode),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SourceGeneration {
    pub generation_id: String,
    pub corpus: Corpus,
    pub manifest_digest: String,
    pub state: String,
    pub created_at: String,
    pub activated_at: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ArtifactEdgeRecord {
    pub parent_artifact_id: ArtifactId,
    pub child_artifact_id: ArtifactId,
    pub relation: String,
}

#[derive(Clone, Debug)]
pub struct NodeCompletion {
    pub node_key: String,
    pub attempt: i64,
    pub output_digest: String,
}

pub struct GenerationBundle<'a> {
    pub generation_id: &'a str,
    pub corpus: Corpus,
    pub manifest_digest: &'a str,
    pub artifacts: &'a [SourceArtifact],
    pub edges: &'a [ArtifactEdgeRecord],
    pub documents: &'a [ParsedDocument],
    pub nodes: &'a [NodeCompletion],
    pub ingest_run: Option<&'a IngestRun>,
}

#[derive(Clone)]
pub struct SqliteStore {
    conn: Arc<Mutex<Connection>>,
    path: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchApplicability {
    /// No facts date was requested, so temporal applicability was not tested.
    NotFiltered,
    /// The selected version definitely applies on the requested date.
    Applicable,
    /// Temporal validity is unknown; callers must not treat this as a safe match.
    Unknown,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SearchHitRecord {
    pub chunk: Chunk,
    pub unit: TextUnit,
    pub version: LegalVersion,
    pub document: LegalDocument,
    pub score: f64,
    pub applicability: SearchApplicability,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ArtifactRecords {
    pub document_ids: Vec<String>,
    pub version_ids: Vec<String>,
    pub units: i64,
    pub chunks: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CorpusStatus {
    pub corpus: Corpus,
    pub documents: i64,
    pub versions: i64,
    pub units: i64,
    pub chunks: i64,
    pub artifacts: i64,
    pub latest_ingest: Option<IngestRun>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DatabaseStatus {
    pub schema_version: i64,
    pub path: String,
    pub documents: i64,
    pub versions: i64,
    pub units: i64,
    pub chunks: i64,
    pub artifacts: i64,
    pub artifact_edges: i64,
    pub fts_rows: i64,
    pub integrity: String,
    pub fingerprint: String,
    pub corpora: Vec<CorpusStatus>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BackupReport {
    pub path: String,
    pub sha256: String,
    pub byte_length: u64,
    pub schema_version: i64,
    pub integrity: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IngestRun {
    pub run_id: String,
    pub corpus: Corpus,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub state: String,
    pub fingerprint: Option<String>,
    pub documents: i64,
    pub versions: i64,
    pub units: i64,
    pub chunks: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PipelineNode {
    pub node_key: String,
    pub run_id: String,
    pub stage: String,
    pub input_digest: String,
    pub transform_version: String,
    pub config_digest: String,
    pub dependency_fingerprint: String,
    pub state: String,
    pub output_digest: Option<String>,
    pub attempt: i64,
    pub lease_until: Option<String>,
    pub error_code: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct QuarantineRecord {
    pub member_id: String,
    pub artifact_id: String,
    pub source_path: String,
    pub member_digest: Option<String>,
    pub error_code: String,
    pub message: String,
    pub created_at: String,
}

impl SqliteStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let path = path.as_ref().to_path_buf();
        let conn = Connection::open(&path)?;
        Self::from_connection(conn, path)
    }

    pub fn open_in_memory() -> Result<Self, StoreError> {
        let conn = Connection::open_in_memory()?;
        Self::from_connection(conn, PathBuf::from(":memory:"))
    }

    fn from_connection(conn: Connection, path: PathBuf) -> Result<Self, StoreError> {
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA synchronous = NORMAL;")?;
        if path != Path::new(":memory:") {
            conn.execute_batch("PRAGMA journal_mode = WAL;")?;
        }
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            path,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn migrate(&self) -> Result<i64, StoreError> {
        let mut conn = self.conn.lock().map_err(|_| StoreError::Lock)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = stored_schema_version(&tx)?;
        if let Some(version) = current
            && version > SCHEMA_VERSION
        {
            return Err(StoreError::SchemaVersionMismatch {
                found: Some(version),
                expected: SCHEMA_VERSION,
            });
        }
        if current != Some(SCHEMA_VERSION) {
            tx.execute_batch(SCHEMA_SQL)?;
            tx.execute(
                "INSERT INTO schema_meta(key, value) VALUES ('schema_version', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![SCHEMA_VERSION.to_string()],
            )?;
            tx.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))?;
        }
        tx.commit()?;
        Ok(SCHEMA_VERSION)
    }

    pub fn schema_version(&self) -> Result<Option<i64>, StoreError> {
        let conn = self.conn.lock().map_err(|_| StoreError::Lock)?;
        stored_schema_version(&conn)
    }

    pub fn ensure_migrated(&self) -> Result<(), StoreError> {
        let version = self.schema_version()?;
        match version {
            Some(version) if version == SCHEMA_VERSION => Ok(()),
            Some(version) => Err(StoreError::SchemaVersionMismatch {
                found: Some(version),
                expected: SCHEMA_VERSION,
            }),
            None => Err(StoreError::NotMigrated),
        }
    }

    fn with_conn<T>(
        &self,
        f: impl FnOnce(&Connection) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let conn = self.conn.lock().map_err(|_| StoreError::Lock)?;
        f(&conn)
    }

    fn with_tx<T>(
        &self,
        f: impl FnOnce(&Transaction<'_>) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let mut conn = self.conn.lock().map_err(|_| StoreError::Lock)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let result = f(&tx)?;
        tx.commit()?;
        Ok(result)
    }

    pub fn put_source(&self, source: &SourceArtifact) -> Result<(), StoreError> {
        self.with_tx(|tx| insert_source(tx, source))
    }

    pub fn source_provenance(
        &self,
        artifact_id: &ArtifactId,
    ) -> Result<Vec<SourceArtifact>, StoreError> {
        self.with_conn(|conn| {
            let mut statement = conn.prepare(
                "SELECT artifact_id, corpus, source_key, source_url, source_digest, sha256,
                        byte_length, retrieved_at, source_published_at, license_id, local_path
                 FROM source_provenance
                 WHERE artifact_id = ?1
                 ORDER BY corpus, source_key",
            )?;
            let mut rows = statement.query(params![artifact_id.0])?;
            let mut values = Vec::new();
            while let Some(row) = rows.next()? {
                values.push(row_to_source(row)?);
            }
            Ok(values)
        })
    }

    pub fn put_document_version(
        &self,
        document: &LegalDocument,
        version: &LegalVersion,
    ) -> Result<WriteOutcome, StoreError> {
        self.with_tx(|tx| {
            insert_document(tx, document)?;
            insert_version(tx, version)
        })
    }

    pub fn put_parsed_document(&self, parsed: &ParsedDocument) -> Result<WriteOutcome, StoreError> {
        self.with_tx(|tx| {
            insert_document(tx, &parsed.document)?;
            let outcome = insert_version(tx, &parsed.version)?;
            let title = search_title(&parsed.document, &parsed.version);

            for unit in &parsed.units {
                insert_unit(tx, unit)?;
            }
            for chunk in &parsed.chunks {
                insert_chunk(tx, chunk, &title)?;
            }
            Ok(outcome)
        })
    }

    pub fn get_document(
        &self,
        corpus: Corpus,
        source_id: &str,
    ) -> Result<Option<DocumentView>, StoreError> {
        self.with_conn(|conn| {
            let document = query_optional(
                conn,
                "SELECT * FROM legal_document WHERE corpus = ?1 AND source_id = ?2",
                params![corpus.as_str(), source_id],
                row_to_document,
            )?;

            let Some(document) = document else {
                return Ok(None);
            };

            let versions = query_versions(conn, document.document_id)?;
            let units = query_units(conn, document.document_id)?;
            let source = match versions.first() {
                Some(version) => query_source(conn, &version.source_artifact_id)?,
                None => None,
            };

            Ok(Some(DocumentView {
                document,
                versions,
                units,
                source,
            }))
        })
    }

    pub fn get_version(&self, version_id: VersionId) -> Result<Option<LegalVersion>, StoreError> {
        self.with_conn(|conn| {
            query_optional(
                conn,
                "SELECT * FROM document_version WHERE version_pk = ?1",
                params![version_id.to_string()],
                row_to_version,
            )
        })
    }

    pub fn list_versions(&self, document_id: DocumentId) -> Result<Vec<LegalVersion>, StoreError> {
        self.with_conn(|conn| query_versions(conn, document_id))
    }

    pub fn select_as_of(
        &self,
        document_id: DocumentId,
        date: NaiveDate,
    ) -> Result<TemporalSelection, StoreError> {
        let versions = self.list_versions(document_id)?;
        Ok(domain_select_as_of(&versions, date))
    }

    pub fn select_period(
        &self,
        document_id: DocumentId,
        period: frenchadmin_domain::DateRange,
    ) -> Result<Vec<frenchadmin_domain::TemporalSegment>, StoreError> {
        let versions = self.list_versions(document_id)?;
        Ok(domain_select_period(&versions, period))
    }

    pub fn get_source_artifact(
        &self,
        artifact_id: &ArtifactId,
    ) -> Result<Option<SourceArtifact>, StoreError> {
        self.with_conn(|conn| query_source(conn, artifact_id))
    }

    pub fn search(
        &self,
        query: &str,
        limit: usize,
        facts_date: Option<NaiveDate>,
    ) -> Result<Vec<SearchHitRecord>, StoreError> {
        let Some(fts_query) = fts_query(query) else {
            return Ok(Vec::new());
        };
        let limit = limit.clamp(1, 100);

        let date_filter = facts_date.map(|date| date.to_string());
        self.with_conn(|conn| {
            let mut statement = conn.prepare(
                "SELECT c.chunk_pk, bm25(chunk_fts) AS rank
                 FROM chunk_fts
                 JOIN chunk c ON c.chunk_pk = chunk_fts.chunk_pk
                 JOIN text_unit u ON u.unit_pk = c.unit_pk
                 JOIN document_version v ON v.version_pk = u.version_pk
                 WHERE chunk_fts MATCH ?1
                   AND (?2 IS NULL OR NOT (
                     (v.validity_state = 'bounded'
                       AND v.valid_from IS NOT NULL AND v.valid_to IS NOT NULL
                       AND v.valid_to > v.valid_from
                       AND (?2 < v.valid_from OR ?2 >= v.valid_to))
                     OR (v.validity_state = 'open_start'
                       AND v.valid_from IS NULL AND v.valid_to IS NOT NULL
                       AND ?2 >= v.valid_to)
                     OR (v.validity_state = 'open_end'
                       AND v.valid_from IS NOT NULL AND v.valid_to IS NULL
                       AND ?2 < v.valid_from)
                   ))
                 ORDER BY rank
                 LIMIT ?3",
            )?;
            let candidate_limit = (limit * 4).max(20) as i64;
            let rows = statement.query_map(
                params![fts_query, date_filter.as_deref(), candidate_limit],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, f64>(1)?)),
            )?;

            let mut hits = Vec::new();
            for row in rows {
                let (chunk_pk, rank) = row?;
                let Some(chunk) = query_chunk_by_id(conn, &chunk_pk)? else {
                    continue;
                };
                let Some(unit) = query_unit(conn, chunk.unit_id)? else {
                    continue;
                };
                let Some(version) = query_version_by_unit(conn, unit.unit_id)? else {
                    continue;
                };
                let applicability_label = match facts_date {
                    None => SearchApplicability::NotFiltered,
                    Some(date) => match applicability(&version, date) {
                        Applicability::Yes => SearchApplicability::Applicable,
                        Applicability::Unknown => SearchApplicability::Unknown,
                        Applicability::No => continue,
                    },
                };
                let Some(document) = query_document_by_id(conn, unit.document_id)? else {
                    continue;
                };
                hits.push(SearchHitRecord {
                    chunk,
                    unit,
                    version,
                    document,
                    score: -rank,
                    applicability: applicability_label,
                });
                if hits.len() >= limit {
                    break;
                }
            }
            Ok(hits)
        })
    }

    /// Records previously written from one artifact, used to rebuild a stable
    /// report when an ingest node is skipped.
    pub fn artifact_records(
        &self,
        artifact_id: &ArtifactId,
    ) -> Result<ArtifactRecords, StoreError> {
        self.with_conn(|conn| {
            let document_ids = query_list(
                conn,
                "SELECT DISTINCT document_pk FROM document_version
                 WHERE source_artifact_id = ?1 ORDER BY document_pk",
                params![artifact_id.0],
                |row| row.get::<_, String>(0),
            )?;
            let version_ids = query_list(
                conn,
                "SELECT version_pk FROM document_version
                 WHERE source_artifact_id = ?1 ORDER BY version_pk",
                params![artifact_id.0],
                |row| row.get::<_, String>(0),
            )?;
            let units = count(
                conn,
                "SELECT COUNT(*) FROM text_unit u
                 JOIN document_version v ON v.version_pk = u.version_pk
                 WHERE v.source_artifact_id = ?1",
                params![artifact_id.0],
            )?;
            let chunks = count(
                conn,
                "SELECT COUNT(*) FROM chunk c
                 JOIN text_unit u ON u.unit_pk = c.unit_pk
                 JOIN document_version v ON v.version_pk = u.version_pk
                 WHERE v.source_artifact_id = ?1",
                params![artifact_id.0],
            )?;
            Ok(ArtifactRecords {
                document_ids,
                version_ids,
                units,
                chunks,
            })
        })
    }

    /// Records written from one artifact under a specific provenance key.
    /// Artifact identity is content-addressed, so several provenance rows can
    /// share one artifact while producing distinct versions and text units.
    pub fn provenance_records(
        &self,
        artifact_id: &ArtifactId,
        corpus: Corpus,
        source_key: &str,
    ) -> Result<ArtifactRecords, StoreError> {
        self.with_conn(|conn| {
            let mut statement = conn.prepare(
                "SELECT v.version_pk, v.document_pk, v.raw_metadata,
                        (SELECT COUNT(*) FROM text_unit u WHERE u.version_pk = v.version_pk),
                        (SELECT COUNT(*) FROM chunk c
                         JOIN text_unit u ON u.unit_pk = c.unit_pk
                         WHERE u.version_pk = v.version_pk)
                 FROM document_version v
                 JOIN legal_document d ON d.document_pk = v.document_pk
                 WHERE v.source_artifact_id = ?1 AND d.corpus = ?2
                 ORDER BY v.document_pk, v.version_pk",
            )?;
            let mut rows = statement.query(params![artifact_id.0, corpus.as_str()])?;
            let mut document_ids: Vec<String> = Vec::new();
            let mut version_ids = Vec::new();
            let mut units = 0_i64;
            let mut chunks = 0_i64;
            while let Some(row) = rows.next()? {
                let raw_metadata: String = row.get(2)?;
                let metadata: serde_json::Value = serde_json::from_str(&raw_metadata)?;
                if metadata.get("source_path").and_then(|value| value.as_str()) != Some(source_key)
                {
                    continue;
                }
                let document_id: String = row.get(1)?;
                if document_ids.last() != Some(&document_id) {
                    document_ids.push(document_id);
                }
                version_ids.push(row.get(0)?);
                units += row.get::<_, i64>(3)?;
                chunks += row.get::<_, i64>(4)?;
            }
            Ok(ArtifactRecords {
                document_ids,
                version_ids,
                units,
                chunks,
            })
        })
    }

    pub fn corpus_status(&self) -> Result<Vec<CorpusStatus>, StoreError> {
        self.with_conn(|conn| {
            let mut statuses = Vec::new();
            for corpus in Corpus::ALL {
                statuses.push(CorpusStatus {
                    corpus,
                    documents: count(
                        conn,
                        "SELECT COUNT(*) FROM legal_document WHERE corpus = ?1",
                        params![corpus.as_str()],
                    )?,
                    versions: count(
                        conn,
                        "SELECT COUNT(*) FROM document_version v
                         JOIN legal_document d ON d.document_pk = v.document_pk
                         WHERE d.corpus = ?1",
                        params![corpus.as_str()],
                    )?,
                    units: count(
                        conn,
                        "SELECT COUNT(*) FROM text_unit u
                         JOIN legal_document d ON d.document_pk = u.document_pk
                         WHERE d.corpus = ?1",
                        params![corpus.as_str()],
                    )?,
                    chunks: count(
                        conn,
                        "SELECT COUNT(*) FROM chunk c
                         JOIN text_unit u ON u.unit_pk = c.unit_pk
                         JOIN legal_document d ON d.document_pk = u.document_pk
                         WHERE d.corpus = ?1",
                        params![corpus.as_str()],
                    )?,
                    artifacts: count(
                        conn,
                        "SELECT COUNT(*) FROM source_artifact WHERE corpus = ?1",
                        params![corpus.as_str()],
                    )?,
                    latest_ingest: latest_ingest(conn, corpus)?,
                });
            }
            Ok(statuses)
        })
    }

    pub fn database_status(&self) -> Result<DatabaseStatus, StoreError> {
        self.with_conn(|conn| {
            let schema_version: Option<String> = conn
                .query_row(
                    "SELECT value FROM schema_meta WHERE key = 'schema_version'",
                    [],
                    |row| row.get(0),
                )
                .optional()?;
            let schema_version = schema_version
                .and_then(|value| value.parse().ok())
                .unwrap_or(0);
            let integrity: String =
                conn.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
            let fts_rows = count(conn, "SELECT COUNT(*) FROM chunk_fts", params![])?;
            Ok(DatabaseStatus {
                schema_version,
                path: self.path.display().to_string(),
                documents: count(conn, "SELECT COUNT(*) FROM legal_document", params![])?,
                versions: count(conn, "SELECT COUNT(*) FROM document_version", params![])?,
                units: count(conn, "SELECT COUNT(*) FROM text_unit", params![])?,
                chunks: count(conn, "SELECT COUNT(*) FROM chunk", params![])?,
                artifacts: count(conn, "SELECT COUNT(*) FROM source_artifact", params![])?,
                artifact_edges: count(conn, "SELECT COUNT(*) FROM artifact_edge", params![])?,
                fts_rows,
                integrity,
                fingerprint: database_fingerprint(conn)?,
                corpora: Vec::new(),
            })
        })
    }

    pub fn get_node(&self, node_key: &str) -> Result<Option<PipelineNode>, StoreError> {
        self.with_conn(|conn| {
            query_optional(
                conn,
                "SELECT * FROM pipeline_node WHERE node_key = ?1",
                params![node_key],
                row_to_node,
            )
        })
    }

    pub fn start_node(&self, node: &PipelineNode) -> Result<(), StoreError> {
        match self.claim_node(node, false)? {
            NodeClaim::Started(_) => Ok(()),
            NodeClaim::AlreadySucceeded(existing) => Err(StoreError::NodeStateConflict {
                node_key: existing.node_key,
                state: existing.state,
            }),
        }
    }

    pub fn succeed_node(&self, node_key: &str, output_digest: &str) -> Result<(), StoreError> {
        validate_non_empty_text(output_digest, "pipeline_node", node_key, "output_digest")?;
        self.with_tx(|tx| {
            let changed = tx.execute(
                "UPDATE pipeline_node
                 SET state = 'succeeded', output_digest = ?2, lease_until = NULL,
                     error_code = NULL, finished_at = ?3
                 WHERE node_key = ?1 AND state = 'running'",
                params![node_key, output_digest, now()],
            )?;
            if changed == 0 {
                return node_state_conflict(tx, node_key);
            }
            Ok(())
        })
    }

    pub fn fail_node(&self, node_key: &str, error_code: &str) -> Result<(), StoreError> {
        validate_non_empty_text(error_code, "pipeline_node", node_key, "error_code")?;
        self.with_tx(|tx| {
            let changed = tx.execute(
                "UPDATE pipeline_node
                 SET state = 'failed', lease_until = NULL, error_code = ?2, finished_at = ?3
                 WHERE node_key = ?1 AND state = 'running'",
                params![node_key, error_code, now()],
            )?;
            if changed == 0 {
                return node_state_conflict(tx, node_key);
            }
            Ok(())
        })
    }

    pub fn record_ingest_run(&self, run: &IngestRun) -> Result<(), StoreError> {
        self.with_tx(|tx| record_ingest_run_tx(tx, run))
    }

    pub fn latest_ingest_run(&self, corpus: Corpus) -> Result<Option<IngestRun>, StoreError> {
        self.with_conn(|conn| latest_ingest(conn, corpus))
    }

    pub fn record_quarantine(&self, record: &QuarantineRecord) -> Result<(), StoreError> {
        validate_quarantine(record)?;
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO quarantine_member
                 (member_id, artifact_id, source_path, member_digest, error_code, message, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(member_id) DO UPDATE SET
                   error_code = excluded.error_code,
                   message = excluded.message,
                   created_at = excluded.created_at",
                params![
                    record.member_id,
                    record.artifact_id,
                    record.source_path,
                    record.member_digest,
                    record.error_code,
                    record.message,
                    record.created_at,
                ],
            )?;
            Ok(())
        })
    }

    pub fn quarantine_count(&self) -> Result<i64, StoreError> {
        self.with_conn(|conn| count(conn, "SELECT COUNT(*) FROM quarantine_member", ()))
    }

    pub fn quarantine_records(&self) -> Result<Vec<QuarantineRecord>, StoreError> {
        self.with_conn(|conn| {
            query_list_store(
                conn,
                "SELECT * FROM quarantine_member ORDER BY member_id",
                (),
                row_to_quarantine,
            )
        })
    }

    pub fn begin_generation(
        &self,
        generation_id: &str,
        corpus: Corpus,
        manifest_digest: &str,
    ) -> Result<(), StoreError> {
        validate_non_empty_text(
            generation_id,
            "source_generation",
            generation_id,
            "generation_id",
        )?;
        validate_non_empty_text(
            manifest_digest,
            "source_generation",
            generation_id,
            "manifest_digest",
        )?;
        self.with_tx(|tx| {
            let existing: Option<String> = tx
                .query_row(
                    "SELECT state FROM source_generation WHERE generation_id = ?1",
                    params![generation_id],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(state) = existing {
                if matches!(state.as_str(), "validated" | "active" | "retired") {
                    return Err(StoreError::InvalidMetadata(format!(
                        "generation {generation_id} is already {state}"
                    )));
                }
                tx.execute(
                    "UPDATE source_generation
                     SET corpus = ?2, manifest_digest = ?3, state = 'building',
                         created_at = ?4, activated_at = NULL
                     WHERE generation_id = ?1",
                    params![generation_id, corpus.as_str(), manifest_digest, now()],
                )?;
            } else {
                tx.execute(
                    "INSERT INTO source_generation
                     (generation_id, corpus, manifest_digest, state, created_at, activated_at)
                     VALUES (?1, ?2, ?3, 'building', ?4, NULL)",
                    params![generation_id, corpus.as_str(), manifest_digest, now()],
                )?;
            }
            Ok(())
        })
    }

    pub fn fail_generation(&self, generation_id: &str) -> Result<(), StoreError> {
        self.with_tx(|tx| {
            let changed = tx.execute(
                "UPDATE source_generation SET state = 'failed'
                 WHERE generation_id = ?1 AND state IN ('building', 'validated')",
                params![generation_id],
            )?;
            if changed == 0 {
                let state: Option<String> = tx
                    .query_row(
                        "SELECT state FROM source_generation WHERE generation_id = ?1",
                        params![generation_id],
                        |row| row.get(0),
                    )
                    .optional()?;
                if state.as_deref() != Some("failed") {
                    return Err(StoreError::InvalidMetadata(format!(
                        "cannot fail generation {generation_id} in state {state:?}"
                    )));
                }
            }
            Ok(())
        })
    }

    pub fn active_generation(
        &self,
        corpus: Corpus,
    ) -> Result<Option<SourceGeneration>, StoreError> {
        self.with_conn(|conn| {
            query_optional(
                conn,
                "SELECT * FROM source_generation WHERE corpus = ?1 AND state = 'active'
                 ORDER BY activated_at DESC LIMIT 1",
                params![corpus.as_str()],
                row_to_generation,
            )
        })
    }

    /// Atomically write all staged records and switch the active generation.
    /// Nothing becomes visible unless the entire promotion commits.
    pub fn publish_generation(&self, bundle: &GenerationBundle<'_>) -> Result<(), StoreError> {
        self.with_tx(|tx| {
            for artifact in bundle.artifacts {
                insert_source(tx, artifact)?;
            }
            for edge in bundle.edges {
                insert_artifact_edge(
                    tx,
                    &edge.parent_artifact_id,
                    &edge.child_artifact_id,
                    &edge.relation,
                )?;
            }
            for parsed in bundle.documents {
                insert_document(tx, &parsed.document)?;
                insert_version(tx, &parsed.version)?;
                let title = search_title(&parsed.document, &parsed.version);
                for unit in &parsed.units {
                    insert_unit(tx, unit)?;
                }
                for chunk in &parsed.chunks {
                    insert_chunk(tx, chunk, &title)?;
                }
            }
            tx.execute(
                "UPDATE source_generation SET state = 'retired', activated_at = COALESCE(activated_at, ?2)
                 WHERE corpus = ?1 AND state = 'active'",
                params![bundle.corpus.as_str(), now()],
            )?;
            let changed = tx.execute(
                "UPDATE source_generation
                 SET state = 'active', activated_at = ?4
                 WHERE generation_id = ?1 AND corpus = ?2 AND manifest_digest = ?3
                   AND state IN ('building', 'validated')",
                params![
                    bundle.generation_id,
                    bundle.corpus.as_str(),
                    bundle.manifest_digest,
                    now()
                ],
            )?;
            if changed != 1 {
                return Err(StoreError::InvalidMetadata(format!(
                    "generation {} is not staged for promotion",
                    bundle.generation_id
                )));
            }
            for completion in bundle.nodes {
                succeed_node_attempt_tx(
                    tx,
                    &completion.node_key,
                    completion.attempt,
                    &completion.output_digest,
                )?;
            }
            if let Some(run) = bundle.ingest_run {
                record_ingest_run_tx(tx, run)?;
            }
            Ok(())
        })
    }

    pub fn claim_node(&self, node: &PipelineNode, resume: bool) -> Result<NodeClaim, StoreError> {
        self.with_tx(|tx| claim_node_tx(tx, node, resume))
    }

    pub fn succeed_node_attempt(
        &self,
        node_key: &str,
        attempt: i64,
        output_digest: &str,
    ) -> Result<(), StoreError> {
        self.with_tx(|tx| succeed_node_attempt_tx(tx, node_key, attempt, output_digest))
    }

    pub fn fail_node_attempt(
        &self,
        node_key: &str,
        attempt: i64,
        error_code: &str,
    ) -> Result<(), StoreError> {
        validate_non_empty_text(error_code, "pipeline_node", node_key, "error_code")?;
        self.with_tx(|tx| {
            let changed = tx.execute(
                "UPDATE pipeline_node
                 SET state = 'failed', lease_until = NULL, error_code = ?3, finished_at = ?4
                 WHERE node_key = ?1 AND attempt = ?2 AND state IN ('running', 'failed')",
                params![node_key, attempt, error_code, now()],
            )?;
            if changed == 0 {
                return node_state_conflict(tx, node_key);
            }
            Ok(())
        })
    }

    pub fn put_artifact_edge(
        &self,
        parent: &ArtifactId,
        child: &ArtifactId,
        relation: &str,
    ) -> Result<(), StoreError> {
        self.with_tx(|tx| insert_artifact_edge(tx, parent, child, relation))
    }

    pub fn artifact_children(
        &self,
        parent: &ArtifactId,
    ) -> Result<Vec<SourceArtifact>, StoreError> {
        self.with_conn(|conn| {
            query_list_store(
                conn,
                "SELECT p.artifact_id, p.corpus, p.source_key, p.source_url, p.source_digest,
                        p.sha256, p.byte_length, p.retrieved_at, p.source_published_at,
                        p.license_id, p.local_path
                 FROM source_provenance p
                 JOIN artifact_edge e ON e.child_artifact_id = p.artifact_id
                 WHERE e.parent_artifact_id = ?1
                 ORDER BY p.source_key, p.corpus",
                params![parent.0],
                row_to_source,
            )
        })
    }

    pub fn artifact_parents(&self, child: &ArtifactId) -> Result<Vec<SourceArtifact>, StoreError> {
        self.with_conn(|conn| {
            query_list_store(
                conn,
                "SELECT s.* FROM source_artifact s
                 JOIN artifact_edge e ON e.parent_artifact_id = s.artifact_id
                 WHERE e.child_artifact_id = ?1
                 ORDER BY s.source_key",
                params![child.0],
                row_to_source,
            )
        })
    }

    pub fn artifact_edge_count(&self) -> Result<i64, StoreError> {
        self.with_conn(|conn| count(conn, "SELECT COUNT(*) FROM artifact_edge", ()))
    }

    /// Write a consistent online backup to a new file, then verify and rotate
    /// it into place atomically.
    pub fn backup_to(&self, destination: &Path) -> Result<BackupReport, StoreError> {
        if same_path(&self.path, destination) {
            return Err(StoreError::BackupPathConflict);
        }
        let conn = self.conn.lock().map_err(|_| StoreError::Lock)?;
        write_backup(&conn, &self.path, destination)
    }
}

/// Restore a verified backup into a new database file using SQLite's online
/// backup API, never a raw file copy.
pub fn restore_database(
    source: &Path,
    destination: &Path,
    expected_sha256: Sha256Digest,
) -> Result<BackupReport, StoreError> {
    if same_path(source, destination) {
        return Err(StoreError::BackupPathConflict);
    }
    let source_metadata = std::fs::metadata(source).map_err(|error| StoreError::InvalidBackup {
        path: source.display().to_string(),
        reason: format!("cannot read backup source: {error}"),
    })?;
    if !source_metadata.is_file() {
        return Err(StoreError::InvalidBackup {
            path: source.display().to_string(),
            reason: "backup source is not a regular file".to_owned(),
        });
    }
    let source_snapshot = FileIdentity::capture(source)?;
    let actual = sha256_file(source)?;
    if FileIdentity::capture(source)? != source_snapshot {
        return Err(StoreError::InvalidBackup {
            path: source.display().to_string(),
            reason: "backup source changed during checksum verification".to_owned(),
        });
    }
    if actual != expected_sha256 {
        return Err(StoreError::ChecksumMismatch {
            expected: expected_sha256.to_hex(),
            actual: actual.to_hex(),
        });
    }
    let source_conn = open_immutable(source)?;
    let report = write_backup(&source_conn, source, destination)?;
    let after = FileIdentity::capture(source)?;
    if after != source_snapshot {
        return Err(StoreError::InvalidBackup {
            path: source.display().to_string(),
            reason: "backup source changed during restore".to_owned(),
        });
    }
    Ok(report)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileIdentity {
    path: PathBuf,
    len: u64,
    modified: Option<std::time::SystemTime>,
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
}

impl FileIdentity {
    fn capture(path: &Path) -> Result<Self, StoreError> {
        let metadata = std::fs::metadata(path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Ok(Self {
                path: path.canonicalize().unwrap_or_else(|_| path.to_path_buf()),
                len: metadata.len(),
                modified: metadata.modified().ok(),
                device: metadata.dev(),
                inode: metadata.ino(),
            })
        }
        #[cfg(not(unix))]
        {
            Ok(Self {
                path: path.canonicalize().unwrap_or_else(|_| path.to_path_buf()),
                len: metadata.len(),
                modified: metadata.modified().ok(),
            })
        }
    }
}

fn same_path(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    if let (Ok(left_id), Ok(right_id)) = (FileIdentity::capture(left), FileIdentity::capture(right))
    {
        #[cfg(unix)]
        {
            return left_id.device == right_id.device && left_id.inode == right_id.inode;
        }
        #[cfg(not(unix))]
        {
            return left_id.path == right_id.path;
        }
    }
    match (
        canonicalize_maybe_missing(left),
        canonicalize_maybe_missing(right),
    ) {
        (Some(left), Some(right)) => left == right,
        _ => false,
    }
}

fn canonicalize_maybe_missing(path: &Path) -> Option<PathBuf> {
    if let Ok(canonical) = path.canonicalize() {
        return Some(canonical);
    }
    let parent = path.parent()?;
    let name = path.file_name()?;
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    Some(parent.canonicalize().ok()?.join(name))
}

fn open_immutable(path: &Path) -> Result<Connection, StoreError> {
    let canonical = path.canonicalize()?;
    let mut encoded = String::from("file:");
    for byte in canonical.to_string_lossy().as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                encoded.push(*byte as char)
            }
            other => encoded.push_str(&format!("%{other:02X}")),
        }
    }
    encoded.push_str("?mode=ro&immutable=1");
    let conn = Connection::open_with_flags(
        encoded,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.execute_batch("PRAGMA query_only = ON; PRAGMA foreign_keys = ON;")?;
    Ok(conn)
}

fn write_backup(
    source: &Connection,
    source_path: &Path,
    destination: &Path,
) -> Result<BackupReport, StoreError> {
    if destination.is_dir() {
        return Err(StoreError::InvalidBackup {
            path: destination.display().to_string(),
            reason: "destination is a directory".to_owned(),
        });
    }
    if same_path(source_path, destination) {
        return Err(StoreError::BackupPathConflict);
    }
    let parent = destination
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;

    let file_name = destination
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "backup.sqlite3".to_owned());
    let temp = tempfile::Builder::new()
        .prefix(&format!(".{file_name}."))
        .suffix(".tmp")
        .tempfile_in(parent)?;
    let temp_path = temp.path().to_path_buf();

    let result = (|| -> Result<(String, i64, u64), StoreError> {
        {
            let mut target = Connection::open(&temp_path)?;
            {
                let backup = rusqlite::backup::Backup::new(source, &mut target)?;
                backup.run_to_completion(5, Duration::from_millis(10), None)?;
            }
            write_backup_manifest(&mut target)?;
        }
        let (integrity, schema_version) = inspect_database(&temp_path)?;
        if integrity != "ok" {
            return Err(StoreError::InvalidBackup {
                path: temp_path.display().to_string(),
                reason: format!("integrity check returned {integrity:?}"),
            });
        }
        if schema_version != SCHEMA_VERSION {
            return Err(StoreError::InvalidBackup {
                path: temp_path.display().to_string(),
                reason: format!("schema version {schema_version} does not match {SCHEMA_VERSION}"),
            });
        }
        temp.as_file().sync_all()?;
        let byte_length = temp.as_file().metadata()?.len();
        Ok((integrity, schema_version, byte_length))
    })();

    let (integrity, schema_version, byte_length) = match result {
        Ok(value) => value,
        Err(error) => {
            let _ = temp.close();
            return Err(error);
        }
    };

    temp.persist(destination)
        .map_err(|error| StoreError::Io(error.error))?;
    sync_directory(parent)?;

    let sha256 = sha256_file(destination)?;
    Ok(BackupReport {
        path: destination.display().to_string(),
        sha256: sha256.to_hex(),
        byte_length,
        schema_version,
        integrity,
    })
}

fn sync_directory(path: &Path) -> Result<(), StoreError> {
    #[cfg(unix)]
    {
        let directory = File::open(path)?;
        directory.sync_all()?;
    }
    Ok(())
}

fn write_backup_manifest(conn: &mut Connection) -> Result<(), StoreError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let database_fp = database_fingerprint(&tx)?;
    let artifact_manifest = artifact_manifest_digest(&tx)?;
    let active_generations = active_generation_manifest(&tx)?;
    let config_digests = transformation_config_manifest(&tx)?;
    let schema_version = stored_schema_version(&tx)?
        .ok_or_else(|| StoreError::InvalidMetadata("missing schema version".to_owned()))?;
    let entries = [
        ("manifest_version", "1".to_owned()),
        ("schema_version", schema_version.to_string()),
        ("database_fingerprint", database_fp),
        ("artifact_manifest_digest", artifact_manifest),
        ("active_generation_fingerprint", active_generations),
        ("transformation_config_digest", config_digests),
        ("model_tokenizer_digest", "not-configured".to_owned()),
    ];
    for (key, value) in entries {
        tx.execute(
            "INSERT INTO backup_manifest(key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
    }
    tx.commit()?;
    Ok(())
}

fn artifact_manifest_digest(conn: &Connection) -> Result<String, StoreError> {
    let mut hasher = frenchadmin_domain::CanonicalHasher::new("frenchadmin.artifact_manifest/v1");
    fingerprint_query(
        conn,
        &mut hasher,
        "artifact",
        "SELECT quote(artifact_id), quote(corpus), quote(source_key), quote(source_url),
                quote(source_digest), quote(sha256), quote(byte_length), quote(retrieved_at),
                quote(source_published_at), quote(license_id), quote(local_path)
         FROM source_artifact ORDER BY artifact_id",
    )?;
    fingerprint_query(
        conn,
        &mut hasher,
        "provenance",
        "SELECT quote(artifact_id), quote(corpus), quote(source_key), quote(source_url),
                quote(source_digest), quote(sha256), quote(byte_length), quote(retrieved_at),
                quote(source_published_at), quote(license_id), quote(local_path)
         FROM source_provenance ORDER BY artifact_id, corpus, source_key",
    )?;
    fingerprint_query(
        conn,
        &mut hasher,
        "edge",
        "SELECT quote(parent_artifact_id), quote(child_artifact_id), quote(relation),
                quote(created_at)
         FROM artifact_edge ORDER BY parent_artifact_id, child_artifact_id, relation",
    )?;
    Ok(hasher.finish().to_hex())
}

fn active_generation_manifest(conn: &Connection) -> Result<String, StoreError> {
    let mut hasher = frenchadmin_domain::CanonicalHasher::new("frenchadmin.active_generation/v1");
    fingerprint_query(
        conn,
        &mut hasher,
        "generation",
        "SELECT quote(corpus), quote(generation_id), quote(manifest_digest), quote(state),
                quote(activated_at)
         FROM source_generation WHERE state = 'active' ORDER BY corpus, generation_id",
    )?;
    Ok(hasher.finish().to_hex())
}

fn transformation_config_manifest(conn: &Connection) -> Result<String, StoreError> {
    let mut hasher = frenchadmin_domain::CanonicalHasher::new("frenchadmin.transform_config/v1");
    fingerprint_query(
        conn,
        &mut hasher,
        "node_config",
        "SELECT DISTINCT quote(stage), quote(transform_version), quote(config_digest)
         FROM pipeline_node ORDER BY 1, 2, 3",
    )?;
    Ok(hasher.finish().to_hex())
}

fn inspect_database(path: &Path) -> Result<(String, i64), StoreError> {
    let conn = open_immutable(path)?;
    let integrity: String = conn.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    let schema_version =
        stored_schema_version(&conn)?.ok_or_else(|| StoreError::InvalidBackup {
            path: path.display().to_string(),
            reason: "missing schema version".to_owned(),
        })?;
    if schema_version != SCHEMA_VERSION {
        return Err(StoreError::InvalidBackup {
            path: path.display().to_string(),
            reason: format!(
                "schema version {schema_version} does not match expected {SCHEMA_VERSION}"
            ),
        });
    }
    if integrity != "ok" {
        return Ok((integrity, schema_version));
    }
    let mut foreign_key_statement = conn.prepare("PRAGMA foreign_key_check")?;
    let mut foreign_key_cursor = foreign_key_statement.query([])?;
    let mut foreign_key_rows = 0_i64;
    while foreign_key_cursor.next()?.is_some() {
        foreign_key_rows += 1;
    }
    if foreign_key_rows != 0 {
        return Err(StoreError::InvalidBackup {
            path: path.display().to_string(),
            reason: format!("foreign key check failed with {foreign_key_rows} row(s)"),
        });
    }
    validate_database_contents(&conn).map_err(|error| StoreError::InvalidBackup {
        path: path.display().to_string(),
        reason: error.to_string(),
    })?;
    Ok((integrity, schema_version))
}

fn sha256_file(path: &Path) -> Result<Sha256Digest, StoreError> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(Sha256Digest::from_bytes(hasher.finalize().into()))
}

fn stored_schema_version(conn: &Connection) -> Result<Option<i64>, StoreError> {
    let table_exists: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'schema_meta'",
        [],
        |row| row.get(0),
    )?;
    if table_exists == 0 {
        return Ok(None);
    }
    let value: Option<String> = conn
        .query_row(
            "SELECT value FROM schema_meta WHERE key = 'schema_version'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    match value {
        None => Ok(None),
        Some(value) => value.parse::<i64>().map(Some).map_err(|_| {
            StoreError::InvalidMetadata(format!("unparseable schema version {value:?}"))
        }),
    }
}

fn now() -> String {
    Utc::now().to_rfc3339()
}

fn count(conn: &Connection, sql: &str, param: impl rusqlite::Params) -> Result<i64, StoreError> {
    Ok(conn.query_row(sql, param, |row| row.get(0))?)
}

fn insert_artifact_edge(
    conn: &Connection,
    parent: &ArtifactId,
    child: &ArtifactId,
    relation: &str,
) -> Result<(), StoreError> {
    if parent == child {
        return Err(StoreError::ArtifactCycle);
    }
    let existing: Option<String> = conn
        .query_row(
            "SELECT relation FROM artifact_edge
             WHERE parent_artifact_id = ?1 AND child_artifact_id = ?2 AND relation = ?3",
            params![parent.0, child.0, relation],
            |row| row.get(0),
        )
        .optional()?;
    if existing.is_some() {
        return Ok(());
    }
    let cycle: Option<i64> = conn
        .query_row(
            "WITH RECURSIVE reachable(id) AS (
               SELECT ?1
               UNION
               SELECT e.child_artifact_id
               FROM artifact_edge e
               JOIN reachable r ON e.parent_artifact_id = r.id
             )
             SELECT 1 FROM reachable WHERE id = ?2 LIMIT 1",
            params![child.0, parent.0],
            |row| row.get(0),
        )
        .optional()?;
    if cycle.is_some() {
        return Err(StoreError::ArtifactCycle);
    }
    conn.execute(
        "INSERT INTO artifact_edge
         (parent_artifact_id, child_artifact_id, relation, created_at)
         VALUES (?1, ?2, ?3, ?4)",
        params![parent.0, child.0, relation, now()],
    )?;
    Ok(())
}

fn node_state_conflict<T>(conn: &Connection, node_key: &str) -> Result<T, StoreError> {
    let state: Option<String> = conn
        .query_row(
            "SELECT state FROM pipeline_node WHERE node_key = ?1",
            params![node_key],
            |row| row.get(0),
        )
        .optional()?;
    Err(StoreError::NodeStateConflict {
        node_key: node_key.to_owned(),
        state: state.unwrap_or_else(|| "missing".to_owned()),
    })
}

fn claim_node_tx(
    conn: &Connection,
    node: &PipelineNode,
    resume: bool,
) -> Result<NodeClaim, StoreError> {
    let id = node.node_key.as_str();
    for (field, value) in [
        ("node_key", node.node_key.as_str()),
        ("run_id", node.run_id.as_str()),
        ("stage", node.stage.as_str()),
        ("input_digest", node.input_digest.as_str()),
        ("transform_version", node.transform_version.as_str()),
        ("config_digest", node.config_digest.as_str()),
        (
            "dependency_fingerprint",
            node.dependency_fingerprint.as_str(),
        ),
    ] {
        validate_non_empty_text(value, "pipeline_node", id, field)?;
    }
    if let Some(lease_until) = &node.lease_until {
        validate_datetime_text(lease_until, "pipeline_node.lease_until")?;
    }
    if let Some(started_at) = &node.started_at {
        validate_datetime_text(started_at, "pipeline_node.started_at")?;
    }
    let existing = query_optional(
        conn,
        "SELECT * FROM pipeline_node WHERE node_key = ?1",
        params![node.node_key],
        row_to_node,
    )?;
    if let Some(existing) = &existing {
        if existing.state == "succeeded" {
            return Ok(NodeClaim::AlreadySucceeded(existing.clone()));
        }
        if existing.state == "running" {
            let lease_active = existing
                .lease_until
                .as_deref()
                .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
                .map(|value| value.with_timezone(&Utc) > Utc::now())
                .unwrap_or(false);
            if lease_active && !resume {
                return Err(StoreError::NodeLeaseActive {
                    lease_until: existing.lease_until.clone().unwrap_or_default(),
                });
            }
        }
    }
    let attempt = existing.as_ref().map(|node| node.attempt + 1).unwrap_or(1);
    let started_at = node.started_at.clone().unwrap_or_else(now);
    if existing.is_some() {
        conn.execute(
            "UPDATE pipeline_node
             SET run_id = ?2, stage = ?3, input_digest = ?4, transform_version = ?5,
                 config_digest = ?6, dependency_fingerprint = ?7, state = 'running',
                 output_digest = NULL, attempt = ?8, lease_until = ?9, error_code = NULL,
                 started_at = ?10, finished_at = NULL
             WHERE node_key = ?1",
            params![
                node.node_key,
                node.run_id,
                node.stage,
                node.input_digest,
                node.transform_version,
                node.config_digest,
                node.dependency_fingerprint,
                attempt,
                node.lease_until,
                started_at,
            ],
        )?;
    } else {
        conn.execute(
            "INSERT INTO pipeline_node
             (node_key, run_id, stage, input_digest, transform_version, config_digest,
              dependency_fingerprint, state, output_digest, attempt, lease_until, error_code,
              started_at, finished_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'running', NULL, ?8, ?9, NULL, ?10, NULL)",
            params![
                node.node_key,
                node.run_id,
                node.stage,
                node.input_digest,
                node.transform_version,
                node.config_digest,
                node.dependency_fingerprint,
                attempt,
                node.lease_until,
                started_at,
            ],
        )?;
    }
    let claimed = query_optional(
        conn,
        "SELECT * FROM pipeline_node WHERE node_key = ?1",
        params![node.node_key],
        row_to_node,
    )?
    .ok_or_else(|| StoreError::InvalidMetadata("claimed node disappeared".to_owned()))?;
    Ok(NodeClaim::Started(claimed))
}

fn succeed_node_attempt_tx(
    conn: &Connection,
    node_key: &str,
    attempt: i64,
    output_digest: &str,
) -> Result<(), StoreError> {
    validate_non_empty_text(output_digest, "pipeline_node", node_key, "output_digest")?;
    let changed = conn.execute(
        "UPDATE pipeline_node
         SET state = 'succeeded', output_digest = ?3, lease_until = NULL,
             error_code = NULL, finished_at = ?4
         WHERE node_key = ?1 AND attempt = ?2 AND state = 'running'",
        params![node_key, attempt, output_digest, now()],
    )?;
    if changed > 0 {
        return Ok(());
    }
    let existing = query_optional(
        conn,
        "SELECT * FROM pipeline_node WHERE node_key = ?1",
        params![node_key],
        row_to_node,
    )?;
    if let Some(existing) = existing
        && existing.state == "succeeded"
        && existing.attempt == attempt
        && existing.output_digest.as_deref() == Some(output_digest)
    {
        return Ok(());
    }
    node_state_conflict(conn, node_key)
}

fn record_ingest_run_tx(conn: &Connection, run: &IngestRun) -> Result<(), StoreError> {
    validate_ingest_run(run)?;
    conn.execute(
        "INSERT INTO ingest_run
         (run_id, corpus, started_at, finished_at, state, fingerprint, documents,
          versions, units, chunks)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT(run_id) DO UPDATE SET
           finished_at = excluded.finished_at,
           state = excluded.state,
           fingerprint = excluded.fingerprint,
           documents = excluded.documents,
           versions = excluded.versions,
           units = excluded.units,
           chunks = excluded.chunks",
        params![
            run.run_id,
            run.corpus.as_str(),
            run.started_at,
            run.finished_at,
            run.state,
            run.fingerprint,
            run.documents,
            run.versions,
            run.units,
            run.chunks,
        ],
    )?;
    Ok(())
}

fn row_to_quarantine(row: &Row<'_>) -> Result<QuarantineRecord, StoreError> {
    Ok(QuarantineRecord {
        member_id: row.get("member_id")?,
        artifact_id: row.get("artifact_id")?,
        source_path: row.get("source_path")?,
        member_digest: row.get("member_digest")?,
        error_code: row.get("error_code")?,
        message: row.get("message")?,
        created_at: row.get("created_at")?,
    })
}

fn row_to_generation(row: &Row<'_>) -> Result<SourceGeneration, StoreError> {
    let corpus_value: String = row.get("corpus")?;
    let corpus = corpus_value
        .parse()
        .map_err(|_| StoreError::InvalidCorpus(corpus_value.clone()))?;
    Ok(SourceGeneration {
        generation_id: row.get("generation_id")?,
        corpus,
        manifest_digest: row.get("manifest_digest")?,
        state: row.get("state")?,
        created_at: row.get("created_at")?,
        activated_at: row.get("activated_at")?,
    })
}

fn validate_source(source: &SourceArtifact) -> Result<(), StoreError> {
    if source.artifact_id != ArtifactId::from_digest(source.sha256) {
        return Err(StoreError::InvalidRecord {
            entity: "source_artifact",
            id: source.artifact_id.0.clone(),
            reason: "artifact_id is not derived from sha256".to_owned(),
        });
    }
    i64::try_from(source.byte_length).map_err(|_| StoreError::InvalidRecord {
        entity: "source_artifact",
        id: source.artifact_id.0.clone(),
        reason: "byte_length exceeds i64::MAX".to_owned(),
    })?;
    Ok(())
}

/// Validate artifact-edge rows that constraints enforce at write time but a
/// corrupted file can still contain: relation vocabulary, self-edges, the
/// `created_at` timestamp shape and the global DAG acyclicity invariant.
fn validate_artifact_edges(conn: &Connection) -> Result<(), StoreError> {
    let mut adjacency: HashMap<String, Vec<String>> = HashMap::new();
    {
        let mut statement = conn.prepare(
            "SELECT parent_artifact_id, child_artifact_id, relation, created_at
             FROM artifact_edge
             ORDER BY parent_artifact_id, child_artifact_id, relation",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let parent: String = row.get(0)?;
            let child: String = row.get(1)?;
            let relation: String = row.get(2)?;
            let created_at: String = row.get(3)?;
            let id = format!("{parent}->{child}");
            if relation != "contains" {
                return Err(StoreError::InvalidRecord {
                    entity: "artifact_edge",
                    id,
                    reason: format!("unknown relation {relation:?}"),
                });
            }
            if parent == child {
                return Err(StoreError::InvalidRecord {
                    entity: "artifact_edge",
                    id,
                    reason: "edge references the same artifact on both ends".to_owned(),
                });
            }
            validate_datetime_text(&created_at, "artifact_edge.created_at")?;
            adjacency.entry(parent).or_default().push(child);
        }
    }
    assert_edges_acyclic(&adjacency)
}

/// Reject edge sets that would break the artifact DAG. Iterative coloring
/// keeps validation safe on adversarially deep chains.
fn assert_edges_acyclic(adjacency: &HashMap<String, Vec<String>>) -> Result<(), StoreError> {
    // 0 = unvisited, 1 = on the current path, 2 = fully explored.
    let mut state: HashMap<&str, u8> = HashMap::new();
    for start in adjacency.keys() {
        if state.get(start.as_str()).copied().unwrap_or(0) != 0 {
            continue;
        }
        let mut stack: Vec<(&str, usize)> = vec![(start.as_str(), 0)];
        state.insert(start.as_str(), 1);
        while let Some((node, index)) = stack.last().copied() {
            let children: &[String] = adjacency.get(node).map(Vec::as_slice).unwrap_or(&[]);
            let Some(child) = children.get(index) else {
                state.insert(node, 2);
                stack.pop();
                continue;
            };
            stack.last_mut().expect("stack is non-empty").1 = index + 1;
            let child = child.as_str();
            match state.get(child).copied().unwrap_or(0) {
                0 => {
                    state.insert(child, 1);
                    stack.push((child, 0));
                }
                1 => return Err(StoreError::ArtifactCycle),
                _ => {}
            }
        }
    }
    Ok(())
}

fn insert_source(conn: &Connection, source: &SourceArtifact) -> Result<(), StoreError> {
    validate_source(source)?;
    let existing = query_optional(
        conn,
        "SELECT * FROM source_artifact WHERE artifact_id = ?1",
        params![source.artifact_id.0],
        row_to_source,
    )?;
    if let Some(existing) = existing {
        if existing.sha256 != source.sha256
            || existing.byte_length != source.byte_length
            || existing.local_path != source.local_path
        {
            return Err(StoreError::ArtifactConflict {
                artifact_id: source.artifact_id.0.clone(),
            });
        }
    } else {
        conn.execute(
            "INSERT INTO source_artifact
             (artifact_id, corpus, source_key, source_url, source_digest, sha256, byte_length,
              retrieved_at, source_published_at, license_id, local_path)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                source.artifact_id.0,
                source.corpus.as_str(),
                source.source_key,
                source.source_url,
                source.source_digest,
                source.sha256.to_hex(),
                i64::try_from(source.byte_length).map_err(|_| StoreError::InvalidRecord {
                    entity: "source_artifact",
                    id: source.artifact_id.0.clone(),
                    reason: "byte_length exceeds i64::MAX".to_owned(),
                })?,
                source.retrieved_at.to_rfc3339(),
                source.source_published_at.map(|value| value.to_rfc3339()),
                source.license_id,
                source.local_path,
            ],
        )?;
    }

    let existing_provenance = query_optional(
        conn,
        "SELECT artifact_id, corpus, source_key, source_url, source_digest, sha256,
                byte_length, retrieved_at, source_published_at, license_id, local_path
         FROM source_provenance
         WHERE artifact_id = ?1 AND corpus = ?2 AND source_key = ?3",
        params![
            source.artifact_id.0,
            source.corpus.as_str(),
            source.source_key
        ],
        row_to_source,
    )?;
    if let Some(existing) = existing_provenance {
        // Re-ingest of the same provenance key is idempotent: retrieval time
        // moves forward, but content, locator and license metadata must agree.
        if existing.sha256 != source.sha256
            || existing.byte_length != source.byte_length
            || existing.local_path != source.local_path
            || existing.source_url != source.source_url
            || existing.source_digest != source.source_digest
            || existing.source_published_at != source.source_published_at
            || existing.license_id != source.license_id
        {
            return Err(StoreError::ArtifactConflict {
                artifact_id: source.artifact_id.0.clone(),
            });
        }
    } else {
        conn.execute(
            "INSERT INTO source_provenance
             (artifact_id, corpus, source_key, source_url, source_digest, sha256, byte_length,
              retrieved_at, source_published_at, license_id, local_path)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                source.artifact_id.0,
                source.corpus.as_str(),
                source.source_key,
                source.source_url,
                source.source_digest,
                source.sha256.to_hex(),
                i64::try_from(source.byte_length).map_err(|_| StoreError::InvalidRecord {
                    entity: "source_artifact",
                    id: source.artifact_id.0.clone(),
                    reason: "byte_length exceeds i64::MAX".to_owned(),
                })?,
                source.retrieved_at.to_rfc3339(),
                source.source_published_at.map(|value| value.to_rfc3339()),
                source.license_id,
                source.local_path,
            ],
        )?;
    }
    Ok(())
}

fn validate_document(document: &LegalDocument) -> Result<(), StoreError> {
    let document_pk = document.document_id.to_string();
    validate_non_empty_text(
        &document.source_id,
        "legal_document",
        &document_pk,
        "source_id",
    )?;
    validate_non_empty_text(
        &document.document_kind,
        "legal_document",
        &document_pk,
        "document_kind",
    )?;
    if let Some(parent) = &document.parent_source_id {
        validate_non_empty_text(parent, "legal_document", &document_pk, "parent_source_id")?;
    }
    let expected_id = document_id(document.corpus, &document.source_id);
    if document.document_id != expected_id {
        return Err(StoreError::DocumentConflict {
            document_id: document.document_id.to_string(),
            reason: "document_id does not match corpus/source_id".to_owned(),
        });
    }
    let expected_digest = document_content_digest(
        document.corpus,
        &document.source_id,
        &document.document_kind,
        document.parent_source_id.as_deref(),
        document.title.as_deref(),
        document.canonical_uri.as_deref(),
    );
    if document.content_digest != expected_digest {
        return Err(StoreError::DocumentConflict {
            document_id: document.document_id.to_string(),
            reason: "content_digest does not match document metadata".to_owned(),
        });
    }
    Ok(())
}

fn insert_document(conn: &Connection, document: &LegalDocument) -> Result<(), StoreError> {
    validate_document(document)?;
    let existing = query_optional(
        conn,
        "SELECT * FROM legal_document WHERE document_pk = ?1",
        params![document.document_id.to_string()],
        row_to_document,
    )?;
    if let Some(existing) = existing {
        if existing.corpus != document.corpus
            || existing.source_id != document.source_id
            || existing.document_kind != document.document_kind
            || existing.parent_source_id != document.parent_source_id
            || existing.title != document.title
            || existing.canonical_uri != document.canonical_uri
            || existing.raw_metadata != document.raw_metadata
        {
            return Err(StoreError::DocumentConflict {
                document_id: document.document_id.to_string(),
                reason: "stored metadata differs from incoming metadata".to_owned(),
            });
        }
        return Ok(());
    }
    let by_source = query_optional(
        conn,
        "SELECT * FROM legal_document WHERE corpus = ?1 AND source_id = ?2",
        params![document.corpus.as_str(), document.source_id],
        row_to_document,
    )?;
    if let Some(existing) = by_source {
        return Err(StoreError::DocumentIdentityConflict {
            corpus: existing.corpus,
            source_id: existing.source_id,
        });
    }
    conn.execute(
        "INSERT INTO legal_document
         (document_pk, corpus, source_id, document_kind, parent_source_id, title, canonical_uri,
          raw_metadata, first_seen_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            document.document_id.to_string(),
            document.corpus.as_str(),
            document.source_id,
            document.document_kind,
            document.parent_source_id,
            document.title,
            document.canonical_uri,
            serde_json::to_string(&document.raw_metadata)?,
            document.first_seen_at.to_rfc3339(),
        ],
    )?;
    Ok(())
}

fn validate_version(version: &LegalVersion) -> Result<(), StoreError> {
    let version_pk = version.version_id.to_string();
    validate_non_empty_text(
        &version.version_key,
        "document_version",
        &version_pk,
        "version_key",
    )?;
    validate_non_empty_text(&version.status, "document_version", &version_pk, "status")?;
    let expected_id = version_id(
        version.document_id,
        &version.version_key,
        version.content_digest,
    );
    if version.version_id != expected_id {
        return Err(StoreError::VersionConflict {
            version_id: version.version_id.to_string(),
            reason: "version_id does not match document/version/content".to_owned(),
        });
    }
    let expected_digest = version_content_digest(
        version.document_id,
        &version.version_key,
        version.valid_from,
        version.valid_to,
        version.validity_state,
        version.publication_date,
        &version.status,
        &version.source_artifact_id,
        &version.raw_metadata,
    );
    if version.content_digest != expected_digest {
        return Err(StoreError::VersionConflict {
            version_id: version.version_id.to_string(),
            reason: "content_digest does not match version metadata".to_owned(),
        });
    }
    Ok(())
}

fn insert_version(conn: &Connection, version: &LegalVersion) -> Result<WriteOutcome, StoreError> {
    validate_version(version)?;
    let existing = query_optional(
        conn,
        "SELECT * FROM document_version WHERE version_pk = ?1",
        params![version.version_id.to_string()],
        row_to_version,
    )?;
    if let Some(existing) = existing {
        if existing != *version {
            return Err(StoreError::VersionConflict {
                version_id: version.version_id.to_string(),
                reason: "stored metadata differs from incoming metadata".to_owned(),
            });
        }
        return Ok(WriteOutcome::Unchanged);
    }
    conn.execute(
        "INSERT INTO document_version
         (version_pk, document_pk, version_key, valid_from, valid_to, validity_state,
          publication_date, status, source_artifact_id, content_digest, raw_metadata)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            version.version_id.to_string(),
            version.document_id.to_string(),
            version.version_key,
            version.valid_from.map(|date| date.to_string()),
            version.valid_to.map(|date| date.to_string()),
            version.validity_state.as_str(),
            version.publication_date.map(|date| date.to_string()),
            version.status,
            version.source_artifact_id.0,
            version.content_digest.to_hex(),
            serde_json::to_string(&version.raw_metadata)?,
        ],
    )?;
    Ok(WriteOutcome::Inserted)
}

fn validate_unit(unit: &TextUnit) -> Result<(), StoreError> {
    let expected_digest = unit_content_digest(
        &unit.unit_kind,
        unit.ordinal,
        &unit.source_path,
        &unit.source_element_path,
        unit.source_member_digest,
        &unit.display_text,
        &unit.normalizer_version,
    );
    if unit.content_digest != expected_digest {
        return Err(StoreError::UnitConflict {
            unit_id: unit.unit_id.to_string(),
            reason: "content_digest does not match unit fields".to_owned(),
        });
    }
    if let Some(version_id) = unit.version_id {
        let expected_id = unit_id(
            version_id,
            &unit.unit_kind,
            unit.ordinal,
            unit.content_digest,
        );
        if unit.unit_id != expected_id {
            return Err(StoreError::UnitConflict {
                unit_id: unit.unit_id.to_string(),
                reason: "unit_id does not match version/kind/ordinal/content".to_owned(),
            });
        }
    }
    match (unit.raw_start, unit.raw_end) {
        (None, None) => {}
        (Some(start), Some(end)) if end > start => {
            i64::try_from(start).map_err(|_| StoreError::InvalidRecord {
                entity: "text_unit",
                id: unit.unit_id.to_string(),
                reason: "raw_start exceeds i64::MAX".to_owned(),
            })?;
            i64::try_from(end).map_err(|_| StoreError::InvalidRecord {
                entity: "text_unit",
                id: unit.unit_id.to_string(),
                reason: "raw_end exceeds i64::MAX".to_owned(),
            })?;
        }
        _ => {
            return Err(StoreError::InvalidRecord {
                entity: "text_unit",
                id: unit.unit_id.to_string(),
                reason: "raw offsets must be an ordered pair or both absent".to_owned(),
            });
        }
    }
    Ok(())
}

fn insert_unit(conn: &Connection, unit: &TextUnit) -> Result<(), StoreError> {
    validate_unit(unit)?;
    if let Some(version) = unit.version_id {
        let version_document: Option<String> = conn
            .query_row(
                "SELECT document_pk FROM document_version WHERE version_pk = ?1",
                params![version.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        if version_document.as_deref() != Some(&unit.document_id.to_string()) {
            return Err(StoreError::UnitConflict {
                unit_id: unit.unit_id.to_string(),
                reason: "unit version does not belong to the unit document".to_owned(),
            });
        }
    }
    let existing = query_optional(
        conn,
        "SELECT * FROM text_unit WHERE unit_pk = ?1",
        params![unit.unit_id.to_string()],
        row_to_unit,
    )?;
    if let Some(existing) = existing {
        if existing != *unit {
            return Err(StoreError::UnitConflict {
                unit_id: unit.unit_id.to_string(),
                reason: "stored metadata differs from incoming metadata".to_owned(),
            });
        }
        return Ok(());
    }
    conn.execute(
        "INSERT INTO text_unit
         (unit_pk, version_pk, document_pk, unit_kind, ordinal, source_path, source_element_path,
          source_member_digest, raw_start, raw_end, title_context, raw_text, display_text,
          content_digest, normalizer_version)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
        params![
            unit.unit_id.to_string(),
            unit.version_id.map(|value| value.to_string()),
            unit.document_id.to_string(),
            unit.unit_kind,
            i64::from(unit.ordinal),
            unit.source_path,
            unit.source_element_path,
            unit.source_member_digest.to_hex(),
            unit.raw_start.map(i64::try_from).transpose().map_err(|_| {
                StoreError::InvalidRecord {
                    entity: "text_unit",
                    id: unit.unit_id.to_string(),
                    reason: "raw_start exceeds i64::MAX".to_owned(),
                }
            })?,
            unit.raw_end
                .map(i64::try_from)
                .transpose()
                .map_err(|_| StoreError::InvalidRecord {
                    entity: "text_unit",
                    id: unit.unit_id.to_string(),
                    reason: "raw_end exceeds i64::MAX".to_owned(),
                })?,
            unit.title_context,
            unit.raw_text,
            unit.display_text,
            unit.content_digest.to_hex(),
            unit.normalizer_version,
        ],
    )?;
    Ok(())
}

fn validate_chunk(chunk: &Chunk, display_text: &str) -> Result<(), StoreError> {
    let start = usize::try_from(chunk.byte_start).map_err(|_| StoreError::InvalidChunkBounds {
        start: u64::from(chunk.byte_start),
        end: u64::from(chunk.byte_end),
        len: display_text.len(),
    })?;
    let end = usize::try_from(chunk.byte_end).map_err(|_| StoreError::InvalidChunkBounds {
        start: u64::from(chunk.byte_start),
        end: u64::from(chunk.byte_end),
        len: display_text.len(),
    })?;
    if start >= end
        || end > display_text.len()
        || !display_text.is_char_boundary(start)
        || !display_text.is_char_boundary(end)
    {
        return Err(StoreError::InvalidChunkBounds {
            start: u64::from(chunk.byte_start),
            end: u64::from(chunk.byte_end),
            len: display_text.len(),
        });
    }
    if display_text[start..end] != chunk.text {
        return Err(StoreError::InvalidChunkContent {
            chunk_id: chunk.chunk_id.to_string(),
        });
    }
    let expected_digest = chunk_content_digest(
        &chunk.chunker_version,
        chunk.ordinal,
        chunk.byte_start,
        chunk.byte_end,
        &chunk.text,
    );
    let expected_id = chunk_id(
        chunk.unit_id,
        &chunk.chunker_version,
        chunk.ordinal,
        chunk.content_digest,
    );
    if expected_digest != chunk.content_digest || expected_id != chunk.chunk_id {
        return Err(StoreError::InvalidChunkContent {
            chunk_id: chunk.chunk_id.to_string(),
        });
    }
    Ok(())
}

fn insert_chunk(conn: &Connection, chunk: &Chunk, title: &str) -> Result<(), StoreError> {
    let unit = query_unit(conn, chunk.unit_id)?.ok_or_else(|| StoreError::InvalidRecord {
        entity: "chunk",
        id: chunk.chunk_id.to_string(),
        reason: "referenced text unit does not exist".to_owned(),
    })?;
    validate_chunk(chunk, &unit.display_text)?;
    if chunk.unit_id != unit.unit_id {
        return Err(StoreError::ChunkConflict {
            chunk_id: chunk.chunk_id.to_string(),
            reason: "chunk unit does not match".to_owned(),
        });
    }
    let existing = query_optional(
        conn,
        "SELECT * FROM chunk WHERE chunk_pk = ?1",
        params![chunk.chunk_id.to_string()],
        row_to_chunk,
    )?;
    if let Some(existing) = existing {
        if existing != *chunk {
            return Err(StoreError::ChunkConflict {
                chunk_id: chunk.chunk_id.to_string(),
                reason: "stored metadata differs from incoming metadata".to_owned(),
            });
        }
        return Ok(());
    }
    conn.execute(
        "INSERT INTO chunk
         (chunk_pk, unit_pk, chunker_version, ordinal, byte_start, byte_end, chunk_digest, text)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            chunk.chunk_id.to_string(),
            chunk.unit_id.to_string(),
            chunk.chunker_version,
            i64::from(chunk.ordinal),
            i64::from(chunk.byte_start),
            i64::from(chunk.byte_end),
            chunk.content_digest.to_hex(),
            chunk.text,
        ],
    )?;
    conn.execute(
        "INSERT INTO chunk_fts(chunk_pk, title, body) VALUES (?1, ?2, ?3)",
        params![chunk.chunk_id.to_string(), title, chunk.text],
    )?;
    Ok(())
}

fn search_title(document: &LegalDocument, version: &LegalVersion) -> String {
    let title = document
        .title
        .clone()
        .unwrap_or_else(|| document.source_id.clone());
    let number = version
        .raw_metadata
        .pointer("/meta_article/num")
        .and_then(|value| value.as_str())
        .or_else(|| {
            document
                .raw_metadata
                .pointer("/meta_article/num")
                .and_then(|value| value.as_str())
        });
    match number {
        Some(number) => format!("{title} - Article {number}"),
        None => title,
    }
}

fn query_optional<T, P, F>(
    conn: &Connection,
    sql: &str,
    params: P,
    map: F,
) -> Result<Option<T>, StoreError>
where
    P: rusqlite::Params,
    F: FnOnce(&Row<'_>) -> Result<T, StoreError>,
{
    let mut statement = conn.prepare(sql)?;
    let mut rows = statement.query(params)?;
    match rows.next()? {
        Some(row) => Ok(Some(map(row)?)),
        None => Ok(None),
    }
}

fn query_list<T, P, F>(
    conn: &Connection,
    sql: &str,
    params: P,
    mut map: F,
) -> Result<Vec<T>, StoreError>
where
    P: rusqlite::Params,
    F: FnMut(&Row<'_>) -> rusqlite::Result<T>,
{
    let mut statement = conn.prepare(sql)?;
    let mut rows = statement.query(params)?;
    let mut values = Vec::new();
    while let Some(row) = rows.next()? {
        values.push(map(row)?);
    }
    Ok(values)
}

fn query_list_store<T, P, F>(
    conn: &Connection,
    sql: &str,
    params: P,
    mut map: F,
) -> Result<Vec<T>, StoreError>
where
    P: rusqlite::Params,
    F: FnMut(&Row<'_>) -> Result<T, StoreError>,
{
    let mut statement = conn.prepare(sql)?;
    let mut rows = statement.query(params)?;
    let mut values = Vec::new();
    while let Some(row) = rows.next()? {
        values.push(map(row)?);
    }
    Ok(values)
}

fn query_versions(
    conn: &Connection,
    document_id: DocumentId,
) -> Result<Vec<LegalVersion>, StoreError> {
    let mut statement = conn.prepare(
        "SELECT * FROM document_version
         WHERE document_pk = ?1
         ORDER BY valid_from IS NULL, valid_from, version_pk",
    )?;
    let mut rows = statement.query(params![document_id.to_string()])?;
    let mut versions = Vec::new();
    while let Some(row) = rows.next()? {
        versions.push(row_to_version(row)?);
    }
    Ok(versions)
}

fn query_units(
    conn: &Connection,
    document_id: DocumentId,
) -> Result<Vec<TextUnitWithChunks>, StoreError> {
    let mut statement =
        conn.prepare("SELECT * FROM text_unit WHERE document_pk = ?1 ORDER BY ordinal, unit_pk")?;
    let raw_units = {
        let mut rows = statement.query(params![document_id.to_string()])?;
        let mut units = Vec::new();
        while let Some(row) = rows.next()? {
            units.push(row_to_unit(row)?);
        }
        units
    };
    drop(statement);
    let mut units = Vec::new();
    for unit in raw_units {
        let chunks = query_chunks(conn, unit.unit_id)?;
        units.push(TextUnitWithChunks { unit, chunks });
    }
    Ok(units)
}

fn query_chunks(conn: &Connection, unit_id: UnitId) -> Result<Vec<Chunk>, StoreError> {
    let mut statement = conn.prepare(
        "SELECT * FROM chunk WHERE unit_pk = ?1 ORDER BY chunker_version, ordinal, chunk_pk",
    )?;
    let mut rows = statement.query(params![unit_id.to_string()])?;
    let mut chunks = Vec::new();
    while let Some(row) = rows.next()? {
        chunks.push(row_to_chunk(row)?);
    }
    Ok(chunks)
}

fn query_source(
    conn: &Connection,
    artifact_id: &ArtifactId,
) -> Result<Option<SourceArtifact>, StoreError> {
    query_optional(
        conn,
        "SELECT * FROM source_artifact WHERE artifact_id = ?1",
        params![artifact_id.0],
        row_to_source,
    )
}

pub(crate) fn query_document_by_id(
    conn: &Connection,
    document_id: DocumentId,
) -> Result<Option<LegalDocument>, StoreError> {
    query_optional(
        conn,
        "SELECT * FROM legal_document WHERE document_pk = ?1",
        params![document_id.to_string()],
        row_to_document,
    )
}

pub(crate) fn query_unit(
    conn: &Connection,
    unit_id: UnitId,
) -> Result<Option<TextUnit>, StoreError> {
    query_optional(
        conn,
        "SELECT * FROM text_unit WHERE unit_pk = ?1",
        params![unit_id.to_string()],
        row_to_unit,
    )
}

pub(crate) fn query_chunk_by_id(
    conn: &Connection,
    chunk_id: &str,
) -> Result<Option<Chunk>, StoreError> {
    query_optional(
        conn,
        "SELECT * FROM chunk WHERE chunk_pk = ?1",
        params![chunk_id],
        row_to_chunk,
    )
}

pub(crate) fn query_version_by_unit(
    conn: &Connection,
    unit_id: UnitId,
) -> Result<Option<LegalVersion>, StoreError> {
    query_optional(
        conn,
        "SELECT v.* FROM document_version v
         JOIN text_unit u ON u.version_pk = v.version_pk
         WHERE u.unit_pk = ?1",
        params![unit_id.to_string()],
        row_to_version,
    )
}

fn row_to_source(row: &Row<'_>) -> Result<SourceArtifact, StoreError> {
    let corpus: String = row.get("corpus")?;
    let sha256: String = row.get("sha256")?;
    let byte_length: i64 = row.get("byte_length")?;
    let byte_length = u64::try_from(byte_length).map_err(|_| StoreError::InvalidRecord {
        entity: "source_artifact",
        id: row.get::<_, String>("artifact_id").unwrap_or_default(),
        reason: "byte_length is negative".to_owned(),
    })?;
    Ok(SourceArtifact {
        artifact_id: ArtifactId(row.get("artifact_id")?),
        corpus: corpus
            .parse()
            .map_err(|_| StoreError::InvalidCorpus(corpus.clone()))?,
        source_key: row.get("source_key")?,
        source_url: row.get("source_url")?,
        source_digest: row.get("source_digest")?,
        sha256: Sha256Digest::parse_hex(&sha256).map_err(|_| StoreError::InvalidDigest {
            column: "source_artifact.sha256",
            value: sha256,
        })?,
        byte_length,
        retrieved_at: parse_datetime(row.get::<_, String>("retrieved_at")?)?,
        source_published_at: row
            .get::<_, Option<String>>("source_published_at")?
            .map(parse_datetime)
            .transpose()?,
        license_id: row.get("license_id")?,
        local_path: row.get("local_path")?,
    })
}

fn row_to_document(row: &Row<'_>) -> Result<LegalDocument, StoreError> {
    let corpus_value: String = row.get("corpus")?;
    let corpus = corpus_value
        .parse()
        .map_err(|_| StoreError::InvalidCorpus(corpus_value.clone()))?;
    let source_id: String = row.get("source_id")?;
    let document_kind: String = row.get("document_kind")?;
    let parent_source_id: Option<String> = row.get("parent_source_id")?;
    let title: Option<String> = row.get("title")?;
    let canonical_uri: Option<String> = row.get("canonical_uri")?;
    let content_digest = document_content_digest(
        corpus,
        &source_id,
        &document_kind,
        parent_source_id.as_deref(),
        title.as_deref(),
        canonical_uri.as_deref(),
    );
    Ok(LegalDocument {
        document_id: row.get::<_, String>("document_pk")?.parse().map_err(|_| {
            StoreError::InvalidDigest {
                column: "legal_document.document_pk",
                value: "invalid UUID".to_owned(),
            }
        })?,
        corpus,
        source_id,
        document_kind,
        parent_source_id,
        title,
        canonical_uri,
        raw_metadata: parse_json(row.get::<_, String>("raw_metadata")?)?,
        first_seen_at: parse_datetime(row.get::<_, String>("first_seen_at")?)?,
        content_digest,
    })
}

fn row_to_version(row: &Row<'_>) -> Result<LegalVersion, StoreError> {
    let validity_value: String = row.get("validity_state")?;
    let content_digest: String = row.get("content_digest")?;
    Ok(LegalVersion {
        version_id: row.get::<_, String>("version_pk")?.parse().map_err(|_| {
            StoreError::InvalidDigest {
                column: "document_version.version_pk",
                value: "invalid UUID".to_owned(),
            }
        })?,
        document_id: row.get::<_, String>("document_pk")?.parse().map_err(|_| {
            StoreError::InvalidDigest {
                column: "document_version.document_pk",
                value: "invalid UUID".to_owned(),
            }
        })?,
        version_key: row.get("version_key")?,
        valid_from: parse_date_opt(row.get("valid_from")?, "document_version.valid_from")?,
        valid_to: parse_date_opt(row.get("valid_to")?, "document_version.valid_to")?,
        validity_state: ValidityState::from_str(&validity_value)
            .map_err(|_| StoreError::InvalidValidity(validity_value.clone()))?,
        publication_date: parse_date_opt(
            row.get("publication_date")?,
            "document_version.publication_date",
        )?,
        status: row.get("status")?,
        source_artifact_id: ArtifactId(row.get("source_artifact_id")?),
        content_digest: Sha256Digest::parse_hex(&content_digest).map_err(|_| {
            StoreError::InvalidDigest {
                column: "document_version.content_digest",
                value: content_digest,
            }
        })?,
        raw_metadata: parse_json(row.get::<_, String>("raw_metadata")?)?,
    })
}

fn row_to_unit(row: &Row<'_>) -> Result<TextUnit, StoreError> {
    let member_digest: String = row.get("source_member_digest")?;
    let content_digest: String = row.get("content_digest")?;
    Ok(TextUnit {
        unit_id: row.get::<_, String>("unit_pk")?.parse().map_err(|_| {
            StoreError::InvalidDigest {
                column: "text_unit.unit_pk",
                value: "invalid UUID".to_owned(),
            }
        })?,
        version_id: row
            .get::<_, Option<String>>("version_pk")?
            .map(|value| {
                value.parse().map_err(|_| StoreError::InvalidDigest {
                    column: "text_unit.version_pk",
                    value,
                })
            })
            .transpose()?,
        document_id: row.get::<_, String>("document_pk")?.parse().map_err(|_| {
            StoreError::InvalidDigest {
                column: "text_unit.document_pk",
                value: "invalid UUID".to_owned(),
            }
        })?,
        unit_kind: row.get("unit_kind")?,
        ordinal: {
            let value: i64 = row.get("ordinal")?;
            u32::try_from(value).map_err(|_| StoreError::InvalidRecord {
                entity: "text_unit",
                id: row.get::<_, String>("unit_pk").unwrap_or_default(),
                reason: "ordinal is out of range".to_owned(),
            })?
        },
        source_path: row.get("source_path")?,
        source_element_path: row.get("source_element_path")?,
        source_member_digest: Sha256Digest::parse_hex(&member_digest).map_err(|_| {
            StoreError::InvalidDigest {
                column: "text_unit.source_member_digest",
                value: member_digest,
            }
        })?,
        raw_start: row
            .get::<_, Option<i64>>("raw_start")?
            .map(|value| {
                u64::try_from(value).map_err(|_| StoreError::InvalidRecord {
                    entity: "text_unit",
                    id: row.get::<_, String>("unit_pk").unwrap_or_default(),
                    reason: "raw_start is negative".to_owned(),
                })
            })
            .transpose()?,
        raw_end: row
            .get::<_, Option<i64>>("raw_end")?
            .map(|value| {
                u64::try_from(value).map_err(|_| StoreError::InvalidRecord {
                    entity: "text_unit",
                    id: row.get::<_, String>("unit_pk").unwrap_or_default(),
                    reason: "raw_end is negative".to_owned(),
                })
            })
            .transpose()?,
        title_context: row.get("title_context")?,
        raw_text: row.get("raw_text")?,
        display_text: row.get("display_text")?,
        content_digest: Sha256Digest::parse_hex(&content_digest).map_err(|_| {
            StoreError::InvalidDigest {
                column: "text_unit.content_digest",
                value: content_digest,
            }
        })?,
        normalizer_version: row.get("normalizer_version")?,
    })
}

fn row_to_chunk(row: &Row<'_>) -> Result<Chunk, StoreError> {
    let content_digest: String = row.get("chunk_digest")?;
    let chunk_pk: String = row.get("chunk_pk")?;
    let ordinal: i64 = row.get("ordinal")?;
    let byte_start: i64 = row.get("byte_start")?;
    let byte_end: i64 = row.get("byte_end")?;
    Ok(Chunk {
        chunk_id: chunk_pk.parse().map_err(|_| StoreError::InvalidDigest {
            column: "chunk.chunk_pk",
            value: "invalid UUID".to_owned(),
        })?,
        unit_id: row.get::<_, String>("unit_pk")?.parse().map_err(|_| {
            StoreError::InvalidDigest {
                column: "chunk.unit_pk",
                value: "invalid UUID".to_owned(),
            }
        })?,
        chunker_version: row.get("chunker_version")?,
        ordinal: u32::try_from(ordinal).map_err(|_| StoreError::InvalidRecord {
            entity: "chunk",
            id: chunk_pk.clone(),
            reason: "ordinal is out of range".to_owned(),
        })?,
        byte_start: u32::try_from(byte_start).map_err(|_| StoreError::InvalidRecord {
            entity: "chunk",
            id: chunk_pk.clone(),
            reason: "byte_start is out of range".to_owned(),
        })?,
        byte_end: u32::try_from(byte_end).map_err(|_| StoreError::InvalidRecord {
            entity: "chunk",
            id: chunk_pk,
            reason: "byte_end is out of range".to_owned(),
        })?,
        content_digest: Sha256Digest::parse_hex(&content_digest).map_err(|_| {
            StoreError::InvalidDigest {
                column: "chunk.chunk_digest",
                value: content_digest,
            }
        })?,
        text: row.get("text")?,
    })
}

fn row_to_node(row: &Row<'_>) -> Result<PipelineNode, StoreError> {
    Ok(PipelineNode {
        node_key: row.get("node_key")?,
        run_id: row.get("run_id")?,
        stage: row.get("stage")?,
        input_digest: row.get("input_digest")?,
        transform_version: row.get("transform_version")?,
        config_digest: row.get("config_digest")?,
        dependency_fingerprint: row.get("dependency_fingerprint")?,
        state: row.get("state")?,
        output_digest: row.get("output_digest")?,
        attempt: row.get("attempt")?,
        lease_until: row.get("lease_until")?,
        error_code: row.get("error_code")?,
        started_at: row.get("started_at")?,
        finished_at: row.get("finished_at")?,
    })
}

fn row_to_ingest_run(row: &Row<'_>) -> Result<IngestRun, StoreError> {
    Ok(IngestRun {
        run_id: row.get("run_id")?,
        corpus: {
            let value: String = row.get("corpus")?;
            value
                .parse()
                .map_err(|_| StoreError::InvalidCorpus(value))?
        },
        started_at: row.get("started_at")?,
        finished_at: row.get("finished_at")?,
        state: row.get("state")?,
        fingerprint: row.get("fingerprint")?,
        documents: row.get("documents")?,
        versions: row.get("versions")?,
        units: row.get("units")?,
        chunks: row.get("chunks")?,
    })
}

fn latest_ingest(conn: &Connection, corpus: Corpus) -> Result<Option<IngestRun>, StoreError> {
    query_optional(
        conn,
        "SELECT * FROM ingest_run WHERE corpus = ?1 ORDER BY started_at DESC LIMIT 1",
        params![corpus.as_str()],
        row_to_ingest_run,
    )
}

fn database_fingerprint(conn: &Connection) -> Result<String, StoreError> {
    let mut hasher = frenchadmin_domain::CanonicalHasher::new("frenchadmin.db_fingerprint/v1");
    fingerprint_query(
        conn,
        &mut hasher,
        "artifact",
        "SELECT COALESCE(quote(artifact_id),'') || '|' || COALESCE(quote(corpus),'') || '|' ||
                COALESCE(quote(source_key),'') || '|' || COALESCE(quote(source_url),'') || '|' ||
                COALESCE(quote(source_digest),'') || '|' || COALESCE(quote(sha256),'') || '|' ||
                COALESCE(quote(byte_length),'') || '|' || COALESCE(quote(retrieved_at),'') || '|' ||
                COALESCE(quote(source_published_at),'') || '|' || COALESCE(quote(license_id),'') ||
                '|' || COALESCE(quote(local_path),'')
         FROM source_artifact ORDER BY artifact_id",
    )?;
    fingerprint_query(
        conn,
        &mut hasher,
        "provenance",
        "SELECT COALESCE(quote(artifact_id),'') || '|' || COALESCE(quote(corpus),'') || '|' ||
                COALESCE(quote(source_key),'') || '|' || COALESCE(quote(source_url),'') || '|' ||
                COALESCE(quote(source_digest),'') || '|' || COALESCE(quote(sha256),'') || '|' ||
                COALESCE(quote(byte_length),'') || '|' || COALESCE(quote(retrieved_at),'') || '|' ||
                COALESCE(quote(source_published_at),'') || '|' || COALESCE(quote(license_id),'') ||
                '|' || COALESCE(quote(local_path),'')
         FROM source_provenance ORDER BY artifact_id, corpus, source_key",
    )?;
    fingerprint_query(
        conn,
        &mut hasher,
        "edge",
        "SELECT COALESCE(quote(parent_artifact_id),'') || '|' ||
                COALESCE(quote(child_artifact_id),'') || '|' || COALESCE(quote(relation),'') ||
                '|' || COALESCE(quote(created_at),'')
         FROM artifact_edge ORDER BY parent_artifact_id, child_artifact_id, relation",
    )?;
    fingerprint_query(
        conn,
        &mut hasher,
        "document",
        "SELECT COALESCE(quote(document_pk),'') || '|' || COALESCE(quote(corpus),'') || '|' ||
                COALESCE(quote(source_id),'') || '|' || COALESCE(quote(document_kind),'') || '|' ||
                COALESCE(quote(parent_source_id),'') || '|' || COALESCE(quote(title),'') || '|' ||
                COALESCE(quote(canonical_uri),'') || '|' || COALESCE(quote(raw_metadata),'') || '|' ||
                COALESCE(quote(first_seen_at),'')
         FROM legal_document ORDER BY document_pk",
    )?;
    fingerprint_query(
        conn,
        &mut hasher,
        "version",
        "SELECT COALESCE(quote(version_pk),'') || '|' || COALESCE(quote(document_pk),'') || '|' ||
                COALESCE(quote(version_key),'') || '|' || COALESCE(quote(valid_from),'') || '|' ||
                COALESCE(quote(valid_to),'') || '|' || COALESCE(quote(validity_state),'') || '|' ||
                COALESCE(quote(publication_date),'') || '|' || COALESCE(quote(status),'') || '|' ||
                COALESCE(quote(source_artifact_id),'') || '|' || COALESCE(quote(content_digest),'') ||
                '|' || COALESCE(quote(raw_metadata),'')
         FROM document_version ORDER BY version_pk",
    )?;
    fingerprint_query(
        conn,
        &mut hasher,
        "unit",
        "SELECT COALESCE(quote(unit_pk),'') || '|' || COALESCE(quote(version_pk),'') || '|' ||
                COALESCE(quote(document_pk),'') || '|' || COALESCE(quote(unit_kind),'') || '|' ||
                COALESCE(quote(ordinal),'') || '|' || COALESCE(quote(source_path),'') || '|' ||
                COALESCE(quote(source_element_path),'') || '|' ||
                COALESCE(quote(source_member_digest),'') || '|' || COALESCE(quote(raw_start),'') ||
                '|' || COALESCE(quote(raw_end),'') || '|' || COALESCE(quote(title_context),'') ||
                '|' || COALESCE(quote(raw_text),'') || '|' || COALESCE(quote(display_text),'') ||
                '|' || COALESCE(quote(content_digest),'') || '|' ||
                COALESCE(quote(normalizer_version),'')
         FROM text_unit ORDER BY unit_pk",
    )?;
    fingerprint_query(
        conn,
        &mut hasher,
        "chunk",
        "SELECT COALESCE(quote(chunk_pk),'') || '|' || COALESCE(quote(unit_pk),'') || '|' ||
                COALESCE(quote(chunker_version),'') || '|' || COALESCE(quote(ordinal),'') || '|' ||
                COALESCE(quote(byte_start),'') || '|' || COALESCE(quote(byte_end),'') || '|' ||
                COALESCE(quote(chunk_digest),'') || '|' || COALESCE(quote(text),'')
         FROM chunk ORDER BY chunk_pk",
    )?;
    fingerprint_query(
        conn,
        &mut hasher,
        "quarantine",
        "SELECT COALESCE(quote(member_id),'') || '|' || COALESCE(quote(artifact_id),'') || '|' ||
                COALESCE(quote(source_path),'') || '|' || COALESCE(quote(member_digest),'') || '|' ||
                COALESCE(quote(error_code),'') || '|' || COALESCE(quote(message),'') || '|' ||
                COALESCE(quote(created_at),'')
         FROM quarantine_member ORDER BY member_id",
    )?;
    fingerprint_query(
        conn,
        &mut hasher,
        "generation",
        "SELECT COALESCE(quote(generation_id),'') || '|' || COALESCE(quote(corpus),'') || '|' ||
                COALESCE(quote(manifest_digest),'') || '|' || COALESCE(quote(state),'') || '|' ||
                COALESCE(quote(created_at),'') || '|' || COALESCE(quote(activated_at),'')
         FROM source_generation ORDER BY generation_id",
    )?;
    fingerprint_query(
        conn,
        &mut hasher,
        "ingest_run",
        "SELECT COALESCE(quote(run_id),'') || '|' || COALESCE(quote(corpus),'') || '|' ||
                COALESCE(quote(started_at),'') || '|' || COALESCE(quote(finished_at),'') || '|' ||
                COALESCE(quote(state),'') || '|' || COALESCE(quote(fingerprint),'') || '|' ||
                COALESCE(quote(documents),'') || '|' || COALESCE(quote(versions),'') || '|' ||
                COALESCE(quote(units),'') || '|' || COALESCE(quote(chunks),'')
         FROM ingest_run ORDER BY run_id",
    )?;
    fingerprint_query(
        conn,
        &mut hasher,
        "pipeline_node",
        "SELECT COALESCE(quote(node_key),'') || '|' || COALESCE(quote(run_id),'') || '|' ||
                COALESCE(quote(stage),'') || '|' || COALESCE(quote(input_digest),'') || '|' ||
                COALESCE(quote(transform_version),'') || '|' || COALESCE(quote(config_digest),'') ||
                '|' || COALESCE(quote(dependency_fingerprint),'') || '|' ||
                COALESCE(quote(state),'') || '|' || COALESCE(quote(output_digest),'') || '|' ||
                COALESCE(quote(attempt),'') || '|' || COALESCE(quote(lease_until),'') || '|' ||
                COALESCE(quote(error_code),'') || '|' || COALESCE(quote(started_at),'') || '|' ||
                COALESCE(quote(finished_at),'')
         FROM pipeline_node ORDER BY node_key",
    )?;
    Ok(hasher.finish().to_hex())
}

fn fingerprint_query(
    conn: &Connection,
    hasher: &mut frenchadmin_domain::CanonicalHasher,
    tag: &str,
    sql: &str,
) -> Result<(), StoreError> {
    let mut statement = conn.prepare(sql)?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let value: Option<String> = row.get(0)?;
        hasher.field_str(tag, value.as_deref().unwrap_or(""));
    }
    Ok(())
}

fn validate_non_empty_text(
    value: &str,
    entity: &'static str,
    id: &str,
    field: &'static str,
) -> Result<(), StoreError> {
    if value.is_empty() {
        return Err(StoreError::InvalidRecord {
            entity,
            id: id.to_owned(),
            reason: format!("{field} is empty"),
        });
    }
    Ok(())
}

fn validate_datetime_text(value: &str, column: &'static str) -> Result<(), StoreError> {
    DateTime::parse_from_rfc3339(value)
        .map(|_| ())
        .map_err(|_| StoreError::InvalidDate {
            column,
            value: value.to_owned(),
        })
}

fn validate_sha256_text(
    value: &str,
    entity: &'static str,
    id: &str,
    field: &'static str,
) -> Result<(), StoreError> {
    Sha256Digest::parse_hex(value)
        .map(|_| ())
        .map_err(|_| StoreError::InvalidRecord {
            entity,
            id: id.to_owned(),
            reason: format!("{field} is not a lowercase SHA-256 digest"),
        })
}

fn validate_quarantine(record: &QuarantineRecord) -> Result<(), StoreError> {
    let id = record.member_id.as_str();
    validate_non_empty_text(id, "quarantine_member", id, "member_id")?;
    validate_non_empty_text(&record.artifact_id, "quarantine_member", id, "artifact_id")?;
    let Some(artifact_hex) = record.artifact_id.strip_prefix("sha256:") else {
        return Err(StoreError::InvalidRecord {
            entity: "quarantine_member",
            id: id.to_owned(),
            reason: "artifact_id must have sha256:<hex> form".to_owned(),
        });
    };
    validate_sha256_text(artifact_hex, "quarantine_member", id, "artifact_id")?;
    validate_non_empty_text(&record.source_path, "quarantine_member", id, "source_path")?;
    validate_non_empty_text(&record.error_code, "quarantine_member", id, "error_code")?;
    validate_non_empty_text(&record.message, "quarantine_member", id, "message")?;
    if let Some(digest) = &record.member_digest {
        validate_sha256_text(digest, "quarantine_member", id, "member_digest")?;
    }
    validate_datetime_text(&record.created_at, "quarantine_member.created_at")
}

fn validate_generation(generation: &SourceGeneration) -> Result<(), StoreError> {
    let id = generation.generation_id.as_str();
    validate_non_empty_text(id, "source_generation", id, "generation_id")?;
    validate_non_empty_text(
        &generation.manifest_digest,
        "source_generation",
        id,
        "manifest_digest",
    )?;
    if !matches!(
        generation.state.as_str(),
        "building" | "validated" | "active" | "retired" | "failed"
    ) {
        return Err(StoreError::InvalidRecord {
            entity: "source_generation",
            id: id.to_owned(),
            reason: format!("unknown state {:?}", generation.state),
        });
    }
    validate_datetime_text(&generation.created_at, "source_generation.created_at")?;
    if let Some(activated_at) = &generation.activated_at {
        validate_datetime_text(activated_at, "source_generation.activated_at")?;
    }
    let activated = generation.activated_at.is_some();
    match generation.state.as_str() {
        "active" | "retired" if !activated => {
            return Err(StoreError::InvalidRecord {
                entity: "source_generation",
                id: id.to_owned(),
                reason: format!(
                    "{} generation has no activated_at timestamp",
                    generation.state
                ),
            });
        }
        "building" | "validated" | "failed" if activated => {
            return Err(StoreError::InvalidRecord {
                entity: "source_generation",
                id: id.to_owned(),
                reason: format!(
                    "{} generation unexpectedly has an activated_at timestamp",
                    generation.state
                ),
            });
        }
        _ => {}
    }
    Ok(())
}

fn validate_ingest_run(run: &IngestRun) -> Result<(), StoreError> {
    let id = run.run_id.as_str();
    validate_non_empty_text(id, "ingest_run", id, "run_id")?;
    validate_datetime_text(&run.started_at, "ingest_run.started_at")?;
    if let Some(finished_at) = &run.finished_at {
        validate_datetime_text(finished_at, "ingest_run.finished_at")?;
    }
    if !matches!(
        run.state.as_str(),
        "running" | "succeeded" | "partial" | "failed"
    ) {
        return Err(StoreError::InvalidRecord {
            entity: "ingest_run",
            id: id.to_owned(),
            reason: format!("unknown state {:?}", run.state),
        });
    }
    match run.state.as_str() {
        "running" if run.finished_at.is_some() => {
            return Err(StoreError::InvalidRecord {
                entity: "ingest_run",
                id: id.to_owned(),
                reason: "running ingest run has a finished_at timestamp".to_owned(),
            });
        }
        "succeeded" | "partial" | "failed" if run.finished_at.is_none() => {
            return Err(StoreError::InvalidRecord {
                entity: "ingest_run",
                id: id.to_owned(),
                reason: format!("{} ingest run has no finished_at timestamp", run.state),
            });
        }
        _ => {}
    }
    if let Some(fingerprint) = &run.fingerprint {
        validate_non_empty_text(fingerprint, "ingest_run", id, "fingerprint")?;
    }
    if run.documents < 0 || run.versions < 0 || run.units < 0 || run.chunks < 0 {
        return Err(StoreError::InvalidRecord {
            entity: "ingest_run",
            id: id.to_owned(),
            reason: "ingest counts must be non-negative".to_owned(),
        });
    }
    Ok(())
}

fn validate_pipeline_node(node: &PipelineNode) -> Result<(), StoreError> {
    let id = node.node_key.as_str();
    for (field, value) in [
        ("node_key", node.node_key.as_str()),
        ("run_id", node.run_id.as_str()),
        ("stage", node.stage.as_str()),
        ("input_digest", node.input_digest.as_str()),
        ("transform_version", node.transform_version.as_str()),
        ("config_digest", node.config_digest.as_str()),
        (
            "dependency_fingerprint",
            node.dependency_fingerprint.as_str(),
        ),
    ] {
        validate_non_empty_text(value, "pipeline_node", id, field)?;
    }
    if !matches!(
        node.state.as_str(),
        "planned" | "running" | "succeeded" | "failed" | "skipped"
    ) {
        return Err(StoreError::InvalidRecord {
            entity: "pipeline_node",
            id: id.to_owned(),
            reason: format!("unknown state {:?}", node.state),
        });
    }
    if node.attempt < 0 {
        return Err(StoreError::InvalidRecord {
            entity: "pipeline_node",
            id: id.to_owned(),
            reason: "attempt must be non-negative".to_owned(),
        });
    }
    if let Some(output_digest) = &node.output_digest {
        validate_non_empty_text(output_digest, "pipeline_node", id, "output_digest")?;
    }
    if let Some(error_code) = &node.error_code {
        validate_non_empty_text(error_code, "pipeline_node", id, "error_code")?;
    }
    if let Some(lease_until) = &node.lease_until {
        validate_datetime_text(lease_until, "pipeline_node.lease_until")?;
    }
    if let Some(started_at) = &node.started_at {
        validate_datetime_text(started_at, "pipeline_node.started_at")?;
    }
    if let Some(finished_at) = &node.finished_at {
        validate_datetime_text(finished_at, "pipeline_node.finished_at")?;
    }
    let invalid = |reason: String| StoreError::InvalidRecord {
        entity: "pipeline_node",
        id: id.to_owned(),
        reason,
    };
    match node.state.as_str() {
        "running" => {
            if node.started_at.is_none() {
                return Err(invalid(
                    "running node has no started_at timestamp".to_owned(),
                ));
            }
            if node.output_digest.is_some() {
                return Err(invalid(
                    "running node unexpectedly has an output_digest".to_owned(),
                ));
            }
            if node.error_code.is_some() {
                return Err(invalid(
                    "running node unexpectedly has an error_code".to_owned(),
                ));
            }
            if node.finished_at.is_some() {
                return Err(invalid(
                    "running node unexpectedly has a finished_at timestamp".to_owned(),
                ));
            }
        }
        "succeeded" => {
            if node.started_at.is_none() {
                return Err(invalid(
                    "succeeded node has no started_at timestamp".to_owned(),
                ));
            }
            if node.output_digest.is_none() {
                return Err(invalid("succeeded node has no output_digest".to_owned()));
            }
            if node.finished_at.is_none() {
                return Err(invalid(
                    "succeeded node has no finished_at timestamp".to_owned(),
                ));
            }
            if node.error_code.is_some() {
                return Err(invalid(
                    "succeeded node unexpectedly has an error_code".to_owned(),
                ));
            }
            if node.lease_until.is_some() {
                return Err(invalid(
                    "succeeded node unexpectedly has a lease_until timestamp".to_owned(),
                ));
            }
        }
        "failed" => {
            if node.started_at.is_none() {
                return Err(invalid(
                    "failed node has no started_at timestamp".to_owned(),
                ));
            }
            if node.error_code.is_none() {
                return Err(invalid("failed node has no error_code".to_owned()));
            }
            if node.finished_at.is_none() {
                return Err(invalid(
                    "failed node has no finished_at timestamp".to_owned(),
                ));
            }
            if node.output_digest.is_some() {
                return Err(invalid(
                    "failed node unexpectedly has an output_digest".to_owned(),
                ));
            }
            if node.lease_until.is_some() {
                return Err(invalid(
                    "failed node unexpectedly has a lease_until timestamp".to_owned(),
                ));
            }
        }
        _ => {}
    }
    Ok(())
}

fn validate_database_contents(conn: &Connection) -> Result<(), StoreError> {
    let sources = query_list_store(
        conn,
        "SELECT * FROM source_artifact ORDER BY artifact_id",
        (),
        row_to_source,
    )?;
    for source in &sources {
        validate_source(source)?;
    }
    let provenance = query_list_store(
        conn,
        "SELECT * FROM source_provenance ORDER BY artifact_id, corpus, source_key",
        (),
        row_to_source,
    )?;
    for source in &provenance {
        validate_source(source)?;
    }
    validate_artifact_edges(conn)?;
    let documents = query_list_store(
        conn,
        "SELECT * FROM legal_document ORDER BY document_pk",
        (),
        row_to_document,
    )?;
    for document in &documents {
        validate_document(document)?;
    }
    let versions = query_list_store(
        conn,
        "SELECT * FROM document_version ORDER BY version_pk",
        (),
        row_to_version,
    )?;
    for version in &versions {
        validate_version(version)?;
    }
    let units = query_list_store(
        conn,
        "SELECT * FROM text_unit ORDER BY unit_pk",
        (),
        row_to_unit,
    )?;
    for unit in &units {
        validate_unit(unit)?;
        if let Some(version_id) = unit.version_id {
            let version = versions
                .iter()
                .find(|version| version.version_id == version_id);
            match version {
                Some(version) if version.document_id == unit.document_id => {}
                _ => {
                    return Err(StoreError::UnitConflict {
                        unit_id: unit.unit_id.to_string(),
                        reason: "unit version/document link is invalid".to_owned(),
                    });
                }
            }
        }
    }
    let mut chunk_statement = conn.prepare("SELECT * FROM chunk ORDER BY chunk_pk")?;
    let mut chunk_rows = chunk_statement.query([])?;
    while let Some(row) = chunk_rows.next()? {
        let chunk = row_to_chunk(row)?;
        let unit = units
            .iter()
            .find(|unit| unit.unit_id == chunk.unit_id)
            .ok_or_else(|| StoreError::InvalidRecord {
                entity: "chunk",
                id: chunk.chunk_id.to_string(),
                reason: "referenced text unit does not exist".to_owned(),
            })?;
        validate_chunk(&chunk, &unit.display_text)?;
    }
    let quarantines = query_list_store(
        conn,
        "SELECT * FROM quarantine_member ORDER BY member_id",
        (),
        row_to_quarantine,
    )?;
    for record in &quarantines {
        validate_quarantine(record)?;
    }
    let generations = query_list_store(
        conn,
        "SELECT * FROM source_generation ORDER BY generation_id",
        (),
        row_to_generation,
    )?;
    let mut active_generations: HashMap<Corpus, &str> = HashMap::new();
    for generation in &generations {
        validate_generation(generation)?;
        if generation.state == "active"
            && let Some(existing) =
                active_generations.insert(generation.corpus, generation.generation_id.as_str())
        {
            return Err(StoreError::InvalidRecord {
                entity: "source_generation",
                id: generation.generation_id.clone(),
                reason: format!(
                    "corpus {} has multiple active generations ({existing} and {})",
                    generation.corpus, generation.generation_id
                ),
            });
        }
    }
    let runs = query_list_store(
        conn,
        "SELECT * FROM ingest_run ORDER BY run_id",
        (),
        row_to_ingest_run,
    )?;
    for run in &runs {
        validate_ingest_run(run)?;
    }
    let nodes = query_list_store(
        conn,
        "SELECT * FROM pipeline_node ORDER BY node_key",
        (),
        row_to_node,
    )?;
    for node in &nodes {
        validate_pipeline_node(node)?;
    }
    Ok(())
}

pub(crate) fn fts_query(query: &str) -> Option<String> {
    let tokens: Vec<String> = query
        .split(|character: char| !character.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(|token| format!("\"{}\"", token.replace('"', "\"\"")))
        .collect();
    if tokens.is_empty() {
        None
    } else {
        Some(tokens.join(" OR "))
    }
}

fn parse_json(value: String) -> Result<serde_json::Value, StoreError> {
    Ok(serde_json::from_str(&value)?)
}

fn parse_datetime(value: String) -> Result<DateTime<Utc>, StoreError> {
    DateTime::parse_from_rfc3339(&value)
        .map(|value| value.with_timezone(&Utc))
        .map_err(|_| StoreError::InvalidDate {
            column: "datetime",
            value,
        })
}

fn parse_date_opt(
    value: Option<String>,
    column: &'static str,
) -> Result<Option<NaiveDate>, StoreError> {
    match value {
        None => Ok(None),
        Some(value) => NaiveDate::parse_from_str(&value, "%Y-%m-%d")
            .map(Some)
            .map_err(|_| StoreError::InvalidDate { column, value }),
    }
}
