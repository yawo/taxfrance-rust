//! Shared async storage facade over `SqliteStore` (dev profile) and
//! `PostgresStore` (prod profile). Both adapters keep their own dependency
//! graphs isolated (`store-postgres` never links SQLite).

use std::collections::BTreeSet;

use chrono::NaiveDate;
use frenchadmin_crossref::{RelationKind, ReviewEvent, ReviewItem, ReviewItemState};
use frenchadmin_decider::DecisionRecord;
use frenchadmin_domain::{Corpus, DocumentId, DocumentView, TemporalSelection};
use frenchadmin_parser::ParsedDocument;
use frenchadmin_retrieval::{EmbeddingSpace, EmbeddingSpaceState};
use frenchadmin_store_postgres::{PgStoreError, PostgresStore};
use frenchadmin_store_sqlite::extensions::{
    ChunkToEmbed, EmbeddingBundleItem, GraphEdgeRow, GraphNeighborhood, SparseSearchHit,
    SubmitReviewRequest, VectorSearchHit,
};
use frenchadmin_store_sqlite::{
    CorpusStatus, DatabaseStatus, IngestRun, SearchApplicability, SearchHitRecord, SqliteStore,
    StoreError,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum AppStoreError {
    #[error(transparent)]
    Sqlite(#[from] StoreError),
    #[error(transparent)]
    Postgres(#[from] PgStoreError),
    #[error("task join error: {0}")]
    Join(String),
    #[error("not found")]
    NotFound,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExportedEdgeView {
    pub edge_id: String,
    pub source_id: String,
    pub target_id: String,
    pub relation_kind: String,
    pub evidence_kind: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CrossrefReportView {
    pub documents_scanned: usize,
    pub catalog_entries: usize,
    pub mentions_extracted: usize,
    pub mentions_resolved: usize,
    pub mentions_ambiguous: usize,
    pub mentions_unresolved: usize,
    pub mentions_external: usize,
    pub route_counts: std::collections::BTreeMap<String, usize>,
    pub metadata_edges_written: usize,
    pub mention_edges_written: usize,
    pub review_items_enqueued: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MetricsSnapshot {
    pub documents: i64,
    pub versions: i64,
    pub units: i64,
    pub chunks: i64,
    pub artifacts: i64,
    pub relation_edges: i64,
    pub mentions: i64,
    pub review_items: i64,
    pub quarantine_members: i64,
}

#[derive(Clone)]
pub enum AppStore {
    Sqlite(SqliteStore),
    Postgres(PostgresStore),
}

impl AppStore {
    pub fn backend_name(&self) -> &'static str {
        match self {
            Self::Sqlite(_) => "sqlite",
            Self::Postgres(_) => "postgres",
        }
    }

    pub fn as_sqlite(&self) -> Option<&SqliteStore> {
        match self {
            Self::Sqlite(s) => Some(s),
            Self::Postgres(_) => None,
        }
    }

    pub async fn database_status(&self) -> Result<DatabaseStatus, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || {
                    let mut st = s.database_status()?;
                    st.corpora = s.corpus_status()?;
                    Ok(st)
                })
                .await?)
            }
            Self::Postgres(pg) => {
                let st = pg.database_status().await?;
                let corpora = st
                    .corpora
                    .into_iter()
                    .map(|c| CorpusStatus {
                        corpus: c.corpus,
                        documents: c.documents,
                        versions: c.versions,
                        units: c.units,
                        chunks: c.chunks,
                        artifacts: c.artifacts,
                        latest_ingest: c.latest_ingest.map(pg_ingest_run_to_sqlite),
                    })
                    .collect();
                Ok(DatabaseStatus {
                    path: "postgresql".to_owned(),
                    schema_version: st.schema_version,
                    integrity: "ok".to_owned(),
                    fingerprint: st.fingerprint,
                    documents: st.documents,
                    versions: st.versions,
                    units: st.units,
                    chunks: st.chunks,
                    artifacts: st.artifacts,
                    artifact_edges: 0,
                    fts_rows: st.chunks,
                    corpora,
                })
            }
        }
    }

    pub async fn corpus_status(&self) -> Result<Vec<CorpusStatus>, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || s.corpus_status()).await?)
            }
            Self::Postgres(pg) => Ok(pg
                .corpus_status()
                .await?
                .into_iter()
                .map(|c| CorpusStatus {
                    corpus: c.corpus,
                    documents: c.documents,
                    versions: c.versions,
                    units: c.units,
                    chunks: c.chunks,
                    artifacts: c.artifacts,
                    latest_ingest: c.latest_ingest.map(pg_ingest_run_to_sqlite),
                })
                .collect()),
        }
    }

    pub async fn metrics_snapshot(&self) -> Result<MetricsSnapshot, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || {
                    let st = s.database_status()?;
                    Ok(MetricsSnapshot {
                        documents: st.documents,
                        versions: st.versions,
                        units: st.units,
                        chunks: st.chunks,
                        artifacts: st.artifacts,
                        relation_edges: s.relation_edge_count()?,
                        mentions: s.mention_count()?,
                        review_items: s.review_item_count()?,
                        quarantine_members: s.quarantine_count()?,
                    })
                })
                .await?)
            }
            Self::Postgres(pg) => {
                let st = pg.database_status().await?;
                Ok(MetricsSnapshot {
                    documents: st.documents,
                    versions: st.versions,
                    units: st.units,
                    chunks: st.chunks,
                    artifacts: st.artifacts,
                    relation_edges: pg.relation_edge_count().await?,
                    mentions: pg.mention_count().await?,
                    review_items: pg.review_item_count().await?,
                    quarantine_members: pg.quarantine_count().await?,
                })
            }
        }
    }

    pub async fn get_document(
        &self,
        corpus: Corpus,
        source_id: String,
    ) -> Result<Option<DocumentView>, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || s.get_document(corpus, &source_id)).await?)
            }
            Self::Postgres(pg) => Ok(pg.get_document(corpus, &source_id).await?),
        }
    }

    pub async fn select_as_of(
        &self,
        document_id: DocumentId,
        date: NaiveDate,
    ) -> Result<TemporalSelection, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || s.select_as_of(document_id, date)).await?)
            }
            Self::Postgres(pg) => Ok(pg.select_as_of(document_id, date).await?),
        }
    }

    pub async fn search(
        &self,
        query: String,
        limit: usize,
        facts_date: Option<NaiveDate>,
    ) -> Result<Vec<SearchHitRecord>, AppStoreError> {
        self.search_with_facets(query, limit, facts_date, None)
            .await
    }

    pub async fn search_with_facets(
        &self,
        query: String,
        limit: usize,
        facts_date: Option<NaiveDate>,
        facets: Option<frenchadmin_retrieval::SearchFacets>,
    ) -> Result<Vec<SearchHitRecord>, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || {
                    s.search_with_facets(&query, limit, facts_date, facets.as_ref())
                })
                .await?)
            }
            Self::Postgres(pg) => {
                let hits = pg
                    .search_full_with_facets(&query, limit, facts_date, facets.as_ref())
                    .await?;
                Ok(hits.into_iter().map(pg_hit_to_record).collect())
            }
        }
    }

    pub async fn load_search_hit_by_chunk_id(
        &self,
        chunk_id: String,
        facts_date: Option<NaiveDate>,
        score: f64,
    ) -> Result<Option<SearchHitRecord>, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || {
                    s.load_search_hit_by_chunk_id(&chunk_id, facts_date, score)
                })
                .await?)
            }
            Self::Postgres(pg) => Ok(pg
                .load_search_hit_by_chunk_id(&chunk_id, facts_date, score)
                .await?
                .map(pg_hit_to_record)),
        }
    }

    pub async fn active_embedding_space(&self) -> Result<Option<EmbeddingSpace>, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || s.active_embedding_space()).await?)
            }
            Self::Postgres(pg) => Ok(pg.active_embedding_space().await?),
        }
    }

    pub async fn put_embedding_space(&self, space: &EmbeddingSpace) -> Result<(), AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                let sp = space.clone();
                Ok(blocking_sqlite(move || s.put_embedding_space(&sp)).await?)
            }
            Self::Postgres(pg) => Ok(pg.put_embedding_space(space).await?),
        }
    }

    pub async fn set_embedding_space_state(
        &self,
        space_id: &str,
        state: EmbeddingSpaceState,
    ) -> Result<(), AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                let sid = space_id.to_owned();
                Ok(blocking_sqlite(move || s.set_embedding_space_state(&sid, state)).await?)
            }
            Self::Postgres(pg) => Ok(pg.set_embedding_space_state(space_id, state).await?),
        }
    }

    pub async fn list_unembedded_chunks(
        &self,
        space_id: &str,
        limit: usize,
    ) -> Result<Vec<ChunkToEmbed>, AppStoreError> {
        self.list_unembedded_chunks_filtered(space_id, limit, &[])
            .await
    }

    pub async fn list_unembedded_chunks_filtered(
        &self,
        space_id: &str,
        limit: usize,
        exclude_corpora: &[Corpus],
    ) -> Result<Vec<ChunkToEmbed>, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                let sid = space_id.to_owned();
                let excl = exclude_corpora.to_vec();
                Ok(
                    blocking_sqlite(move || s.list_unembedded_chunks_filtered(&sid, limit, &excl))
                        .await?,
                )
            }
            Self::Postgres(pg) => Ok(pg
                .list_unembedded_chunks_filtered(space_id, limit, exclude_corpora)
                .await?
                .into_iter()
                .map(|c| ChunkToEmbed {
                    chunk_id: c.chunk_id,
                    text: c.text,
                    title: c.title,
                })
                .collect()),
        }
    }

    pub async fn put_embedding_batch(
        &self,
        space_id: &str,
        items: Vec<EmbeddingBundleItem>,
    ) -> Result<(), AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                let sid = space_id.to_owned();
                Ok(blocking_sqlite(move || s.put_embedding_batch(&sid, &items)).await?)
            }
            Self::Postgres(pg) => Ok(pg.put_embedding_batch(space_id, &items).await?),
        }
    }

    pub async fn chunk_vector_count(&self, space_id: &str) -> Result<i64, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                let sid = space_id.to_owned();
                Ok(blocking_sqlite(move || s.chunk_vector_count(&sid)).await?)
            }
            Self::Postgres(pg) => Ok(pg.chunk_vector_count(space_id).await?),
        }
    }

    pub async fn chunk_sparse_term_count(&self, space_id: &str) -> Result<i64, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                let sid = space_id.to_owned();
                Ok(blocking_sqlite(move || s.chunk_sparse_term_count(&sid)).await?)
            }
            Self::Postgres(pg) => Ok(pg.chunk_sparse_term_count(space_id).await?),
        }
    }

    pub async fn search_vectors_for_date(
        &self,
        space_id: String,
        query: Vec<f32>,
        top_k: usize,
        facts_date: Option<NaiveDate>,
    ) -> Result<Vec<VectorSearchHit>, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || {
                    s.search_vectors_for_date(&space_id, &query, top_k, facts_date)
                })
                .await?)
            }
            Self::Postgres(pg) => Ok(pg
                .search_vectors_1024(&space_id, &query, top_k, facts_date)
                .await?
                .into_iter()
                .map(|h| VectorSearchHit {
                    chunk_id: h.chunk_id,
                    space_id: h.space_id,
                    cosine: h.cosine_similarity as f32,
                })
                .collect()),
        }
    }

    pub async fn search_sparse_for_date(
        &self,
        space_id: String,
        query_terms: Vec<(u32, f32)>,
        top_k: usize,
        facts_date: Option<NaiveDate>,
    ) -> Result<Vec<SparseSearchHit>, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || {
                    s.search_sparse_for_date(&space_id, &query_terms, top_k, facts_date)
                })
                .await?)
            }
            Self::Postgres(pg) => Ok(pg
                .search_sparse_for_date(&space_id, &query_terms, top_k, facts_date)
                .await?
                .into_iter()
                .map(|h| SparseSearchHit {
                    chunk_id: h.chunk_id,
                    space_id: h.space_id,
                    score: h.score,
                })
                .collect()),
        }
    }

    pub async fn graph_neighborhood(
        &self,
        seeds: Vec<String>,
        max_depth: u32,
        max_rows: usize,
        relation_allowlist: Option<Vec<String>>,
        evidence_kind: Option<String>,
        facts_date: Option<NaiveDate>,
    ) -> Result<GraphNeighborhood, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || {
                    s.graph_neighborhood(
                        &seeds,
                        max_depth,
                        max_rows,
                        relation_allowlist.as_deref(),
                        evidence_kind.as_deref(),
                        facts_date,
                    )
                })
                .await?)
            }
            Self::Postgres(pg) => {
                let n = pg
                    .graph_neighborhood_full(
                        &seeds,
                        max_depth,
                        max_rows,
                        relation_allowlist.as_deref(),
                        evidence_kind.as_deref(),
                        facts_date,
                    )
                    .await?;
                Ok(GraphNeighborhood {
                    seeds: n.seeds,
                    max_depth: n.max_depth,
                    truncated: n.truncated,
                    nodes: n.nodes,
                    edges: n
                        .edges
                        .into_iter()
                        .map(|e| GraphEdgeRow {
                            edge_id: e.edge_id,
                            source_entity_id: e.source_entity_id,
                            target_entity_id: e.target_entity_id,
                            relation_kind: e.relation_kind,
                            mention_id: e.mention_id,
                            evidence_kind: e.evidence_kind,
                            source_artifact_digest: e.source_artifact_digest,
                            resolver_version: e.resolver_version,
                            valid_from: e.valid_from,
                            valid_to: e.valid_to,
                            depth: e.depth,
                        })
                        .collect(),
                })
            }
        }
    }

    pub async fn list_review_items(
        &self,
        state: Option<ReviewItemState>,
        limit: usize,
    ) -> Result<Vec<ReviewItem>, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || s.list_review_items(state, limit)).await?)
            }
            Self::Postgres(pg) => Ok(pg.list_review_items(state, limit).await?),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn submit_review_event(
        &self,
        item_id: String,
        reviewer_id: String,
        action: frenchadmin_crossref::ReviewAction,
        corrected_target_id: Option<String>,
        corrected_relation_kind: Option<RelationKind>,
        reason: String,
        input_digest: String,
        idempotency_key: Option<String>,
    ) -> Result<ReviewEvent, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || {
                    s.submit_review_event(&SubmitReviewRequest {
                        item_id: &item_id,
                        reviewer_id: &reviewer_id,
                        action,
                        corrected_target_id: corrected_target_id.as_deref(),
                        corrected_relation_kind,
                        reason: &reason,
                        input_digest: &input_digest,
                        idempotency_key: idempotency_key.as_deref(),
                    })
                })
                .await?)
            }
            Self::Postgres(pg) => Ok(pg
                .submit_review_event(
                    &frenchadmin_store_postgres::extensions::PgSubmitReviewRequest {
                        item_id: &item_id,
                        reviewer_id: &reviewer_id,
                        action,
                        corrected_target_id: corrected_target_id.as_deref(),
                        corrected_relation_kind,
                        reason: &reason,
                        input_digest: &input_digest,
                        idempotency_key: idempotency_key.as_deref(),
                    },
                )
                .await?),
        }
    }

    pub async fn put_decision_record(&self, record: DecisionRecord) -> Result<(), AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || s.put_decision_record(&record)).await?)
            }
            Self::Postgres(pg) => Ok(pg.put_decision_record(&record).await?),
        }
    }

    pub async fn append_audit_event(
        &self,
        actor: &str,
        action: &str,
        object_ids: serde_json::Value,
        before_digest: Option<&str>,
        after_digest: Option<&str>,
    ) -> Result<String, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                let actor = actor.to_owned();
                let action = action.to_owned();
                let before = before_digest.map(str::to_owned);
                let after = after_digest.map(str::to_owned);
                Ok(blocking_sqlite(move || {
                    let ev = s.append_audit_event(
                        &actor,
                        &action,
                        object_ids,
                        before.as_deref(),
                        after.as_deref(),
                    )?;
                    Ok(ev.event_id)
                })
                .await?)
            }
            Self::Postgres(pg) => Ok(pg
                .append_audit_event(actor, action, object_ids, before_digest, after_digest)
                .await?),
        }
    }

    pub async fn get_decision_record(
        &self,
        decision_id: String,
    ) -> Result<Option<DecisionRecord>, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || s.get_decision_record(&decision_id)).await?)
            }
            Self::Postgres(pg) => Ok(pg.get_decision_record(&decision_id).await?),
        }
    }

    pub async fn list_document_source_ids(&self) -> Result<BTreeSet<String>, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || s.list_document_source_ids()).await?)
            }
            Self::Postgres(pg) => Ok(pg.list_document_source_ids().await?),
        }
    }

    pub async fn list_all_relation_edges(&self) -> Result<Vec<ExportedEdgeView>, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || s.list_all_relation_edges())
                    .await?
                    .into_iter()
                    .map(|e| ExportedEdgeView {
                        edge_id: e.edge_id,
                        source_id: e.source_id,
                        target_id: e.target_id,
                        relation_kind: e.relation_kind,
                        evidence_kind: e.evidence_kind,
                    })
                    .collect())
            }
            Self::Postgres(pg) => Ok(pg
                .list_all_relation_edges()
                .await?
                .into_iter()
                .map(|e| ExportedEdgeView {
                    edge_id: e.edge_id,
                    source_id: e.source_id,
                    target_id: e.target_id,
                    relation_kind: e.relation_kind,
                    evidence_kind: e.evidence_kind,
                })
                .collect()),
        }
    }

    pub async fn index_cross_references(
        &self,
        policy: frenchadmin_crossref::ResolutionPolicy,
    ) -> Result<CrossrefReportView, AppStoreError> {
        self.index_cross_references_incremental(policy, false).await
    }

    pub async fn index_cross_references_incremental(
        &self,
        policy: frenchadmin_crossref::ResolutionPolicy,
        incremental: bool,
    ) -> Result<CrossrefReportView, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                if incremental {
                    tracing::warn!(
                        "crossref-index --incremental is only supported on PostgreSQL; running full scan on SQLite"
                    );
                }
                let s = store.clone();
                let r = blocking_sqlite(move || s.index_cross_references(&policy)).await?;
                Ok(CrossrefReportView {
                    documents_scanned: r.documents_scanned,
                    catalog_entries: r.catalog_entries,
                    mentions_extracted: r.mentions_extracted,
                    mentions_resolved: r.mentions_resolved,
                    mentions_ambiguous: r.mentions_ambiguous,
                    mentions_unresolved: r.mentions_unresolved,
                    mentions_external: r.mentions_external,
                    route_counts: r.route_counts,
                    metadata_edges_written: r.metadata_edges_written,
                    mention_edges_written: r.mention_edges_written,
                    review_items_enqueued: r.review_items_enqueued,
                })
            }
            Self::Postgres(pg) => {
                let r = pg
                    .index_cross_references_incremental(&policy, incremental)
                    .await?;
                Ok(CrossrefReportView {
                    documents_scanned: r.documents_scanned,
                    catalog_entries: r.catalog_entries,
                    mentions_extracted: r.mentions_extracted,
                    mentions_resolved: r.mentions_resolved,
                    mentions_ambiguous: r.mentions_ambiguous,
                    mentions_unresolved: r.mentions_unresolved,
                    mentions_external: r.mentions_external,
                    route_counts: r.route_counts,
                    metadata_edges_written: r.metadata_edges_written,
                    mention_edges_written: r.mention_edges_written,
                    review_items_enqueued: r.review_items_enqueued,
                })
            }
        }
    }

    pub async fn put_pg_parsed(
        &self,
        source: &frenchadmin_domain::SourceArtifact,
        parsed: &ParsedDocument,
    ) -> Result<(), AppStoreError> {
        match self {
            Self::Postgres(pg) => {
                pg.put_source(source).await?;
                pg.put_parsed_document(parsed).await?;
                Ok(())
            }
            Self::Sqlite(_) => Err(AppStoreError::Join(
                "put_pg_parsed called on SQLite store".to_owned(),
            )),
        }
    }

    // ---- Practitioner expansion methods (#2, #3, #5, #11-#14) ----

    pub async fn incoming_citations(
        &self,
        target_entity_id: String,
        facts_date: Option<NaiveDate>,
        limit: usize,
    ) -> Result<Vec<frenchadmin_store_sqlite::practitioner::BacklinkRow>, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || {
                    s.incoming_citations(&target_entity_id, facts_date, limit)
                })
                .await?)
            }
            Self::Postgres(pg) => Ok(pg
                .incoming_citations(&target_entity_id, facts_date, limit)
                .await?
                .into_iter()
                .map(|r| frenchadmin_store_sqlite::practitioner::BacklinkRow {
                    edge_id: r.edge_id,
                    source_entity_id: r.source_entity_id,
                    source_corpus: r.source_corpus,
                    source_id: r.source_id,
                    source_title: r.source_title,
                    relation_kind: r.relation_kind,
                    evidence_kind: r.evidence_kind,
                    valid_from: r.valid_from,
                    valid_to: r.valid_to,
                })
                .collect()),
        }
    }

    pub async fn lookup_documents(
        &self,
        query: String,
        limit: usize,
    ) -> Result<Vec<frenchadmin_store_sqlite::practitioner::LookupMatch>, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || s.lookup_documents(&query, limit)).await?)
            }
            Self::Postgres(pg) => Ok(pg
                .lookup_documents(&query, limit)
                .await?
                .into_iter()
                .map(|r| frenchadmin_store_sqlite::practitioner::LookupMatch {
                    kind: r.kind,
                    corpus: r.corpus,
                    source_id: r.source_id,
                    title: r.title,
                    canonical_uri: r.canonical_uri,
                    opposable_l80a: r.opposable_l80a,
                })
                .collect()),
        }
    }

    pub async fn list_watchlists(
        &self,
    ) -> Result<Vec<frenchadmin_store_sqlite::practitioner::WatchlistEntry>, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || s.list_watchlists()).await?)
            }
            Self::Postgres(pg) => Ok(pg
                .list_watchlists()
                .await?
                .into_iter()
                .map(|r| frenchadmin_store_sqlite::practitioner::WatchlistEntry {
                    watch_id: r.watch_id,
                    kind: r.kind,
                    pattern: r.pattern,
                    label: r.label,
                    created_at: r.created_at,
                })
                .collect()),
        }
    }

    pub async fn add_watchlist(
        &self,
        kind: String,
        pattern: String,
        label: String,
    ) -> Result<frenchadmin_store_sqlite::practitioner::WatchlistEntry, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || s.add_watchlist(&kind, &pattern, &label)).await?)
            }
            Self::Postgres(pg) => {
                let r = pg.add_watchlist(&kind, &pattern, &label).await?;
                Ok(frenchadmin_store_sqlite::practitioner::WatchlistEntry {
                    watch_id: r.watch_id,
                    kind: r.kind,
                    pattern: r.pattern,
                    label: r.label,
                    created_at: r.created_at,
                })
            }
        }
    }

    pub async fn delete_watchlist(&self, watch_id: String) -> Result<bool, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || s.delete_watchlist(&watch_id)).await?)
            }
            Self::Postgres(pg) => Ok(pg.delete_watchlist(&watch_id).await?),
        }
    }

    pub async fn watch_diff(
        &self,
        since_run_id: Option<String>,
    ) -> Result<Vec<frenchadmin_store_sqlite::practitioner::WatchDiffItem>, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || s.watch_diff(since_run_id.as_deref())).await?)
            }
            Self::Postgres(pg) => Ok(pg
                .watch_diff(since_run_id.as_deref())
                .await?
                .into_iter()
                .map(|r| frenchadmin_store_sqlite::practitioner::WatchDiffItem {
                    watch_id: r.watch_id,
                    label: r.label,
                    pattern: r.pattern,
                    match_reason: r.match_reason,
                    corpus: r.corpus,
                    source_id: r.source_id,
                    title: r.title,
                    observed_at: r.observed_at,
                })
                .collect()),
        }
    }

    pub async fn put_ext_documents(
        &self,
        records: Vec<frenchadmin_parser::ExtDocumentRecord>,
    ) -> Result<usize, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || s.put_ext_documents(&records)).await?)
            }
            Self::Postgres(pg) => Ok(pg.put_ext_documents(&records).await?),
        }
    }

    pub async fn search_ext_documents(
        &self,
        query: String,
        corpus_filter: Option<frenchadmin_parser::ExtCorpus>,
        limit: usize,
    ) -> Result<Vec<frenchadmin_store_sqlite::practitioner::ExtSearchHit>, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(
                    blocking_sqlite(move || s.search_ext_documents(&query, corpus_filter, limit))
                        .await?,
                )
            }
            Self::Postgres(pg) => Ok(pg
                .search_ext_documents(&query, corpus_filter, limit)
                .await?
                .into_iter()
                .map(|r| frenchadmin_store_sqlite::practitioner::ExtSearchHit {
                    corpus: r.corpus,
                    source_id: r.source_id,
                    title: r.title,
                    snippet: r.snippet,
                    publication_date: r.publication_date,
                    valid_from: r.valid_from,
                    valid_to: r.valid_to,
                    canonical_uri: r.canonical_uri,
                    opposable_l80a: r.opposable_l80a,
                    license_id: r.license_id,
                    content_digest: r.content_digest,
                    metadata: r.metadata,
                })
                .collect()),
        }
    }

    pub async fn get_ext_document(
        &self,
        corpus: frenchadmin_parser::ExtCorpus,
        source_id: String,
    ) -> Result<Option<frenchadmin_store_sqlite::practitioner::ExtSearchHit>, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || s.get_ext_document(corpus, &source_id)).await?)
            }
            Self::Postgres(pg) => Ok(pg.get_ext_document(corpus, &source_id).await?.map(|r| {
                frenchadmin_store_sqlite::practitioner::ExtSearchHit {
                    corpus: r.corpus,
                    source_id: r.source_id,
                    title: r.title,
                    snippet: r.snippet,
                    publication_date: r.publication_date,
                    valid_from: r.valid_from,
                    valid_to: r.valid_to,
                    canonical_uri: r.canonical_uri,
                    opposable_l80a: r.opposable_l80a,
                    license_id: r.license_id,
                    content_digest: r.content_digest,
                    metadata: r.metadata,
                }
            })),
        }
    }

    pub async fn list_ext_counts(&self) -> Result<Vec<(String, i64)>, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || s.list_ext_counts()).await?)
            }
            Self::Postgres(pg) => Ok(pg.list_ext_counts().await?),
        }
    }

    pub async fn list_cabinet_notes(
        &self,
        entity_id: Option<String>,
    ) -> Result<Vec<frenchadmin_store_sqlite::practitioner::CabinetNote>, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || s.list_cabinet_notes(entity_id.as_deref())).await?)
            }
            Self::Postgres(pg) => Ok(pg
                .list_cabinet_notes(entity_id.as_deref())
                .await?
                .into_iter()
                .map(|r| frenchadmin_store_sqlite::practitioner::CabinetNote {
                    note_id: r.note_id,
                    entity_id: r.entity_id,
                    author: r.author,
                    body: r.body,
                    tags: r.tags,
                    created_at: r.created_at,
                    updated_at: r.updated_at,
                })
                .collect()),
        }
    }

    pub async fn add_cabinet_note(
        &self,
        entity_id: String,
        author: String,
        body: String,
        tags: Vec<String>,
    ) -> Result<frenchadmin_store_sqlite::practitioner::CabinetNote, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(
                    blocking_sqlite(move || s.add_cabinet_note(&entity_id, &author, &body, &tags))
                        .await?,
                )
            }
            Self::Postgres(pg) => {
                let r = pg
                    .add_cabinet_note(&entity_id, &author, &body, &tags)
                    .await?;
                Ok(frenchadmin_store_sqlite::practitioner::CabinetNote {
                    note_id: r.note_id,
                    entity_id: r.entity_id,
                    author: r.author,
                    body: r.body,
                    tags: r.tags,
                    created_at: r.created_at,
                    updated_at: r.updated_at,
                })
            }
        }
    }

    pub async fn delete_cabinet_note(&self, note_id: String) -> Result<bool, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || s.delete_cabinet_note(&note_id)).await?)
            }
            Self::Postgres(pg) => Ok(pg.delete_cabinet_note(&note_id).await?),
        }
    }

    // ---- Private client dossier workspaces (schema v6) ----

    pub async fn list_dossiers(
        &self,
    ) -> Result<Vec<frenchadmin_store_sqlite::dossiers::DossierRecord>, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || s.list_dossiers()).await?)
            }
            Self::Postgres(pg) => Ok(pg
                .list_dossiers()
                .await?
                .into_iter()
                .map(|r| frenchadmin_store_sqlite::dossiers::DossierRecord {
                    dossier_id: r.dossier_id,
                    title: r.title,
                    client_ref: r.client_ref,
                    facts_date: r.facts_date,
                    summary: r.summary,
                    created_by: r.created_by,
                    created_at: r.created_at,
                    updated_at: r.updated_at,
                })
                .collect()),
        }
    }

    pub async fn get_dossier(
        &self,
        dossier_id: String,
    ) -> Result<Option<frenchadmin_store_sqlite::dossiers::DossierDetail>, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || s.get_dossier(&dossier_id)).await?)
            }
            Self::Postgres(pg) => Ok(pg.get_dossier(&dossier_id).await?.map(|d| {
                frenchadmin_store_sqlite::dossiers::DossierDetail {
                    dossier: frenchadmin_store_sqlite::dossiers::DossierRecord {
                        dossier_id: d.dossier.dossier_id,
                        title: d.dossier.title,
                        client_ref: d.dossier.client_ref,
                        facts_date: d.dossier.facts_date,
                        summary: d.dossier.summary,
                        created_by: d.dossier.created_by,
                        created_at: d.dossier.created_at,
                        updated_at: d.dossier.updated_at,
                    },
                    items: d
                        .items
                        .into_iter()
                        .map(|i| frenchadmin_store_sqlite::dossiers::DossierItemRecord {
                            item_id: i.item_id,
                            dossier_id: i.dossier_id,
                            item_kind: i.item_kind,
                            corpus: i.corpus,
                            source_id: i.source_id,
                            pinned_version_id: i.pinned_version_id,
                            pinned_content_digest: i.pinned_content_digest,
                            payload_json: i.payload_json,
                            created_at: i.created_at,
                        })
                        .collect(),
                }
            })),
        }
    }

    pub async fn create_dossier(
        &self,
        input: frenchadmin_store_sqlite::dossiers::NewDossier,
    ) -> Result<frenchadmin_store_sqlite::dossiers::DossierRecord, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || s.create_dossier(&input)).await?)
            }
            Self::Postgres(pg) => {
                let r = pg
                    .create_dossier(
                        &input.title,
                        &input.client_ref,
                        input.facts_date,
                        &input.summary,
                        &input.created_by,
                    )
                    .await?;
                Ok(frenchadmin_store_sqlite::dossiers::DossierRecord {
                    dossier_id: r.dossier_id,
                    title: r.title,
                    client_ref: r.client_ref,
                    facts_date: r.facts_date,
                    summary: r.summary,
                    created_by: r.created_by,
                    created_at: r.created_at,
                    updated_at: r.updated_at,
                })
            }
        }
    }

    pub async fn update_dossier(
        &self,
        dossier_id: String,
        patch: frenchadmin_store_sqlite::dossiers::UpdateDossier,
    ) -> Result<Option<frenchadmin_store_sqlite::dossiers::DossierRecord>, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || s.update_dossier(&dossier_id, &patch)).await?)
            }
            Self::Postgres(pg) => Ok(pg
                .update_dossier(
                    &dossier_id,
                    patch.title.as_deref(),
                    patch.client_ref.as_deref(),
                    patch.facts_date,
                    patch.summary.as_deref(),
                )
                .await?
                .map(|r| frenchadmin_store_sqlite::dossiers::DossierRecord {
                    dossier_id: r.dossier_id,
                    title: r.title,
                    client_ref: r.client_ref,
                    facts_date: r.facts_date,
                    summary: r.summary,
                    created_by: r.created_by,
                    created_at: r.created_at,
                    updated_at: r.updated_at,
                })),
        }
    }

    pub async fn delete_dossier(&self, dossier_id: String) -> Result<bool, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || s.delete_dossier(&dossier_id)).await?)
            }
            Self::Postgres(pg) => Ok(pg.delete_dossier(&dossier_id).await?),
        }
    }

    pub async fn add_dossier_item(
        &self,
        dossier_id: String,
        item: frenchadmin_store_sqlite::dossiers::NewDossierItem,
    ) -> Result<frenchadmin_store_sqlite::dossiers::DossierItemRecord, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || s.add_dossier_item(&dossier_id, &item)).await?)
            }
            Self::Postgres(pg) => {
                let r = pg
                    .add_dossier_item(
                        &dossier_id,
                        &item.item_kind,
                        item.corpus.as_deref(),
                        item.source_id.as_deref(),
                        item.pinned_version_id.as_deref(),
                        item.pinned_content_digest.as_deref(),
                        &item.payload_json,
                    )
                    .await?;
                Ok(frenchadmin_store_sqlite::dossiers::DossierItemRecord {
                    item_id: r.item_id,
                    dossier_id: r.dossier_id,
                    item_kind: r.item_kind,
                    corpus: r.corpus,
                    source_id: r.source_id,
                    pinned_version_id: r.pinned_version_id,
                    pinned_content_digest: r.pinned_content_digest,
                    payload_json: r.payload_json,
                    created_at: r.created_at,
                })
            }
        }
    }

    pub async fn delete_dossier_item(
        &self,
        dossier_id: String,
        item_id: String,
    ) -> Result<bool, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || s.delete_dossier_item(&dossier_id, &item_id)).await?)
            }
            Self::Postgres(pg) => Ok(pg.delete_dossier_item(&dossier_id, &item_id).await?),
        }
    }

    pub async fn dossier_drift(
        &self,
        dossier_id: String,
    ) -> Result<Vec<frenchadmin_store_sqlite::dossiers::DossierDriftItem>, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || s.dossier_drift(&dossier_id)).await?)
            }
            Self::Postgres(pg) => Ok(pg
                .dossier_drift(&dossier_id)
                .await?
                .into_iter()
                .map(|r| frenchadmin_store_sqlite::dossiers::DossierDriftItem {
                    item_id: r.item_id,
                    corpus: r.corpus,
                    source_id: r.source_id,
                    pinned_version_id: r.pinned_version_id,
                    latest_version_id: r.latest_version_id,
                    pinned_content_digest: r.pinned_content_digest,
                    latest_content_digest: r.latest_content_digest,
                    latest_status: r.latest_status,
                    drift_kind: r.drift_kind,
                })
                .collect()),
        }
    }

    pub async fn dossiers_referencing_document(
        &self,
        corpus: String,
        source_id: String,
    ) -> Result<Vec<(String, String)>, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(
                    blocking_sqlite(move || s.dossiers_referencing_document(&corpus, &source_id))
                        .await?,
                )
            }
            Self::Postgres(pg) => Ok(pg
                .dossiers_referencing_document(&corpus, &source_id)
                .await?),
        }
    }

    pub async fn corpus_health_report(
        &self,
    ) -> Result<frenchadmin_store_sqlite::practitioner::CorpusHealthReport, AppStoreError> {
        match self {
            Self::Sqlite(store) => {
                let s = store.clone();
                Ok(blocking_sqlite(move || s.corpus_health_report()).await?)
            }
            Self::Postgres(pg) => {
                let r = pg.corpus_health_report().await?;
                Ok(frenchadmin_store_sqlite::practitioner::CorpusHealthReport {
                    retrieval_mode: r.retrieval_mode,
                    active_embedding_space: r.active_embedding_space,
                    total_chunks: r.total_chunks,
                    embedded_chunks: r.embedded_chunks,
                    embedding_coverage_pct: r.embedding_coverage_pct,
                    corpora: r
                        .corpora
                        .into_iter()
                        .map(
                            |c| frenchadmin_store_sqlite::practitioner::CorpusHealthRow {
                                corpus: c.corpus,
                                documents: c.documents,
                                latest_publication_date: c.latest_publication_date,
                                latest_ingest_at: c.latest_ingest_at,
                                days_since_latest_ingest: c.days_since_latest_ingest,
                                missing_valid_from_pct: c.missing_valid_from_pct,
                            },
                        )
                        .collect(),
                    supplementary_counts: r.supplementary_counts,
                    crossref: frenchadmin_store_sqlite::practitioner::CrossrefHealthSummary {
                        resolved: r.crossref.resolved,
                        ambiguous: r.crossref.ambiguous,
                        external: r.crossref.external,
                        unresolved: r.crossref.unresolved,
                    },
                })
            }
        }
    }
}

fn pg_ingest_run_to_sqlite(r: frenchadmin_store_postgres::extensions::PgIngestRun) -> IngestRun {
    IngestRun {
        run_id: r.run_id,
        corpus: r.corpus,
        started_at: r.started_at,
        finished_at: r.finished_at,
        state: r.state,
        fingerprint: r.fingerprint,
        documents: r.documents,
        versions: r.versions,
        units: r.units,
        chunks: r.chunks,
    }
}

fn pg_hit_to_record(h: frenchadmin_store_postgres::extensions::PgSearchHitFull) -> SearchHitRecord {
    let app = match h.applicability {
        frenchadmin_store_postgres::extensions::PgSearchApplicability::NotFiltered => {
            SearchApplicability::NotFiltered
        }
        frenchadmin_store_postgres::extensions::PgSearchApplicability::Applicable => {
            SearchApplicability::Applicable
        }
        frenchadmin_store_postgres::extensions::PgSearchApplicability::Unknown => {
            SearchApplicability::Unknown
        }
    };
    SearchHitRecord {
        chunk: h.chunk,
        unit: h.unit,
        version: h.version,
        document: h.document,
        score: h.score,
        applicability: app,
    }
}

async fn blocking_sqlite<T, F>(f: F) -> Result<T, AppStoreError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, StoreError> + Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| AppStoreError::Join(e.to_string()))?
        .map_err(AppStoreError::from)
}
