//! M3–M6 SQLite store extensions: cross-reference mentions, relation graph
//! recursive CTE traversal, append-only human review queue, embedding spaces
//! with filtered-first exact cosine search, public-ingest decision records,
//! and audit logging.

use chrono::{NaiveDate, Utc};
use frenchadmin_crossref::{
    Mention, RelationEdge, RelationKind, ResolutionStatus, ReviewAction, ReviewEvent, ReviewItem,
    ReviewItemKind, ReviewItemState,
};
use frenchadmin_decider::{CacheScope, DecisionRecord, DecisionTask};
use frenchadmin_domain::{Applicability, applicability};
use frenchadmin_retrieval::{
    EmbeddingSpace, EmbeddingSpaceState, cosine_similarity, decode_f32_le, encode_f32_le,
    validate_dense_vector,
};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    SearchApplicability, SearchHitRecord, SqliteStore, StoreError, query_chunk_by_id,
    query_document_by_id, query_unit, query_version_by_unit,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphEdgeRow {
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
pub struct GraphNeighborhood {
    pub seeds: Vec<String>,
    pub max_depth: u32,
    pub truncated: bool,
    pub nodes: Vec<String>,
    pub edges: Vec<GraphEdgeRow>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VectorSearchHit {
    pub chunk_id: String,
    pub space_id: String,
    pub cosine: f32,
}

pub type EmbeddingBundleItem = (String, Vec<f32>, Vec<(u32, f32)>);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SparseSearchHit {
    pub chunk_id: String,
    pub space_id: String,
    pub score: f64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkToEmbed {
    pub chunk_id: String,
    pub text: String,
    pub title: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditEvent {
    pub event_id: String,
    pub actor: String,
    pub action: String,
    pub object_ids: serde_json::Value,
    pub before_digest: Option<String>,
    pub after_digest: Option<String>,
    pub created_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubmitReviewRequest<'a> {
    pub item_id: &'a str,
    pub reviewer_id: &'a str,
    pub action: ReviewAction,
    pub corrected_target_id: Option<&'a str>,
    pub corrected_relation_kind: Option<RelationKind>,
    pub reason: &'a str,
    pub input_digest: &'a str,
    pub idempotency_key: Option<&'a str>,
}

impl SqliteStore {
    /// Persist an extracted mention tied to an immutable `text_unit`.
    #[allow(clippy::too_many_arguments)]
    pub fn put_mention(
        &self,
        mention: &Mention,
        status: ResolutionStatus,
        target_document_id: Option<&str>,
        target_version_id: Option<&str>,
        score: Option<f64>,
        score_kind: Option<&str>,
        decision_record_id: Option<&str>,
    ) -> Result<(), StoreError> {
        let unit_id = mention
            .source_unit_id
            .ok_or_else(|| StoreError::InvalidRecord {
                entity: "reference_mention",
                id: mention.mention_id.to_string(),
                reason: "source_unit_id is required".to_owned(),
            })?;
        let expr_json = serde_json::to_string(&mention.expression)?;
        let parse_status = match mention.parse_status {
            frenchadmin_crossref::ParseStatus::Ok => "ok",
            frenchadmin_crossref::ParseStatus::Partial => "partial",
            frenchadmin_crossref::ParseStatus::Unparseable => "unparseable",
        };
        self.with_tx(|tx| {
            tx.execute(
                "INSERT INTO reference_mention(
                    mention_id, source_unit_id, start_byte, end_byte, raw_surface,
                    normalized_surface, expression_json, parse_status, resolver_version,
                    resolution_status, target_document_id, target_version_id,
                    score, score_kind, decision_record_id, source_date
                ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)
                ON CONFLICT(mention_id) DO UPDATE SET
                    resolution_status = excluded.resolution_status,
                    target_document_id = excluded.target_document_id,
                    target_version_id = excluded.target_version_id,
                    score = excluded.score,
                    score_kind = excluded.score_kind,
                    decision_record_id = excluded.decision_record_id",
                params![
                    mention.mention_id.to_string(),
                    unit_id.to_string(),
                    mention.span.start as i64,
                    mention.span.end as i64,
                    mention.raw_surface,
                    mention.normalized_surface,
                    expr_json,
                    parse_status,
                    mention.resolver_version,
                    status.as_str(),
                    target_document_id,
                    target_version_id,
                    score,
                    score_kind,
                    decision_record_id,
                    mention.source_date.map(|d| d.to_string()),
                ],
            )?;
            Ok(())
        })
    }

    /// Insert a typed relation edge idempotently.
    pub fn put_relation_edge(&self, edge: &RelationEdge) -> Result<(), StoreError> {
        self.with_tx(|tx| {
            tx.execute(
                "INSERT OR IGNORE INTO relation_edge(
                    edge_id, source_entity_id, target_entity_id, relation_kind,
                    mention_id, evidence_kind, source_artifact_digest, resolver_version,
                    reviewed_by, reviewed_at, valid_from, valid_to
                ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
                params![
                    edge.edge_id,
                    edge.source_entity_id,
                    edge.target_entity_id,
                    edge.relation_kind.as_str(),
                    edge.mention_id.map(|m| m.to_string()),
                    edge.evidence_kind,
                    edge.source_artifact_digest.to_hex(),
                    edge.resolver_version,
                    edge.reviewed_by,
                    edge.reviewed_at,
                    edge.valid_from.map(|d| d.to_string()),
                    edge.valid_to.map(|d| d.to_string()),
                ],
            )?;
            Ok(())
        })
    }

    /// Multi-hop neighborhood expansion via recursive CTE with hop cap, row cap,
    /// optional relation allowlist, evidence_kind filter, and facts_date filter.
    pub fn graph_neighborhood(
        &self,
        seeds: &[String],
        max_depth: u32,
        max_rows: usize,
        relation_allowlist: Option<&[String]>,
        evidence_kind: Option<&str>,
        facts_date: Option<NaiveDate>,
    ) -> Result<GraphNeighborhood, StoreError> {
        let capped_depth = max_depth.clamp(1, 4);
        let capped_rows = max_rows.clamp(1, 500);
        if seeds.is_empty() {
            return Ok(GraphNeighborhood {
                seeds: Vec::new(),
                max_depth: capped_depth,
                truncated: false,
                nodes: Vec::new(),
                edges: Vec::new(),
            });
        }
        let date_str = facts_date.map(|d| d.to_string());
        self.with_conn(|conn| {
            let mut visited_edges = Vec::new();
            let mut node_set = std::collections::BTreeSet::new();
            for s in seeds {
                node_set.insert(s.clone());
            }
            let placeholders = seeds.iter().map(|_| "?").collect::<Vec<_>>().join(",");
            let sql = format!(
                "WITH RECURSIVE walk(edge_id, src, dst, rkind, mid, ev, dig, rver, vf, vt, depth) AS (
                    SELECT edge_id, source_entity_id, target_entity_id, relation_kind,
                           mention_id, evidence_kind, source_artifact_digest, resolver_version,
                           valid_from, valid_to, 1
                    FROM relation_edge
                    WHERE source_entity_id IN ({placeholders}) OR target_entity_id IN ({placeholders})
                  UNION ALL
                    SELECT e.edge_id, e.source_entity_id, e.target_entity_id, e.relation_kind,
                           e.mention_id, e.evidence_kind, e.source_artifact_digest, e.resolver_version,
                           e.valid_from, e.valid_to, w.depth + 1
                    FROM relation_edge e
                    JOIN walk w ON (e.source_entity_id = w.dst OR e.target_entity_id = w.dst
                                 OR e.source_entity_id = w.src OR e.target_entity_id = w.src)
                    WHERE w.depth < ? AND e.edge_id <> w.edge_id
                )
                SELECT edge_id, src, dst, rkind, mid, ev, dig, rver, vf, vt, MIN(depth) AS depth
                FROM walk
                GROUP BY edge_id
                ORDER BY depth ASC, edge_id ASC
                LIMIT ?"
            );
            let mut stmt = conn.prepare(&sql)?;
            let mut bind: Vec<rusqlite::types::Value> = Vec::with_capacity(seeds.len() * 2 + 2);
            for s in seeds {
                bind.push(rusqlite::types::Value::Text(s.clone()));
            }
            for s in seeds {
                bind.push(rusqlite::types::Value::Text(s.clone()));
            }
            bind.push(rusqlite::types::Value::Integer(i64::from(capped_depth)));
            bind.push(rusqlite::types::Value::Integer((capped_rows + 1) as i64));

            let mut rows = stmt.query(rusqlite::params_from_iter(bind))?;
            let mut truncated = false;
            while let Some(row) = rows.next()? {
                let rkind: String = row.get(3)?;
                let ev: String = row.get(5)?;
                let vf: Option<String> = row.get(8)?;
                let vt: Option<String> = row.get(9)?;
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
                if let Some(ref d) = date_str {
                    if let Some(ref from) = vf
                        && d < from
                    {
                        continue;
                    }
                    if let Some(ref to) = vt
                        && d >= to
                    {
                        continue;
                    }
                }
                if visited_edges.len() >= capped_rows {
                    truncated = true;
                    break;
                }
                let src: String = row.get(1)?;
                let dst: String = row.get(2)?;
                node_set.insert(src.clone());
                node_set.insert(dst.clone());
                visited_edges.push(GraphEdgeRow {
                    edge_id: row.get(0)?,
                    source_entity_id: src,
                    target_entity_id: dst,
                    relation_kind: rkind,
                    mention_id: row.get(4)?,
                    evidence_kind: ev,
                    source_artifact_digest: row.get(6)?,
                    resolver_version: row.get(7)?,
                    valid_from: vf,
                    valid_to: vt,
                    depth: row.get::<_, i64>(10)? as u32,
                });
            }
            Ok(GraphNeighborhood {
                seeds: seeds.to_vec(),
                max_depth: capped_depth,
                truncated,
                nodes: node_set.into_iter().collect(),
                edges: visited_edges,
            })
        })
    }

    /// Enqueue a public-corpus human review item.
    pub fn put_review_item(&self, item: &ReviewItem) -> Result<(), StoreError> {
        self.with_tx(|tx| {
            tx.execute(
                "INSERT OR IGNORE INTO review_item(
                    item_id, item_kind, mention_id, state, priority,
                    input_digest, created_at, claimed_by, claimed_at
                ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![
                    item.item_id,
                    item.item_kind.as_str(),
                    item.mention_id.to_string(),
                    item.state.as_str(),
                    item.priority,
                    item.input_digest,
                    item.created_at,
                    item.claimed_by,
                    item.claimed_at,
                ],
            )?;
            Ok(())
        })
    }

    /// List public-corpus review items filtered by state/kind.
    pub fn list_review_items(
        &self,
        state: Option<ReviewItemState>,
        limit: usize,
    ) -> Result<Vec<ReviewItem>, StoreError> {
        let cap = limit.clamp(1, 200) as i64;
        self.with_conn(|conn| {
            let (sql, bind): (&str, Vec<rusqlite::types::Value>) = match state {
                Some(s) => (
                    "SELECT item_id, item_kind, mention_id, state, priority, input_digest, created_at, claimed_by, claimed_at
                     FROM review_item WHERE state = ?1 ORDER BY priority DESC, created_at ASC LIMIT ?2",
                    vec![
                        rusqlite::types::Value::Text(s.as_str().to_owned()),
                        rusqlite::types::Value::Integer(cap),
                    ],
                ),
                None => (
                    "SELECT item_id, item_kind, mention_id, state, priority, input_digest, created_at, claimed_by, claimed_at
                     FROM review_item ORDER BY priority DESC, created_at ASC LIMIT ?1",
                    vec![rusqlite::types::Value::Integer(cap)],
                ),
            };
            let mut stmt = conn.prepare(sql)?;
            let mut rows = stmt.query(rusqlite::params_from_iter(bind))?;
            let mut out = Vec::new();
            while let Some(row) = rows.next()? {
                let kind_str: String = row.get(1)?;
                let state_str: String = row.get(3)?;
                let mid_str: String = row.get(2)?;
                let kind = match kind_str.as_str() {
                    "target_resolution" => ReviewItemKind::TargetResolution,
                    _ => ReviewItemKind::RelationClassification,
                };
                let state = match state_str.as_str() {
                    "pending" => ReviewItemState::Pending,
                    "claimed" => ReviewItemState::Claimed,
                    "resolved" => ReviewItemState::Resolved,
                    _ => ReviewItemState::Deferred,
                };
                let mention_uuid = Uuid::parse_str(&mid_str).map_err(|_| {
                    StoreError::InvalidMetadata(format!("invalid mention_id {mid_str:?}"))
                })?;
                out.push(ReviewItem {
                    item_id: row.get(0)?,
                    item_kind: kind,
                    mention_id: frenchadmin_crossref::MentionId(mention_uuid),
                    state,
                    priority: row.get(4)?,
                    input_digest: row.get(5)?,
                    created_at: row.get(6)?,
                    claimed_by: row.get(7)?,
                    claimed_at: row.get(8)?,
                });
            }
            Ok(out)
        })
    }

    /// Append an immutable `review_event` and project the updated state onto
    /// `review_item` (and `reference_mention` when accepted/corrected).
    /// Idempotent when `idempotency_key` matches a prior event.
    pub fn submit_review_event(
        &self,
        req: &SubmitReviewRequest<'_>,
    ) -> Result<ReviewEvent, StoreError> {
        self.with_tx(|tx| {
            if let Some(key) = req.idempotency_key
                && let Some(existing) = tx
                    .query_row(
                        "SELECT event_id, item_id, reviewer_id, action, corrected_target_id,
                                corrected_relation_kind, reason, input_digest, created_at
                         FROM review_event WHERE idempotency_key = ?1",
                        params![key],
                        |row| {
                            let action_s: String = row.get(3)?;
                            let rel_s: Option<String> = row.get(5)?;
                            Ok((
                                row.get::<_, String>(0)?,
                                row.get::<_, String>(1)?,
                                row.get::<_, String>(2)?,
                                action_s,
                                row.get::<_, Option<String>>(4)?,
                                rel_s,
                                row.get::<_, String>(6)?,
                                row.get::<_, String>(7)?,
                                row.get::<_, String>(8)?,
                            ))
                        },
                    )
                    .optional()?
            {
                return Ok(ReviewEvent {
                    event_id: existing.0,
                    item_id: existing.1,
                    reviewer_id: existing.2,
                    action: parse_review_action(&existing.3),
                    corrected_target_id: existing.4,
                    corrected_relation_kind: existing.5.and_then(|s| s.parse().ok()),
                    reason: existing.6,
                    input_digest: existing.7,
                    created_at: existing.8,
                });
            }

            let mention_id: Option<String> = tx
                .query_row(
                    "SELECT mention_id FROM review_item WHERE item_id = ?1",
                    params![req.item_id],
                    |r| r.get(0),
                )
                .optional()?;
            let mention_id = mention_id.ok_or(StoreError::NotFound)?;

            let event_id = Uuid::new_v4().to_string();
            let now = Utc::now().to_rfc3339();
            tx.execute(
                "INSERT INTO review_event(
                    event_id, item_id, reviewer_id, action, corrected_target_id,
                    corrected_relation_kind, reason, input_digest, idempotency_key, created_at
                ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                params![
                    event_id,
                    req.item_id,
                    req.reviewer_id,
                    req.action.as_str(),
                    req.corrected_target_id,
                    req.corrected_relation_kind.map(|r| r.as_str()),
                    req.reason,
                    req.input_digest,
                    req.idempotency_key,
                    now,
                ],
            )?;

            let new_state = match req.action {
                ReviewAction::Defer => ReviewItemState::Deferred,
                ReviewAction::Accept | ReviewAction::Reject | ReviewAction::Correct => {
                    ReviewItemState::Resolved
                }
            };
            tx.execute(
                "UPDATE review_item SET state = ?1 WHERE item_id = ?2",
                params![new_state.as_str(), req.item_id],
            )?;

            if matches!(req.action, ReviewAction::Accept | ReviewAction::Correct) {
                tx.execute(
                    "UPDATE reference_mention
                     SET resolution_status = 'reviewed',
                         target_document_id = COALESCE(?1, target_document_id)
                     WHERE mention_id = ?2",
                    params![req.corrected_target_id, mention_id],
                )?;
            }

            Ok(ReviewEvent {
                event_id,
                item_id: req.item_id.to_owned(),
                reviewer_id: req.reviewer_id.to_owned(),
                action: req.action,
                corrected_target_id: req.corrected_target_id.map(str::to_owned),
                corrected_relation_kind: req.corrected_relation_kind,
                reason: req.reason.to_owned(),
                input_digest: req.input_digest.to_owned(),
                created_at: now,
            })
        })
    }

    /// Persist a public-ingest decision record for inspection.
    pub fn put_decision_record(&self, record: &DecisionRecord) -> Result<(), StoreError> {
        if record.cache_scope != CacheScope::PublicIngest {
            return Err(StoreError::InvalidRecord {
                entity: "decision_record",
                id: record.decision_id.clone(),
                reason: "only public_ingest decision records may be persisted".to_owned(),
            });
        }
        self.with_tx(|tx| {
            tx.execute(
                "INSERT OR REPLACE INTO decision_record(
                    decision_id, task, backend_id, backend_version, protocol_version,
                    input_digest, candidate_digest, result_json, outcome, abstain_reason,
                    threshold, calibration_id, policy_version, created_at, duration_ms, cache_scope
                ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)",
                params![
                    record.decision_id,
                    record.task.as_str(),
                    record.backend_id,
                    record.backend_version,
                    record.protocol_version,
                    record.input_digest,
                    record.candidate_digest,
                    serde_json::to_string(&record.result_json)?,
                    record.outcome,
                    record.abstain_reason,
                    record.threshold.map(f64::from),
                    record.calibration_id,
                    record.policy_version,
                    record.created_at,
                    record.duration_ms as i64,
                    record.cache_scope.as_str(),
                ],
            )?;
            Ok(())
        })
    }

    pub fn get_decision_record(
        &self,
        decision_id: &str,
    ) -> Result<Option<DecisionRecord>, StoreError> {
        self.with_conn(|conn| {
            conn.query_row(
                "SELECT decision_id, task, backend_id, backend_version, protocol_version,
                        input_digest, candidate_digest, result_json, outcome, abstain_reason,
                        threshold, calibration_id, policy_version, created_at, duration_ms, cache_scope
                 FROM decision_record WHERE decision_id = ?1",
                params![decision_id],
                |row| {
                    let task_s: String = row.get(1)?;
                    let res_s: String = row.get(7)?;
                    let thr: Option<f64> = row.get(10)?;
                    let scope_s: String = row.get(15)?;
                    Ok((
                        row.get::<_, String>(0)?,
                        task_s,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, String>(6)?,
                        res_s,
                        row.get::<_, String>(8)?,
                        row.get::<_, Option<String>>(9)?,
                        thr,
                        row.get::<_, Option<String>>(11)?,
                        row.get::<_, String>(12)?,
                        row.get::<_, String>(13)?,
                        row.get::<_, i64>(14)?,
                        scope_s,
                    ))
                },
            )
            .optional()?
            .map(|r| {
                let task = match r.1.as_str() {
                    "target_resolution" => DecisionTask::TargetResolution,
                    "relation_kind" => DecisionTask::RelationKind,
                    "domain_route" => DecisionTask::DomainRoute,
                    "answer_sufficiency" => DecisionTask::AnswerSufficiency,
                    _ => DecisionTask::HumanReviewPriority,
                };
                let cache_scope = match r.15.as_str() {
                    "public_ingest" => CacheScope::PublicIngest,
                    "local_ephemeral" => CacheScope::LocalEphemeral,
                    _ => CacheScope::Disabled,
                };
                Ok(DecisionRecord {
                    decision_id: r.0,
                    task,
                    backend_id: r.2,
                    backend_version: r.3,
                    protocol_version: r.4,
                    input_digest: r.5,
                    candidate_digest: r.6,
                    result_json: serde_json::from_str(&r.7)?,
                    outcome: r.8,
                    abstain_reason: r.9,
                    threshold: r.10.map(|v| v as f32),
                    calibration_id: r.11,
                    policy_version: r.12,
                    created_at: r.13,
                    duration_ms: r.14 as u64,
                    cache_scope,
                })
            })
            .transpose()
        })
    }

    /// Register an embedding space isolated by model, revision, digests, and chunker version.
    pub fn put_embedding_space(&self, space: &EmbeddingSpace) -> Result<(), StoreError> {
        self.with_tx(|tx| {
            tx.execute(
                "INSERT INTO embedding_space(
                    space_id, model_name, model_revision, model_sha256, tokenizer_sha256,
                    runtime, runtime_version, dimensions, normalized, metric,
                    chunker_version, input_template_version, state
                ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)
                ON CONFLICT(space_id) DO UPDATE SET state = excluded.state",
                params![
                    space.space_id,
                    space.model_name,
                    space.model_revision,
                    space.model_sha256,
                    space.tokenizer_sha256,
                    space.runtime,
                    space.runtime_version,
                    space.dimensions as i64,
                    i64::from(space.normalized),
                    space.metric,
                    space.chunker_version,
                    space.input_template_version,
                    space.state.as_str(),
                ],
            )?;
            Ok(())
        })
    }

    pub fn list_embedding_spaces(&self) -> Result<Vec<EmbeddingSpace>, StoreError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT space_id, model_name, model_revision, model_sha256, tokenizer_sha256,
                        runtime, runtime_version, dimensions, normalized, metric,
                        chunker_version, input_template_version, state
                 FROM embedding_space ORDER BY space_id",
            )?;
            let mut rows = stmt.query([])?;
            let mut out = Vec::new();
            while let Some(row) = rows.next()? {
                let state_s: String = row.get(12)?;
                let state = match state_s.as_str() {
                    "building" => EmbeddingSpaceState::Building,
                    "validated" => EmbeddingSpaceState::Validated,
                    "active" => EmbeddingSpaceState::Active,
                    _ => EmbeddingSpaceState::Retired,
                };
                out.push(EmbeddingSpace {
                    space_id: row.get(0)?,
                    model_name: row.get(1)?,
                    model_revision: row.get(2)?,
                    model_sha256: row.get(3)?,
                    tokenizer_sha256: row.get(4)?,
                    runtime: row.get(5)?,
                    runtime_version: row.get(6)?,
                    dimensions: row.get::<_, i64>(7)? as usize,
                    normalized: row.get::<_, i64>(8)? != 0,
                    metric: row.get(9)?,
                    chunker_version: row.get(10)?,
                    input_template_version: row.get(11)?,
                    state,
                });
            }
            Ok(out)
        })
    }

    /// Store a validated dense vector inside an isolated `embedding_space`.
    pub fn put_chunk_vector(
        &self,
        chunk_id: &str,
        space_id: &str,
        vector: &[f32],
    ) -> Result<(), StoreError> {
        let dims: Option<i64> = self.with_conn(|conn| {
            conn.query_row(
                "SELECT dimensions FROM embedding_space WHERE space_id = ?1",
                params![space_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(Into::into)
        })?;
        let dims = dims.ok_or(StoreError::NotFound)? as usize;
        validate_dense_vector(vector, dims).map_err(|e| StoreError::InvalidRecord {
            entity: "chunk_vector",
            id: chunk_id.to_owned(),
            reason: e.to_string(),
        })?;
        let blob = encode_f32_le(vector);
        self.with_tx(|tx| {
            tx.execute(
                "INSERT INTO chunk_vector(chunk_id, space_id, embedding_le)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(chunk_id, space_id) DO UPDATE SET embedding_le = excluded.embedding_le",
                params![chunk_id, space_id, blob],
            )?;
            Ok(())
        })
    }

    /// Transition an embedding space state. Activating a space retires any other
    /// currently active space in the same transaction so queries never mix spaces.
    pub fn set_embedding_space_state(
        &self,
        space_id: &str,
        state: EmbeddingSpaceState,
    ) -> Result<(), StoreError> {
        self.with_tx(|tx| {
            let exists: Option<String> = tx
                .query_row(
                    "SELECT space_id FROM embedding_space WHERE space_id = ?1",
                    params![space_id],
                    |r| r.get(0),
                )
                .optional()?;
            if exists.is_none() {
                return Err(StoreError::NotFound);
            }
            if state == EmbeddingSpaceState::Active {
                tx.execute(
                    "UPDATE embedding_space SET state = 'retired'
                     WHERE state = 'active' AND space_id <> ?1",
                    params![space_id],
                )?;
            }
            tx.execute(
                "UPDATE embedding_space SET state = ?1 WHERE space_id = ?2",
                params![state.as_str(), space_id],
            )?;
            Ok(())
        })
    }

    /// Return the single currently active embedding space, if any.
    pub fn active_embedding_space(&self) -> Result<Option<EmbeddingSpace>, StoreError> {
        Ok(self
            .list_embedding_spaces()?
            .into_iter()
            .find(|s| s.state == EmbeddingSpaceState::Active))
    }

    /// List chunks not yet embedded in `space_id` (resumable batch embedding).
    pub fn list_unembedded_chunks(
        &self,
        space_id: &str,
        limit: usize,
    ) -> Result<Vec<ChunkToEmbed>, StoreError> {
        self.list_unembedded_chunks_filtered(space_id, limit, &[])
    }

    pub fn list_unembedded_chunks_filtered(
        &self,
        space_id: &str,
        limit: usize,
        exclude_corpora: &[frenchadmin_domain::Corpus],
    ) -> Result<Vec<ChunkToEmbed>, StoreError> {
        let cap = limit.clamp(1, 10_000) as i64;
        let mut sql_params: Vec<rusqlite::types::Value> = vec![
            rusqlite::types::Value::Text(space_id.to_owned()),
            rusqlite::types::Value::Integer(cap),
        ];
        let corpus_clause = if exclude_corpora.is_empty() {
            String::new()
        } else {
            let placeholders = exclude_corpora
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    sql_params.push(rusqlite::types::Value::Text(c.as_str().to_owned()));
                    format!("?{}", i + 3)
                })
                .collect::<Vec<_>>()
                .join(",");
            format!(" AND d.corpus NOT IN ({placeholders})")
        };
        let sql = format!(
            "SELECT c.chunk_pk, c.text, d.title
             FROM chunk c
             JOIN text_unit u ON u.unit_pk = c.unit_pk
             JOIN legal_document d ON d.document_pk = u.document_pk
             WHERE NOT EXISTS (
                 SELECT 1 FROM chunk_vector cv
                 WHERE cv.chunk_id = c.chunk_pk AND cv.space_id = ?1
             ){corpus_clause}
             ORDER BY c.chunk_pk ASC
             LIMIT ?2"
        );
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(sql_params.iter()), |row| {
                Ok(ChunkToEmbed {
                    chunk_id: row.get(0)?,
                    text: row.get(1)?,
                    title: row.get(2)?,
                })
            })?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
    }

    /// Store both dense and sparse representations for a batch of chunks inside
    /// a single transaction.
    pub fn put_embedding_batch(
        &self,
        space_id: &str,
        items: &[EmbeddingBundleItem],
    ) -> Result<(), StoreError> {
        let dims: Option<i64> = self.with_conn(|conn| {
            conn.query_row(
                "SELECT dimensions FROM embedding_space WHERE space_id = ?1",
                params![space_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(Into::into)
        })?;
        let dims = dims.ok_or(StoreError::NotFound)? as usize;
        for (chunk_id, dense, _) in items {
            validate_dense_vector(dense, dims).map_err(|e| StoreError::InvalidRecord {
                entity: "chunk_vector",
                id: chunk_id.clone(),
                reason: e.to_string(),
            })?;
        }
        self.with_tx(|tx| {
            let mut ins_dense = tx.prepare_cached(
                "INSERT INTO chunk_vector(chunk_id, space_id, embedding_le)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(chunk_id, space_id) DO UPDATE SET embedding_le = excluded.embedding_le",
            )?;
            let mut del_sparse = tx.prepare_cached(
                "DELETE FROM chunk_sparse_term WHERE space_id = ?1 AND chunk_id = ?2",
            )?;
            let mut ins_sparse = tx.prepare_cached(
                "INSERT INTO chunk_sparse_term(space_id, chunk_id, term_id, weight)
                 VALUES (?1, ?2, ?3, ?4)",
            )?;
            for (chunk_id, dense, sparse) in items {
                let blob = encode_f32_le(dense);
                ins_dense.execute(params![chunk_id, space_id, blob])?;
                del_sparse.execute(params![space_id, chunk_id])?;
                for &(term_id, weight) in sparse {
                    if weight.is_finite() && weight > 0.0 {
                        ins_sparse.execute(params![
                            space_id,
                            chunk_id,
                            i64::from(term_id),
                            f64::from(weight)
                        ])?;
                    }
                }
            }
            Ok(())
        })
    }

    /// Count dense vectors stored in `space_id`.
    pub fn chunk_vector_count(&self, space_id: &str) -> Result<i64, StoreError> {
        self.with_conn(|conn| {
            conn.query_row(
                "SELECT COUNT(*) FROM chunk_vector WHERE space_id = ?1",
                params![space_id],
                |r| r.get(0),
            )
            .map_err(Into::into)
        })
    }

    /// Count sparse term rows stored in `space_id`.
    pub fn chunk_sparse_term_count(&self, space_id: &str) -> Result<i64, StoreError> {
        self.with_conn(|conn| {
            conn.query_row(
                "SELECT COUNT(*) FROM chunk_sparse_term WHERE space_id = ?1",
                params![space_id],
                |r| r.get(0),
            )
            .map_err(Into::into)
        })
    }

    /// Filtered-first exact cosine KNN search scoped strictly to `space_id`.
    /// Never mixes vectors across spaces or drops eligible filtered results.
    pub fn search_vectors_filtered(
        &self,
        space_id: &str,
        query: &[f32],
        top_k: usize,
    ) -> Result<Vec<VectorSearchHit>, StoreError> {
        self.search_vectors_for_date(space_id, query, top_k, None)
    }

    /// Filtered-first exact cosine KNN search with strict half-open temporal
    /// filtering when `facts_date` is provided.
    pub fn search_vectors_for_date(
        &self,
        space_id: &str,
        query: &[f32],
        top_k: usize,
        facts_date: Option<NaiveDate>,
    ) -> Result<Vec<VectorSearchHit>, StoreError> {
        let date_filter = facts_date.map(|d| d.to_string());
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT cv.chunk_id, cv.embedding_le
                 FROM chunk_vector cv
                 JOIN chunk c ON c.chunk_pk = cv.chunk_id
                 JOIN text_unit u ON u.unit_pk = c.unit_pk
                 JOIN document_version v ON v.version_pk = u.version_pk
                 WHERE cv.space_id = ?1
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
                   ))",
            )?;
            let mut rows = stmt.query(params![space_id, date_filter.as_deref()])?;
            let mut hits = Vec::new();
            while let Some(row) = rows.next()? {
                let cid: String = row.get(0)?;
                let blob: Vec<u8> = row.get(1)?;
                let vec = decode_f32_le(&blob).map_err(|e| StoreError::InvalidRecord {
                    entity: "chunk_vector",
                    id: cid.clone(),
                    reason: e.to_string(),
                })?;
                let cosine =
                    cosine_similarity(query, &vec).map_err(|e| StoreError::InvalidRecord {
                        entity: "chunk_vector",
                        id: cid.clone(),
                        reason: e.to_string(),
                    })?;
                hits.push(VectorSearchHit {
                    chunk_id: cid,
                    space_id: space_id.to_owned(),
                    cosine,
                });
            }
            hits.sort_by(|a, b| {
                b.cosine
                    .total_cmp(&a.cosine)
                    .then_with(|| a.chunk_id.cmp(&b.chunk_id))
            });
            hits.truncate(top_k);
            Ok(hits)
        })
    }

    /// Filtered-first exact sparse dot-product search scoped to `space_id`.
    pub fn search_sparse_for_date(
        &self,
        space_id: &str,
        query_terms: &[(u32, f32)],
        top_k: usize,
        facts_date: Option<NaiveDate>,
    ) -> Result<Vec<SparseSearchHit>, StoreError> {
        if query_terms.is_empty() || top_k == 0 {
            return Ok(Vec::new());
        }
        let mut qmap: std::collections::HashMap<i64, f64> = std::collections::HashMap::new();
        for &(tid, w) in query_terms {
            if w.is_finite() && w > 0.0 {
                let entry = qmap.entry(i64::from(tid)).or_insert(0.0);
                if f64::from(w) > *entry {
                    *entry = f64::from(w);
                }
            }
        }
        if qmap.is_empty() {
            return Ok(Vec::new());
        }
        let date_filter = facts_date.map(|d| d.to_string());
        let placeholders = qmap.keys().map(|_| "?").collect::<Vec<_>>().join(",");
        let sql = format!(
            "SELECT st.chunk_id, st.term_id, st.weight
             FROM chunk_sparse_term st
             JOIN chunk c ON c.chunk_pk = st.chunk_id
             JOIN text_unit u ON u.unit_pk = c.unit_pk
             JOIN document_version v ON v.version_pk = u.version_pk
             WHERE st.space_id = ?
               AND st.term_id IN ({placeholders})
               AND (? IS NULL OR NOT (
                 (v.validity_state = 'bounded'
                   AND v.valid_from IS NOT NULL AND v.valid_to IS NOT NULL
                   AND v.valid_to > v.valid_from
                   AND (? < v.valid_from OR ? >= v.valid_to))
                 OR (v.validity_state = 'open_start'
                   AND v.valid_from IS NULL AND v.valid_to IS NOT NULL
                   AND ? >= v.valid_to)
                 OR (v.validity_state = 'open_end'
                   AND v.valid_from IS NOT NULL AND v.valid_to IS NULL
                   AND ? < v.valid_from)
               ))"
        );
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(&sql)?;
            let mut bind: Vec<rusqlite::types::Value> = Vec::with_capacity(qmap.len() + 6);
            bind.push(rusqlite::types::Value::Text(space_id.to_owned()));
            for &tid in qmap.keys() {
                bind.push(rusqlite::types::Value::Integer(tid));
            }
            for _ in 0..5 {
                bind.push(match date_filter.as_deref() {
                    Some(d) => rusqlite::types::Value::Text(d.to_owned()),
                    None => rusqlite::types::Value::Null,
                });
            }
            let mut scores: std::collections::HashMap<String, f64> =
                std::collections::HashMap::new();
            let mut rows = stmt.query(rusqlite::params_from_iter(bind))?;
            while let Some(row) = rows.next()? {
                let cid: String = row.get(0)?;
                let tid: i64 = row.get(1)?;
                let weight: f64 = row.get(2)?;
                if let Some(&qw) = qmap.get(&tid) {
                    *scores.entry(cid).or_insert(0.0) += qw * weight;
                }
            }
            let mut hits: Vec<SparseSearchHit> = scores
                .into_iter()
                .map(|(chunk_id, score)| SparseSearchHit {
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
        })
    }

    /// Hydrate a full `SearchHitRecord` from a `chunk_pk`, enforcing temporal
    /// applicability rules identical to `search()`.
    pub fn load_search_hit_by_chunk_id(
        &self,
        chunk_id: &str,
        facts_date: Option<NaiveDate>,
        score: f64,
    ) -> Result<Option<SearchHitRecord>, StoreError> {
        self.with_conn(|conn| {
            let Some(chunk) = query_chunk_by_id(conn, chunk_id)? else {
                return Ok(None);
            };
            let Some(unit) = query_unit(conn, chunk.unit_id)? else {
                return Ok(None);
            };
            let Some(version) = query_version_by_unit(conn, unit.unit_id)? else {
                return Ok(None);
            };
            let applicability_label = match facts_date {
                None => SearchApplicability::NotFiltered,
                Some(date) => match applicability(&version, date) {
                    Applicability::Yes => SearchApplicability::Applicable,
                    Applicability::Unknown => SearchApplicability::Unknown,
                    Applicability::No => return Ok(None),
                },
            };
            let Some(document) = query_document_by_id(conn, unit.document_id)? else {
                return Ok(None);
            };
            Ok(Some(SearchHitRecord {
                chunk,
                unit,
                version,
                document,
                score,
                applicability: applicability_label,
            }))
        })
    }

    /// Append an audit event for configuration, review, or ingest mutations.
    pub fn append_audit_event(
        &self,
        actor: &str,
        action: &str,
        object_ids: serde_json::Value,
        before_digest: Option<&str>,
        after_digest: Option<&str>,
    ) -> Result<AuditEvent, StoreError> {
        let event = AuditEvent {
            event_id: Uuid::new_v4().to_string(),
            actor: actor.to_owned(),
            action: action.to_owned(),
            object_ids,
            before_digest: before_digest.map(str::to_owned),
            after_digest: after_digest.map(str::to_owned),
            created_at: Utc::now().to_rfc3339(),
        };
        self.with_tx(|tx| {
            tx.execute(
                "INSERT INTO audit_log(event_id, actor, action, object_ids, before_digest, after_digest, created_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7)",
                params![
                    event.event_id,
                    event.actor,
                    event.action,
                    serde_json::to_string(&event.object_ids)?,
                    event.before_digest,
                    event.after_digest,
                    event.created_at,
                ],
            )?;
            Ok(())
        })?;
        Ok(event)
    }

    /// Return the total count of `relation_edge` rows.
    pub fn relation_edge_count(&self) -> Result<i64, StoreError> {
        self.with_conn(|conn| {
            conn.query_row("SELECT COUNT(*) FROM relation_edge", [], |r| r.get(0))
                .map_err(Into::into)
        })
    }

    /// Return the total count of `review_item` rows.
    pub fn review_item_count(&self) -> Result<i64, StoreError> {
        self.with_conn(|conn| {
            conn.query_row("SELECT COUNT(*) FROM review_item", [], |r| r.get(0))
                .map_err(Into::into)
        })
    }

    /// Return the total count of `reference_mention` rows.
    pub fn mention_count(&self) -> Result<i64, StoreError> {
        self.with_conn(|conn| {
            conn.query_row("SELECT COUNT(*) FROM reference_mention", [], |r| r.get(0))
                .map_err(Into::into)
        })
    }
}

fn parse_review_action(s: &str) -> ReviewAction {
    match s {
        "accept" => ReviewAction::Accept,
        "reject" => ReviewAction::Reject,
        "correct" => ReviewAction::Correct,
        _ => ReviewAction::Defer,
    }
}
