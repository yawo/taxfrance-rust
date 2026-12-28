//! PostgreSQL + pgvector production storage adapter using `tokio-postgres`.
//!
//! Note on driver choice: `sqlx 0.9.1` conflicts with `rusqlite 0.44`'s
//! `libsqlite3-sys 0.41.0` inside the same Cargo workspace because `sqlx-sqlite`
//! requires `libsqlite3-sys <0.41.0`. `tokio-postgres` avoids that conflict
//! completely and keeps the PostgreSQL adapter free of SQLite dependencies.

pub mod dossiers;
pub mod extensions;
pub mod practitioner;
pub mod schema;

use std::sync::Arc;
use std::time::Duration;

use chrono::NaiveDate;
use frenchadmin_crossref::{RelationEdge, RelationKind, ReviewAction};
use frenchadmin_decider::{CacheScope, DecisionRecord};
use frenchadmin_domain::SourceArtifact;
use frenchadmin_parser::ParsedDocument;
use frenchadmin_retrieval::{EmbeddingSpace, validate_dense_vector};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::{OwnedRwLockWriteGuard, RwLock};
use tokio_postgres::types::ToSql;
use tokio_postgres::{Client, NoTls, Row};
use uuid::Uuid;

use crate::schema::{PG_SCHEMA_STATEMENTS, PG_SCHEMA_VERSION};

#[derive(Debug, Error)]
pub enum PgStoreError {
    #[error("PostgreSQL error: {0}")]
    Postgres(#[from] tokio_postgres::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("privacy policy violation: {0}")]
    PrivacyViolation(String),
    #[error("vector error: {0}")]
    Vector(String),
    #[error("invalid record: {0}")]
    InvalidRecord(String),
    #[error("record not found")]
    NotFound,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PgSearchHit {
    pub chunk_id: String,
    pub source_id: String,
    pub corpus: String,
    pub title: Option<String>,
    pub text: String,
    pub valid_from: Option<NaiveDate>,
    pub valid_to: Option<NaiveDate>,
    pub rank: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PgVectorHit {
    pub chunk_id: String,
    pub space_id: String,
    pub cosine_similarity: f64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PgGraphEdge {
    pub edge_id: String,
    pub source_entity_id: String,
    pub target_entity_id: String,
    pub relation_kind: String,
    pub evidence_kind: String,
    pub depth: i32,
}

/// Reconnecting single-connection handle for `tokio-postgres`.
///
/// The read path is lock-free except for a shared `RwLock::read()`. When
/// Cloud SQL restarts or drops an idle socket, the next query detects
/// `client.is_closed()` (or retries once on an `is_closed()` error) and
/// transparently opens a fresh connection.
#[derive(Clone)]
pub struct PgConn {
    database_url: Arc<str>,
    inner: Arc<RwLock<Arc<Client>>>,
    op_lock: Arc<RwLock<()>>,
}

impl PgConn {
    pub async fn connect(database_url: &str) -> Result<Self, PgStoreError> {
        let client = open_pg_client(database_url).await?;
        Ok(Self {
            database_url: Arc::from(database_url),
            inner: Arc::new(RwLock::new(client)),
            op_lock: Arc::new(RwLock::new(())),
        })
    }

    /// Serialize explicit `BEGIN`/`COMMIT` transaction blocks exclusively against
    /// all other queries on the shared connection.
    pub(crate) async fn lock_tx(&self) -> OwnedRwLockWriteGuard<()> {
        Arc::clone(&self.op_lock).write_owned().await
    }

    /// Return a live `Arc<Client>`, reconnecting if the current connection closed.
    pub async fn snapshot(&self) -> Result<Arc<Client>, PgStoreError> {
        {
            let guard = self.inner.read().await;
            if !guard.is_closed() {
                return Ok(Arc::clone(&guard));
            }
        }
        self.reconnect_if_matches(None).await
    }

    async fn reconnect_if_matches(
        &self,
        failed: Option<&Arc<Client>>,
    ) -> Result<Arc<Client>, PgStoreError> {
        let mut guard = self.inner.write().await;
        if let Some(prev) = failed
            && !Arc::ptr_eq(&guard, prev)
            && !guard.is_closed()
        {
            return Ok(Arc::clone(&guard));
        }
        if failed.is_none() && !guard.is_closed() {
            return Ok(Arc::clone(&guard));
        }
        tracing::info!("reconnecting to PostgreSQL after closed connection");
        let fresh = open_pg_client(&self.database_url).await?;
        *guard = Arc::clone(&fresh);
        Ok(fresh)
    }

    pub async fn query(
        &self,
        sql: &str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<Vec<Row>, PgStoreError> {
        let _read_guard = self.op_lock.read().await;
        let client = self.snapshot().await?;
        match client.query(sql, params).await {
            Ok(rows) => Ok(rows),
            Err(err) if err.is_closed() => {
                let fresh = self.reconnect_if_matches(Some(&client)).await?;
                Ok(fresh.query(sql, params).await?)
            }
            Err(err) => Err(err.into()),
        }
    }

    pub async fn query_one(
        &self,
        sql: &str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<Row, PgStoreError> {
        let _read_guard = self.op_lock.read().await;
        let client = self.snapshot().await?;
        match client.query_one(sql, params).await {
            Ok(row) => Ok(row),
            Err(err) if err.is_closed() => {
                let fresh = self.reconnect_if_matches(Some(&client)).await?;
                Ok(fresh.query_one(sql, params).await?)
            }
            Err(err) => Err(err.into()),
        }
    }

    pub async fn query_opt(
        &self,
        sql: &str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<Option<Row>, PgStoreError> {
        let _read_guard = self.op_lock.read().await;
        let client = self.snapshot().await?;
        match client.query_opt(sql, params).await {
            Ok(row) => Ok(row),
            Err(err) if err.is_closed() => {
                let fresh = self.reconnect_if_matches(Some(&client)).await?;
                Ok(fresh.query_opt(sql, params).await?)
            }
            Err(err) => Err(err.into()),
        }
    }

    pub async fn execute(
        &self,
        sql: &str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<u64, PgStoreError> {
        let _read_guard = self.op_lock.read().await;
        let client = self.snapshot().await?;
        match client.execute(sql, params).await {
            Ok(n) => Ok(n),
            Err(err) if err.is_closed() => {
                let fresh = self.reconnect_if_matches(Some(&client)).await?;
                Ok(fresh.execute(sql, params).await?)
            }
            Err(err) => Err(err.into()),
        }
    }

    pub async fn batch_execute(&self, sql: &str) -> Result<(), PgStoreError> {
        let _read_guard = self.op_lock.read().await;
        let client = self.snapshot().await?;
        match client.batch_execute(sql).await {
            Ok(()) => Ok(()),
            Err(err) if err.is_closed() => {
                let fresh = self.reconnect_if_matches(Some(&client)).await?;
                Ok(fresh.batch_execute(sql).await?)
            }
            Err(err) => Err(err.into()),
        }
    }
}

const PG_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

async fn open_pg_client(database_url: &str) -> Result<Arc<Client>, PgStoreError> {
    let (client, connection) = tokio::time::timeout(
        PG_CONNECT_TIMEOUT,
        tokio_postgres::connect(database_url, NoTls),
    )
    .await
    .map_err(|_| {
        PgStoreError::InvalidRecord(format!(
            "PostgreSQL connect timed out after {}s",
            PG_CONNECT_TIMEOUT.as_secs()
        ))
    })??;
    tokio::spawn(async move {
        if let Err(err) = connection.await {
            tracing::error!(error = %err, "PostgreSQL connection error");
        }
    });
    Ok(Arc::new(client))
}

#[derive(Clone)]
pub struct PostgresStore {
    client: PgConn,
}

impl PostgresStore {
    pub async fn connect(database_url: &str, _max_connections: u32) -> Result<Self, PgStoreError> {
        let client = PgConn::connect(database_url).await?;
        Ok(Self { client })
    }

    pub async fn migrate(&self) -> Result<i64, PgStoreError> {
        if let Some(current) = self.schema_version().await?
            && current > PG_SCHEMA_VERSION
        {
            return Err(PgStoreError::InvalidRecord(format!(
                "database schema_version {current} is newer than supported {PG_SCHEMA_VERSION}"
            )));
        }
        let _tx_guard = self.client.lock_tx().await;
        let conn = self.client.snapshot().await?;
        conn.batch_execute("BEGIN").await?;
        let res = async {
            for stmt in PG_SCHEMA_STATEMENTS {
                conn.batch_execute(stmt).await?;
            }
            conn.execute(
                "INSERT INTO schema_meta(key, value) VALUES ('schema_version', $1)
                 ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value",
                &[&PG_SCHEMA_VERSION.to_string()],
            )
            .await?;
            Ok::<_, PgStoreError>(())
        }
        .await;
        match res {
            Ok(()) => {
                conn.batch_execute("COMMIT").await?;
                Ok(PG_SCHEMA_VERSION)
            }
            Err(err) => {
                let _ = conn.batch_execute("ROLLBACK").await;
                Err(err)
            }
        }
    }

    /// Append an audit event for configuration, review, or ingest mutations.
    pub async fn append_audit_event(
        &self,
        actor: &str,
        action: &str,
        object_ids: serde_json::Value,
        before_digest: Option<&str>,
        after_digest: Option<&str>,
    ) -> Result<String, PgStoreError> {
        let event_id = Uuid::new_v4();
        let now = chrono::Utc::now();
        self.client
            .execute(
                "INSERT INTO audit_log(event_id, actor, action, object_ids, before_digest, after_digest, created_at)
                 VALUES ($1,$2,$3,$4,$5,$6,$7)",
                &[
                    &event_id,
                    &actor,
                    &action,
                    &object_ids,
                    &before_digest,
                    &after_digest,
                    &now,
                ],
            )
            .await?;
        Ok(event_id.to_string())
    }

    pub async fn schema_version(&self) -> Result<Option<i64>, PgStoreError> {
        let exists: bool = self
            .client
            .query_one("SELECT to_regclass('schema_meta') IS NOT NULL", &[])
            .await?
            .get(0);
        if !exists {
            return Ok(None);
        }
        let row = self
            .client
            .query_opt(
                "SELECT value FROM schema_meta WHERE key = 'schema_version'",
                &[],
            )
            .await?;
        Ok(row.and_then(|r| r.get::<_, String>(0).parse::<i64>().ok()))
    }

    pub async fn put_source(&self, source: &SourceArtifact) -> Result<(), PgStoreError> {
        let byte_len = source.byte_length as i64;
        let sha = source.sha256.to_hex();
        self.client
            .execute(
                "INSERT INTO source_artifact(
                    artifact_id, corpus, source_key, source_url, source_digest,
                    sha256, byte_length, retrieved_at, source_published_at, license_id, local_path
                ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)
                ON CONFLICT (artifact_id) DO NOTHING",
                &[
                    &source.artifact_id.0,
                    &source.corpus.as_str(),
                    &source.source_key,
                    &source.source_url,
                    &source.source_digest,
                    &sha,
                    &byte_len,
                    &source.retrieved_at,
                    &source.source_published_at,
                    &source.license_id,
                    &source.local_path,
                ],
            )
            .await?;
        Ok(())
    }

    pub async fn put_parsed_document(&self, parsed: &ParsedDocument) -> Result<(), PgStoreError> {
        let d = &parsed.document;
        self.client
            .execute(
                "INSERT INTO legal_document(
                    document_pk, corpus, source_id, document_kind, parent_source_id,
                    title, canonical_uri, raw_metadata, first_seen_at
                ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)
                ON CONFLICT (document_pk) DO NOTHING",
                &[
                    &d.document_id.0,
                    &d.corpus.as_str(),
                    &d.source_id,
                    &d.document_kind,
                    &d.parent_source_id,
                    &d.title,
                    &d.canonical_uri,
                    &d.raw_metadata,
                    &d.first_seen_at,
                ],
            )
            .await?;

        let v = &parsed.version;
        let v_digest = v.content_digest.to_hex();
        self.client
            .execute(
                "INSERT INTO document_version(
                    version_pk, document_pk, version_key, valid_from, valid_to,
                    validity_state, publication_date, status, source_artifact_id,
                    content_digest, raw_metadata
                ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)
                ON CONFLICT (version_pk) DO NOTHING",
                &[
                    &v.version_id.0,
                    &v.document_id.0,
                    &v.version_key,
                    &v.valid_from,
                    &v.valid_to,
                    &v.validity_state.as_str(),
                    &v.publication_date,
                    &v.status,
                    &v.source_artifact_id.0,
                    &v_digest,
                    &v.raw_metadata,
                ],
            )
            .await?;

        let title_str = d.title.as_deref().unwrap_or("");
        for u in &parsed.units {
            let ordinal = u.ordinal as i32;
            let member_digest = u.source_member_digest.to_hex();
            let raw_start = u.raw_start.map(|x| x as i64);
            let raw_end = u.raw_end.map(|x| x as i64);
            let content_digest = u.content_digest.to_hex();
            let ver_uuid = u.version_id.map(|id| id.0);
            self.client
                .execute(
                    "INSERT INTO text_unit(
                        unit_pk, version_pk, document_pk, unit_kind, ordinal,
                        source_path, source_element_path, source_member_digest,
                        raw_start, raw_end, title_context, raw_text, display_text,
                        content_digest, normalizer_version
                    ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15)
                    ON CONFLICT (unit_pk) DO NOTHING",
                    &[
                        &u.unit_id.0,
                        &ver_uuid,
                        &u.document_id.0,
                        &u.unit_kind,
                        &ordinal,
                        &u.source_path,
                        &u.source_element_path,
                        &member_digest,
                        &raw_start,
                        &raw_end,
                        &u.title_context,
                        &u.raw_text,
                        &u.display_text,
                        &content_digest,
                        &u.normalizer_version,
                    ],
                )
                .await?;
        }
        for c in &parsed.chunks {
            let ordinal = c.ordinal as i32;
            let byte_start = c.byte_start as i32;
            let byte_end = c.byte_end as i32;
            let digest = c.content_digest.to_hex();
            self.client
                .execute(
                    "INSERT INTO chunk(
                        chunk_pk, unit_pk, chunker_version, ordinal, byte_start, byte_end,
                        chunk_digest, text
                    ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
                    ON CONFLICT (chunk_pk) DO NOTHING",
                    &[
                        &c.chunk_id.0,
                        &c.unit_id.0,
                        &c.chunker_version,
                        &ordinal,
                        &byte_start,
                        &byte_end,
                        &digest,
                        &c.text,
                    ],
                )
                .await?;
            self.client
                .execute(
                    "INSERT INTO chunk_search_text(chunk_pk, title, body)
                     VALUES ($1, $2, $3)
                     ON CONFLICT (chunk_pk) DO NOTHING",
                    &[&c.chunk_id.0, &title_str, &c.text],
                )
                .await?;
        }
        Ok(())
    }

    /// French PostgreSQL FTS search (`to_tsvector('french', ...)`) with strict
    /// half-open temporal filtering when `facts_date` is supplied.
    pub async fn search_fts(
        &self,
        query: &str,
        limit: usize,
        facts_date: Option<NaiveDate>,
    ) -> Result<Vec<PgSearchHit>, PgStoreError> {
        let cap = limit.clamp(1, 100) as i64;
        let rows = self
            .client
            .query(
                "SELECT c.chunk_pk, d.source_id, d.corpus, d.title, c.text,
                        v.valid_from, v.valid_to,
                        ts_rank_cd(s.search_vector, plainto_tsquery('french', $1), 1)::double precision AS rank
                 FROM chunk_search_text s
                 JOIN chunk c ON c.chunk_pk = s.chunk_pk
                 JOIN text_unit u ON u.unit_pk = c.unit_pk
                 JOIN legal_document d ON d.document_pk = u.document_pk
                 JOIN document_version v ON v.version_pk = u.version_pk
                 WHERE s.search_vector @@ plainto_tsquery('french', $1)
                   AND ($2::date IS NULL OR (
                       (v.valid_from IS NULL OR v.valid_from <= $2::date)
                       AND (v.valid_to IS NULL OR v.valid_to > $2::date)
                   ))
                 ORDER BY rank DESC, c.chunk_pk ASC
                 LIMIT $3",
                &[&query, &facts_date, &cap],
            )
            .await?;

        Ok(rows
            .into_iter()
            .map(|r| PgSearchHit {
                chunk_id: r.get::<_, Uuid>("chunk_pk").to_string(),
                source_id: r.get("source_id"),
                corpus: r.get("corpus"),
                title: r.get("title"),
                text: r.get("text"),
                valid_from: r.get("valid_from"),
                valid_to: r.get("valid_to"),
                rank: r.get("rank"),
            })
            .collect())
    }

    pub async fn put_embedding_space(&self, space: &EmbeddingSpace) -> Result<(), PgStoreError> {
        let dims = space.dimensions as i32;
        self.client
            .execute(
                "INSERT INTO embedding_space(
                    space_id, model_name, model_revision, model_sha256, tokenizer_sha256,
                    runtime, runtime_version, dimensions, normalized, metric,
                    chunker_version, input_template_version, state
                ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13)
                ON CONFLICT (space_id) DO UPDATE SET state = EXCLUDED.state",
                &[
                    &space.space_id,
                    &space.model_name,
                    &space.model_revision,
                    &space.model_sha256,
                    &space.tokenizer_sha256,
                    &space.runtime,
                    &space.runtime_version,
                    &dims,
                    &space.normalized,
                    &space.metric,
                    &space.chunker_version,
                    &space.input_template_version,
                    &space.state.as_str(),
                ],
            )
            .await?;
        Ok(())
    }

    pub async fn put_chunk_vector_1024(
        &self,
        chunk_id: Uuid,
        space_id: &str,
        vec: &[f32],
    ) -> Result<(), PgStoreError> {
        validate_dense_vector(vec, 1024).map_err(|e| PgStoreError::Vector(e.to_string()))?;
        let literal = format_pg_vector(vec);
        self.client
            .execute(
                "INSERT INTO chunk_vector_bge_m3(chunk_pk, space_id, embedding)
                 VALUES ($1, $2, $3::text::vector)
                 ON CONFLICT (chunk_pk, space_id) DO UPDATE SET embedding = EXCLUDED.embedding",
                &[&chunk_id, &space_id, &literal],
            )
            .await?;
        Ok(())
    }

    pub async fn search_vectors_1024(
        &self,
        space_id: &str,
        query: &[f32],
        top_k: usize,
        facts_date: Option<NaiveDate>,
    ) -> Result<Vec<PgVectorHit>, PgStoreError> {
        validate_dense_vector(query, 1024).map_err(|e| PgStoreError::Vector(e.to_string()))?;
        let literal = format_pg_vector(query);
        let cap = top_k.clamp(1, 200) as i64;
        let rows = self
            .client
            .query(
                "SELECT cv.chunk_pk, cv.space_id,
                        (1.0 - (cv.embedding <=> $1::text::vector))::double precision AS sim
                 FROM chunk_vector_bge_m3 cv
                 JOIN chunk c ON c.chunk_pk = cv.chunk_pk
                 JOIN text_unit u ON u.unit_pk = c.unit_pk
                 JOIN document_version v ON v.version_pk = u.version_pk
                 WHERE cv.space_id = $2
                   AND ($3::date IS NULL OR (
                       (v.valid_from IS NULL OR v.valid_from <= $3::date)
                       AND (v.valid_to IS NULL OR v.valid_to > $3::date)
                   ))
                 ORDER BY cv.embedding <=> $1::text::vector ASC
                 LIMIT $4",
                &[&literal, &space_id, &facts_date, &cap],
            )
            .await?;

        Ok(rows
            .into_iter()
            .map(|r| PgVectorHit {
                chunk_id: r.get::<_, Uuid>("chunk_pk").to_string(),
                space_id: r.get("space_id"),
                cosine_similarity: r.get("sim"),
            })
            .collect())
    }

    pub async fn put_relation_edge(&self, edge: &RelationEdge) -> Result<(), PgStoreError> {
        let mid = edge.mention_id.map(|m| m.0);
        let art_hex = edge.source_artifact_digest.to_hex();
        self.client
            .execute(
                "INSERT INTO relation_edge(
                    edge_id, source_entity_id, target_entity_id, relation_kind,
                    mention_id, evidence_kind, source_artifact_digest, resolver_version,
                    reviewed_by, reviewed_at, valid_from, valid_to
                ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,NULL,$10,$11)
                ON CONFLICT (edge_id) DO NOTHING",
                &[
                    &edge.edge_id,
                    &edge.source_entity_id,
                    &edge.target_entity_id,
                    &edge.relation_kind.as_str(),
                    &mid,
                    &edge.evidence_kind,
                    &art_hex,
                    &edge.resolver_version,
                    &edge.reviewed_by,
                    &edge.valid_from,
                    &edge.valid_to,
                ],
            )
            .await?;
        Ok(())
    }

    pub async fn graph_neighborhood(
        &self,
        seeds: &[String],
        max_depth: i32,
        max_rows: i64,
        facts_date: Option<NaiveDate>,
    ) -> Result<Vec<PgGraphEdge>, PgStoreError> {
        let capped_depth = max_depth.clamp(1, 4);
        let capped_rows = max_rows.clamp(1, 500);
        let rows = self
            .client
            .query(
                "WITH RECURSIVE walk AS (
                    SELECT edge_id, source_entity_id, target_entity_id, relation_kind,
                           evidence_kind, valid_from, valid_to, 1 AS depth
                    FROM relation_edge
                    WHERE source_entity_id = ANY($1) OR target_entity_id = ANY($1)
                  UNION ALL
                    SELECT e.edge_id, e.source_entity_id, e.target_entity_id, e.relation_kind,
                           e.evidence_kind, e.valid_from, e.valid_to, w.depth + 1
                    FROM relation_edge e
                    JOIN walk w ON (e.source_entity_id = w.target_entity_id
                                 OR e.target_entity_id = w.target_entity_id
                                 OR e.source_entity_id = w.source_entity_id
                                 OR e.target_entity_id = w.source_entity_id)
                    WHERE w.depth < $2 AND e.edge_id <> w.edge_id
                )
                SELECT edge_id, source_entity_id, target_entity_id, relation_kind,
                       evidence_kind, MIN(depth) AS depth
                FROM walk
                WHERE ($3::date IS NULL OR (
                    (valid_from IS NULL OR valid_from <= $3::date)
                    AND (valid_to IS NULL OR valid_to > $3::date)
                ))
                GROUP BY edge_id, source_entity_id, target_entity_id, relation_kind, evidence_kind
                ORDER BY depth ASC, edge_id ASC
                LIMIT $4",
                &[&seeds, &capped_depth, &facts_date, &capped_rows],
            )
            .await?;

        Ok(rows
            .into_iter()
            .map(|r| PgGraphEdge {
                edge_id: r.get("edge_id"),
                source_entity_id: r.get("source_entity_id"),
                target_entity_id: r.get("target_entity_id"),
                relation_kind: r.get("relation_kind"),
                evidence_kind: r.get("evidence_kind"),
                depth: r.get("depth"),
            })
            .collect())
    }

    pub async fn put_decision_record(&self, record: &DecisionRecord) -> Result<(), PgStoreError> {
        if record.cache_scope != CacheScope::PublicIngest {
            return Err(PgStoreError::PrivacyViolation(
                "only public_ingest decision records may be persisted in PostgreSQL".to_owned(),
            ));
        }
        let thr = record.threshold.map(f64::from);
        let dur = record.duration_ms as i64;
        self.client
            .execute(
                "INSERT INTO decision_record(
                    decision_id, task, backend_id, backend_version, protocol_version,
                    input_digest, candidate_digest, result_json, outcome, abstain_reason,
                    threshold, calibration_id, policy_version, created_at, duration_ms, cache_scope
                ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,now(),$14,$15)
                ON CONFLICT (decision_id) DO UPDATE SET outcome = EXCLUDED.outcome",
                &[
                    &record.decision_id,
                    &record.task.as_str(),
                    &record.backend_id,
                    &record.backend_version,
                    &record.protocol_version,
                    &record.input_digest,
                    &record.candidate_digest,
                    &record.result_json,
                    &record.outcome,
                    &record.abstain_reason,
                    &thr,
                    &record.calibration_id,
                    &record.policy_version,
                    &dur,
                    &record.cache_scope.as_str(),
                ],
            )
            .await?;
        Ok(())
    }

    pub async fn insert_review_event_for_test(
        &self,
        item_id: &str,
        reviewer: &str,
        action: ReviewAction,
        rel: Option<RelationKind>,
        reason: &str,
    ) -> Result<Uuid, PgStoreError> {
        let id = Uuid::new_v4();
        let rel_s = rel.map(|r| r.as_str());
        self.client
            .execute(
                "INSERT INTO review_event(
                    event_id, item_id, reviewer_id, action, corrected_relation_kind,
                    reason, input_digest, created_at
                ) VALUES ($1,$2,$3,$4,$5,$6,'test',now())",
                &[&id, &item_id, &reviewer, &action.as_str(), &rel_s, &reason],
            )
            .await?;
        Ok(id)
    }
}

fn format_pg_vector(vec: &[f32]) -> String {
    let mut s = String::with_capacity(vec.len() * 10 + 2);
    s.push('[');
    for (i, v) in vec.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&format!("{v:.7}"));
    }
    s.push(']');
    s
}
