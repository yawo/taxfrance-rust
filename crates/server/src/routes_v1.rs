//! Additional `/api/v1` endpoints for M3–M6:
//! - `POST /api/v1/search/debug`
//! - `POST /api/v1/chat` (strictly local evidence-pack mode; no remote synthesis)
//! - `POST /api/v1/synthesize` (explicitly disabled — 410 Gone)
//! - `GET /api/v1/graph/neighborhood`
//! - `GET /api/v1/reviews` and `POST /api/v1/reviews/{item_id}`
//! - `GET /api/v1/decisions/{id}`
//! - `GET /metrics`

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use frenchadmin_crossref::{RelationKind, ReviewAction, ReviewItemState};
use frenchadmin_decider::{EvidenceChecklistInput, evaluate_sufficiency};
use frenchadmin_retrieval::{
    SafeAnswerResponse, bofip_authority_profile, jade_authority_profile, legi_authority_profile,
    normalize_query,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{ApiError, AppState, SearchRequest, hit_to_dto, parse_date};

pub async fn legacy_synthesize_disabled() -> Response {
    ApiError::new(
        StatusCode::GONE,
        "REMOTE_SYNTHESIS_DISABLED",
        "legacy remote synthesis (/api/synthesize) is permanently disabled; use local POST /api/v1/chat",
    )
    .into_response()
}

pub(crate) async fn search_debug(
    State(state): State<AppState>,
    Json(request): Json<SearchRequest>,
) -> Result<Json<Value>, ApiError> {
    let raw_query = request.query.trim().to_owned();
    if raw_query.is_empty() {
        return Err(ApiError::bad_request(
            "EMPTY_QUERY",
            "query must not be empty",
        ));
    }
    let normalized = normalize_query(&raw_query);
    let limit = request.limit.unwrap_or(10).clamp(1, 50);
    let facts_date = match request.facts_date.as_deref() {
        Some(value) if !value.trim().is_empty() => Some(parse_date(value)?),
        _ => None,
    };
    let mut outcome = crate::run_hybrid_search_ext(
        &state,
        &raw_query,
        limit,
        facts_date,
        request.facets.as_ref(),
        request.expand_synonyms,
    )
    .await?;
    if let Some(ref facets) = request.facets
        && !facets.is_empty()
    {
        outcome.hits.retain(|(hit, _)| {
            facets.matches(
                hit.document.corpus.as_str(),
                &hit.version.raw_metadata,
                &hit.chunk.text,
            )
        });
        outcome.hits.truncate(limit);
    }
    let debug_hits: Vec<Value> = outcome
        .hits
        .into_iter()
        .enumerate()
        .map(|(idx, (hit, breakdown))| {
            let authority = match hit.document.corpus.as_str() {
                "legi" => legi_authority_profile(&hit.version.status),
                "bofip" => {
                    let pub_d = hit.version.publication_date.map(|d| d.to_string());
                    bofip_authority_profile(pub_d.as_deref())
                }
                _ => jade_authority_profile(
                    hit.version
                        .raw_metadata
                        .pointer("/meta_juri/juridiction")
                        .and_then(Value::as_str),
                    hit.version
                        .raw_metadata
                        .pointer("/meta_juri_admin/formation")
                        .and_then(Value::as_str),
                    hit.version
                        .raw_metadata
                        .pointer("/meta_juri_admin/publi_recueil")
                        .or_else(|| hit.version.raw_metadata.pointer("/meta_juri/publie"))
                        .and_then(Value::as_str),
                ),
            };
            let dto = hit_to_dto(hit);
            json!({
                "rank": idx + 1,
                "lexical_rank": breakdown.lexical_rank,
                "lexical_score": breakdown.lexical_score,
                "dense_rank": breakdown.dense_rank,
                "dense_score": breakdown.dense_score,
                "sparse_rank": breakdown.sparse_rank,
                "sparse_score": breakdown.sparse_score,
                "graph_bonus": breakdown.graph_bonus,
                "fused_rrf": breakdown.fused_rrf,
                "final_score": breakdown.final_score,
                "authority": authority,
                "hit": dto,
            })
        })
        .collect();
    Ok(Json(json!({
        "query_retained": false,
        "normalized_query": normalized,
        "expanded_query": outcome.expanded_query,
        "retrieval_mode": outcome.retrieval_mode,
        "embedding_space_id": outcome.embedding_space_id,
        "warnings": outcome.warnings,
        "facts_date": facts_date.map(|d| d.to_string()),
        "temporal_policy": if facts_date.is_some() { "strict" } else { "none" },
        "hit_count": debug_hits.len(),
        "hits": debug_hits,
    })))
}

#[derive(Debug, Deserialize)]
pub struct ChatRequest {
    pub query: String,
    #[serde(default)]
    pub facts_date: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
}

pub async fn chat(
    State(state): State<AppState>,
    Json(request): Json<ChatRequest>,
) -> Result<Json<Value>, ApiError> {
    let query = request.query.trim().to_owned();
    if query.is_empty() {
        return Err(ApiError::bad_request(
            "EMPTY_QUERY",
            "query must not be empty",
        ));
    }
    let facts_date = match request.facts_date.as_deref() {
        Some(value) if !value.trim().is_empty() => Some(parse_date(value)?),
        _ => None,
    };
    let limit = request.limit.unwrap_or(8).clamp(1, 20);
    let hits = state.store.search(query.clone(), limit, facts_date).await?;
    let db_status = state.store.database_status().await?;

    let checklist = evaluate_sufficiency(&EvidenceChecklistInput {
        facts_date_known: facts_date.is_some(),
        law_version_resolved_without_conflict: facts_date.is_some()
            && !hits.iter().any(|h| {
                matches!(
                    h.applicability,
                    frenchadmin_store_sqlite::SearchApplicability::Unknown
                )
            }),
        all_material_claims_have_cited_spans: !hits.is_empty(),
        source_roles_labeled: true,
        missing_key_facts: Vec::new(),
        source_coverage_truncated: false,
    });

    let mut uncertainties = Vec::new();
    if !checklist.sufficient {
        uncertainties.push(
            "No local prose generator is installed and/or sufficiency checks did not pass; returning validated source evidence only."
                .to_owned(),
        );
    }

    let response = SafeAnswerResponse::evidence_pack_only(
        facts_date.map(|d| d.to_string()),
        checklist.missing_facts.clone(),
        uncertainties,
        checklist.refusal_code.clone(),
        db_status.fingerprint,
    );

    let evidence: Vec<_> = hits.into_iter().map(hit_to_dto).collect();
    Ok(Json(json!({
        "answer": response,
        "sufficiency": checklist,
        "evidence": evidence,
    })))
}

#[derive(Debug, Deserialize)]
pub struct GraphQuery {
    pub entity_ids: String,
    #[serde(default)]
    pub max_depth: Option<u32>,
    #[serde(default)]
    pub max_rows: Option<usize>,
    #[serde(default)]
    pub relation_types: Option<String>,
    #[serde(default)]
    pub evidence_kind: Option<String>,
    #[serde(default)]
    pub facts_date: Option<String>,
}

pub async fn graph_neighborhood(
    State(state): State<AppState>,
    Query(query): Query<GraphQuery>,
) -> Result<Json<Value>, ApiError> {
    let seeds: Vec<String> = query
        .entity_ids
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    if seeds.is_empty() {
        return Err(ApiError::bad_request(
            "EMPTY_SEEDS",
            "entity_ids must contain at least one ID",
        ));
    }
    let relations: Option<Vec<String>> = query.relation_types.as_deref().map(|raw| {
        raw.split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect()
    });
    let facts_date = match query.facts_date.as_deref() {
        Some(value) if !value.trim().is_empty() => Some(parse_date(value)?),
        _ => None,
    };
    let max_depth = query.max_depth.unwrap_or(1).clamp(1, 4);
    let max_rows = query.max_rows.unwrap_or(100).clamp(1, 500);
    let ev = query.evidence_kind.clone();
    let result = state
        .store
        .graph_neighborhood(seeds, max_depth, max_rows, relations, ev, facts_date)
        .await?;
    Ok(Json(serde_json::to_value(result).unwrap_or(Value::Null)))
}

#[derive(Debug, Deserialize)]
pub struct ReviewsQuery {
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
}

pub async fn list_reviews(
    State(state): State<AppState>,
    Query(query): Query<ReviewsQuery>,
) -> Result<Json<Value>, ApiError> {
    let filter_state = match query.state.as_deref() {
        Some("pending") => Some(ReviewItemState::Pending),
        Some("claimed") => Some(ReviewItemState::Claimed),
        Some("resolved") => Some(ReviewItemState::Resolved),
        Some("deferred") => Some(ReviewItemState::Deferred),
        Some(other) => {
            return Err(ApiError::bad_request(
                "INVALID_REVIEW_STATE",
                format!("unknown review state {other:?}"),
            ));
        }
        None => None,
    };
    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let items = state.store.list_review_items(filter_state, limit).await?;
    Ok(Json(json!({ "items": items })))
}

#[derive(Debug, Deserialize)]
pub struct SubmitReviewBody {
    pub reviewer_id: String,
    pub action: String,
    #[serde(default)]
    pub corrected_target_id: Option<String>,
    #[serde(default)]
    pub corrected_relation_kind: Option<String>,
    pub reason: String,
    pub input_digest: String,
}

pub async fn submit_review(
    State(state): State<AppState>,
    Path(item_id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<SubmitReviewBody>,
) -> Result<Json<Value>, ApiError> {
    let action = match body.action.as_str() {
        "accept" => ReviewAction::Accept,
        "reject" => ReviewAction::Reject,
        "correct" => ReviewAction::Correct,
        "defer" => ReviewAction::Defer,
        other => {
            return Err(ApiError::bad_request(
                "INVALID_REVIEW_ACTION",
                format!("unknown review action {other:?}"),
            ));
        }
    };
    let corrected_rel: Option<RelationKind> = match body.corrected_relation_kind.as_deref() {
        Some(s) if !s.trim().is_empty() => Some(
            s.parse()
                .map_err(|e: String| ApiError::bad_request("INVALID_RELATION_KIND", e))?,
        ),
        _ => None,
    };
    let idem_key = headers
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);

    let event = state
        .store
        .submit_review_event(
            item_id,
            body.reviewer_id,
            action,
            body.corrected_target_id,
            corrected_rel,
            body.reason,
            body.input_digest,
            idem_key,
        )
        .await?;
    Ok(Json(serde_json::to_value(event).unwrap_or(Value::Null)))
}

pub async fn get_decision(
    State(state): State<AppState>,
    Path(decision_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let rec = state
        .store
        .get_decision_record(decision_id)
        .await?
        .ok_or_else(|| ApiError::not_found("DECISION_NOT_FOUND", "decision record not found"))?;
    Ok(Json(serde_json::to_value(rec).unwrap_or(Value::Null)))
}

pub async fn metrics(State(state): State<AppState>) -> Result<Response, ApiError> {
    let snap = state.store.metrics_snapshot().await?;
    let body = format!(
        "# HELP frenchadmin_documents Total legal_document rows.\n\
         # TYPE frenchadmin_documents gauge\n\
         frenchadmin_documents {}\n\
         frenchadmin_versions {}\n\
         frenchadmin_units {}\n\
         frenchadmin_chunks {}\n\
         frenchadmin_artifacts {}\n\
         frenchadmin_relation_edges {}\n\
         frenchadmin_mentions {}\n\
         frenchadmin_review_items {}\n\
         frenchadmin_quarantine_members {}\n",
        snap.documents,
        snap.versions,
        snap.units,
        snap.chunks,
        snap.artifacts,
        snap.relation_edges,
        snap.mentions,
        snap.review_items,
        snap.quarantine_members
    );
    Ok((
        StatusCode::OK,
        [("content-type", "text/plain; version=0.0.4; charset=utf-8")],
        body,
    )
        .into_response())
}
