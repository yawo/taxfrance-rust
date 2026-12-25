//! HTTP endpoints for tax practitioners & entrepreneurs:
//! - #1  `GET  /api/v1/documents/{corpus}/{source_id}/diff`
//! - #2  `GET  /api/v1/documents/{corpus}/{source_id}/backlinks`
//! - #3  `GET  /api/v1/lookup`
//! - #4  `POST /api/v1/export`
//! - #5  `GET/POST /api/v1/watchlists`, `DELETE /api/v1/watchlists/{watch_id}`, `GET /api/v1/watchlists/diff`
//! - #9  `GET  /api/v1/calculators`, `POST /api/v1/calculators/{kind}`, `GET /api/v1/calendar`
//! - #11-#13 `GET /api/v1/ext-corpora`, `GET /api/v1/ext-corpora/search`, `GET /api/v1/ext-corpora/{corpus}/{source_id}`
//! - #14 `GET/POST /api/v1/notes`, `GET /api/v1/notes/{entity_id}`, `DELETE /api/v1/notes/{note_id}`

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::http::header::CONTENT_TYPE;
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use frenchadmin_domain::calculators::{
    IrRequest, IsRequest, MicroRequest, PfuVsBaremeRequest, TvaFranchiseRequest, calculate_ir,
    calculate_is, calculate_micro, check_tva_franchise, compare_pfu_vs_bareme, tax_calendar,
};
use frenchadmin_domain::{Corpus, diff_text};
use frenchadmin_parser::ExtCorpus;
use frenchadmin_retrieval::{
    ExportEvidenceItem, ExportPackInput, bofip_authority_profile, jade_authority_profile,
    legi_authority_profile, parse_lookup_query, render_evidence_html, render_evidence_markdown,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{ApiError, AppState, parse_date};

#[derive(Debug, Deserialize)]
pub struct DiffQuery {
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub to: Option<String>,
}

pub async fn document_diff(
    State(state): State<AppState>,
    Path((corpus_s, source_id)): Path<(String, String)>,
    Query(query): Query<DiffQuery>,
) -> Result<Json<Value>, ApiError> {
    let corpus: Corpus = corpus_s.parse().map_err(|_| {
        ApiError::bad_request("INVALID_CORPUS", format!("unknown corpus {corpus_s:?}"))
    })?;
    let view = state
        .store
        .get_document(corpus, source_id.clone())
        .await?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "document not found"))?;
    if view.versions.is_empty() {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "NO_VERSIONS",
            "document has no versions to compare",
        ));
    }
    let find_ver = |key: Option<&str>, fallback_idx: usize| {
        if let Some(k) = key.filter(|s| !s.trim().is_empty()) {
            view.versions
                .iter()
                .find(|v| {
                    v.version_key == k
                        || v.version_id.to_string() == k
                        || v.valid_from.map(|d| d.to_string()).as_deref() == Some(k)
                })
                .ok_or_else(|| {
                    ApiError::new(
                        StatusCode::NOT_FOUND,
                        "VERSION_NOT_FOUND",
                        format!("version {k:?} not found on {corpus_s}:{source_id}"),
                    )
                })
        } else {
            Ok(&view.versions[fallback_idx.min(view.versions.len() - 1)])
        }
    };
    let from_idx = if view.versions.len() >= 2 {
        view.versions.len() - 2
    } else {
        0
    };
    let to_idx = view.versions.len() - 1;
    let from_v = find_ver(query.from.as_deref(), from_idx)?;
    let to_v = find_ver(query.to.as_deref(), to_idx)?;

    let body_for = |vid| -> String {
        view.units
            .iter()
            .filter(|u| u.unit.version_id == Some(vid))
            .map(|u| u.unit.display_text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n")
    };
    let before = body_for(from_v.version_id);
    let after = body_for(to_v.version_id);
    let diff = diff_text(&before, &after);
    Ok(Json(json!({
        "corpus": corpus_s,
        "source_id": source_id,
        "from_version": {
            "id": from_v.version_id.to_string(),
            "version_key": from_v.version_key,
            "valid_from": from_v.valid_from.map(|d| d.to_string()),
            "valid_to": from_v.valid_to.map(|d| d.to_string()),
            "status": from_v.status,
        },
        "to_version": {
            "id": to_v.version_id.to_string(),
            "version_key": to_v.version_key,
            "valid_from": to_v.valid_from.map(|d| d.to_string()),
            "valid_to": to_v.valid_to.map(|d| d.to_string()),
            "status": to_v.status,
        },
        "version_count": view.versions.len(),
        "diff": diff,
    })))
}

#[derive(Debug, Deserialize)]
pub struct BacklinksQuery {
    #[serde(default)]
    pub facts_date: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
}

pub async fn document_backlinks(
    State(state): State<AppState>,
    Path((corpus_s, source_id)): Path<(String, String)>,
    Query(query): Query<BacklinksQuery>,
) -> Result<Json<Value>, ApiError> {
    let corpus: Corpus = corpus_s.parse().map_err(|_| {
        ApiError::bad_request("INVALID_CORPUS", format!("unknown corpus {corpus_s:?}"))
    })?;
    let facts_date = match query.facts_date.as_deref() {
        Some(v) if !v.trim().is_empty() => Some(parse_date(v)?),
        _ => None,
    };
    let limit = query.limit.unwrap_or(100).clamp(1, 200);
    let entity_id = format!("{}:{}", corpus.as_str(), source_id);
    let mut backlinks = state
        .store
        .incoming_citations(entity_id.clone(), facts_date, limit)
        .await?;
    if backlinks.is_empty() {
        backlinks = state
            .store
            .incoming_citations(source_id.clone(), facts_date, limit)
            .await?;
    }
    Ok(Json(json!({
        "entity_id": entity_id,
        "facts_date": facts_date.map(|d| d.to_string()),
        "count": backlinks.len(),
        "backlinks": backlinks,
    })))
}

/// Extract external citations (BOFiP, CE/CAA/TA, Rescrits, Lois/Décrets, EU directives)
/// from a document's text units and attach official clickable reference URLs.
pub async fn document_citations(
    State(state): State<AppState>,
    Path((corpus_s, source_id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let corpus: Corpus = corpus_s.parse().map_err(|_| {
        ApiError::bad_request("INVALID_CORPUS", format!("unknown corpus {corpus_s:?}"))
    })?;
    let view = state
        .store
        .get_document(corpus, source_id.clone())
        .await?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "document not found"))?;
    let mut seen = std::collections::BTreeSet::new();
    let mut citations = Vec::new();
    for u in &view.units {
        let mentions =
            frenchadmin_crossref::extract_mentions(&u.unit.display_text, None, None, &[], false);
        for m in mentions {
            if let frenchadmin_crossref::ParsedExpression::External {
                external_kind,
                identifier,
            } = m.expression
            {
                let key = format!("{external_kind:?}:{identifier}");
                if !seen.insert(key) {
                    continue;
                }
                let url = frenchadmin_crossref::external_official_url(external_kind, &identifier);
                citations.push(json!({
                    "kind": external_kind,
                    "identifier": identifier,
                    "official_url": url,
                }));
            }
        }
    }
    Ok(Json(json!({
        "corpus": corpus_s,
        "source_id": source_id,
        "count": citations.len(),
        "citations": citations,
    })))
}

#[derive(Debug, Deserialize)]
pub struct LookupQuery {
    pub q: String,
    #[serde(default)]
    pub limit: Option<usize>,
}

pub async fn lookup(
    State(state): State<AppState>,
    Query(query): Query<LookupQuery>,
) -> Result<Json<Value>, ApiError> {
    let raw = query.q.trim();
    if raw.is_empty() {
        return Err(ApiError::bad_request("EMPTY_QUERY", "q must not be empty"));
    }
    let parsed = parse_lookup_query(raw);
    let limit = query.limit.unwrap_or(12).clamp(1, 50);
    let mut matches = state
        .store
        .lookup_documents(parsed.normalized.clone(), limit)
        .await?;
    if matches.is_empty() && parsed.normalized != raw {
        matches = state.store.lookup_documents(raw.to_owned(), limit).await?;
    }
    Ok(Json(json!({
        "parsed": parsed,
        "count": matches.len(),
        "matches": matches,
    })))
}

#[derive(Debug, Deserialize)]
pub struct ExportRequest {
    pub query: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub facts_date: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
    #[serde(default = "default_export_format")]
    pub format: String,
    #[serde(default = "crate::default_true")]
    pub include_supplementary: bool,
}

fn default_export_format() -> String {
    "markdown".to_owned()
}

pub async fn export_evidence_pack(
    State(state): State<AppState>,
    Json(req): Json<ExportRequest>,
) -> Result<Response, ApiError> {
    let query = req.query.trim().to_owned();
    if query.is_empty() {
        return Err(ApiError::bad_request(
            "EMPTY_QUERY",
            "query must not be empty",
        ));
    }
    let facts_date = match req.facts_date.as_deref() {
        Some(v) if !v.trim().is_empty() => Some(parse_date(v)?),
        _ => None,
    };
    let limit = req.limit.unwrap_or(8).clamp(1, 20);
    let outcome = crate::run_hybrid_search(&state, &query, limit, facts_date, None).await?;
    let status = state.store.database_status().await?;
    let mut warnings = outcome.warnings;
    if facts_date.is_none() {
        warnings.push(
            "Aucune date des faits (facts_date) fournie : applicabilité temporelle non filtrée."
                .to_owned(),
        );
    }
    let mut items: Vec<ExportEvidenceItem> = outcome
        .hits
        .into_iter()
        .map(|(h, _)| {
            let auth = match h.document.corpus.as_str() {
                "legi" => legi_authority_profile(&h.version.status),
                "bofip" => {
                    let pd = h.version.publication_date.map(|d| d.to_string());
                    bofip_authority_profile(pd.as_deref())
                }
                _ => jade_authority_profile(
                    h.version
                        .raw_metadata
                        .pointer("/meta_juri/juridiction")
                        .and_then(Value::as_str),
                    h.version
                        .raw_metadata
                        .pointer("/meta_juri_admin/formation")
                        .and_then(Value::as_str),
                    h.version
                        .raw_metadata
                        .pointer("/meta_juri_admin/publi_recueil")
                        .or_else(|| h.version.raw_metadata.pointer("/meta_juri/publie"))
                        .and_then(Value::as_str),
                ),
            };
            ExportEvidenceItem {
                corpus: h.document.corpus.to_string(),
                source_id: h.document.source_id,
                title: h.document.title,
                text: h.chunk.text,
                valid_from: h.version.valid_from.map(|d| d.to_string()),
                valid_to: h.version.valid_to.map(|d| d.to_string()),
                publication_date: h.version.publication_date.map(|d| d.to_string()),
                authority_label: auth.role_label.to_owned(),
                opposability_note: auth.opposability_note,
                canonical_uri: h.document.canonical_uri,
                artifact_sha256: Some(
                    h.version
                        .source_artifact_id
                        .0
                        .strip_prefix("sha256:")
                        .unwrap_or(&h.version.source_artifact_id.0)
                        .to_owned(),
                ),
            }
        })
        .collect();
    if req.include_supplementary {
        let mut ext_hits = state
            .store
            .search_ext_documents(query.clone(), None, limit.min(10))
            .await?;
        if let Some(d) = facts_date {
            let ds = d.to_string();
            ext_hits.retain(|h| match (h.valid_from.as_deref(), h.valid_to.as_deref()) {
                (Some(vf), Some(vt)) => ds.as_str() >= vf && ds.as_str() < vt,
                (Some(vf), None) => ds.as_str() >= vf,
                _ => false,
            });
        }
        for ext in ext_hits {
            let authority_label = match ext.corpus.as_str() {
                "rep_min" if ext.opposable_l80a => {
                    "Réponse ministérielle publiée au JO (LPF art. L. 80 A)".to_owned()
                }
                "rep_min" => {
                    "Réponse ministérielle (opposabilité L. 80 A non confirmée)".to_owned()
                }
                "convention_fiscale" => "Convention fiscale bilatérale".to_owned(),
                "judilibre_cass" => "Cour de cassation (Judilibre)".to_owned(),
                other => other.to_owned(),
            };
            let opp_note = ext
                .metadata
                .get("opposable_note")
                .and_then(Value::as_str)
                .map(str::to_owned);
            items.push(ExportEvidenceItem {
                corpus: ext.corpus,
                source_id: ext.source_id,
                title: Some(ext.title),
                text: ext.snippet,
                valid_from: ext.valid_from,
                valid_to: ext.valid_to,
                publication_date: ext.publication_date,
                authority_label,
                opposability_note: opp_note,
                canonical_uri: ext.canonical_uri,
                artifact_sha256: Some(ext.content_digest),
            });
        }
    }
    let pack = ExportPackInput {
        title: req
            .title
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("Note de recherche fiscale — {query}")),
        query,
        facts_date: facts_date.map(|d| d.to_string()),
        generated_at: Utc::now().to_rfc3339(),
        db_fingerprint: status.fingerprint,
        sufficient: facts_date.is_some() && !items.is_empty(),
        warnings,
        items,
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

pub async fn list_watchlists(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let entries = state.store.list_watchlists().await?;
    Ok(Json(json!({ "count": entries.len(), "items": entries })))
}

#[derive(Debug, Deserialize)]
pub struct CreateWatchlistRequest {
    pub kind: String,
    pub pattern: String,
    #[serde(default)]
    pub label: String,
}

pub async fn create_watchlist(
    State(state): State<AppState>,
    Json(req): Json<CreateWatchlistRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let kind = req.kind.trim();
    if !matches!(kind, "entity" | "bofip_series" | "keyword") {
        return Err(ApiError::bad_request(
            "INVALID_WATCHLIST_KIND",
            "kind must be entity, bofip_series, or keyword",
        ));
    }
    if req.pattern.trim().is_empty() {
        return Err(ApiError::bad_request(
            "EMPTY_PATTERN",
            "pattern must not be empty",
        ));
    }
    let entry = state
        .store
        .add_watchlist(
            kind.to_owned(),
            req.pattern.trim().to_owned(),
            req.label.trim().to_owned(),
        )
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(serde_json::to_value(entry).unwrap_or(Value::Null)),
    ))
}

pub async fn delete_watchlist(
    State(state): State<AppState>,
    Path(watch_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let deleted = state.store.delete_watchlist(watch_id).await?;
    if !deleted {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "watchlist entry not found",
        ));
    }
    Ok(Json(json!({ "deleted": true })))
}

#[derive(Debug, Deserialize)]
pub struct WatchDiffQuery {
    #[serde(default)]
    pub since_run_id: Option<String>,
}

pub async fn watch_diff(
    State(state): State<AppState>,
    Query(query): Query<WatchDiffQuery>,
) -> Result<Json<Value>, ApiError> {
    let matches = state
        .store
        .watch_diff(query.since_run_id)
        .await
        .map_err(|err| {
            let msg = err.to_string();
            if msg.contains("since_run_id") && msg.contains("not found") {
                ApiError::new(StatusCode::NOT_FOUND, "RUN_NOT_FOUND", msg)
            } else {
                ApiError::from(err)
            }
        })?;
    Ok(Json(json!({ "count": matches.len(), "matches": matches })))
}

pub async fn list_calculators() -> Json<Value> {
    Json(json!({
        "calculators": [
            { "id": "ir", "title": "Impôt sur le revenu (barème 2026 / revenus 2025)", "cgi_ref": "CGI art. 197" },
            { "id": "is", "title": "Impôt sur les sociétés PME (15 % / 25 %)", "cgi_ref": "CGI art. 219 I-b" },
            { "id": "tva", "title": "Franchise en base de TVA (2025/2026)", "cgi_ref": "CGI art. 293 B" },
            { "id": "micro", "title": "Micro-BIC / Micro-BNC (plafonds & abattements 2026)", "cgi_ref": "CGI art. 50-0 / 102 ter" },
            { "id": "pfu", "title": "PFU (30 % 2025 / 31,4 % 2026) vs barème (abattement 40 %)", "cgi_ref": "CGI art. 200 A / 158, 3-2°" }
        ]
    }))
}

pub async fn run_calculator(
    Path(kind): Path<String>,
    Json(payload): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let bad = |msg: String| ApiError::bad_request("INVALID_CALCULATOR_INPUT", msg);
    let out = match kind.to_ascii_lowercase().as_str() {
        "ir" => {
            let req: IrRequest = serde_json::from_value(payload).map_err(|e| bad(e.to_string()))?;
            serde_json::to_value(calculate_ir(&req).map_err(bad)?).unwrap_or(Value::Null)
        }
        "is" => {
            let req: IsRequest = serde_json::from_value(payload).map_err(|e| bad(e.to_string()))?;
            serde_json::to_value(calculate_is(&req).map_err(bad)?).unwrap_or(Value::Null)
        }
        "tva" => {
            let req: TvaFranchiseRequest =
                serde_json::from_value(payload).map_err(|e| bad(e.to_string()))?;
            serde_json::to_value(check_tva_franchise(&req).map_err(bad)?).unwrap_or(Value::Null)
        }
        "micro" => {
            let req: MicroRequest =
                serde_json::from_value(payload).map_err(|e| bad(e.to_string()))?;
            serde_json::to_value(calculate_micro(&req).map_err(bad)?).unwrap_or(Value::Null)
        }
        "pfu" => {
            let req: PfuVsBaremeRequest =
                serde_json::from_value(payload).map_err(|e| bad(e.to_string()))?;
            serde_json::to_value(compare_pfu_vs_bareme(&req).map_err(bad)?).unwrap_or(Value::Null)
        }
        other => {
            return Err(ApiError::new(
                StatusCode::NOT_FOUND,
                "UNKNOWN_CALCULATOR",
                format!("unknown calculator {other:?}"),
            ));
        }
    };
    Ok(Json(out))
}

#[derive(Debug, Deserialize)]
pub struct CalendarQuery {
    #[serde(default)]
    pub regime: Option<String>,
}

pub async fn calendar(Query(query): Query<CalendarQuery>) -> Json<Value> {
    let deadlines = tax_calendar(query.regime.as_deref());
    Json(json!({ "count": deadlines.len(), "deadlines": deadlines }))
}

pub async fn list_ext_corpora(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let counts = state.store.list_ext_counts().await?;
    let corpora: Vec<Value> = ExtCorpus::ALL
        .iter()
        .map(|c| {
            let count = counts
                .iter()
                .find(|(k, _)| k == c.as_str())
                .map(|(_, n)| *n)
                .unwrap_or(0);
            json!({
                "corpus": c.as_str(),
                "label": c.label(),
                "license_id": c.license_id(),
                "documents": count,
            })
        })
        .collect();
    Ok(Json(json!({ "corpora": corpora })))
}

#[derive(Debug, Deserialize)]
pub struct ExtSearchQuery {
    pub q: String,
    #[serde(default)]
    pub corpus: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
}

pub async fn search_ext_corpora(
    State(state): State<AppState>,
    Query(query): Query<ExtSearchQuery>,
) -> Result<Json<Value>, ApiError> {
    let q = query.q.trim();
    if q.is_empty() {
        return Err(ApiError::bad_request("EMPTY_QUERY", "q must not be empty"));
    }
    let filter: Option<ExtCorpus> = match query.corpus.as_deref() {
        Some(s) if !s.trim().is_empty() => Some(
            s.parse()
                .map_err(|e: String| ApiError::bad_request("INVALID_CORPUS", e))?,
        ),
        _ => None,
    };
    let limit = query.limit.unwrap_or(15).clamp(1, 50);
    let hits = state
        .store
        .search_ext_documents(q.to_owned(), filter, limit)
        .await?;
    Ok(Json(json!({ "count": hits.len(), "hits": hits })))
}

pub async fn get_ext_document(
    State(state): State<AppState>,
    Path((corpus_s, source_id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let corpus: ExtCorpus = corpus_s
        .parse()
        .map_err(|e: String| ApiError::bad_request("INVALID_CORPUS", e))?;
    let doc = state
        .store
        .get_ext_document(corpus, source_id)
        .await?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "document not found"))?;
    Ok(Json(serde_json::to_value(doc).unwrap_or(Value::Null)))
}

#[derive(Debug, Deserialize)]
pub struct NotesQuery {
    #[serde(default)]
    pub entity_id: Option<String>,
}

pub async fn list_notes(
    State(state): State<AppState>,
    Query(query): Query<NotesQuery>,
) -> Result<Json<Value>, ApiError> {
    let notes = state.store.list_cabinet_notes(query.entity_id).await?;
    Ok(Json(json!({
        "privacy_scope": "local_private_only",
        "count": notes.len(),
        "notes": notes,
    })))
}

pub async fn list_notes_for_entity(
    State(state): State<AppState>,
    Path(entity_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let notes = state.store.list_cabinet_notes(Some(entity_id)).await?;
    Ok(Json(json!({
        "privacy_scope": "local_private_only",
        "count": notes.len(),
        "notes": notes,
    })))
}

#[derive(Debug, Deserialize)]
pub struct CreateNoteRequest {
    pub entity_id: String,
    #[serde(default = "default_author")]
    pub author: String,
    pub body: String,
    #[serde(default)]
    pub tags: Vec<String>,
}

fn default_author() -> String {
    "cabinet".to_owned()
}

pub async fn create_note(
    State(state): State<AppState>,
    Json(req): Json<CreateNoteRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let entity_id = req.entity_id.trim();
    let body = req.body.trim();
    if entity_id.is_empty() || body.is_empty() {
        return Err(ApiError::bad_request(
            "INVALID_NOTE",
            "entity_id and body are required",
        ));
    }
    if entity_id.chars().count() > 256 || body.chars().count() > 16_384 {
        return Err(ApiError::bad_request(
            "NOTE_TOO_LARGE",
            "entity_id must be <= 256 chars and body <= 16384 chars",
        ));
    }
    if req.tags.len() > 20 || req.tags.iter().any(|t| t.chars().count() > 64) {
        return Err(ApiError::bad_request(
            "INVALID_TAGS",
            "at most 20 tags of <= 64 chars each are permitted",
        ));
    }
    let note = state
        .store
        .add_cabinet_note(entity_id.to_owned(), req.author, body.to_owned(), req.tags)
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(serde_json::to_value(note).unwrap_or(Value::Null)),
    ))
}

pub async fn delete_note(
    State(state): State<AppState>,
    Path(note_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let deleted = state.store.delete_cabinet_note(note_id).await?;
    if !deleted {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "note not found",
        ));
    }
    Ok(Json(json!({ "deleted": true })))
}
