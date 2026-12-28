//! Full prod-profile PostgreSQL operations matching `SqliteStore` semantics:
//! status/corpus counts, full document reads, temporal selection, French FTS
//! with `Chunk`/`TextUnit`/`LegalVersion`/`LegalDocument` hydration, dense +
//! sparse embedding management, graph neighborhood with filters, review queue
//! with idempotency, decision lookup, cross-reference indexing with A–E route
//! breakdown, and subset export.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{DateTime, NaiveDate, Utc};
use frenchadmin_crossref::{
    CatalogEntry, CodeFamily, EvidenceKind, Mention, ReferenceCatalog, RelationEdge, RelationKind,
    ResolutionPolicy, ResolutionStatus, ReviewAction, ReviewEvent, ReviewItem, ReviewItemKind,
    ReviewItemState, bofip_relation_to_kind, dila_link_to_kind, extract_mentions, resolve_mentions,
};
use frenchadmin_decider::{CacheScope, DecisionRecord, DecisionTask};
use frenchadmin_domain::{
    Applicability, ArtifactId, CanonicalHasher, Chunk, ChunkId, Corpus, DocumentId, DocumentView,
    LegalDocument, LegalVersion, Sha256Digest, SourceArtifact, TemporalSelection, TextUnit,
    TextUnitWithChunks, UnitId, ValidityState, VersionId, applicability,
    select_as_of as domain_select_as_of,
};
use frenchadmin_retrieval::{EmbeddingSpace, EmbeddingSpaceState, validate_dense_vector};
use serde::{Deserialize, Serialize};
use tokio_postgres::Row;
use uuid::Uuid;

use crate::schema::PG_SCHEMA_VERSION;
use crate::{PgStoreError, PostgresStore, format_pg_vector};

pub type PgEmbeddingBundleItem = (String, Vec<f32>, Vec<(u32, f32)>);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PgSearchApplicability {
    NotFiltered,
    Applicable,
    Unknown,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PgSearchHitFull {
    pub chunk: Chunk,
    pub unit: TextUnit,
    pub version: LegalVersion,
    pub document: LegalDocument,
    pub score: f64,
    pub applicability: PgSearchApplicability,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PgIngestRun {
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

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PgCorpusStatus {
    pub corpus: Corpus,
    pub documents: i64,
    pub versions: i64,
    pub units: i64,
    pub chunks: i64,
    pub artifacts: i64,
    pub latest_ingest: Option<PgIngestRun>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PgDatabaseStatus {
    pub schema_version: i64,
    pub fingerprint: String,
    pub documents: i64,
    pub versions: i64,
    pub units: i64,
    pub chunks: i64,
    pub artifacts: i64,
    pub corpora: Vec<PgCorpusStatus>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PgChunkToEmbed {
    pub chunk_id: String,
    pub text: String,
    pub title: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PgSparseSearchHit {
    pub chunk_id: String,
    pub space_id: String,
    pub score: f64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PgGraphEdgeFull {
    pub edge_id: String,
    pub source_entity_id: String,
    pub target_entity_id: String,
    pub relation_kind: String,
    pub mention_id: Option<String>,
    pub evidence_kind: String,
    pub source_artifact_digest: String,
    pub resolver_version: String,
    pub valid_from: Option<String>,
    pub valid_to: Option<String>,
    pub depth: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PgGraphNeighborhood {
    pub seeds: Vec<String>,
    pub max_depth: u32,
    pub truncated: bool,
    pub nodes: Vec<String>,
    pub edges: Vec<PgGraphEdgeFull>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PgSubmitReviewRequest<'a> {
    pub item_id: &'a str,
    pub reviewer_id: &'a str,
    pub action: ReviewAction,
    pub corrected_target_id: Option<&'a str>,
    pub corrected_relation_kind: Option<RelationKind>,
    pub reason: &'a str,
    pub input_digest: &'a str,
    pub idempotency_key: Option<&'a str>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PgCrossrefIndexReport {
    pub documents_scanned: usize,
    pub catalog_entries: usize,
    pub mentions_extracted: usize,
    pub mentions_resolved: usize,
    pub mentions_ambiguous: usize,
    pub mentions_unresolved: usize,
    pub mentions_external: usize,
    pub route_counts: BTreeMap<String, usize>,
    pub metadata_edges_written: usize,
    pub mention_edges_written: usize,
    pub review_items_enqueued: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PgExportedEdge {
    pub edge_id: String,
    pub source_id: String,
    pub target_id: String,
    pub relation_kind: String,
    pub evidence_kind: String,
}

impl PostgresStore {
    pub async fn ensure_migrated(&self) -> Result<i64, PgStoreError> {
        let ver = self.schema_version().await?;
        match ver {
            Some(v) if v == PG_SCHEMA_VERSION => Ok(v),
            other => Err(PgStoreError::Vector(format!(
                "schema version mismatch: found {other:?}, expected {PG_SCHEMA_VERSION}; run `frenchadmin init`"
            ))),
        }
    }

    pub async fn database_status(&self) -> Result<PgDatabaseStatus, PgStoreError> {
        let schema_version = self.schema_version().await?.unwrap_or(0);
        let documents = self
            .scalar_count("SELECT COUNT(*) FROM legal_document")
            .await?;
        let versions = self
            .scalar_count("SELECT COUNT(*) FROM document_version")
            .await?;
        let units = self.scalar_count("SELECT COUNT(*) FROM text_unit").await?;
        let chunks = self.scalar_count("SELECT COUNT(*) FROM chunk").await?;
        let artifacts = self
            .scalar_count("SELECT COUNT(*) FROM source_artifact")
            .await?;
        let corpora = self.corpus_status().await?;
        let mut h = CanonicalHasher::new("frenchadmin.pg.status/v1");
        h.field_u64("schema_version", schema_version as u64)
            .field_u64("documents", documents as u64)
            .field_u64("versions", versions as u64)
            .field_u64("units", units as u64)
            .field_u64("chunks", chunks as u64)
            .field_u64("artifacts", artifacts as u64);
        Ok(PgDatabaseStatus {
            schema_version,
            fingerprint: h.finish().to_hex(),
            documents,
            versions,
            units,
            chunks,
            artifacts,
            corpora,
        })
    }

    pub async fn corpus_status(&self) -> Result<Vec<PgCorpusStatus>, PgStoreError> {
        let mut out = Vec::new();
        for corpus in [Corpus::Legi, Corpus::Bofip, Corpus::Jade] {
            let cs = corpus.as_str();
            let documents = self
                .scalar_count_param("SELECT COUNT(*) FROM legal_document WHERE corpus = $1", cs)
                .await?;
            let versions = self
                .scalar_count_param(
                    "SELECT COUNT(*) FROM document_version v
                     JOIN legal_document d ON d.document_pk = v.document_pk
                     WHERE d.corpus = $1",
                    cs,
                )
                .await?;
            let units = self
                .scalar_count_param(
                    "SELECT COUNT(*) FROM text_unit u
                     JOIN legal_document d ON d.document_pk = u.document_pk
                     WHERE d.corpus = $1",
                    cs,
                )
                .await?;
            let chunks = self
                .scalar_count_param(
                    "SELECT COUNT(*) FROM chunk c
                     JOIN text_unit u ON u.unit_pk = c.unit_pk
                     JOIN legal_document d ON d.document_pk = u.document_pk
                     WHERE d.corpus = $1",
                    cs,
                )
                .await?;
            let artifacts = self
                .scalar_count_param("SELECT COUNT(*) FROM source_artifact WHERE corpus = $1", cs)
                .await?;
            let latest_ingest: Option<PgIngestRun> = self
                .client
                .query_opt(
                    "SELECT run_id, started_at, finished_at, state, fingerprint,
                            documents, versions, units, chunks
                     FROM ingest_run
                     WHERE corpus = $1
                     ORDER BY COALESCE(finished_at, started_at) DESC
                     LIMIT 1",
                    &[&cs],
                )
                .await?
                .map(|r| PgIngestRun {
                    run_id: r.get(0),
                    corpus,
                    started_at: r.get::<_, DateTime<Utc>>(1).to_rfc3339(),
                    finished_at: r
                        .get::<_, Option<DateTime<Utc>>>(2)
                        .map(|dt| dt.to_rfc3339()),
                    state: r.get(3),
                    fingerprint: r.get(4),
                    documents: r.get(5),
                    versions: r.get(6),
                    units: r.get(7),
                    chunks: r.get(8),
                });
            out.push(PgCorpusStatus {
                corpus,
                documents,
                versions,
                units,
                chunks,
                artifacts,
                latest_ingest,
            });
        }
        Ok(out)
    }

    pub async fn quarantine_count(&self) -> Result<i64, PgStoreError> {
        self.scalar_count("SELECT COUNT(*) FROM quarantine_member")
            .await
    }

    pub async fn relation_edge_count(&self) -> Result<i64, PgStoreError> {
        self.scalar_count("SELECT COUNT(*) FROM relation_edge")
            .await
    }

    pub async fn mention_count(&self) -> Result<i64, PgStoreError> {
        self.scalar_count("SELECT COUNT(*) FROM reference_mention")
            .await
    }

    pub async fn review_item_count(&self) -> Result<i64, PgStoreError> {
        self.scalar_count("SELECT COUNT(*) FROM review_item").await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn put_ingest_run(
        &self,
        run_id: &str,
        corpus: Corpus,
        state: &str,
        fingerprint: Option<&str>,
        documents: i64,
        versions: i64,
        units: i64,
        chunks: i64,
    ) -> Result<(), PgStoreError> {
        self.client
            .execute(
                "INSERT INTO ingest_run(
                    run_id, corpus, started_at, finished_at, state, fingerprint,
                    documents, versions, units, chunks
                ) VALUES ($1,$2,now(),now(),$3,$4,$5,$6,$7,$8)
                ON CONFLICT (run_id) DO UPDATE SET
                    finished_at = now(), state = EXCLUDED.state, fingerprint = EXCLUDED.fingerprint,
                    documents = EXCLUDED.documents, versions = EXCLUDED.versions,
                    units = EXCLUDED.units, chunks = EXCLUDED.chunks",
                &[
                    &run_id,
                    &corpus.as_str(),
                    &state,
                    &fingerprint,
                    &documents,
                    &versions,
                    &units,
                    &chunks,
                ],
            )
            .await?;
        Ok(())
    }

    pub async fn put_quarantine_member(
        &self,
        member_id: &str,
        artifact_id: &str,
        source_path: &str,
        member_digest: Option<&str>,
        error_code: &str,
        message: &str,
    ) -> Result<(), PgStoreError> {
        self.client
            .execute(
                "INSERT INTO quarantine_member(
                    member_id, artifact_id, source_path, member_digest, error_code, message, created_at
                ) VALUES ($1,$2,$3,$4,$5,$6,now())
                ON CONFLICT (member_id) DO NOTHING",
                &[
                    &member_id,
                    &artifact_id,
                    &source_path,
                    &member_digest,
                    &error_code,
                    &message,
                ],
            )
            .await?;
        Ok(())
    }

    pub async fn get_document(
        &self,
        corpus: Corpus,
        source_id: &str,
    ) -> Result<Option<DocumentView>, PgStoreError> {
        let Some(doc_row) = self
            .client
            .query_opt(
                "SELECT * FROM legal_document WHERE corpus = $1 AND source_id = $2",
                &[&corpus.as_str(), &source_id],
            )
            .await?
        else {
            return Ok(None);
        };
        let document = row_to_document(&doc_row)?;

        let ver_rows = self
            .client
            .query(
                "SELECT * FROM document_version WHERE document_pk = $1
                 ORDER BY valid_from ASC NULLS LAST, version_key",
                &[&document.document_id.0],
            )
            .await?;
        let versions: Vec<LegalVersion> = ver_rows
            .iter()
            .map(row_to_version)
            .collect::<Result<_, _>>()?;

        let unit_rows = self
            .client
            .query(
                "SELECT * FROM text_unit WHERE document_pk = $1 ORDER BY ordinal, unit_pk",
                &[&document.document_id.0],
            )
            .await?;
        let mut units = Vec::with_capacity(unit_rows.len());
        for urow in &unit_rows {
            let unit = row_to_unit(urow)?;
            let chunk_rows = self
                .client
                .query(
                    "SELECT * FROM chunk WHERE unit_pk = $1 ORDER BY chunker_version, ordinal",
                    &[&unit.unit_id.0],
                )
                .await?;
            let chunks: Vec<Chunk> = chunk_rows
                .iter()
                .map(row_to_chunk)
                .collect::<Result<_, _>>()?;
            units.push(TextUnitWithChunks { unit, chunks });
        }

        let source = if let Some(first_ver) = versions.first() {
            self.client
                .query_opt(
                    "SELECT * FROM source_artifact WHERE artifact_id = $1",
                    &[&first_ver.source_artifact_id.0],
                )
                .await?
                .map(|r| row_to_source(&r))
                .transpose()?
        } else {
            None
        };

        Ok(Some(DocumentView {
            document,
            versions,
            units,
            source,
        }))
    }

    pub async fn select_as_of(
        &self,
        document_id: DocumentId,
        date: NaiveDate,
    ) -> Result<TemporalSelection, PgStoreError> {
        let rows = self
            .client
            .query(
                "SELECT * FROM document_version WHERE document_pk = $1",
                &[&document_id.0],
            )
            .await?;
        let versions: Vec<LegalVersion> =
            rows.iter().map(row_to_version).collect::<Result<_, _>>()?;
        Ok(domain_select_as_of(&versions, date))
    }

    pub async fn search_full(
        &self,
        query: &str,
        limit: usize,
        facts_date: Option<NaiveDate>,
    ) -> Result<Vec<PgSearchHitFull>, PgStoreError> {
        let cap = (limit.clamp(1, 100) * 4).max(20) as i64;
        let rows = self
            .client
            .query(
                "SELECT c.chunk_pk,
                        ts_rank_cd(s.search_vector, plainto_tsquery('french', $1), 1)::double precision AS rank
                 FROM chunk_search_text s
                 JOIN chunk c ON c.chunk_pk = s.chunk_pk
                 JOIN text_unit u ON u.unit_pk = c.unit_pk
                 JOIN document_version v ON v.version_pk = u.version_pk
                 WHERE s.search_vector @@ plainto_tsquery('french', $1)
                   AND ($2::date IS NULL OR NOT (
                     (v.validity_state = 'bounded'
                       AND v.valid_from IS NOT NULL AND v.valid_to IS NOT NULL
                       AND v.valid_to > v.valid_from
                       AND ($2::date < v.valid_from OR $2::date >= v.valid_to))
                     OR (v.validity_state = 'open_start'
                       AND v.valid_from IS NULL AND v.valid_to IS NOT NULL
                       AND $2::date >= v.valid_to)
                     OR (v.validity_state = 'open_end'
                       AND v.valid_from IS NOT NULL AND v.valid_to IS NULL
                       AND $2::date < v.valid_from)
                   ))
                 ORDER BY rank DESC, c.chunk_pk ASC
                 LIMIT $3",
                &[&query, &facts_date, &cap],
            )
            .await?;

        let mut hits = Vec::new();
        for row in rows {
            let chunk_pk: Uuid = row.get("chunk_pk");
            let rank: f64 = row.get("rank");
            if let Some(hit) = self
                .load_search_hit_by_chunk_id(&chunk_pk.to_string(), facts_date, rank)
                .await?
            {
                hits.push(hit);
                if hits.len() >= limit.clamp(1, 100) {
                    break;
                }
            }
        }
        Ok(hits)
    }

    pub async fn load_search_hit_by_chunk_id(
        &self,
        chunk_id: &str,
        facts_date: Option<NaiveDate>,
        score: f64,
    ) -> Result<Option<PgSearchHitFull>, PgStoreError> {
        let Ok(chunk_uuid) = Uuid::parse_str(chunk_id) else {
            return Ok(None);
        };
        let Some(c_row) = self
            .client
            .query_opt("SELECT * FROM chunk WHERE chunk_pk = $1", &[&chunk_uuid])
            .await?
        else {
            return Ok(None);
        };
        let chunk = row_to_chunk(&c_row)?;
        let Some(u_row) = self
            .client
            .query_opt(
                "SELECT * FROM text_unit WHERE unit_pk = $1",
                &[&chunk.unit_id.0],
            )
            .await?
        else {
            return Ok(None);
        };
        let unit = row_to_unit(&u_row)?;
        let Some(v_row) = self
            .client
            .query_opt(
                "SELECT v.* FROM document_version v
                 JOIN text_unit u ON u.version_pk = v.version_pk
                 WHERE u.unit_pk = $1",
                &[&unit.unit_id.0],
            )
            .await?
        else {
            return Ok(None);
        };
        let version = row_to_version(&v_row)?;
        let app_label = match facts_date {
            None => PgSearchApplicability::NotFiltered,
            Some(date) => match applicability(&version, date) {
                Applicability::Yes => PgSearchApplicability::Applicable,
                Applicability::Unknown => PgSearchApplicability::Unknown,
                Applicability::No => return Ok(None),
            },
        };
        let Some(d_row) = self
            .client
            .query_opt(
                "SELECT * FROM legal_document WHERE document_pk = $1",
                &[&unit.document_id.0],
            )
            .await?
        else {
            return Ok(None);
        };
        let document = row_to_document(&d_row)?;
        Ok(Some(PgSearchHitFull {
            chunk,
            unit,
            version,
            document,
            score,
            applicability: app_label,
        }))
    }

    pub async fn list_embedding_spaces(&self) -> Result<Vec<EmbeddingSpace>, PgStoreError> {
        let rows = self
            .client
            .query(
                "SELECT space_id, model_name, model_revision, model_sha256, tokenizer_sha256,
                        runtime, runtime_version, dimensions, normalized, metric,
                        chunker_version, input_template_version, state
                 FROM embedding_space ORDER BY space_id",
                &[],
            )
            .await?;
        Ok(rows
            .into_iter()
            .map(|r| {
                let state = match r.get::<_, String>(12).as_str() {
                    "building" => EmbeddingSpaceState::Building,
                    "validated" => EmbeddingSpaceState::Validated,
                    "active" => EmbeddingSpaceState::Active,
                    _ => EmbeddingSpaceState::Retired,
                };
                EmbeddingSpace {
                    space_id: r.get(0),
                    model_name: r.get(1),
                    model_revision: r.get(2),
                    model_sha256: r.get(3),
                    tokenizer_sha256: r.get(4),
                    runtime: r.get(5),
                    runtime_version: r.get(6),
                    dimensions: r.get::<_, i32>(7) as usize,
                    normalized: r.get(8),
                    metric: r.get(9),
                    chunker_version: r.get(10),
                    input_template_version: r.get(11),
                    state,
                }
            })
            .collect())
    }

    pub async fn active_embedding_space(&self) -> Result<Option<EmbeddingSpace>, PgStoreError> {
        Ok(self
            .list_embedding_spaces()
            .await?
            .into_iter()
            .find(|s| s.state == EmbeddingSpaceState::Active))
    }

    pub async fn set_embedding_space_state(
        &self,
        space_id: &str,
        state: EmbeddingSpaceState,
    ) -> Result<(), PgStoreError> {
        if state == EmbeddingSpaceState::Active {
            self.client
                .execute(
                    "UPDATE embedding_space SET state = 'retired'
                     WHERE state = 'active' AND space_id <> $1",
                    &[&space_id],
                )
                .await?;
        }
        let updated = self
            .client
            .execute(
                "UPDATE embedding_space SET state = $1 WHERE space_id = $2",
                &[&state.as_str(), &space_id],
            )
            .await?;
        if updated == 0 {
            return Err(PgStoreError::NotFound);
        }
        Ok(())
    }

    pub async fn list_unembedded_chunks(
        &self,
        space_id: &str,
        limit: usize,
    ) -> Result<Vec<PgChunkToEmbed>, PgStoreError> {
        self.list_unembedded_chunks_filtered(space_id, limit, &[])
            .await
    }

    pub async fn list_unembedded_chunks_filtered(
        &self,
        space_id: &str,
        limit: usize,
        exclude_corpora: &[Corpus],
    ) -> Result<Vec<PgChunkToEmbed>, PgStoreError> {
        let cap = limit.clamp(1, 10_000) as i64;
        let excluded: Vec<String> = exclude_corpora
            .iter()
            .map(|c| c.as_str().to_owned())
            .collect();
        let rows = if excluded.is_empty() {
            self.client
                .query(
                    "SELECT c.chunk_pk, c.text, d.title
                     FROM chunk c
                     JOIN text_unit u ON u.unit_pk = c.unit_pk
                     JOIN legal_document d ON d.document_pk = u.document_pk
                     WHERE NOT EXISTS (
                         SELECT 1 FROM chunk_vector_bge_m3 cv
                         WHERE cv.chunk_pk = c.chunk_pk AND cv.space_id = $1
                     )
                     ORDER BY c.chunk_pk ASC
                     LIMIT $2",
                    &[&space_id, &cap],
                )
                .await?
        } else {
            self.client
                .query(
                    "SELECT c.chunk_pk, c.text, d.title
                     FROM chunk c
                     JOIN text_unit u ON u.unit_pk = c.unit_pk
                     JOIN legal_document d ON d.document_pk = u.document_pk
                     WHERE NOT (d.corpus = ANY($3::text[]))
                       AND NOT EXISTS (
                         SELECT 1 FROM chunk_vector_bge_m3 cv
                         WHERE cv.chunk_pk = c.chunk_pk AND cv.space_id = $1
                     )
                     ORDER BY c.chunk_pk ASC
                     LIMIT $2",
                    &[&space_id, &cap, &excluded],
                )
                .await?
        };
        Ok(rows
            .into_iter()
            .map(|r| PgChunkToEmbed {
                chunk_id: r.get::<_, Uuid>(0).to_string(),
                text: r.get(1),
                title: r.get(2),
            })
            .collect())
    }

    pub async fn put_embedding_batch(
        &self,
        space_id: &str,
        items: &[PgEmbeddingBundleItem],
    ) -> Result<(), PgStoreError> {
        if items.is_empty() {
            return Ok(());
        }
        // Deduplicate by chunk_id (last wins) so ON CONFLICT DO UPDATE never hits 21000.
        type EmbeddingSlices<'a> = (&'a [f32], &'a [(u32, f32)]);
        let mut dedup: std::collections::HashMap<Uuid, EmbeddingSlices<'_>> =
            std::collections::HashMap::with_capacity(items.len());
        let mut order: Vec<Uuid> = Vec::with_capacity(items.len());
        for (chunk_id, dense, sparse) in items {
            let cid = Uuid::parse_str(chunk_id)
                .map_err(|e| PgStoreError::Vector(format!("invalid chunk_id {chunk_id}: {e}")))?;
            validate_dense_vector(dense, 1024).map_err(|e| PgStoreError::Vector(e.to_string()))?;
            if !dedup.contains_key(&cid) {
                order.push(cid);
            }
            dedup.insert(cid, (dense.as_slice(), sparse.as_slice()));
        }

        let mut cids = Vec::with_capacity(order.len());
        let mut literals = Vec::with_capacity(order.len());
        let mut sparse_cids: Vec<Uuid> = Vec::new();
        let mut sparse_tids: Vec<i64> = Vec::new();
        let mut sparse_weights: Vec<f64> = Vec::new();
        let mut delete_sparse_cids: Vec<Uuid> = Vec::new();

        for cid in order {
            let (dense, sparse) = dedup[&cid];
            cids.push(cid);
            literals.push(format_pg_vector(dense));
            if !sparse.is_empty() {
                delete_sparse_cids.push(cid);
                let mut seen_tid = std::collections::HashSet::with_capacity(sparse.len());
                for &(term_id, weight) in sparse {
                    if weight.is_finite() && weight > 0.0 && seen_tid.insert(term_id) {
                        sparse_cids.push(cid);
                        sparse_tids.push(i64::from(term_id));
                        sparse_weights.push(f64::from(weight));
                    }
                }
            }
        }

        let _tx_guard = self.client.lock_tx().await;
        let conn = self.client.snapshot().await?;
        conn.batch_execute("BEGIN").await?;
        let res = async {
            conn.execute(
                "INSERT INTO chunk_vector_bge_m3(chunk_pk, space_id, embedding)
                 SELECT c, $1, e::vector
                 FROM UNNEST($2::uuid[], $3::text[]) AS t(c, e)
                 ON CONFLICT (chunk_pk, space_id) DO UPDATE SET embedding = EXCLUDED.embedding",
                &[&space_id, &cids, &literals],
            )
            .await?;
            if !delete_sparse_cids.is_empty() {
                conn.execute(
                    "DELETE FROM chunk_sparse_term WHERE space_id = $1 AND chunk_pk = ANY($2::uuid[])",
                    &[&space_id, &delete_sparse_cids],
                )
                .await?;
            }
            if !sparse_cids.is_empty() {
                conn.execute(
                    "INSERT INTO chunk_sparse_term(space_id, chunk_pk, term_id, weight)
                     SELECT $1, c, tid, w
                     FROM UNNEST($2::uuid[], $3::bigint[], $4::double precision[]) AS t(c, tid, w)
                     ON CONFLICT (space_id, chunk_pk, term_id) DO UPDATE SET weight = EXCLUDED.weight",
                    &[&space_id, &sparse_cids, &sparse_tids, &sparse_weights],
                )
                .await?;
            }
            Ok::<_, PgStoreError>(())
        }
        .await;
        match res {
            Ok(()) => {
                conn.batch_execute("COMMIT").await?;
                Ok(())
            }
            Err(err) => {
                let _ = conn.batch_execute("ROLLBACK").await;
                Err(err)
            }
        }
    }

    pub async fn chunk_vector_count(&self, space_id: &str) -> Result<i64, PgStoreError> {
        self.scalar_count_param(
            "SELECT COUNT(*) FROM chunk_vector_bge_m3 WHERE space_id = $1",
            space_id,
        )
        .await
    }

    pub async fn chunk_sparse_term_count(&self, space_id: &str) -> Result<i64, PgStoreError> {
        self.scalar_count_param(
            "SELECT COUNT(*) FROM chunk_sparse_term WHERE space_id = $1",
            space_id,
        )
        .await
    }

    pub async fn search_sparse_for_date(
        &self,
        space_id: &str,
        query_terms: &[(u32, f32)],
        top_k: usize,
        facts_date: Option<NaiveDate>,
    ) -> Result<Vec<PgSparseSearchHit>, PgStoreError> {
        if query_terms.is_empty() || top_k == 0 {
            return Ok(Vec::new());
        }
        let mut qmap: HashMap<i64, f64> = HashMap::new();
        for &(tid, w) in query_terms {
            if w.is_finite() && w > 0.0 {
                let entry = qmap.entry(i64::from(tid)).or_insert(0.0);
                if f64::from(w) > *entry {
                    *entry = f64::from(w);
                }
            }
        }
        let tids: Vec<i64> = qmap.keys().copied().collect();
        let rows = self
            .client
            .query(
                "SELECT st.chunk_pk, st.term_id, st.weight
                 FROM chunk_sparse_term st
                 JOIN chunk c ON c.chunk_pk = st.chunk_pk
                 JOIN text_unit u ON u.unit_pk = c.unit_pk
                 JOIN document_version v ON v.version_pk = u.version_pk
                 WHERE st.space_id = $1
                   AND st.term_id = ANY($2)
                   AND ($3::date IS NULL OR NOT (
                     (v.validity_state = 'bounded'
                       AND v.valid_from IS NOT NULL AND v.valid_to IS NOT NULL
                       AND v.valid_to > v.valid_from
                       AND ($3::date < v.valid_from OR $3::date >= v.valid_to))
                     OR (v.validity_state = 'open_start'
                       AND v.valid_from IS NULL AND v.valid_to IS NOT NULL
                       AND $3::date >= v.valid_to)
                     OR (v.validity_state = 'open_end'
                       AND v.valid_from IS NOT NULL AND v.valid_to IS NULL
                       AND $3::date < v.valid_from)
                   ))",
                &[&space_id, &tids, &facts_date],
            )
            .await?;
        let mut scores: HashMap<String, f64> = HashMap::new();
        for r in rows {
            let cid = r.get::<_, Uuid>(0).to_string();
            let tid: i64 = r.get(1);
            let weight: f64 = r.get(2);
            if let Some(&qw) = qmap.get(&tid) {
                *scores.entry(cid).or_insert(0.0) += qw * weight;
            }
        }
        let mut hits: Vec<PgSparseSearchHit> = scores
            .into_iter()
            .map(|(chunk_id, score)| PgSparseSearchHit {
                chunk_id,
                space_id: space_id.to_owned(),
                score,
            })
            .collect();
        hits.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.chunk_id.cmp(&b.chunk_id))
        });
        hits.truncate(top_k);
        Ok(hits)
    }

    pub async fn graph_neighborhood_full(
        &self,
        seeds: &[String],
        max_depth: u32,
        max_rows: usize,
        relation_allowlist: Option<&[String]>,
        evidence_kind: Option<&str>,
        facts_date: Option<NaiveDate>,
    ) -> Result<PgGraphNeighborhood, PgStoreError> {
        let capped_depth = max_depth.clamp(1, 4) as i32;
        let capped_rows = max_rows.clamp(1, 500) as i64;
        if seeds.is_empty() {
            return Ok(PgGraphNeighborhood {
                seeds: Vec::new(),
                max_depth: capped_depth as u32,
                truncated: false,
                nodes: Vec::new(),
                edges: Vec::new(),
            });
        }
        let rows = self
            .client
            .query(
                "WITH RECURSIVE walk AS (
                    SELECT edge_id, source_entity_id, target_entity_id, relation_kind,
                           mention_id, evidence_kind, source_artifact_digest, resolver_version,
                           valid_from, valid_to, 1 AS depth
                    FROM relation_edge
                    WHERE source_entity_id = ANY($1) OR target_entity_id = ANY($1)
                  UNION ALL
                    SELECT e.edge_id, e.source_entity_id, e.target_entity_id, e.relation_kind,
                           e.mention_id, e.evidence_kind, e.source_artifact_digest, e.resolver_version,
                           e.valid_from, e.valid_to, w.depth + 1
                    FROM relation_edge e
                    JOIN walk w ON (e.source_entity_id = w.target_entity_id
                                 OR e.target_entity_id = w.target_entity_id
                                 OR e.source_entity_id = w.source_entity_id
                                 OR e.target_entity_id = w.source_entity_id)
                    WHERE w.depth < $2 AND e.edge_id <> w.edge_id
                )
                SELECT edge_id, source_entity_id, target_entity_id, relation_kind,
                       mention_id, evidence_kind, source_artifact_digest, resolver_version,
                       valid_from, valid_to, MIN(depth) AS depth
                FROM walk
                WHERE ($3::date IS NULL OR (
                    (valid_from IS NULL OR valid_from <= $3::date)
                    AND (valid_to IS NULL OR valid_to > $3::date)
                ))
                GROUP BY edge_id, source_entity_id, target_entity_id, relation_kind,
                         mention_id, evidence_kind, source_artifact_digest, resolver_version,
                         valid_from, valid_to
                ORDER BY depth ASC, edge_id ASC
                LIMIT $4",
                &[&seeds, &capped_depth, &facts_date, &(capped_rows + 1)],
            )
            .await?;

        let mut node_set: BTreeSet<String> = seeds.iter().cloned().collect();
        let mut edges = Vec::new();
        let mut truncated = false;
        for r in rows {
            let rkind: String = r.get("relation_kind");
            let ev: String = r.get("evidence_kind");
            if let Some(allow) = relation_allowlist
                && !allow.is_empty()
                && !allow.iter().any(|a| a.eq_ignore_ascii_case(&rkind))
            {
                continue;
            }
            if let Some(req_ev) = evidence_kind
                && ev != req_ev
            {
                continue;
            }
            if edges.len() >= capped_rows as usize {
                truncated = true;
                break;
            }
            let src: String = r.get("source_entity_id");
            let dst: String = r.get("target_entity_id");
            node_set.insert(src.clone());
            node_set.insert(dst.clone());
            let vf: Option<NaiveDate> = r.get("valid_from");
            let vt: Option<NaiveDate> = r.get("valid_to");
            let mid: Option<Uuid> = r.get("mention_id");
            edges.push(PgGraphEdgeFull {
                edge_id: r.get("edge_id"),
                source_entity_id: src,
                target_entity_id: dst,
                relation_kind: rkind,
                mention_id: mid.map(|u| u.to_string()),
                evidence_kind: ev,
                source_artifact_digest: r.get("source_artifact_digest"),
                resolver_version: r.get("resolver_version"),
                valid_from: vf.map(|d| d.to_string()),
                valid_to: vt.map(|d| d.to_string()),
                depth: r.get::<_, i32>("depth") as u32,
            });
        }
        Ok(PgGraphNeighborhood {
            seeds: seeds.to_vec(),
            max_depth: capped_depth as u32,
            truncated,
            nodes: node_set.into_iter().collect(),
            edges,
        })
    }

    pub async fn put_review_item(&self, item: &ReviewItem) -> Result<(), PgStoreError> {
        let created = DateTime::parse_from_rfc3339(&item.created_at)
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or_else(|_| Utc::now());
        self.client
            .execute(
                "INSERT INTO review_item(
                    item_id, item_kind, mention_id, state, priority, input_digest, created_at
                ) VALUES ($1,$2,$3,$4,$5,$6,$7)
                ON CONFLICT (item_id) DO NOTHING",
                &[
                    &item.item_id,
                    &item.item_kind.as_str(),
                    &item.mention_id.0,
                    &item.state.as_str(),
                    &item.priority,
                    &item.input_digest,
                    &created,
                ],
            )
            .await?;
        Ok(())
    }

    pub async fn list_review_items(
        &self,
        state: Option<ReviewItemState>,
        limit: usize,
    ) -> Result<Vec<ReviewItem>, PgStoreError> {
        let cap = limit.clamp(1, 200) as i64;
        let rows = match state {
            Some(s) => {
                self.client
                    .query(
                        "SELECT item_id, item_kind, mention_id, state, priority, input_digest,
                                created_at, claimed_by, claimed_at
                         FROM review_item WHERE state = $1
                         ORDER BY priority DESC, created_at ASC LIMIT $2",
                        &[&s.as_str(), &cap],
                    )
                    .await?
            }
            None => {
                self.client
                    .query(
                        "SELECT item_id, item_kind, mention_id, state, priority, input_digest,
                                created_at, claimed_by, claimed_at
                         FROM review_item
                         ORDER BY priority DESC, created_at ASC LIMIT $1",
                        &[&cap],
                    )
                    .await?
            }
        };
        Ok(rows
            .into_iter()
            .map(|r| {
                let kind = match r.get::<_, String>(1).as_str() {
                    "target_resolution" => ReviewItemKind::TargetResolution,
                    _ => ReviewItemKind::RelationClassification,
                };
                let state = match r.get::<_, String>(3).as_str() {
                    "pending" => ReviewItemState::Pending,
                    "claimed" => ReviewItemState::Claimed,
                    "resolved" => ReviewItemState::Resolved,
                    _ => ReviewItemState::Deferred,
                };
                let created_at: DateTime<Utc> = r.get(6);
                let claimed_at: Option<DateTime<Utc>> = r.get(8);
                ReviewItem {
                    item_id: r.get(0),
                    item_kind: kind,
                    mention_id: frenchadmin_crossref::MentionId(r.get(2)),
                    state,
                    priority: r.get(4),
                    input_digest: r.get(5),
                    created_at: created_at.to_rfc3339(),
                    claimed_by: r.get(7),
                    claimed_at: claimed_at.map(|d| d.to_rfc3339()),
                }
            })
            .collect())
    }

    pub async fn submit_review_event(
        &self,
        req: &PgSubmitReviewRequest<'_>,
    ) -> Result<ReviewEvent, PgStoreError> {
        if let Some(key) = req.idempotency_key
            && let Some(row) = self
                .client
                .query_opt(
                    "SELECT event_id, item_id, reviewer_id, action, corrected_target_id,
                            corrected_relation_kind, reason, input_digest, created_at
                     FROM review_event WHERE idempotency_key = $1",
                    &[&key],
                )
                .await?
        {
            let created_at: DateTime<Utc> = row.get(8);
            let rel: Option<String> = row.get(5);
            return Ok(ReviewEvent {
                event_id: row.get::<_, Uuid>(0).to_string(),
                item_id: row.get(1),
                reviewer_id: row.get(2),
                action: parse_review_action(row.get::<_, String>(3).as_str()),
                corrected_target_id: row.get(4),
                corrected_relation_kind: rel.and_then(|s| s.parse().ok()),
                reason: row.get(6),
                input_digest: row.get(7),
                created_at: created_at.to_rfc3339(),
            });
        }

        let Some(item_row) = self
            .client
            .query_opt(
                "SELECT mention_id FROM review_item WHERE item_id = $1",
                &[&req.item_id],
            )
            .await?
        else {
            return Err(PgStoreError::NotFound);
        };
        let mention_uuid: Uuid = item_row.get(0);
        let event_uuid = Uuid::new_v4();
        let now = Utc::now();
        let rel_s = req.corrected_relation_kind.map(|r| r.as_str());
        self.client
            .execute(
                "INSERT INTO review_event(
                    event_id, item_id, reviewer_id, action, corrected_target_id,
                    corrected_relation_kind, reason, input_digest, idempotency_key, created_at
                ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)",
                &[
                    &event_uuid,
                    &req.item_id,
                    &req.reviewer_id,
                    &req.action.as_str(),
                    &req.corrected_target_id,
                    &rel_s,
                    &req.reason,
                    &req.input_digest,
                    &req.idempotency_key,
                    &now,
                ],
            )
            .await?;

        let new_state = match req.action {
            ReviewAction::Defer => ReviewItemState::Deferred,
            ReviewAction::Accept | ReviewAction::Reject | ReviewAction::Correct => {
                ReviewItemState::Resolved
            }
        };
        self.client
            .execute(
                "UPDATE review_item SET state = $1 WHERE item_id = $2",
                &[&new_state.as_str(), &req.item_id],
            )
            .await?;
        if matches!(req.action, ReviewAction::Accept | ReviewAction::Correct) {
            let target_uuid = req
                .corrected_target_id
                .and_then(|s| Uuid::parse_str(s).ok());
            self.client
                .execute(
                    "UPDATE reference_mention
                     SET resolution_status = 'reviewed',
                         target_document_id = COALESCE($1, target_document_id)
                     WHERE mention_id = $2",
                    &[&target_uuid, &mention_uuid],
                )
                .await?;
        }
        Ok(ReviewEvent {
            event_id: event_uuid.to_string(),
            item_id: req.item_id.to_owned(),
            reviewer_id: req.reviewer_id.to_owned(),
            action: req.action,
            corrected_target_id: req.corrected_target_id.map(str::to_owned),
            corrected_relation_kind: req.corrected_relation_kind,
            reason: req.reason.to_owned(),
            input_digest: req.input_digest.to_owned(),
            created_at: now.to_rfc3339(),
        })
    }

    pub async fn get_decision_record(
        &self,
        decision_id: &str,
    ) -> Result<Option<DecisionRecord>, PgStoreError> {
        let Some(r) = self
            .client
            .query_opt(
                "SELECT decision_id, task, backend_id, backend_version, protocol_version,
                        input_digest, candidate_digest, result_json, outcome, abstain_reason,
                        threshold, calibration_id, policy_version, created_at, duration_ms, cache_scope
                 FROM decision_record WHERE decision_id = $1",
                &[&decision_id],
            )
            .await?
        else {
            return Ok(None);
        };
        let task = match r.get::<_, String>(1).as_str() {
            "target_resolution" => DecisionTask::TargetResolution,
            "relation_kind" => DecisionTask::RelationKind,
            "domain_route" => DecisionTask::DomainRoute,
            "answer_sufficiency" => DecisionTask::AnswerSufficiency,
            _ => DecisionTask::HumanReviewPriority,
        };
        let scope = match r.get::<_, String>(15).as_str() {
            "public_ingest" => CacheScope::PublicIngest,
            "local_ephemeral" => CacheScope::LocalEphemeral,
            _ => CacheScope::Disabled,
        };
        let created_at: DateTime<Utc> = r.get(13);
        let thr: Option<f64> = r.get(10);
        Ok(Some(DecisionRecord {
            decision_id: r.get(0),
            task,
            backend_id: r.get(2),
            backend_version: r.get(3),
            protocol_version: r.get(4),
            input_digest: r.get(5),
            candidate_digest: r.get(6),
            result_json: r.get(7),
            outcome: r.get(8),
            abstain_reason: r.get(9),
            threshold: thr.map(|v| v as f32),
            calibration_id: r.get(11),
            policy_version: r.get(12),
            created_at: created_at.to_rfc3339(),
            duration_ms: r.get::<_, i64>(14) as u64,
            cache_scope: scope,
        }))
    }

    pub async fn list_document_source_ids(&self) -> Result<BTreeSet<String>, PgStoreError> {
        let rows = self
            .client
            .query(
                "SELECT source_id FROM legal_document ORDER BY source_id",
                &[],
            )
            .await?;
        Ok(rows.into_iter().map(|r| r.get(0)).collect())
    }

    pub async fn list_all_relation_edges(&self) -> Result<Vec<PgExportedEdge>, PgStoreError> {
        let rows = self
            .client
            .query(
                "SELECT edge_id, source_entity_id, target_entity_id, relation_kind, evidence_kind
                 FROM relation_edge
                 ORDER BY relation_kind, source_entity_id, target_entity_id, edge_id",
                &[],
            )
            .await?;
        Ok(rows
            .into_iter()
            .map(|r| PgExportedEdge {
                edge_id: r.get(0),
                source_id: r.get(1),
                target_id: r.get(2),
                relation_kind: r.get(3),
                evidence_kind: r.get(4),
            })
            .collect())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn put_mention(
        &self,
        mention: &Mention,
        status: ResolutionStatus,
        target_document_id: Option<Uuid>,
        target_version_id: Option<Uuid>,
        score: Option<f64>,
        score_kind: Option<&str>,
        decision_record_id: Option<&str>,
    ) -> Result<(), PgStoreError> {
        let unit_id = mention
            .source_unit_id
            .ok_or_else(|| PgStoreError::Vector("source_unit_id required".to_owned()))?;
        let expr_json = serde_json::to_value(&mention.expression)?;
        let parse_status = match mention.parse_status {
            frenchadmin_crossref::ParseStatus::Ok => "ok",
            frenchadmin_crossref::ParseStatus::Partial => "partial",
            frenchadmin_crossref::ParseStatus::Unparseable => "unparseable",
        };
        let sb = mention.span.start as i64;
        let eb = mention.span.end as i64;
        self.client
            .execute(
                "INSERT INTO reference_mention(
                    mention_id, source_unit_id, start_byte, end_byte, raw_surface,
                    normalized_surface, expression_json, parse_status, resolver_version,
                    resolution_status, target_document_id, target_version_id,
                    score, score_kind, decision_record_id, source_date
                ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16)
                ON CONFLICT (mention_id) DO UPDATE SET
                    resolution_status = EXCLUDED.resolution_status,
                    target_document_id = EXCLUDED.target_document_id,
                    target_version_id = EXCLUDED.target_version_id,
                    score = EXCLUDED.score,
                    score_kind = EXCLUDED.score_kind,
                    decision_record_id = EXCLUDED.decision_record_id",
                &[
                    &mention.mention_id.0,
                    &unit_id.0,
                    &sb,
                    &eb,
                    &mention.raw_surface,
                    &mention.normalized_surface,
                    &expr_json,
                    &parse_status,
                    &mention.resolver_version,
                    &status.as_str(),
                    &target_document_id,
                    &target_version_id,
                    &score,
                    &score_kind,
                    &decision_record_id,
                    &mention.source_date,
                ],
            )
            .await?;
        Ok(())
    }

    pub async fn index_cross_references(
        &self,
        policy: &ResolutionPolicy,
    ) -> Result<PgCrossrefIndexReport, PgStoreError> {
        self.index_cross_references_incremental(policy, false).await
    }

    pub async fn index_cross_references_incremental(
        &self,
        policy: &ResolutionPolicy,
        incremental: bool,
    ) -> Result<PgCrossrefIndexReport, PgStoreError> {
        const BATCH_SIZE: usize = 500;
        const INCREMENTAL_OVERLAP_MINUTES: i64 = 15;
        const RESOLVER_VERSION: &str = "m3-metadata-v1+prose-v1";
        let mut report = PgCrossrefIndexReport::default();
        let cat_rows = self
            .client
            .query(
                "SELECT d.document_pk, d.source_id, d.parent_source_id, v.version_pk,
                        v.valid_from, v.valid_to, v.raw_metadata
                 FROM legal_document d
                 JOIN document_version v ON v.document_pk = d.document_pk
                 WHERE d.corpus = 'legi'",
                &[],
            )
            .await?;
        let mut entries = Vec::new();
        for r in cat_rows {
            let raw: serde_json::Value = r.get(6);
            let num = raw
                .pointer("/meta_article/num")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            if num.trim().is_empty() {
                continue;
            }
            let parent: String = r.get::<_, Option<String>>(2).unwrap_or_default();
            entries.push(CatalogEntry::new(
                DocumentId(r.get(0)),
                Some(VersionId(r.get(3))),
                r.get::<_, String>(1),
                parent.clone(),
                code_family_from_parent(&parent),
                num,
                r.get(4),
                r.get(5),
            ));
        }
        report.catalog_entries = entries.len();
        let catalog = ReferenceCatalog::new(entries);

        let run_started = Utc::now();
        let since: Option<DateTime<Utc>> = if incremental {
            let last_ts = self
                .client
                .query_opt(
                    "SELECT value FROM schema_meta WHERE key = 'last_crossref_indexed_at'",
                    &[],
                )
                .await?
                .and_then(|r| {
                    let s: String = r.get(0);
                    DateTime::parse_from_rfc3339(&s)
                        .ok()
                        .map(|dt| dt.with_timezone(&Utc))
                });
            let meta_ok = match self
                .client
                .query_opt(
                    "SELECT value FROM schema_meta WHERE key = 'last_crossref_meta'",
                    &[],
                )
                .await?
            {
                Some(r) => {
                    let raw: String = r.get(0);
                    serde_json::from_str::<serde_json::Value>(&raw)
                        .ok()
                        .is_some_and(|v| {
                            let rv_ok = v
                                .get("resolver_version")
                                .and_then(serde_json::Value::as_str)
                                == Some(RESOLVER_VERSION);
                            let prev_cat = v
                                .get("catalog_entries")
                                .and_then(serde_json::Value::as_u64)
                                .unwrap_or(0) as usize;
                            rv_ok && report.catalog_entries >= prev_cat
                        })
                }
                // Backwards compatibility when `last_crossref_indexed_at` was seeded before meta existed.
                None => true,
            };
            if meta_ok {
                last_ts.map(|dt| dt - chrono::Duration::minutes(INCREMENTAL_OVERLAP_MINUTES))
            } else {
                tracing::info!(
                    catalog_entries = report.catalog_entries,
                    resolver_version = RESOLVER_VERSION,
                    "crossref catalog or resolver changed; falling back to full scan"
                );
                None
            }
        } else {
            None
        };

        let ver_rows = if let Some(cutoff) = since {
            self.client
                .query(
                    "SELECT d.corpus, d.source_id, v.valid_from, v.valid_to, v.raw_metadata, a.sha256
                     FROM legal_document d
                     JOIN document_version v ON v.document_pk = d.document_pk
                     JOIN source_artifact a ON a.artifact_id = v.source_artifact_id
                     WHERE a.retrieved_at >= $1
                     ORDER BY d.corpus, d.source_id",
                    &[&cutoff],
                )
                .await?
        } else {
            self.client
                .query(
                    "SELECT d.corpus, d.source_id, v.valid_from, v.valid_to, v.raw_metadata, a.sha256
                     FROM legal_document d
                     JOIN document_version v ON v.document_pk = d.document_pk
                     JOIN source_artifact a ON a.artifact_id = v.source_artifact_id
                     ORDER BY d.corpus, d.source_id",
                    &[],
                )
                .await?
        };
        report.documents_scanned = ver_rows.len();

        let mut edge_buf: Vec<RelationEdge> = Vec::with_capacity(BATCH_SIZE);
        for r in ver_rows {
            let corpus_s: String = r.get(0);
            let source_id: String = r.get(1);
            let vf: Option<NaiveDate> = r.get(2);
            let vt: Option<NaiveDate> = r.get(3);
            let raw: serde_json::Value = r.get(4);
            let art_sha_hex: String = r.get(5);
            let Ok(art_digest) = Sha256Digest::parse_hex(&art_sha_hex) else {
                continue;
            };
            if corpus_s == "legi"
                && let Some(links) = raw.get("links").and_then(serde_json::Value::as_array)
            {
                for link in links {
                    let Some(target) = link.get("doc_id").and_then(serde_json::Value::as_str)
                    else {
                        continue;
                    };
                    if target.trim().is_empty() {
                        continue;
                    }
                    let ltype = link
                        .get("link_type")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("CITATION");
                    let direction = link
                        .get("link_direction")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("source");
                    let (src, dst) = if direction == "cible" {
                        (target, source_id.as_str())
                    } else {
                        (source_id.as_str(), target)
                    };
                    let rkind = dila_link_to_kind(ltype);
                    let edge_id = deterministic_edge_id(src, dst, rkind, None, &art_digest);
                    edge_buf.push(RelationEdge {
                        edge_id,
                        source_entity_id: src.to_owned(),
                        target_entity_id: dst.to_owned(),
                        relation_kind: rkind,
                        mention_id: None,
                        evidence_kind: EvidenceKind::SourceMetadata.as_str().to_owned(),
                        source_artifact_digest: art_digest,
                        resolver_version: "m3-metadata-v1".to_owned(),
                        reviewed_by: None,
                        reviewed_at: None,
                        valid_from: vf,
                        valid_to: vt,
                    });
                    report.metadata_edges_written += 1;
                    if edge_buf.len() >= BATCH_SIZE {
                        self.flush_crossref_batch(&[], &edge_buf, &[]).await?;
                        edge_buf.clear();
                    }
                }
            } else if corpus_s == "bofip"
                && let Some(rels) = raw.get("relations").and_then(serde_json::Value::as_array)
            {
                for rel in rels {
                    let Some(target) = rel.get("id").and_then(serde_json::Value::as_str) else {
                        continue;
                    };
                    if target.trim().is_empty() {
                        continue;
                    }
                    let rtype = rel
                        .get("relation_type")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("references");
                    let (src, dst) = if rtype == "isReferencedBy" || rtype == "isRequiredBy" {
                        (target, source_id.as_str())
                    } else {
                        (source_id.as_str(), target)
                    };
                    let rkind = bofip_relation_to_kind(rtype);
                    let edge_id = deterministic_edge_id(src, dst, rkind, None, &art_digest);
                    edge_buf.push(RelationEdge {
                        edge_id,
                        source_entity_id: src.to_owned(),
                        target_entity_id: dst.to_owned(),
                        relation_kind: rkind,
                        mention_id: None,
                        evidence_kind: EvidenceKind::SourceMetadata.as_str().to_owned(),
                        source_artifact_digest: art_digest,
                        resolver_version: "m3-metadata-v1".to_owned(),
                        reviewed_by: None,
                        reviewed_at: None,
                        valid_from: None,
                        valid_to: None,
                    });
                    report.metadata_edges_written += 1;
                    if edge_buf.len() >= BATCH_SIZE {
                        self.flush_crossref_batch(&[], &edge_buf, &[]).await?;
                        edge_buf.clear();
                    }
                }
            }
        }
        if !edge_buf.is_empty() {
            self.flush_crossref_batch(&[], &edge_buf, &[]).await?;
            edge_buf.clear();
        }

        let unit_rows = if let Some(cutoff) = since {
            self.client
                .query(
                    "SELECT u.unit_pk, d.corpus, d.source_id, d.parent_source_id,
                            u.display_text, v.publication_date, v.valid_from, v.valid_to, a.sha256
                     FROM text_unit u
                     JOIN legal_document d ON d.document_pk = u.document_pk
                     LEFT JOIN document_version v ON v.version_pk = u.version_pk
                     LEFT JOIN source_artifact a ON a.artifact_id = v.source_artifact_id
                     WHERE a.retrieved_at >= $1 OR u.version_pk IS NULL
                     ORDER BY u.unit_pk",
                    &[&cutoff],
                )
                .await?
        } else {
            self.client
                .query(
                    "SELECT u.unit_pk, d.corpus, d.source_id, d.parent_source_id,
                            u.display_text, v.publication_date, v.valid_from, v.valid_to, a.sha256
                     FROM text_unit u
                     JOIN legal_document d ON d.document_pk = u.document_pk
                     LEFT JOIN document_version v ON v.version_pk = u.version_pk
                     LEFT JOIN source_artifact a ON a.artifact_id = v.source_artifact_id
                     ORDER BY u.unit_pk",
                    &[],
                )
                .await?
        };

        let mut mention_buf: Vec<MentionBatchRow> = Vec::with_capacity(BATCH_SIZE);
        let mut review_buf: Vec<ReviewItem> = Vec::with_capacity(BATCH_SIZE);
        for r in unit_rows {
            let unit_uuid: Uuid = r.get(0);
            let corpus_s: String = r.get(1);
            let source_id: String = r.get(2);
            let parent_opt: Option<String> = r.get(3);
            let display_text: String = r.get(4);
            let pub_d: Option<NaiveDate> = r.get(5);
            let vf: Option<NaiveDate> = r.get(6);
            let vt: Option<NaiveDate> = r.get(7);
            let art_sha_opt: Option<String> = r.get(8);
            let source_date = vf.or(pub_d);
            let parent_ids: Vec<String> = if corpus_s == "legi" {
                parent_opt.into_iter().filter(|p| !p.is_empty()).collect()
            } else {
                Vec::new()
            };
            let mentions = extract_mentions(
                &display_text,
                Some(UnitId(unit_uuid)),
                source_date,
                &parent_ids,
                false,
            );
            if mentions.is_empty() {
                continue;
            }
            let art_digest = art_sha_opt
                .as_deref()
                .and_then(|h| Sha256Digest::parse_hex(h).ok())
                .unwrap_or_else(|| Sha256Digest::of_bytes(source_id.as_bytes()));
            let resolutions = resolve_mentions(&mentions, &catalog, policy, None);
            for (mention, res) in mentions.iter().zip(resolutions.iter()) {
                report.mentions_extracted += 1;
                *report
                    .route_counts
                    .entry(res.route.as_str().to_owned())
                    .or_insert(0) += 1;
                match res.status {
                    ResolutionStatus::Resolved => report.mentions_resolved += 1,
                    ResolutionStatus::Ambiguous => report.mentions_ambiguous += 1,
                    ResolutionStatus::Unresolved => report.mentions_unresolved += 1,
                    ResolutionStatus::External => report.mentions_external += 1,
                    ResolutionStatus::Reviewed => {}
                }
                let parse_status = match mention.parse_status {
                    frenchadmin_crossref::ParseStatus::Ok => "ok",
                    frenchadmin_crossref::ParseStatus::Partial => "partial",
                    frenchadmin_crossref::ParseStatus::Unparseable => "unparseable",
                };
                mention_buf.push(MentionBatchRow {
                    mention_id: mention.mention_id.0,
                    source_unit_id: unit_uuid,
                    start_byte: mention.span.start as i64,
                    end_byte: mention.span.end as i64,
                    raw_surface: mention.raw_surface.clone(),
                    normalized_surface: mention.normalized_surface.clone(),
                    expression_json: serde_json::to_value(&mention.expression)?,
                    parse_status,
                    resolver_version: mention.resolver_version.clone(),
                    resolution_status: res.status.as_str(),
                    target_document_id: res.target_document_id.map(|id| id.0),
                    target_version_id: res.target_version_id.map(|id| id.0),
                    score: Some(f64::from(res.confidence.value())),
                    score_kind: Some(res.confidence.kind().as_str()),
                    source_date: mention.source_date,
                });
                if res.accepted_as_edge {
                    let targets: Vec<&str> = if !res.expanded_targets.is_empty() {
                        res.expanded_targets.iter().map(String::as_str).collect()
                    } else {
                        res.target_source_id.iter().map(String::as_str).collect()
                    };
                    let rkind = frenchadmin_crossref::classify_relation_from_context(
                        &corpus_s,
                        &mention.context_window,
                        mention.in_vu_section,
                    );
                    for target in targets {
                        if target == source_id {
                            continue;
                        }
                        let edge_id = deterministic_edge_id(
                            &source_id,
                            target,
                            rkind,
                            Some(&mention.mention_id.to_string()),
                            &art_digest,
                        );
                        edge_buf.push(RelationEdge {
                            edge_id,
                            source_entity_id: source_id.clone(),
                            target_entity_id: target.to_owned(),
                            relation_kind: rkind,
                            mention_id: Some(mention.mention_id),
                            evidence_kind: EvidenceKind::ExtractedMention.as_str().to_owned(),
                            source_artifact_digest: art_digest,
                            resolver_version: mention.resolver_version.clone(),
                            reviewed_by: None,
                            reviewed_at: None,
                            valid_from: vf,
                            valid_to: vt,
                        });
                        report.mention_edges_written += 1;
                    }
                } else if res.status == ResolutionStatus::Ambiguous {
                    let item_id = format!("rev-{}", mention.mention_id);
                    let input_digest =
                        Sha256Digest::of_bytes(mention.context_window.as_bytes()).to_hex();
                    review_buf.push(ReviewItem {
                        item_id,
                        item_kind: ReviewItemKind::TargetResolution,
                        mention_id: mention.mention_id,
                        state: ReviewItemState::Pending,
                        priority: 1.0,
                        input_digest,
                        created_at: Utc::now().to_rfc3339(),
                        claimed_by: None,
                        claimed_at: None,
                    });
                    report.review_items_enqueued += 1;
                }

                if mention_buf.len() >= BATCH_SIZE
                    || edge_buf.len() >= BATCH_SIZE
                    || review_buf.len() >= BATCH_SIZE
                {
                    // Flush mentions, dependent edges, and review items atomically in one transaction.
                    self.flush_crossref_batch(&mention_buf, &edge_buf, &review_buf)
                        .await?;
                    mention_buf.clear();
                    edge_buf.clear();
                    review_buf.clear();
                }
            }
        }
        if !mention_buf.is_empty() || !edge_buf.is_empty() || !review_buf.is_empty() {
            self.flush_crossref_batch(&mention_buf, &edge_buf, &review_buf)
                .await?;
        }
        let meta_json = serde_json::json!({
            "indexed_at": run_started.to_rfc3339(),
            "resolver_version": RESOLVER_VERSION,
            "catalog_entries": report.catalog_entries,
        })
        .to_string();
        self.client
            .execute(
                "INSERT INTO schema_meta(key, value) VALUES ('last_crossref_indexed_at', $1), ('last_crossref_meta', $2)
                 ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value",
                &[&run_started.to_rfc3339(), &meta_json],
            )
            .await?;
        Ok(report)
    }

    async fn flush_crossref_batch(
        &self,
        mentions: &[MentionBatchRow],
        edges: &[RelationEdge],
        reviews: &[ReviewItem],
    ) -> Result<(), PgStoreError> {
        let _tx_guard = self.client.lock_tx().await;
        let conn = self.client.snapshot().await?;
        conn.batch_execute("BEGIN").await?;
        let res = async {
            self.flush_mentions_on(&conn, mentions).await?;
            self.flush_relation_edges_on(&conn, edges).await?;
            self.flush_review_items_on(&conn, reviews).await?;
            Ok::<_, PgStoreError>(())
        }
        .await;
        match res {
            Ok(()) => {
                conn.batch_execute("COMMIT").await?;
                Ok(())
            }
            Err(err) => {
                let _ = conn.batch_execute("ROLLBACK").await;
                Err(err)
            }
        }
    }

    async fn flush_relation_edges_on(
        &self,
        conn: &tokio_postgres::Client,
        edges: &[RelationEdge],
    ) -> Result<(), PgStoreError> {
        if edges.is_empty() {
            return Ok(());
        }
        let mut edge_ids = Vec::with_capacity(edges.len());
        let mut sources = Vec::with_capacity(edges.len());
        let mut targets = Vec::with_capacity(edges.len());
        let mut kinds = Vec::with_capacity(edges.len());
        let mut mention_ids: Vec<Option<Uuid>> = Vec::with_capacity(edges.len());
        let mut evidence_kinds = Vec::with_capacity(edges.len());
        let mut digests = Vec::with_capacity(edges.len());
        let mut versions = Vec::with_capacity(edges.len());
        let mut reviewers: Vec<Option<&str>> = Vec::with_capacity(edges.len());
        let mut valid_froms: Vec<Option<NaiveDate>> = Vec::with_capacity(edges.len());
        let mut valid_tos: Vec<Option<NaiveDate>> = Vec::with_capacity(edges.len());
        for e in edges {
            edge_ids.push(e.edge_id.as_str());
            sources.push(e.source_entity_id.as_str());
            targets.push(e.target_entity_id.as_str());
            kinds.push(e.relation_kind.as_str());
            mention_ids.push(e.mention_id.map(|m| m.0));
            evidence_kinds.push(e.evidence_kind.as_str());
            digests.push(e.source_artifact_digest.to_hex());
            versions.push(e.resolver_version.as_str());
            reviewers.push(e.reviewed_by.as_deref());
            valid_froms.push(e.valid_from);
            valid_tos.push(e.valid_to);
        }
        conn.execute(
            "INSERT INTO relation_edge(
                    edge_id, source_entity_id, target_entity_id, relation_kind,
                    mention_id, evidence_kind, source_artifact_digest, resolver_version,
                    reviewed_by, reviewed_at, valid_from, valid_to
                )
                SELECT eid, src, dst, rk, mid, ev, dig, rv, rb, NULL::timestamptz, vf, vt
                FROM UNNEST(
                    $1::text[], $2::text[], $3::text[], $4::text[], $5::uuid[],
                    $6::text[], $7::text[], $8::text[], $9::text[], $10::date[], $11::date[]
                ) AS t(eid, src, dst, rk, mid, ev, dig, rv, rb, vf, vt)
                ON CONFLICT (edge_id) DO NOTHING",
            &[
                &edge_ids,
                &sources,
                &targets,
                &kinds,
                &mention_ids,
                &evidence_kinds,
                &digests,
                &versions,
                &reviewers,
                &valid_froms,
                &valid_tos,
            ],
        )
        .await?;
        Ok(())
    }

    async fn flush_mentions_on(
        &self,
        conn: &tokio_postgres::Client,
        mentions: &[MentionBatchRow],
    ) -> Result<(), PgStoreError> {
        if mentions.is_empty() {
            return Ok(());
        }
        // Deduplicate by mention_id (last wins) so ON CONFLICT DO UPDATE never hits 21000.
        let mut dedup: std::collections::HashMap<Uuid, &MentionBatchRow> =
            std::collections::HashMap::with_capacity(mentions.len());
        let mut order = Vec::with_capacity(mentions.len());
        for m in mentions {
            if !dedup.contains_key(&m.mention_id) {
                order.push(m.mention_id);
            }
            dedup.insert(m.mention_id, m);
        }
        let mut ids = Vec::with_capacity(order.len());
        let mut unit_ids = Vec::with_capacity(order.len());
        let mut starts = Vec::with_capacity(order.len());
        let mut ends = Vec::with_capacity(order.len());
        let mut raws = Vec::with_capacity(order.len());
        let mut norms = Vec::with_capacity(order.len());
        let mut exprs = Vec::with_capacity(order.len());
        let mut pstats = Vec::with_capacity(order.len());
        let mut rvers = Vec::with_capacity(order.len());
        let mut rstats = Vec::with_capacity(order.len());
        let mut tdids: Vec<Option<Uuid>> = Vec::with_capacity(order.len());
        let mut tvids: Vec<Option<Uuid>> = Vec::with_capacity(order.len());
        let mut scores: Vec<Option<f64>> = Vec::with_capacity(order.len());
        let mut skinds: Vec<Option<&str>> = Vec::with_capacity(order.len());
        let mut sdates: Vec<Option<NaiveDate>> = Vec::with_capacity(order.len());
        for id in order {
            let m = dedup[&id];
            ids.push(m.mention_id);
            unit_ids.push(m.source_unit_id);
            starts.push(m.start_byte);
            ends.push(m.end_byte);
            raws.push(m.raw_surface.as_str());
            norms.push(m.normalized_surface.as_str());
            exprs.push(m.expression_json.clone());
            pstats.push(m.parse_status);
            rvers.push(m.resolver_version.as_str());
            rstats.push(m.resolution_status);
            tdids.push(m.target_document_id);
            tvids.push(m.target_version_id);
            scores.push(m.score);
            skinds.push(m.score_kind);
            sdates.push(m.source_date);
        }
        conn.execute(
            "INSERT INTO reference_mention(
                    mention_id, source_unit_id, start_byte, end_byte, raw_surface,
                    normalized_surface, expression_json, parse_status, resolver_version,
                    resolution_status, target_document_id, target_version_id,
                    score, score_kind, decision_record_id, source_date
                )
                SELECT mid, suid, sb, eb, rs, ns, ej, ps, rv, rstat, tdid, tvid, sc, sk, NULL::text, sd
                FROM UNNEST(
                    $1::uuid[], $2::uuid[], $3::bigint[], $4::bigint[], $5::text[],
                    $6::text[], $7::jsonb[], $8::text[], $9::text[], $10::text[],
                    $11::uuid[], $12::uuid[], $13::double precision[], $14::text[], $15::date[]
                ) AS t(mid, suid, sb, eb, rs, ns, ej, ps, rv, rstat, tdid, tvid, sc, sk, sd)
                ON CONFLICT (mention_id) DO UPDATE SET
                    resolution_status = EXCLUDED.resolution_status,
                    target_document_id = EXCLUDED.target_document_id,
                    target_version_id = EXCLUDED.target_version_id,
                    score = EXCLUDED.score,
                    score_kind = EXCLUDED.score_kind,
                    decision_record_id = EXCLUDED.decision_record_id",
                &[
                    &ids,
                    &unit_ids,
                    &starts,
                    &ends,
                    &raws,
                    &norms,
                    &exprs,
                    &pstats,
                    &rvers,
                    &rstats,
                    &tdids,
                    &tvids,
                    &scores,
                    &skinds,
                    &sdates,
                ],
            )
            .await?;
        Ok(())
    }

    async fn flush_review_items_on(
        &self,
        conn: &tokio_postgres::Client,
        items: &[ReviewItem],
    ) -> Result<(), PgStoreError> {
        if items.is_empty() {
            return Ok(());
        }
        let mut item_ids = Vec::with_capacity(items.len());
        let mut item_kinds = Vec::with_capacity(items.len());
        let mut mention_ids = Vec::with_capacity(items.len());
        let mut states = Vec::with_capacity(items.len());
        let mut priorities = Vec::with_capacity(items.len());
        let mut digests = Vec::with_capacity(items.len());
        let mut created_ats = Vec::with_capacity(items.len());
        for item in items {
            item_ids.push(item.item_id.as_str());
            item_kinds.push(item.item_kind.as_str());
            mention_ids.push(item.mention_id.0);
            states.push(item.state.as_str());
            priorities.push(item.priority);
            digests.push(item.input_digest.as_str());
            created_ats.push(
                DateTime::parse_from_rfc3339(&item.created_at)
                    .map(|dt| dt.with_timezone(&Utc))
                    .unwrap_or_else(|_| Utc::now()),
            );
        }
        conn.execute(
            "INSERT INTO review_item(
                    item_id, item_kind, mention_id, state, priority, input_digest, created_at
                )
                SELECT iid, ik, mid, st, pr, dig, ca
                FROM UNNEST(
                    $1::text[], $2::text[], $3::uuid[], $4::text[],
                    $5::double precision[], $6::text[], $7::timestamptz[]
                ) AS t(iid, ik, mid, st, pr, dig, ca)
                ON CONFLICT (item_id) DO NOTHING",
            &[
                &item_ids,
                &item_kinds,
                &mention_ids,
                &states,
                &priorities,
                &digests,
                &created_ats,
            ],
        )
        .await?;
        Ok(())
    }

    async fn scalar_count(&self, sql: &str) -> Result<i64, PgStoreError> {
        let row = self.client.query_one(sql, &[]).await?;
        Ok(row.get(0))
    }

    async fn scalar_count_param(&self, sql: &str, param: &str) -> Result<i64, PgStoreError> {
        let row = self.client.query_one(sql, &[&param]).await?;
        Ok(row.get(0))
    }
}

struct MentionBatchRow {
    mention_id: Uuid,
    source_unit_id: Uuid,
    start_byte: i64,
    end_byte: i64,
    raw_surface: String,
    normalized_surface: String,
    expression_json: serde_json::Value,
    parse_status: &'static str,
    resolver_version: String,
    resolution_status: &'static str,
    target_document_id: Option<Uuid>,
    target_version_id: Option<Uuid>,
    score: Option<f64>,
    score_kind: Option<&'static str>,
    source_date: Option<NaiveDate>,
}

fn row_to_document(r: &Row) -> Result<LegalDocument, PgStoreError> {
    let corpus_s: String = r.get("corpus");
    let corpus: Corpus = corpus_s
        .parse()
        .map_err(|_| PgStoreError::Vector(format!("invalid corpus {corpus_s:?}")))?;
    let source_id: String = r.get("source_id");
    let document_kind: String = r.get("document_kind");
    let parent_source_id: Option<String> = r.get("parent_source_id");
    let title: Option<String> = r.get("title");
    let canonical_uri: Option<String> = r.get("canonical_uri");
    let content_digest = frenchadmin_domain::document_content_digest(
        corpus,
        &source_id,
        &document_kind,
        parent_source_id.as_deref(),
        title.as_deref(),
        canonical_uri.as_deref(),
    );
    Ok(LegalDocument {
        document_id: DocumentId(r.get("document_pk")),
        corpus,
        source_id,
        document_kind,
        parent_source_id,
        title,
        canonical_uri,
        content_digest,
        raw_metadata: r.get("raw_metadata"),
        first_seen_at: r.get("first_seen_at"),
    })
}

fn row_to_version(r: &Row) -> Result<LegalVersion, PgStoreError> {
    let vs: String = r.get("validity_state");
    let validity_state = match vs.as_str() {
        "bounded" => ValidityState::Bounded,
        "open_start" => ValidityState::OpenStart,
        "open_end" => ValidityState::OpenEnd,
        "unbounded" => ValidityState::Unbounded,
        _ => ValidityState::Unknown,
    };
    let digest_hex: String = r.get("content_digest");
    let content_digest = Sha256Digest::parse_hex(&digest_hex)
        .map_err(|e| PgStoreError::Vector(format!("invalid version digest: {e}")))?;
    Ok(LegalVersion {
        version_id: VersionId(r.get("version_pk")),
        document_id: DocumentId(r.get("document_pk")),
        version_key: r.get("version_key"),
        valid_from: r.get("valid_from"),
        valid_to: r.get("valid_to"),
        validity_state,
        publication_date: r.get("publication_date"),
        status: r.get("status"),
        source_artifact_id: ArtifactId(r.get("source_artifact_id")),
        content_digest,
        raw_metadata: r.get("raw_metadata"),
    })
}

fn row_to_unit(r: &Row) -> Result<TextUnit, PgStoreError> {
    let member_hex: String = r.get("source_member_digest");
    let source_member_digest = Sha256Digest::parse_hex(&member_hex)
        .map_err(|e| PgStoreError::Vector(format!("invalid source_member_digest: {e}")))?;
    let content_hex: String = r.get("content_digest");
    let content_digest = Sha256Digest::parse_hex(&content_hex)
        .map_err(|e| PgStoreError::Vector(format!("invalid unit content_digest: {e}")))?;
    let raw_start: Option<i64> = r.get("raw_start");
    let raw_end: Option<i64> = r.get("raw_end");
    let ver_pk: Option<Uuid> = r.get("version_pk");
    Ok(TextUnit {
        unit_id: UnitId(r.get("unit_pk")),
        version_id: ver_pk.map(VersionId),
        document_id: DocumentId(r.get("document_pk")),
        unit_kind: r.get("unit_kind"),
        ordinal: r.get::<_, i32>("ordinal") as u32,
        source_path: r.get("source_path"),
        source_element_path: r.get("source_element_path"),
        source_member_digest,
        raw_start: raw_start.map(|v| v as u64),
        raw_end: raw_end.map(|v| v as u64),
        title_context: r.get("title_context"),
        raw_text: r.get("raw_text"),
        display_text: r.get("display_text"),
        content_digest,
        normalizer_version: r.get("normalizer_version"),
    })
}

fn row_to_chunk(r: &Row) -> Result<Chunk, PgStoreError> {
    let digest_hex: String = r.get("chunk_digest");
    let content_digest = Sha256Digest::parse_hex(&digest_hex)
        .map_err(|e| PgStoreError::Vector(format!("invalid chunk_digest: {e}")))?;
    Ok(Chunk {
        chunk_id: ChunkId(r.get("chunk_pk")),
        unit_id: UnitId(r.get("unit_pk")),
        chunker_version: r.get("chunker_version"),
        ordinal: r.get::<_, i32>("ordinal") as u32,
        byte_start: r.get::<_, i32>("byte_start") as u32,
        byte_end: r.get::<_, i32>("byte_end") as u32,
        content_digest,
        text: r.get("text"),
    })
}

fn row_to_source(r: &Row) -> Result<SourceArtifact, PgStoreError> {
    let corpus_s: String = r.get("corpus");
    let corpus: Corpus = corpus_s
        .parse()
        .map_err(|_| PgStoreError::Vector(format!("invalid corpus {corpus_s:?}")))?;
    let sha_hex: String = r.get("sha256");
    let sha256 = Sha256Digest::parse_hex(&sha_hex)
        .map_err(|e| PgStoreError::Vector(format!("invalid source sha256: {e}")))?;
    Ok(SourceArtifact {
        artifact_id: ArtifactId(r.get("artifact_id")),
        corpus,
        source_key: r.get("source_key"),
        source_url: r.get("source_url"),
        source_digest: r.get("source_digest"),
        sha256,
        byte_length: r.get::<_, i64>("byte_length") as u64,
        retrieved_at: r.get("retrieved_at"),
        source_published_at: r.get("source_published_at"),
        license_id: r.get("license_id"),
        local_path: r.get("local_path"),
    })
}

fn parse_review_action(s: &str) -> ReviewAction {
    match s {
        "accept" => ReviewAction::Accept,
        "reject" => ReviewAction::Reject,
        "correct" => ReviewAction::Correct,
        _ => ReviewAction::Defer,
    }
}

fn code_family_from_parent(parent_text_id: &str) -> CodeFamily {
    match parent_text_id {
        "LEGITEXT000006069577" => CodeFamily::Cgi,
        "LEGITEXT000006069574" => CodeFamily::CgiAnnexe1,
        "LEGITEXT000006069568" => CodeFamily::CgiAnnexe2,
        "LEGITEXT000006069576" => CodeFamily::CgiAnnexe3,
        "LEGITEXT000006069569" => CodeFamily::CgiAnnexe4,
        "LEGITEXT000006069583" => CodeFamily::Lpf,
        "LEGITEXT000044595989" => CodeFamily::Cibs,
        _ => CodeFamily::OtherCode,
    }
}

fn deterministic_edge_id(
    source: &str,
    target: &str,
    kind: RelationKind,
    mention_id: Option<&str>,
    artifact_digest: &Sha256Digest,
) -> String {
    let mut h = CanonicalHasher::new("frenchadmin.relation_edge/v1");
    h.field_str("src", source)
        .field_str("dst", target)
        .field_str("kind", kind.as_str())
        .field_opt_str("mention", mention_id)
        .field_str("artifact", &artifact_digest.to_hex());
    Uuid::from_slice(&h.finish().as_bytes()[..16])
        .expect("16 bytes")
        .to_string()
}
