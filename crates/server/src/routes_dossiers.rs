//! HTTP endpoints for private client dossier workspaces (schema v6).
//!
//! PRIVACY & RBAC: every `/api/v1/dossiers*` endpoint is restricted to `Role::Reviewer`
//! across ALL HTTP methods when RBAC is enabled. Dossier contents are strictly local-only.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::http::header::CONTENT_TYPE;
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use frenchadmin_domain::{Corpus, Sha256Digest};
use frenchadmin_parser::ExtCorpus;
use frenchadmin_retrieval::{
    ExportEvidenceItem, ExportPackInput, render_evidence_html, render_evidence_markdown,
};
use frenchadmin_store_sqlite::dossiers::{NewDossier, NewDossierItem, UpdateDossier};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::routes_practitioner::{OpposabilityRef, run_opposability_audit};
use crate::{ApiError, AppState, parse_date};

pub async fn list_dossiers(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let dossiers = state.store.list_dossiers().await?;
    Ok(Json(json!({
        "privacy_scope": "local_private_only",
        "count": dossiers.len(),
        "dossiers": dossiers,
    })))
}

#[derive(Debug, Deserialize)]
pub struct CreateDossierRequest {
    pub title: String,
    #[serde(default)]
    pub client_ref: String,
    #[serde(default)]
    pub facts_date: Option<String>,
    #[serde(default)]
    pub summary: String,
    #[serde(default = "default_author")]
    pub created_by: String,
}

fn default_author() -> String {
    "cabinet".to_owned()
}

pub async fn create_dossier(
    State(state): State<AppState>,
    Json(req): Json<CreateDossierRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let title = req.title.trim();
    if title.is_empty() || title.chars().count() > 256 {
        return Err(ApiError::bad_request(
            "INVALID_DOSSIER",
            "title is required and must be <= 256 chars",
        ));
    }
    if req.summary.chars().count() > 16_384 || req.client_ref.chars().count() > 128 {
        return Err(ApiError::bad_request(
            "DOSSIER_TOO_LARGE",
            "client_ref <= 128 chars and summary <= 16384 chars",
        ));
    }
    let facts_date = match req.facts_date.as_deref() {
        Some(s) if !s.trim().is_empty() => Some(parse_date(s)?),
        _ => None,
    };
    let rec = state
        .store
        .create_dossier(NewDossier {
            title: title.to_owned(),
            client_ref: req.client_ref.trim().to_owned(),
            facts_date,
            summary: req.summary.trim().to_owned(),
            created_by: req.created_by.trim().to_owned(),
        })
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(serde_json::to_value(rec).unwrap_or(Value::Null)),
    ))
}

pub async fn get_dossier(
    State(state): State<AppState>,
    Path(dossier_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let detail =
        state.store.get_dossier(dossier_id).await?.ok_or_else(|| {
            ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "dossier not found")
        })?;
    Ok(Json(serde_json::to_value(detail).unwrap_or(Value::Null)))
}

#[derive(Debug, Deserialize)]
pub struct UpdateDossierRequest {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub client_ref: Option<String>,
    #[serde(default)]
    pub facts_date: Option<Option<String>>,
    #[serde(default)]
    pub summary: Option<String>,
}

pub async fn update_dossier(
    State(state): State<AppState>,
    Path(dossier_id): Path<String>,
    Json(req): Json<UpdateDossierRequest>,
) -> Result<Json<Value>, ApiError> {
    let facts_date = match req.facts_date {
        Some(Some(ref s)) if !s.trim().is_empty() => Some(Some(parse_date(s)?)),
        Some(_) => Some(None),
        None => None,
    };
    let updated = state
        .store
        .update_dossier(
            dossier_id,
            UpdateDossier {
                title: req.title.map(|s| s.trim().to_owned()),
                client_ref: req.client_ref.map(|s| s.trim().to_owned()),
                facts_date,
                summary: req.summary.map(|s| s.trim().to_owned()),
            },
        )
        .await?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "dossier not found"))?;
    Ok(Json(serde_json::to_value(updated).unwrap_or(Value::Null)))
}

pub async fn delete_dossier(
    State(state): State<AppState>,
    Path(dossier_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let deleted = state.store.delete_dossier(dossier_id).await?;
    if !deleted {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "dossier not found",
        ));
    }
    Ok(Json(json!({ "deleted": true })))
}

#[derive(Debug, Deserialize)]
pub struct AddDossierItemRequest {
    pub item_kind: String,
    #[serde(default)]
    pub corpus: Option<String>,
    #[serde(default)]
    pub source_id: Option<String>,
    #[serde(default)]
    pub payload_json: Value,
}

pub async fn add_dossier_item(
    State(state): State<AppState>,
    Path(dossier_id): Path<String>,
    Json(req): Json<AddDossierItemRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let kind = req.item_kind.trim();
    if !matches!(kind, "document" | "ext_document" | "note" | "calculation") {
        return Err(ApiError::bad_request(
            "INVALID_ITEM_KIND",
            "item_kind must be document, ext_document, note, or calculation",
        ));
    }
    let mut pinned_version_id = None;
    let mut pinned_content_digest = None;
    if kind == "document" {
        let (Some(cs), Some(sid)) = (req.corpus.as_deref(), req.source_id.as_deref()) else {
            return Err(ApiError::bad_request(
                "MISSING_DOC_REF",
                "corpus and source_id are required for document items",
            ));
        };
        let corpus: Corpus = cs.parse().map_err(|_| {
            ApiError::bad_request("INVALID_CORPUS", format!("unknown corpus {cs:?}"))
        })?;
        if let Some(view) = state.store.get_document(corpus, sid.to_owned()).await?
            && let Some(latest) = view.versions.last()
        {
            pinned_version_id = Some(latest.version_id.to_string());
            pinned_content_digest = Some(latest.content_digest.to_hex());
        }
    } else if kind == "ext_document" {
        let (Some(cs), Some(sid)) = (req.corpus.as_deref(), req.source_id.as_deref()) else {
            return Err(ApiError::bad_request(
                "MISSING_DOC_REF",
                "corpus and source_id are required for ext_document items",
            ));
        };
        let ec: ExtCorpus = cs
            .parse()
            .map_err(|e: String| ApiError::bad_request("INVALID_CORPUS", e))?;
        if let Some(ext) = state.store.get_ext_document(ec, sid.to_owned()).await? {
            pinned_content_digest = Some(ext.content_digest);
        }
    }
    let rec = state
        .store
        .add_dossier_item(
            dossier_id,
            NewDossierItem {
                item_kind: kind.to_owned(),
                corpus: req.corpus.map(|s| s.trim().to_owned()),
                source_id: req.source_id.map(|s| s.trim().to_owned()),
                pinned_version_id,
                pinned_content_digest,
                payload_json: if req.payload_json.is_null() {
                    json!({})
                } else {
                    req.payload_json
                },
            },
        )
        .await
        .map_err(|e| {
            let msg = e.to_string();
            if msg.contains("not found") {
                ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "dossier not found")
            } else {
                ApiError::from(e)
            }
        })?;
    Ok((
        StatusCode::CREATED,
        Json(serde_json::to_value(rec).unwrap_or(Value::Null)),
    ))
}

pub async fn delete_dossier_item(
    State(state): State<AppState>,
    Path((dossier_id, item_id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let deleted = state.store.delete_dossier_item(dossier_id, item_id).await?;
    if !deleted {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "dossier item not found",
        ));
    }
    Ok(Json(json!({ "deleted": true })))
}

pub async fn dossier_drift(
    State(state): State<AppState>,
    Path(dossier_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let drifts = state
        .store
        .dossier_drift(dossier_id.clone())
        .await
        .map_err(|e| {
            let msg = e.to_string();
            if msg.contains("not found") {
                ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "dossier not found")
            } else {
                ApiError::from(e)
            }
        })?;
    Ok(Json(json!({
        "dossier_id": dossier_id,
        "count": drifts.len(),
        "drifts": drifts,
    })))
}

#[derive(Debug, Deserialize)]
pub struct ExportDossierRequest {
    #[serde(default = "default_fmt")]
    pub format: String,
}

fn default_fmt() -> String {
    "markdown".to_owned()
}

pub async fn export_dossier(
    State(state): State<AppState>,
    Path(dossier_id): Path<String>,
    Json(req): Json<ExportDossierRequest>,
) -> Result<Response, ApiError> {
    let detail = state
        .store
        .get_dossier(dossier_id.clone())
        .await?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "dossier not found"))?;
    let facts_date = detail
        .dossier
        .facts_date
        .as_deref()
        .and_then(|s| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok());
    let mut items = Vec::new();
    let mut opp_refs = Vec::new();
    let mut warnings = Vec::new();
    let drifts = state.store.dossier_drift(dossier_id).await?;
    for dr in &drifts {
        warnings.push(format!(
            "Dérive détectée sur {}:{} ({}).",
            dr.corpus, dr.source_id, dr.drift_kind
        ));
    }
    for it in &detail.items {
        match it.item_kind.as_str() {
            "document" => {
                if let (Some(cs), Some(sid)) = (it.corpus.as_deref(), it.source_id.as_deref())
                    && let Ok(corpus) = cs.parse::<Corpus>()
                    && let Some(view) = state.store.get_document(corpus, sid.to_owned()).await?
                {
                    opp_refs.push(OpposabilityRef {
                        corpus: cs.to_owned(),
                        source_id: sid.to_owned(),
                    });
                    let text = view
                        .units
                        .iter()
                        .take(5)
                        .map(|u| u.unit.display_text.as_str())
                        .collect::<Vec<_>>()
                        .join("\n\n");
                    let latest = view.versions.last();
                    items.push(ExportEvidenceItem {
                        corpus: cs.to_owned(),
                        source_id: sid.to_owned(),
                        title: view.document.title,
                        text,
                        valid_from: latest.and_then(|v| v.valid_from.map(|d| d.to_string())),
                        valid_to: latest.and_then(|v| v.valid_to.map(|d| d.to_string())),
                        publication_date: latest
                            .and_then(|v| v.publication_date.map(|d| d.to_string())),
                        authority_label: format!("Source épinglée ({cs})"),
                        opposability_note: None,
                        canonical_uri: view.document.canonical_uri,
                        artifact_sha256: it.pinned_content_digest.clone(),
                    });
                }
            }
            "ext_document" => {
                if let (Some(cs), Some(sid)) = (it.corpus.as_deref(), it.source_id.as_deref())
                    && let Ok(ec) = cs.parse::<ExtCorpus>()
                    && let Some(ext) = state.store.get_ext_document(ec, sid.to_owned()).await?
                {
                    opp_refs.push(OpposabilityRef {
                        corpus: cs.to_owned(),
                        source_id: sid.to_owned(),
                    });
                    items.push(ExportEvidenceItem {
                        corpus: ext.corpus,
                        source_id: ext.source_id,
                        title: Some(ext.title),
                        text: ext.snippet,
                        valid_from: ext.valid_from,
                        valid_to: ext.valid_to,
                        publication_date: ext.publication_date,
                        authority_label: if ext.opposable_l80a {
                            "Source complémentaire opposable L. 80 A".to_owned()
                        } else {
                            "Source complémentaire".to_owned()
                        },
                        opposability_note: None,
                        canonical_uri: ext.canonical_uri,
                        artifact_sha256: Some(ext.content_digest),
                    });
                }
            }
            "note" => {
                let body = it
                    .payload_json
                    .get("body")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                items.push(ExportEvidenceItem {
                    corpus: "note_cabinet".to_owned(),
                    source_id: it.item_id.clone(),
                    title: Some("Note interne du cabinet (privée)".to_owned()),
                    text: body,
                    valid_from: None,
                    valid_to: None,
                    publication_date: None,
                    authority_label: "Annotation privée (non opposable)".to_owned(),
                    opposability_note: None,
                    canonical_uri: None,
                    artifact_sha256: None,
                });
            }
            "calculation" => {
                let summary = serde_json::to_string_pretty(&it.payload_json).unwrap_or_default();
                items.push(ExportEvidenceItem {
                    corpus: "simulation".to_owned(),
                    source_id: it.item_id.clone(),
                    title: Some("Simulation chiffrée épinglée".to_owned()),
                    text: summary,
                    valid_from: None,
                    valid_to: None,
                    publication_date: None,
                    authority_label: "Calcul déterministe CGI/LPF".to_owned(),
                    opposability_note: None,
                    canonical_uri: None,
                    artifact_sha256: None,
                });
            }
            _ => {}
        }
    }
    let opposability = if opp_refs.is_empty() {
        None
    } else {
        Some(run_opposability_audit(&state.store, &opp_refs, facts_date).await?)
    };
    let digest_input = serde_json::to_vec(&detail).unwrap_or_default();
    let dossier_digest = Sha256Digest::of_bytes(&digest_input).to_hex();
    let pack = ExportPackInput {
        title: format!(
            "Dossier de recherche fiscale — {} ({})",
            detail.dossier.title, detail.dossier.client_ref
        ),
        query: detail.dossier.summary,
        facts_date: detail.dossier.facts_date,
        generated_at: Utc::now().to_rfc3339(),
        db_fingerprint: format!("dossier:{dossier_digest}"),
        sufficient: facts_date.is_some() && !items.is_empty(),
        warnings,
        items,
        opposability,
    };
    match req.format.to_ascii_lowercase().as_str() {
        "html" => Ok((
            [(CONTENT_TYPE, "text/html; charset=utf-8")],
            render_evidence_html(&pack),
        )
            .into_response()),
        "json" => Ok(Json(serde_json::to_value(pack).unwrap_or(Value::Null)).into_response()),
        _ => Ok((
            [(CONTENT_TYPE, "text/markdown; charset=utf-8")],
            render_evidence_markdown(&pack),
        )
            .into_response()),
    }
}
