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
    IrCompleteRequest, IrRequest, IsRequest, MicroRequest, PfuVsBaremeRequest,
    StructureCompareRequest, TvaAcomptesRequest, TvaFranchiseRequest, calculate_ir,
    calculate_ir_complete, calculate_is, calculate_micro, calculate_tva_acomptes,
    check_tva_franchise, compare_pfu_vs_bareme, compare_structures, tax_calendar,
};
use frenchadmin_domain::ics::{CalendarEvent, render_ics_calendar};
use frenchadmin_domain::procedure::{
    PenaltiesRequest, ReclamationRequest, RectificationRequest, RepriseRequest,
    calculate_penalties, calculate_reclamation_deadline, calculate_rectification_deadline,
    calculate_reprise,
};
use frenchadmin_domain::{Corpus, diff_text};
use frenchadmin_parser::ExtCorpus;
use frenchadmin_retrieval::{
    AuditCandidate, CitationAuditStatus, ExportEvidenceItem, ExportPackInput,
    MAX_AUDIT_INPUT_BYTES, OpposabilityEntry, OpposabilityReport, VersionSnapshot,
    bofip_authority_profile, build_audit_report, build_opposability_report,
    classify_core_version_for_audit, evaluate_core_opposability, evaluate_ext_opposability,
    external_audit_item, jade_authority_profile, legi_authority_profile, lookup_key_for_mention,
    parse_lookup_query, render_audit_markdown, render_evidence_html, render_evidence_markdown,
    render_opposability_markdown,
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
/// When `?spans=true`, also returns non-overlapping inline citation spans (`unit_id`, `start`,
/// `end`, `raw`, `resolved_target`, `status`, `valid_from`, `official_url`) for safe DOM linking.
#[derive(Debug, Default, Deserialize)]
pub struct CitationsQuery {
    #[serde(default)]
    pub spans: bool,
}

pub async fn document_citations(
    State(state): State<AppState>,
    Path((corpus_s, source_id)): Path<(String, String)>,
    Query(query): Query<CitationsQuery>,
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
    let mut spans = Vec::new();
    for u in &view.units {
        let mentions =
            frenchadmin_crossref::extract_mentions(&u.unit.display_text, None, None, &[], false);
        let mut last_end = 0usize;
        for m in mentions {
            if let frenchadmin_crossref::ParsedExpression::External {
                external_kind,
                identifier,
            } = &m.expression
            {
                let url = frenchadmin_crossref::external_official_url(*external_kind, identifier);
                let key = format!("{external_kind:?}:{identifier}");
                if seen.insert(key) {
                    citations.push(json!({
                        "kind": external_kind,
                        "identifier": identifier,
                        "official_url": url,
                    }));
                }
                if query.spans
                    && m.span.start >= last_end
                    && m.span.end <= u.unit.display_text.len()
                {
                    last_end = m.span.end;
                    spans.push(json!({
                        "unit_id": u.unit.unit_id.to_string(),
                        "start": m.span.start,
                        "end": m.span.end,
                        "raw": m.raw_surface,
                        "resolved_target": Value::Null,
                        "status": "external_only",
                        "valid_from": Value::Null,
                        "official_url": url,
                    }));
                }
            } else if query.spans
                && m.span.start >= last_end
                && m.span.end <= u.unit.display_text.len()
                && let Some(key) = lookup_key_for_mention(&m)
            {
                last_end = m.span.end;
                let top = state
                    .store
                    .lookup_documents(key, 1)
                    .await
                    .ok()
                    .and_then(|v| v.into_iter().next());
                let (resolved_target, status, valid_from, official_url) = match top {
                    Some(t) => {
                        let vf = if let Ok(tc) = t.corpus.parse::<Corpus>() {
                            state
                                .store
                                .get_document(tc, t.source_id.clone())
                                .await
                                .ok()
                                .flatten()
                                .and_then(|dv| {
                                    dv.versions
                                        .last()
                                        .and_then(|v| v.valid_from.map(|d| d.to_string()))
                                })
                        } else {
                            None
                        };
                        (
                            Some(
                                json!({ "corpus": t.corpus, "source_id": t.source_id, "title": t.title }),
                            ),
                            "resolved",
                            vf,
                            t.canonical_uri,
                        )
                    }
                    None => (None, "unresolved", None, None),
                };
                spans.push(json!({
                    "unit_id": u.unit.unit_id.to_string(),
                    "start": m.span.start,
                    "end": m.span.end,
                    "raw": m.raw_surface,
                    "resolved_target": resolved_target,
                    "status": status,
                    "valid_from": valid_from,
                    "official_url": official_url,
                }));
            }
        }
    }
    if query.spans {
        Ok(Json(json!({
            "corpus": corpus_s,
            "source_id": source_id,
            "count": citations.len(),
            "citations": citations,
            "span_count": spans.len(),
            "spans": spans,
        })))
    } else {
        Ok(Json(json!({
            "corpus": corpus_s,
            "source_id": source_id,
            "count": citations.len(),
            "citations": citations,
        })))
    }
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
    let mut opp_refs: Vec<OpposabilityRef> = outcome
        .hits
        .iter()
        .map(|(h, _)| OpposabilityRef {
            corpus: h.document.corpus.to_string(),
            source_id: h.document.source_id.clone(),
        })
        .collect();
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
            opp_refs.push(OpposabilityRef {
                corpus: ext.corpus.clone(),
                source_id: ext.source_id.clone(),
            });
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
    let opposability = if opp_refs.is_empty() {
        None
    } else {
        Some(run_opposability_audit(&state.store, &opp_refs, facts_date).await?)
    };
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
            { "id": "ir_complete", "title": "IR complet (décote, plafonnement QF, CEHR)", "cgi_ref": "CGI art. 197 / 223 sexies" },
            { "id": "is", "title": "Impôt sur les sociétés PME (15 % / 25 %)", "cgi_ref": "CGI art. 219 I-b" },
            { "id": "tva", "title": "Franchise en base de TVA (2025/2026)", "cgi_ref": "CGI art. 293 B" },
            { "id": "tva_acomptes", "title": "Acomptes TVA régime réel simplifié (55 % / 40 %)", "cgi_ref": "CGI art. 287" },
            { "id": "micro", "title": "Micro-BIC / Micro-BNC (plafonds & abattements 2026)", "cgi_ref": "CGI art. 50-0 / 102 ter" },
            { "id": "pfu", "title": "PFU (30 % 2025 / 31,4 % 2026) vs barème (abattement 40 %)", "cgi_ref": "CGI art. 200 A / 158, 3-2°" },
            { "id": "structure", "title": "Comparateur Micro vs EURL (IS) vs SASU (IS)", "cgi_ref": "CGI art. 219 / 200 A / 50-0" },
            { "id": "reprise", "title": "Délai de reprise / prescription fiscale", "cgi_ref": "LPF art. L. 169–L. 186" },
            { "id": "reclamation", "title": "Délai de réclamation contentieuse", "cgi_ref": "LPF art. R.* 196-1 / R.* 196-2" },
            { "id": "rectification", "title": "Délai de réponse à proposition de rectification", "cgi_ref": "LPF art. L. 57" },
            { "id": "penalties", "title": "Intérêts de retard & majorations", "cgi_ref": "CGI art. 1727 / 1728 / 1729" }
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
        "ir_complete" => {
            let req: IrCompleteRequest =
                serde_json::from_value(payload).map_err(|e| bad(e.to_string()))?;
            serde_json::to_value(calculate_ir_complete(&req).map_err(bad)?).unwrap_or(Value::Null)
        }
        "tva_acomptes" => {
            let req: TvaAcomptesRequest =
                serde_json::from_value(payload).map_err(|e| bad(e.to_string()))?;
            serde_json::to_value(calculate_tva_acomptes(&req).map_err(bad)?).unwrap_or(Value::Null)
        }
        "structure" => {
            let req: StructureCompareRequest =
                serde_json::from_value(payload).map_err(|e| bad(e.to_string()))?;
            serde_json::to_value(compare_structures(&req).map_err(bad)?).unwrap_or(Value::Null)
        }
        "reprise" => {
            let req: RepriseRequest =
                serde_json::from_value(payload).map_err(|e| bad(e.to_string()))?;
            serde_json::to_value(calculate_reprise(&req).map_err(bad)?).unwrap_or(Value::Null)
        }
        "reclamation" => {
            let req: ReclamationRequest =
                serde_json::from_value(payload).map_err(|e| bad(e.to_string()))?;
            serde_json::to_value(calculate_reclamation_deadline(&req).map_err(bad)?)
                .unwrap_or(Value::Null)
        }
        "rectification" => {
            let req: RectificationRequest =
                serde_json::from_value(payload).map_err(|e| bad(e.to_string()))?;
            serde_json::to_value(calculate_rectification_deadline(&req).map_err(bad)?)
                .unwrap_or(Value::Null)
        }
        "penalties" => {
            let req: PenaltiesRequest =
                serde_json::from_value(payload).map_err(|e| bad(e.to_string()))?;
            serde_json::to_value(calculate_penalties(&req).map_err(bad)?).unwrap_or(Value::Null)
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

// ---- Step 1: Draft Citation Auditor & Step 2: Opposability Report ----

#[derive(Debug, Clone, Deserialize)]
pub struct OpposabilityRef {
    pub corpus: String,
    pub source_id: String,
}

#[derive(Debug, Deserialize)]
pub struct AuditCitationsRequest {
    pub text: String,
    #[serde(default)]
    pub facts_date: Option<String>,
    #[serde(default)]
    pub format: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct AuditOpposabilityRequest {
    pub refs: Vec<OpposabilityRef>,
    #[serde(default)]
    pub facts_date: Option<String>,
    #[serde(default)]
    pub format: Option<String>,
}

pub(crate) fn to_version_snapshots(
    versions: &[frenchadmin_domain::LegalVersion],
) -> Vec<VersionSnapshot> {
    versions
        .iter()
        .map(|v| VersionSnapshot {
            version_id: v.version_id.to_string(),
            version_key: v.version_key.clone(),
            valid_from: v.valid_from,
            valid_to: v.valid_to,
            publication_date: v.publication_date,
            status: if v.status.is_empty() {
                None
            } else {
                Some(v.status.clone())
            },
        })
        .collect()
}

pub(crate) fn jade_publication_tier(raw: &Value) -> Option<String> {
    let raw_tier = raw
        .pointer("/meta_juri_admin/publi_recueil")
        .or_else(|| raw.pointer("/meta_juri/publie"))
        .and_then(Value::as_str)?;
    let up = raw_tier.trim().to_ascii_uppercase();
    match up.as_str() {
        "A" => Some("Publié au Recueil Lebon".to_owned()),
        "B" => Some("Mentionné aux tables du Recueil Lebon".to_owned()),
        "C" => Some("Inédit".to_owned()),
        "" => None,
        _ => Some(raw_tier.to_owned()),
    }
}

pub async fn run_citation_audit(
    store: &crate::store::AppStore,
    text: &str,
    facts_date: Option<chrono::NaiveDate>,
) -> Result<frenchadmin_retrieval::CitationAuditReport, crate::store::AppStoreError> {
    let mentions = frenchadmin_crossref::extract_mentions(text, None, facts_date, &[], false);
    let mut items = Vec::with_capacity(mentions.len());
    for m in &mentions {
        if let Some(ext) = external_audit_item(m) {
            items.push(ext);
            continue;
        }
        let Some(lookup_key) = lookup_key_for_mention(m) else {
            continue;
        };
        let mut matches = store.lookup_documents(lookup_key.clone(), 5).await?;
        if matches.is_empty() && m.normalized_surface != lookup_key {
            matches = store
                .lookup_documents(m.normalized_surface.clone(), 5)
                .await?;
        }
        if matches.is_empty() {
            items.push(frenchadmin_retrieval::CitationAuditItem {
                start: m.span.start,
                end: m.span.end,
                raw_surface: m.raw_surface.clone(),
                normalized_surface: m.normalized_surface.clone(),
                status: CitationAuditStatus::Unresolved,
                corpus: None,
                source_id: None,
                title: None,
                version_status: None,
                valid_from: None,
                valid_to: None,
                publication_date: None,
                official_url: None,
                warnings: vec![
                    "Référence introuvable dans le corpus local (vérifier le périmètre ingéré)."
                        .to_owned(),
                ],
                candidates: Vec::new(),
            });
            continue;
        }
        // Check if multiple distinct core docs match ambiguously
        if matches.len() > 1 {
            let distinct: Vec<AuditCandidate> = matches
                .iter()
                .map(|cand| AuditCandidate {
                    corpus: cand.corpus.clone(),
                    source_id: cand.source_id.clone(),
                    title: cand.title.clone(),
                })
                .collect();
            let first = &matches[0];
            let second = &matches[1];
            // Only flag ambiguous if both have same corpus and look equally unspecific
            if first.corpus == second.corpus
                && !m
                    .raw_surface
                    .to_ascii_uppercase()
                    .contains(&first.source_id.to_ascii_uppercase())
            {
                items.push(frenchadmin_retrieval::CitationAuditItem {
                    start: m.span.start,
                    end: m.span.end,
                    raw_surface: m.raw_surface.clone(),
                    normalized_surface: m.normalized_surface.clone(),
                    status: CitationAuditStatus::Ambiguous,
                    corpus: None,
                    source_id: None,
                    title: None,
                    version_status: None,
                    valid_from: None,
                    valid_to: None,
                    publication_date: None,
                    official_url: None,
                    warnings: vec![format!(
                        "{} candidats correspondent à cette mention ; préciser le code ou l'identifiant.",
                        distinct.len()
                    )],
                    candidates: distinct,
                });
                continue;
            }
        }
        let top = &matches[0];
        if let Ok(corpus) = top.corpus.parse::<Corpus>()
            && let Some(view) = store.get_document(corpus, top.source_id.clone()).await?
        {
            let snapshots = to_version_snapshots(&view.versions);
            items.push(classify_core_version_for_audit(
                m,
                &top.corpus,
                &top.source_id,
                view.document.title.clone(),
                &snapshots,
                facts_date,
                view.document.canonical_uri.clone(),
            ));
            continue;
        }
        // Fallback for supplementary documents
        items.push(frenchadmin_retrieval::CitationAuditItem {
            start: m.span.start,
            end: m.span.end,
            raw_surface: m.raw_surface.clone(),
            normalized_surface: m.normalized_surface.clone(),
            status: CitationAuditStatus::Active,
            corpus: Some(top.corpus.clone()),
            source_id: Some(top.source_id.clone()),
            title: top.title.clone(),
            version_status: None,
            valid_from: None,
            valid_to: None,
            publication_date: None,
            official_url: top.canonical_uri.clone(),
            warnings: if top.corpus == "rep_min" && !top.opposable_l80a {
                vec!["Réponse ministérielle sans date JO explicite : opposabilité L. 80 A non confirmée.".to_owned()]
            } else {
                Vec::new()
            },
            candidates: Vec::new(),
        });
    }
    Ok(build_audit_report(facts_date, items))
}

pub async fn run_opposability_audit(
    store: &crate::store::AppStore,
    refs: &[OpposabilityRef],
    facts_date: Option<chrono::NaiveDate>,
) -> Result<OpposabilityReport, crate::store::AppStoreError> {
    let mut entries = Vec::with_capacity(refs.len());
    for r in refs.iter().take(100) {
        let corpus_s = r.corpus.trim().to_ascii_lowercase();
        let source_id = r.source_id.trim();
        if source_id.is_empty() {
            continue;
        }
        if let Ok(corpus) = corpus_s.parse::<Corpus>() {
            if let Some(view) = store.get_document(corpus, source_id.to_owned()).await? {
                let snapshots = to_version_snapshots(&view.versions);
                let tier = if corpus_s == "jade" {
                    view.versions
                        .last()
                        .and_then(|v| jade_publication_tier(&v.raw_metadata))
                } else {
                    None
                };
                let backlinks_count = if corpus_s == "jade" {
                    let eid = format!("{corpus_s}:{source_id}");
                    store
                        .incoming_citations(eid, facts_date, 50)
                        .await
                        .ok()
                        .map(|b| b.len())
                } else {
                    None
                };
                entries.push(evaluate_core_opposability(
                    &corpus_s,
                    source_id,
                    view.document.title.clone(),
                    &snapshots,
                    facts_date,
                    tier,
                    backlinks_count,
                    view.document.canonical_uri.clone(),
                ));
                continue;
            }
        } else if let Ok(ext_corpus) = corpus_s.parse::<ExtCorpus>()
            && let Some(ext) = store
                .get_ext_document(ext_corpus, source_id.to_owned())
                .await?
        {
            let pd = ext
                .publication_date
                .as_deref()
                .and_then(|s| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok());
            let vf = ext
                .valid_from
                .as_deref()
                .and_then(|s| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok());
            let vt = ext
                .valid_to
                .as_deref()
                .and_then(|s| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok());
            entries.push(evaluate_ext_opposability(
                &ext.corpus,
                &ext.source_id,
                Some(ext.title),
                pd,
                vf,
                vt,
                ext.opposable_l80a,
                facts_date,
                ext.canonical_uri,
            ));
            continue;
        }
        entries.push(OpposabilityEntry {
            corpus: corpus_s,
            source_id: source_id.to_owned(),
            title: None,
            facts_date: facts_date.map(|d| d.to_string()),
            status: frenchadmin_retrieval::OpposabilityStatus::UnknownDates,
            opposable_l80a: false,
            retroactive_publication: false,
            applicable_version: None,
            publication_tier: None,
            later_backlinks_count: None,
            warnings: vec!["Document introuvable dans le corpus local.".to_owned()],
            notes: Vec::new(),
            official_url: None,
        });
    }
    Ok(build_opposability_report(facts_date, entries))
}

pub async fn audit_citations(
    State(state): State<AppState>,
    Json(req): Json<AuditCitationsRequest>,
) -> Result<Response, ApiError> {
    if req.text.len() > MAX_AUDIT_INPUT_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "PAYLOAD_TOO_LARGE",
            format!("text exceeds maximum size of {MAX_AUDIT_INPUT_BYTES} bytes"),
        ));
    }
    if req.text.trim().is_empty() {
        return Err(ApiError::bad_request(
            "EMPTY_TEXT",
            "text must not be empty",
        ));
    }
    let facts_date = match req.facts_date.as_deref() {
        Some(v) if !v.trim().is_empty() => Some(parse_date(v)?),
        _ => None,
    };
    let report = run_citation_audit(&state.store, &req.text, facts_date).await?;
    if matches!(
        req.format
            .as_deref()
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("markdown" | "md")
    ) {
        return Ok((
            [(CONTENT_TYPE, "text/markdown; charset=utf-8")],
            render_audit_markdown(&report),
        )
            .into_response());
    }
    Ok(Json(serde_json::to_value(report).unwrap_or(Value::Null)).into_response())
}
pub async fn audit_opposability(
    State(state): State<AppState>,
    Json(req): Json<AuditOpposabilityRequest>,
) -> Result<Response, ApiError> {
    if req.refs.is_empty() {
        return Err(ApiError::bad_request(
            "EMPTY_REFS",
            "refs must contain at least one document reference",
        ));
    }
    if req.refs.len() > 100 {
        return Err(ApiError::bad_request(
            "TOO_MANY_REFS",
            "at most 100 references per request are permitted",
        ));
    }
    let facts_date = match req.facts_date.as_deref() {
        Some(v) if !v.trim().is_empty() => Some(parse_date(v)?),
        _ => None,
    };
    let report = run_opposability_audit(&state.store, &req.refs, facts_date).await?;
    if matches!(
        req.format
            .as_deref()
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("markdown" | "md")
    ) {
        return Ok((
            [(CONTENT_TYPE, "text/markdown; charset=utf-8")],
            render_opposability_markdown(&report),
        )
            .into_response());
    }
    Ok(Json(serde_json::to_value(report).unwrap_or(Value::Null)).into_response())
}

// ---- Step 4: .ics exports ----

#[derive(Debug, Deserialize)]
pub struct CalendarIcsQuery {
    #[serde(default)]
    pub regime: Option<String>,
    #[serde(default = "default_ics_year")]
    pub year: i32,
}

fn default_ics_year() -> i32 {
    2026
}

pub async fn calendar_ics(Query(query): Query<CalendarIcsQuery>) -> Result<Response, ApiError> {
    let year = query.year.clamp(2020, 2100);
    let deadlines = tax_calendar(query.regime.as_deref());
    let events: Vec<CalendarEvent> = deadlines
        .into_iter()
        .enumerate()
        .filter_map(|(i, dl)| {
            let rule_low = dl.deadline_rule.to_lowercase();
            let (m, d) = if rule_low.contains("janvier") {
                (1, 15)
            } else if rule_low.contains("mai") {
                (5, 15)
            } else if rule_low.contains("juillet") {
                (7, 15)
            } else if rule_low.contains("décembre") || rule_low.contains("decembre") {
                (12, 15)
            } else {
                ((i as u32 % 12) + 1, 15)
            };
            chrono::NaiveDate::from_ymd_opt(year, m, d).map(|date| CalendarEvent {
                summary: format!("{} ({})", dl.obligation, dl.form),
                date,
                description: format!(
                    "{} — {} (règle : {})",
                    dl.regime, dl.cgi_ref, dl.deadline_rule
                ),
                category: dl.regime.to_owned(),
            })
        })
        .collect();
    let ics = render_ics_calendar(&format!("Échéancier Fiscal {year}"), &events);
    Ok((
        [
            (CONTENT_TYPE, "text/calendar; charset=utf-8"),
            (
                axum::http::header::CONTENT_DISPOSITION,
                "attachment; filename=\"echeancier-fiscal.ics\"",
            ),
        ],
        ics,
    )
        .into_response())
}

#[derive(Debug, Deserialize)]
pub struct ProcedureIcsItem {
    pub summary: String,
    pub date: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_proc_cat")]
    pub category: String,
}

fn default_proc_cat() -> String {
    "CONTENTIEUX".to_owned()
}

#[derive(Debug, Deserialize)]
pub struct ProcedureIcsRequest {
    #[serde(default = "default_ics_title")]
    pub calendar_name: String,
    pub events: Vec<ProcedureIcsItem>,
}

fn default_ics_title() -> String {
    "Échéances Contentieuses FrenchAdmin".to_owned()
}

pub async fn procedure_ics(Json(req): Json<ProcedureIcsRequest>) -> Result<Response, ApiError> {
    if req.events.is_empty() || req.events.len() > 200 {
        return Err(ApiError::bad_request(
            "INVALID_EVENTS",
            "events must contain between 1 and 200 entries",
        ));
    }
    let mut events = Vec::with_capacity(req.events.len());
    for ev in req.events {
        let date = parse_date(&ev.date)?;
        events.push(CalendarEvent {
            summary: ev.summary,
            date,
            description: ev.description,
            category: ev.category,
        });
    }
    let ics = render_ics_calendar(&req.calendar_name, &events);
    Ok((
        [
            (CONTENT_TYPE, "text/calendar; charset=utf-8"),
            (
                axum::http::header::CONTENT_DISPOSITION,
                "attachment; filename=\"procedure-fiscale.ics\"",
            ),
        ],
        ics,
    )
        .into_response())
}

// ---- Step 5: Deterministic Procedural Templates ----

pub async fn list_templates() -> Json<Value> {
    Json(json!({ "templates": frenchadmin_retrieval::TEMPLATES }))
}

#[derive(Debug, Deserialize)]
pub struct RenderTemplateRequest {
    #[serde(default)]
    pub client_name: Option<String>,
    #[serde(default)]
    pub dossier_ref: Option<String>,
    #[serde(default)]
    pub facts_date: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub refs: Vec<OpposabilityRef>,
    #[serde(default = "default_template_format")]
    pub format: String,
}

fn default_template_format() -> String {
    "json".to_owned()
}

pub async fn render_template_endpoint(
    State(state): State<AppState>,
    Path(template_id): Path<String>,
    Json(req): Json<RenderTemplateRequest>,
) -> Result<Response, ApiError> {
    let facts_date = match req.facts_date.as_deref() {
        Some(s) if !s.trim().is_empty() => Some(parse_date(s)?),
        _ => None,
    };
    let mut citations = Vec::new();
    for r in &req.refs {
        let cs = r.corpus.trim().to_ascii_lowercase();
        let sid = r.source_id.trim();
        let (title, official_url) = if let Ok(c) = cs.parse::<Corpus>() {
            match state.store.get_document(c, sid.to_owned()).await? {
                Some(v) => (v.document.title, v.document.canonical_uri),
                None => (None, None),
            }
        } else if let Ok(ec) = cs.parse::<ExtCorpus>() {
            match state.store.get_ext_document(ec, sid.to_owned()).await? {
                Some(e) => (Some(e.title), e.canonical_uri),
                None => (None, None),
            }
        } else {
            (None, None)
        };
        citations.push(frenchadmin_retrieval::TemplateCitation {
            corpus: cs,
            source_id: sid.to_owned(),
            title,
            official_url,
        });
    }
    let opposability = if req.refs.is_empty() {
        None
    } else {
        Some(run_opposability_audit(&state.store, &req.refs, facts_date).await?)
    };
    let rendered =
        frenchadmin_retrieval::render_template(&frenchadmin_retrieval::TemplateRenderInput {
            template_id,
            client_name: req.client_name,
            dossier_ref: req.dossier_ref,
            facts_date: req.facts_date,
            summary: req.summary,
            citations,
            opposability,
        })
        .map_err(|e| ApiError::new(StatusCode::NOT_FOUND, "UNKNOWN_TEMPLATE", e))?;
    match req.format.to_ascii_lowercase().as_str() {
        "html" => Ok((
            [(CONTENT_TYPE, "text/html; charset=utf-8")],
            frenchadmin_retrieval::render_template_html(&rendered),
        )
            .into_response()),
        "markdown" | "md" => Ok((
            [(CONTENT_TYPE, "text/markdown; charset=utf-8")],
            rendered.markdown,
        )
            .into_response()),
        _ => Ok(Json(serde_json::to_value(rendered).unwrap_or(Value::Null)).into_response()),
    }
}

// ---- Step 8: 360° "Dossier d'article" Bundle ----

#[derive(Debug, Deserialize)]
pub struct BundleQuery {
    #[serde(default)]
    pub facts_date: Option<String>,
}

pub async fn document_bundle(
    State(state): State<AppState>,
    role_ext: Option<axum::Extension<crate::Role>>,
    Path((corpus_s, source_id)): Path<(String, String)>,
    Query(query): Query<BundleQuery>,
) -> Result<Json<Value>, ApiError> {
    let corpus: Corpus = corpus_s.parse().map_err(|_| {
        ApiError::bad_request("INVALID_CORPUS", format!("unknown corpus {corpus_s:?}"))
    })?;
    let facts_date = match query.facts_date.as_deref() {
        Some(s) if !s.trim().is_empty() => Some(parse_date(s)?),
        _ => None,
    };
    let view = state
        .store
        .get_document(corpus, source_id.clone())
        .await?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "document not found"))?;
    let entity_id = format!("{}:{}", corpus.as_str(), source_id);
    let mut backlinks = state
        .store
        .incoming_citations(entity_id.clone(), facts_date, 100)
        .await?;
    if backlinks.is_empty() {
        backlinks = state
            .store
            .incoming_citations(source_id.clone(), facts_date, 100)
            .await?;
    }
    let doctrine_bofip: Vec<_> = backlinks
        .iter()
        .filter(|b| b.source_corpus.as_deref() == Some("bofip"))
        .cloned()
        .collect();
    let jurisprudence_jade: Vec<_> = backlinks
        .iter()
        .filter(|b| b.source_corpus.as_deref() == Some("jade"))
        .cloned()
        .collect();
    let autres_textes: Vec<_> = backlinks
        .iter()
        .filter(|b| !matches!(b.source_corpus.as_deref(), Some("bofip" | "jade")))
        .cloned()
        .collect();

    let ext_q = view
        .document
        .title
        .clone()
        .unwrap_or_else(|| source_id.clone());
    let ext_hits = state
        .store
        .search_ext_documents(ext_q, None, 12)
        .await
        .unwrap_or_default();
    let rep_min: Vec<_> = ext_hits
        .iter()
        .filter(|e| e.corpus == "rep_min")
        .cloned()
        .collect();
    let conventions: Vec<_> = ext_hits
        .iter()
        .filter(|e| e.corpus == "convention_fiscale")
        .cloned()
        .collect();
    let judilibre: Vec<_> = ext_hits
        .iter()
        .filter(|e| e.corpus == "judilibre_cass")
        .cloned()
        .collect();

    let can_read_notes = role_ext
        .map(|axum::Extension(r)| r >= crate::Role::Reviewer)
        .unwrap_or(!state.rbac.is_enabled());
    let cabinet_notes = if can_read_notes {
        state
            .store
            .list_cabinet_notes(Some(entity_id.clone()))
            .await
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let opp = run_opposability_audit(
        &state.store,
        &[OpposabilityRef {
            corpus: corpus_s.clone(),
            source_id: source_id.clone(),
        }],
        facts_date,
    )
    .await?;

    Ok(Json(json!({
        "entity_id": entity_id,
        "facts_date": facts_date.map(|d| d.to_string()),
        "texte": {
            "document": view.document,
            "version_count": view.versions.len(),
            "opposability": opp.items.first(),
            "autres_textes": autres_textes,
        },
        "doctrine_opposable": {
            "bofip": doctrine_bofip,
            "rep_min": rep_min,
        },
        "jurisprudence": {
            "jade": jurisprudence_jade,
            "judilibre_cass": judilibre,
        },
        "conventions_fiscales": conventions,
        "cabinet_notes_included": can_read_notes,
        "cabinet_notes": cabinet_notes,
    })))
}

// ---- Step 11: Watch Atom Feed ----

pub async fn watch_feed_atom(
    State(state): State<AppState>,
    Query(query): Query<WatchDiffQuery>,
) -> Result<Response, ApiError> {
    let matches = state.store.watch_diff(query.since_run_id).await?;
    let mut entries = Vec::with_capacity(matches.len());
    for m in matches {
        let mut word_changes_preview = Vec::new();
        if let Ok(c) = m.corpus.parse::<Corpus>()
            && let Ok(Some(view)) = state.store.get_document(c, m.source_id.clone()).await
            && view.versions.len() >= 2
        {
            let before_v = &view.versions[view.versions.len() - 2];
            let after_v = &view.versions[view.versions.len() - 1];
            let body_for = |vid| {
                view.units
                    .iter()
                    .filter(|u| u.unit.version_id == Some(vid))
                    .map(|u| u.unit.display_text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            let d = diff_text(
                &body_for(before_v.version_id),
                &body_for(after_v.version_id),
            );
            word_changes_preview = d.word_changes.into_iter().take(3).collect();
        }
        // Privacy: public Atom feed ALWAYS leaves affected_dossiers empty.
        entries.push(frenchadmin_retrieval::WatchDigestEntry {
            watch_id: m.watch_id,
            label: m.label,
            pattern: m.pattern,
            match_reason: m.match_reason,
            corpus: m.corpus,
            source_id: m.source_id,
            title: m.title,
            observed_at: m.observed_at,
            word_changes_preview,
            affected_dossiers: Vec::new(),
        });
    }
    let updated = entries
        .first()
        .map(|e| e.observed_at.clone())
        .unwrap_or_else(|| Utc::now().to_rfc3339());
    let xml = frenchadmin_retrieval::render_watch_atom(
        "FrenchAdmin — Veille Fiscale",
        &updated,
        &entries,
    );
    Ok(([(CONTENT_TYPE, "application/atom+xml; charset=utf-8")], xml).into_response())
}

// ---- Step 12: Corpus Trust & Freshness ----

pub async fn corpus_health(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let report = state.store.corpus_health_report().await?;
    Ok(Json(serde_json::to_value(report).unwrap_or(Value::Null)))
}
