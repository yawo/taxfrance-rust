//! Local HTTP API for the M0 walking skeleton.
//!
//! The route namespace is `/api/v1`. The embedded page is a development source
//! inspector, not the final React SPA; it exists to prove that a search result
//! resolves to an exact half-open span in immutable normalized text with its
//! source dates and provenance visible.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, Query, Request, State};
use axum::http::StatusCode;
use axum::http::header::AUTHORIZATION;
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::NaiveDate;
use frenchadmin_domain::{Corpus, LegalDocument, LegalVersion, TemporalSelection};
use frenchadmin_retrieval::{Embedder, RankedHit, ScoreBreakdown, normalize_query, rrf_fuse};
use frenchadmin_store_sqlite::{
    CorpusStatus, SearchApplicability, SearchHitRecord, SqliteStore, StoreError,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

pub mod google_decider;
pub mod iap;
pub mod mcp;
pub mod routes_dossiers;
pub mod routes_practitioner;
pub mod routes_v1;
pub mod spa;
pub mod store;
pub mod vertex_embed;

use crate::store::{AppStore, AppStoreError};

const INDEX_HTML: &str = include_str!("static/index.html");

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Reader,
    Reviewer,
    Admin,
}

#[derive(Clone, Debug, Default)]
pub struct RbacTokens {
    pub reader: Option<Arc<str>>,
    pub reviewer: Option<Arc<str>>,
    pub admin: Option<Arc<str>>,
}

impl RbacTokens {
    pub fn is_enabled(&self) -> bool {
        self.reader.is_some() || self.reviewer.is_some() || self.admin.is_some()
    }

    pub fn from_env() -> Self {
        let read = |name: &str| {
            std::env::var(name)
                .ok()
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
                .map(Arc::<str>::from)
        };
        Self {
            reader: read("FRENCHADMIN_TOKEN_READER"),
            reviewer: read("FRENCHADMIN_TOKEN_REVIEWER"),
            admin: read("FRENCHADMIN_TOKEN_ADMIN"),
        }
    }

    pub fn resolve_role(&self, presented: &[u8]) -> Option<Role> {
        if let Some(tok) = self.admin.as_deref()
            && constant_time_eq(presented, tok.as_bytes())
        {
            return Some(Role::Admin);
        }
        if let Some(tok) = self.reviewer.as_deref()
            && constant_time_eq(presented, tok.as_bytes())
        {
            return Some(Role::Reviewer);
        }
        if let Some(tok) = self.reader.as_deref()
            && constant_time_eq(presented, tok.as_bytes())
        {
            return Some(Role::Reader);
        }
        None
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AuthIdentity {
    pub authenticated: bool,
    pub role: Role,
    pub email: Option<String>,
    pub method: &'static str,
}

#[derive(Clone)]
pub struct AppState {
    pub store: AppStore,
    pub embedder: Option<Arc<dyn Embedder>>,
    pub decider: Option<Arc<dyn frenchadmin_decider::HostedJevAdapter>>,
    decider_thresholds: frenchadmin_decider::PolicyThresholds,
    decider_calibration_id: Option<String>,
    auth_token: Option<Arc<str>>,
    rbac: RbacTokens,
    iap: Option<iap::IapVerifier>,
    web_dist: Option<Arc<std::path::PathBuf>>,
}

impl AppState {
    pub fn new(store: SqliteStore) -> Self {
        Self::from_app_store(AppStore::Sqlite(store), None)
    }

    pub fn with_auth_token(store: SqliteStore, auth_token: Option<String>) -> Self {
        Self::from_app_store(AppStore::Sqlite(store), auth_token)
    }

    pub fn from_app_store(store: AppStore, auth_token: Option<String>) -> Self {
        Self {
            store,
            embedder: None,
            decider: None,
            decider_thresholds: frenchadmin_decider::PolicyThresholds::default(),
            decider_calibration_id: None,
            auth_token: auth_token.map(Arc::from),
            rbac: RbacTokens::default(),
            iap: None,
            web_dist: spa::resolve_web_dist().map(Arc::new),
        }
    }

    pub fn with_embedder(mut self, embedder: Option<Arc<dyn Embedder>>) -> Self {
        self.embedder = embedder;
        self
    }

    pub fn with_decider(
        mut self,
        decider: Option<Arc<dyn frenchadmin_decider::HostedJevAdapter>>,
    ) -> Self {
        self.decider = decider;
        self
    }

    pub fn with_decider_policy(
        mut self,
        thresholds: frenchadmin_decider::PolicyThresholds,
        calibration_id: Option<String>,
    ) -> Self {
        self.decider_thresholds = thresholds;
        self.decider_calibration_id = calibration_id;
        self
    }

    pub fn with_rbac(mut self, rbac: RbacTokens) -> Self {
        self.rbac = rbac;
        self
    }

    pub fn with_iap(mut self, iap: Option<iap::IapVerifier>) -> Self {
        self.iap = iap;
        self
    }
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/legacy", get(legacy_index))
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .route("/metrics", get(routes_v1::metrics))
        .route("/api/v1/auth/me", get(auth_me))
        .route(
            "/api/synthesize",
            post(routes_v1::legacy_synthesize_disabled),
        )
        .route(
            "/api/v1/synthesize",
            post(routes_v1::legacy_synthesize_disabled),
        )
        .route("/api/v1/corpora", get(corpora))
        .route("/api/v1/search", post(search))
        .route("/api/v1/search/debug", post(routes_v1::search_debug))
        .route("/api/v1/chat", post(routes_v1::chat))
        .route(
            "/api/v1/graph/neighborhood",
            get(routes_v1::graph_neighborhood),
        )
        .route("/api/v1/reviews", get(routes_v1::list_reviews))
        .route("/api/v1/reviews/{item_id}", post(routes_v1::submit_review))
        .route("/api/v1/decisions/{id}", get(routes_v1::get_decision))
        .route(
            "/api/v1/decisions/public-ingest",
            post(decision_public_ingest),
        )
        .route("/api/v1/documents/{corpus}/{source_id}", get(document))
        .route(
            "/api/v1/documents/{corpus}/{source_id}/versions",
            get(document_versions),
        )
        .route(
            "/api/v1/documents/{corpus}/{source_id}/diff",
            get(routes_practitioner::document_diff),
        )
        .route(
            "/api/v1/documents/{corpus}/{source_id}/backlinks",
            get(routes_practitioner::document_backlinks),
        )
        .route(
            "/api/v1/documents/{corpus}/{source_id}/citations",
            get(routes_practitioner::document_citations),
        )
        .route(
            "/api/v1/documents/{corpus}/{source_id}/bundle",
            get(routes_practitioner::document_bundle),
        )
        .route("/api/v1/lookup", get(routes_practitioner::lookup))
        .route(
            "/api/v1/audit-citations",
            post(routes_practitioner::audit_citations),
        )
        .route(
            "/api/v1/audit-opposability",
            post(routes_practitioner::audit_opposability),
        )
        .route(
            "/api/v1/export",
            post(routes_practitioner::export_evidence_pack),
        )
        .route(
            "/api/v1/watchlists",
            get(routes_practitioner::list_watchlists).post(routes_practitioner::create_watchlist),
        )
        .route(
            "/api/v1/watchlists/diff",
            get(routes_practitioner::watch_diff),
        )
        .route(
            "/api/v1/watchlists/feed.xml",
            get(routes_practitioner::watch_feed_atom),
        )
        .route(
            "/api/v1/watchlists/{watch_id}",
            axum::routing::delete(routes_practitioner::delete_watchlist),
        )
        .route(
            "/api/v1/calculators",
            get(routes_practitioner::list_calculators),
        )
        .route(
            "/api/v1/calculators/{kind}",
            post(routes_practitioner::run_calculator),
        )
        .route("/api/v1/calendar", get(routes_practitioner::calendar))
        .route(
            "/api/v1/calendar.ics",
            get(routes_practitioner::calendar_ics),
        )
        .route(
            "/api/v1/procedure/ics",
            post(routes_practitioner::procedure_ics),
        )
        .route(
            "/api/v1/templates",
            get(routes_practitioner::list_templates),
        )
        .route(
            "/api/v1/templates/{template_id}/render",
            post(routes_practitioner::render_template_endpoint),
        )
        .route(
            "/api/v1/health/corpus",
            get(routes_practitioner::corpus_health),
        )
        .route(
            "/api/v1/ext-corpora",
            get(routes_practitioner::list_ext_corpora),
        )
        .route(
            "/api/v1/ext-corpora/search",
            get(routes_practitioner::search_ext_corpora),
        )
        .route(
            "/api/v1/ext-corpora/{corpus}/{source_id}",
            get(routes_practitioner::get_ext_document),
        )
        .route(
            "/api/v1/notes",
            get(routes_practitioner::list_notes).post(routes_practitioner::create_note),
        )
        .route(
            "/api/v1/notes/{id}",
            get(routes_practitioner::list_notes_for_entity)
                .delete(routes_practitioner::delete_note),
        )
        .route(
            "/api/v1/dossiers",
            get(routes_dossiers::list_dossiers).post(routes_dossiers::create_dossier),
        )
        .route(
            "/api/v1/dossiers/{dossier_id}",
            get(routes_dossiers::get_dossier)
                .put(routes_dossiers::update_dossier)
                .delete(routes_dossiers::delete_dossier),
        )
        .route(
            "/api/v1/dossiers/{dossier_id}/items",
            post(routes_dossiers::add_dossier_item),
        )
        .route(
            "/api/v1/dossiers/{dossier_id}/items/{item_id}",
            axum::routing::delete(routes_dossiers::delete_dossier_item),
        )
        .route(
            "/api/v1/dossiers/{dossier_id}/drift",
            get(routes_dossiers::dossier_drift),
        )
        .route(
            "/api/v1/dossiers/{dossier_id}/export",
            post(routes_dossiers::export_dossier),
        )
        .fallback(spa_fallback)
        .layer(middleware::from_fn_with_state(state.clone(), require_auth))
        .with_state(state)
}

fn required_role(method: &axum::http::Method, path: &str) -> Role {
    if path == "/metrics" || path == "/api/v1/decisions/public-ingest" {
        Role::Admin
    } else if path.starts_with("/api/v1/notes") || path.starts_with("/api/v1/dossiers") {
        // Private cabinet notes and client dossiers are restricted to Reviewer+ for ALL methods.
        Role::Reviewer
    } else if matches!(
        method,
        &axum::http::Method::POST | &axum::http::Method::DELETE
    ) && (path.starts_with("/api/v1/reviews/") || path.starts_with("/api/v1/watchlists"))
    {
        Role::Reviewer
    } else {
        Role::Reader
    }
}

async fn require_auth(State(state): State<AppState>, mut request: Request, next: Next) -> Response {
    let has_single = state.auth_token.is_some();
    let has_rbac = state.rbac.is_enabled();
    let has_iap = state.iap.is_some();
    if !has_single && !has_rbac && !has_iap {
        request.extensions_mut().insert(Role::Admin);
        request.extensions_mut().insert(AuthIdentity {
            authenticated: false,
            role: Role::Admin,
            email: None,
            method: "local",
        });
        return next.run(request).await;
    }

    let (granted, identity) = if let Some(auth_hdr) = request.headers().get(AUTHORIZATION) {
        let Some(presented) = auth_hdr
            .to_str()
            .ok()
            .and_then(|value| value.strip_prefix("Bearer "))
            .map(str::as_bytes)
        else {
            return ApiError::unauthorized("UNAUTHORIZED", "a valid bearer token is required")
                .into_response();
        };
        let role = if let Some(expected) = state.auth_token.as_deref()
            && constant_time_eq(presented, expected.as_bytes())
        {
            Some(Role::Admin)
        } else {
            state.rbac.resolve_role(presented)
        };
        let Some(role) = role else {
            return ApiError::unauthorized("UNAUTHORIZED", "a valid bearer token is required")
                .into_response();
        };
        (
            role,
            AuthIdentity {
                authenticated: true,
                role,
                email: None,
                method: "bearer",
            },
        )
    } else if let Some(iap_verifier) = &state.iap
        && let Some(iap_hdr) = request.headers().get(iap::IAP_HEADER)
    {
        let Ok(jwt) = iap_hdr.to_str() else {
            return ApiError::unauthorized("INVALID_IAP_JWT", "malformed IAP assertion header")
                .into_response();
        };
        match iap_verifier.verify_jwt(jwt).await {
            Ok(id) => (
                id.role,
                AuthIdentity {
                    authenticated: true,
                    role: id.role,
                    email: Some(id.email),
                    method: "iap",
                },
            ),
            Err(iap::IapError::EmailNotAllowed(email)) => {
                tracing::warn!(email = %email, "IAP account rejected: not in role allowlist");
                return ApiError::new(
                    StatusCode::FORBIDDEN,
                    "IAP_EMAIL_NOT_ALLOWED",
                    "Google account is not in the IAP allowlist",
                )
                .into_response();
            }
            Err(iap::IapError::JwksUnavailable(msg)) => {
                tracing::error!(error = %msg, "IAP JWKS refresh failed");
                return ApiError::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "IAP_JWKS_UNAVAILABLE",
                    "unable to verify Google IAP signature keys right now",
                )
                .into_response();
            }
            Err(iap::IapError::InvalidToken(msg)) => {
                return ApiError::unauthorized("INVALID_IAP_JWT", msg).into_response();
            }
        }
    } else {
        return ApiError::unauthorized(
            "UNAUTHORIZED",
            "a valid bearer token or Google IAP assertion is required",
        )
        .into_response();
    };

    let needed = required_role(request.method(), request.uri().path());
    if granted < needed {
        return ApiError::new(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            format!("role {:?} is insufficient; {:?} required", granted, needed),
        )
        .into_response();
    }
    request.extensions_mut().insert(granted);
    request.extensions_mut().insert(identity);
    next.run(request).await
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.iter()
        .zip(right)
        .fold(0u8, |difference, (a, b)| difference | (a ^ b))
        == 0
}

pub async fn serve(
    store: SqliteStore,
    addr: SocketAddr,
    auth_token: Option<String>,
) -> std::io::Result<()> {
    serve_with_embedder(store, addr, auth_token, None).await
}

pub async fn serve_with_embedder(
    store: SqliteStore,
    addr: SocketAddr,
    auth_token: Option<String>,
    embedder: Option<Arc<dyn Embedder>>,
) -> std::io::Result<()> {
    serve_app_store(AppStore::Sqlite(store), addr, auth_token, embedder).await
}

pub async fn serve_app_store(
    store: AppStore,
    addr: SocketAddr,
    auth_token: Option<String>,
    embedder: Option<Arc<dyn Embedder>>,
) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let backend = store.backend_name();
    let iap_verifier = iap::IapVerifier::from_env();
    let rbac = RbacTokens::from_env();
    let decider: Option<Arc<dyn frenchadmin_decider::HostedJevAdapter>> =
        google_decider::GoogleDecisionAdapter::from_env().map(|d| Arc::new(d) as _);
    let (decider_thresholds, decider_calibration_id) = load_decider_policy_from_env()?;
    if std::env::var("FRENCHADMIN_EMBED_PROVIDER")
        .ok()
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("vertex"))
        && embedder.is_some()
    {
        tracing::warn!(
            "FRENCHADMIN_EMBED_PROVIDER=vertex is active on serve: search query text is sent to Google Cloud Vertex AI for query embedding"
        );
    }
    tracing::info!(
        %addr,
        backend,
        authenticated = auth_token.is_some() || rbac.is_enabled(),
        iap_enabled = iap_verifier.is_some(),
        hybrid_embedder = embedder.is_some(),
        google_decider = decider.is_some(),
        "serving frenchadmin API"
    );
    axum::serve(
        listener,
        router(
            AppState::from_app_store(store, auth_token)
                .with_embedder(embedder)
                .with_decider(decider)
                .with_decider_policy(decider_thresholds, decider_calibration_id)
                .with_rbac(rbac)
                .with_iap(iap_verifier),
        ),
    )
    .await
}

async fn index(State(state): State<AppState>, uri: axum::http::Uri) -> Response {
    spa::serve_spa(
        state.web_dist.as_deref().map(|p| p.as_path()),
        uri,
        INDEX_HTML,
    )
    .await
}

async fn legacy_index() -> Response {
    let mut res = Html(INDEX_HTML).into_response();
    spa::apply_security_headers(&mut res, "no-cache");
    res
}

async fn spa_fallback(State(state): State<AppState>, uri: axum::http::Uri) -> Response {
    spa::serve_spa(
        state.web_dist.as_deref().map(|p| p.as_path()),
        uri,
        INDEX_HTML,
    )
    .await
}

async fn auth_me(
    State(state): State<AppState>,
    axum::Extension(identity): axum::Extension<AuthIdentity>,
) -> Json<Value> {
    Json(json!({
        "authenticated": identity.authenticated,
        "role": identity.role,
        "email": identity.email,
        "method": identity.method,
        "backend": state.store.backend_name(),
        "google_decider_enabled": state.decider.is_some(),
    }))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PublicIngestDecisionPayload {
    task: frenchadmin_decider::DecisionTask,
    /// Public corpus containing the already-ingested document (caller-supplied
    /// free text is forbidden so client facts/queries cannot cross the seal).
    corpus: Corpus,
    /// Canonical `source_id` of an ingested public document (`LEGIARTI*`, `CETATEXT*`, BOFiP id).
    source_id: String,
    #[serde(default)]
    unit_ordinal: Option<u32>,
    allow_hosted_public_ingest: bool,
    kind: frenchadmin_decider::DecisionKind,
    prompt: String,
    #[serde(default)]
    candidates: Vec<frenchadmin_decider::DecisionCandidate>,
    #[serde(default)]
    corpus_snapshot: Option<String>,
}

fn load_decider_policy_from_env()
-> std::io::Result<(frenchadmin_decider::PolicyThresholds, Option<String>)> {
    let defaults = frenchadmin_decider::PolicyThresholds::default();
    let parse_prob = |key: &str, fallback: f32| -> std::io::Result<f32> {
        match std::env::var(key) {
            Ok(raw) if !raw.trim().is_empty() => {
                let v: f32 = raw.trim().parse().map_err(|_| {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        format!("{key} must be a number in [0.0, 1.0], got {raw:?}"),
                    )
                })?;
                if !v.is_finite() || !(0.0..=1.0).contains(&v) {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        format!("{key} must be finite and in [0.0, 1.0], got {v}"),
                    ));
                }
                Ok(v)
            }
            _ => Ok(fallback),
        }
    };
    let min_probability = parse_prob("FRENCHADMIN_DECIDER_MIN_PROB", defaults.min_probability)?;
    let min_margin = parse_prob("FRENCHADMIN_DECIDER_MIN_MARGIN", defaults.min_margin)?;
    let calibration_approved = std::env::var("FRENCHADMIN_DECIDER_CALIBRATION_APPROVED")
        .ok()
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    let calibration_id = std::env::var("FRENCHADMIN_DECIDER_CALIBRATION_ID")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    Ok((
        frenchadmin_decider::PolicyThresholds {
            min_probability,
            min_margin,
            calibration_approved,
        },
        calibration_id,
    ))
}

async fn decision_public_ingest(
    State(state): State<AppState>,
    axum::Extension(identity): axum::Extension<AuthIdentity>,
    Json(payload): Json<PublicIngestDecisionPayload>,
) -> Result<Json<Value>, ApiError> {
    let Some(decider) = state.decider.clone() else {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "DECIDER_NOT_CONFIGURED",
            "hosted Google Decision API is not enabled (set FRENCHADMIN_DECIDER_PROVIDER=gemini-decision-2)",
        ));
    };
    if !payload.allow_hosted_public_ingest {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "PRIVACY_POLICY_REJECTED",
            "allow_hosted_public_ingest must be true for hosted public-ingest decisions",
        ));
    }
    let Some(doc_view) = state
        .store
        .get_document(payload.corpus, payload.source_id.clone())
        .await?
    else {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "PUBLIC_DOCUMENT_NOT_FOUND",
            format!(
                "no ingested public document found for {}/{}",
                payload.corpus.as_str(),
                payload.source_id
            ),
        ));
    };
    let selected_unit = match payload.unit_ordinal {
        Some(ord) => doc_view
            .units
            .iter()
            .find(|u| u.unit.ordinal == ord)
            .ok_or_else(|| {
                ApiError::new(
                    StatusCode::NOT_FOUND,
                    "TEXT_UNIT_NOT_FOUND",
                    format!("text unit ordinal {ord} not found"),
                )
            })?,
        None => doc_view.units.first().ok_or_else(|| {
            ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "PUBLIC_DOCUMENT_EMPTY",
                "ingested document has no text units",
            )
        })?,
    };
    let state_text = selected_unit.unit.display_text.clone();
    if state_text.trim().is_empty() {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "PUBLIC_DOCUMENT_EMPTY",
            "selected text unit is empty",
        ));
    }
    let source_date = doc_view
        .versions
        .first()
        .and_then(|v| v.publication_date.or(v.valid_from))
        .map(|d| d.to_string());
    let artifact_id = doc_view
        .versions
        .first()
        .map(|v| v.source_artifact_id.0.clone())
        .unwrap_or_default();
    let unit_id = selected_unit.unit.unit_id.to_string();
    let input_digest = selected_unit.unit.content_digest.to_hex();

    let thresholds = &state.decider_thresholds;
    let policy_version = "v1";
    let mut schema_hasher =
        frenchadmin_domain::CanonicalHasher::new("frenchadmin.public_ingest_schema/v1");
    let kind_json = serde_json::to_string(&payload.kind).unwrap_or_default();
    schema_hasher
        .field_str("kind", &kind_json)
        .field_str("prompt", &payload.prompt)
        .field_str("policy_version", policy_version)
        .field_str(
            "min_probability",
            &format!("{:.6}", thresholds.min_probability),
        )
        .field_str("min_margin", &format!("{:.6}", thresholds.min_margin))
        .field_str(
            "calibration_approved",
            if thresholds.calibration_approved {
                "1"
            } else {
                "0"
            },
        )
        .field_opt_str("calibration_id", state.decider_calibration_id.as_deref())
        .field_u64("candidate_count", payload.candidates.len() as u64);
    for c in &payload.candidates {
        let meta = serde_json::to_string(&c.metadata).unwrap_or_default();
        schema_hasher
            .field_str("candidate_id", &c.id)
            .field_str("candidate_label", &c.label)
            .field_str("candidate_meta", &meta);
    }
    let schema_digest = schema_hasher.finish().to_hex();
    let candidate_ids: Vec<String> = payload.candidates.iter().map(|c| c.id.clone()).collect();
    let cache_key = frenchadmin_decider::DecisionCacheKey::compute(
        decider.backend_id(),
        decider.protocol_revision(),
        payload.task,
        &state_text,
        &candidate_ids,
        policy_version,
        &schema_digest,
        source_date.as_deref(),
        payload.corpus_snapshot.as_deref(),
    );
    let decision_id = format!("dec-{}", cache_key.to_hex());
    let actor = identity.email.as_deref().unwrap_or(identity.method);
    if let Some(cached) = state.store.get_decision_record(decision_id.clone()).await? {
        state
            .store
            .append_audit_event(
                actor,
                "decision.public_ingest",
                json!({
                    "decision_id": cached.decision_id,
                    "corpus": payload.corpus.as_str(),
                    "source_id": payload.source_id,
                    "unit_id": unit_id,
                    "artifact_id": artifact_id,
                    "outcome": cached.outcome,
                    "cached": true,
                }),
                None,
                Some(&cached.input_digest),
            )
            .await?;
        return Ok(Json(json!({
            "decision_id": cached.decision_id,
            "cached": true,
            "corpus": payload.corpus.as_str(),
            "source_id": payload.source_id,
            "unit_id": unit_id,
            "artifact_id": artifact_id,
            "input_digest": cached.input_digest,
            "backend": cached.backend_id,
            "protocol_version": cached.protocol_version,
            "outcome": cached.outcome,
            "abstain_reason": cached.abstain_reason,
            "threshold": cached.threshold,
            "calibration_id": cached.calibration_id,
            "duration_ms": 0,
            "result": cached.result_json,
        })));
    }

    let req = frenchadmin_decider::DecisionRequest {
        decision_id: decision_id.clone(),
        state: frenchadmin_decider::DecisionState {
            text: state_text,
            corpus_snapshot: payload.corpus_snapshot,
            source_date,
            // Provenance-verified: loaded directly from immutable ingested public corpus.
            public_corpus_only: true,
        },
        question: frenchadmin_decider::DecisionQuestion {
            kind: payload.kind,
            prompt: payload.prompt,
            schema_digest,
        },
        candidates: payload.candidates,
        model_policy: frenchadmin_decider::ModelPolicy {
            policy_version: policy_version.to_owned(),
            backend_digest: decider.backend_id().to_owned(),
            timeout_ms: 15_000,
            allow_hosted_public_ingest: payload.allow_hosted_public_ingest,
        },
    };
    let sealed = frenchadmin_decider::PublicIngestDecisionRequest::try_new(req).map_err(|e| {
        ApiError::new(
            StatusCode::FORBIDDEN,
            "PRIVACY_POLICY_REJECTED",
            e.to_string(),
        )
    })?;
    let started = std::time::Instant::now();
    let sealed_clone = sealed.clone();
    let decider_clone = decider.clone();
    let wire_res =
        tokio::task::spawn_blocking(move || decider_clone.invoke_public_ingest(&sealed_clone))
            .await
            .map_err(|e| ApiError::internal("TASK_JOIN_ERROR", e.to_string()))?
            .map_err(|e| {
                ApiError::new(
                    StatusCode::BAD_GATEWAY,
                    "DECIDER_UPSTREAM_ERROR",
                    e.to_string(),
                )
            })?;
    let wire_req = frenchadmin_decider::JevWireRequest {
        decision_id: sealed.inner().decision_id.clone(),
        state_text: sealed.inner().state.text.clone(),
        question: sealed.inner().question.clone(),
        candidates: sealed.inner().candidates.clone(),
    };
    let result = frenchadmin_decider::validate_wire_response(&wire_req, wire_res)
        .map_err(|e| ApiError::bad_request("INVALID_DECIDER_RESPONSE", e.to_string()))?;
    let policy_outcome =
        frenchadmin_decider::apply_thresholds(result, &sealed.inner().candidates, thresholds);
    let (outcome_label, abstain_reason, effective_result) = if !thresholds.calibration_approved {
        let reason = frenchadmin_decider::AbstainReason::NoApprovedBackend;
        (
            "abstain".to_owned(),
            Some(reason.as_str().to_owned()),
            frenchadmin_decider::DecisionResult::Abstain {
                reason,
                candidates: sealed.inner().candidates.clone(),
            },
        )
    } else if policy_outcome.accepted.is_some() {
        ("accepted".to_owned(), None, policy_outcome.result)
    } else {
        (
            "abstain".to_owned(),
            policy_outcome.abstain_reason.map(|r| r.as_str().to_owned()),
            policy_outcome.result,
        )
    };
    let candidate_digest = frenchadmin_domain::Sha256Digest::of_bytes(
        serde_json::to_string(&sealed.inner().candidates)
            .unwrap_or_default()
            .as_bytes(),
    )
    .to_hex();
    let record = frenchadmin_decider::DecisionRecord {
        decision_id: decision_id.clone(),
        task: payload.task,
        backend_id: decider.backend_id().to_owned(),
        backend_version: "v1".to_owned(),
        protocol_version: decider.protocol_revision().to_owned(),
        input_digest: input_digest.clone(),
        candidate_digest,
        result_json: serde_json::to_value(&effective_result).unwrap_or(Value::Null),
        outcome: outcome_label.clone(),
        abstain_reason: abstain_reason.clone(),
        threshold: Some(thresholds.min_probability),
        calibration_id: state.decider_calibration_id.clone(),
        policy_version: policy_version.to_owned(),
        created_at: chrono::Utc::now().to_rfc3339(),
        duration_ms: started.elapsed().as_millis() as u64,
        cache_scope: frenchadmin_decider::CacheScope::PublicIngest,
    };
    state.store.put_decision_record(record.clone()).await?;
    state
        .store
        .append_audit_event(
            actor,
            "decision.public_ingest",
            json!({
                "decision_id": decision_id,
                "corpus": payload.corpus.as_str(),
                "source_id": payload.source_id,
                "unit_id": unit_id,
                "artifact_id": artifact_id,
                "outcome": outcome_label,
                "cached": false,
            }),
            None,
            Some(&input_digest),
        )
        .await?;
    Ok(Json(json!({
        "decision_id": decision_id,
        "cached": false,
        "corpus": payload.corpus.as_str(),
        "source_id": payload.source_id,
        "unit_id": unit_id,
        "artifact_id": artifact_id,
        "input_digest": input_digest,
        "backend": decider.backend_id(),
        "protocol_version": decider.protocol_revision(),
        "outcome": outcome_label,
        "abstain_reason": abstain_reason,
        "threshold": thresholds.min_probability,
        "calibration_id": state.decider_calibration_id,
        "top_probability": policy_outcome.top_probability,
        "margin": policy_outcome.margin,
        "duration_ms": record.duration_ms,
        "result": effective_result,
    })))
}

async fn healthz(State(state): State<AppState>) -> Json<Value> {
    Json(json!({
        "status": "ok",
        "service": "frenchadmin",
        "api": "v1",
        "backend": state.store.backend_name(),
    }))
}

async fn readyz(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let status = state.store.database_status().await?;
    Ok(Json(json!({
        "status": if status.integrity == "ok" { "ready" } else { "degraded" },
        "backend": state.store.backend_name(),
        "schema_version": status.schema_version,
        "integrity": status.integrity,
        "fingerprint": status.fingerprint,
    })))
}

async fn corpora(State(state): State<AppState>) -> Result<Json<Vec<CorpusStatus>>, ApiError> {
    Ok(Json(state.store.corpus_status().await?))
}

#[derive(Debug, Deserialize)]
pub(crate) struct SearchRequest {
    query: String,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    offset: usize,
    #[serde(default)]
    sort: Option<String>,
    #[serde(default)]
    modified_since: Option<String>,
    #[serde(default = "default_true")]
    expand_synonyms: bool,
    #[serde(default)]
    facts_date: Option<String>,
    #[serde(default)]
    facets: Option<frenchadmin_retrieval::SearchFacets>,
    #[serde(default = "default_true")]
    include_supplementary: bool,
}

pub(crate) fn default_true() -> bool {
    true
}

#[derive(Debug, Serialize)]
struct SearchResponse {
    query: String,
    expanded_query: Option<frenchadmin_retrieval::ExpandedQuery>,
    facts_date: Option<String>,
    temporal_policy: &'static str,
    retrieval_mode: &'static str,
    embedding_space_id: Option<String>,
    total_available: usize,
    offset: usize,
    has_more: bool,
    facet_counts: frenchadmin_retrieval::FacetCounts,
    hits: Vec<SearchHitDto>,
    supplementary_hits: Vec<frenchadmin_store_sqlite::practitioner::ExtSearchHit>,
}

pub(crate) struct HybridSearchOutcome {
    pub retrieval_mode: &'static str,
    pub embedding_space_id: Option<String>,
    pub expanded_query: Option<frenchadmin_retrieval::ExpandedQuery>,
    pub hits: Vec<(SearchHitRecord, ScoreBreakdown)>,
    pub warnings: Vec<String>,
}

pub(crate) async fn run_hybrid_search(
    state: &AppState,
    raw_query: &str,
    limit: usize,
    facts_date: Option<NaiveDate>,
    facets: Option<&frenchadmin_retrieval::SearchFacets>,
) -> Result<HybridSearchOutcome, ApiError> {
    run_hybrid_search_ext(state, raw_query, limit, facts_date, facets, true).await
}

pub(crate) async fn run_hybrid_search_ext(
    state: &AppState,
    raw_query: &str,
    limit: usize,
    facts_date: Option<NaiveDate>,
    facets: Option<&frenchadmin_retrieval::SearchFacets>,
    expand_synonyms: bool,
) -> Result<HybridSearchOutcome, ApiError> {
    let expanded_query = if expand_synonyms {
        Some(frenchadmin_retrieval::expand_concepts(raw_query))
    } else {
        None
    };
    let effective_raw = expanded_query
        .as_ref()
        .map(|e| e.expanded.as_str())
        .unwrap_or(raw_query);
    let normalized = normalize_query(effective_raw);
    let candidate_limit = (limit * 4).clamp(20, 120);

    let lex_hits = state
        .store
        .search_with_facets(
            normalized.expanded.clone(),
            candidate_limit,
            facts_date,
            facets.cloned(),
        )
        .await?;
    let active_space = state.store.active_embedding_space().await?;

    let mut warnings = Vec::new();
    let (mode, space_id, dense_ranked, sparse_ranked) = match (active_space, state.embedder.clone())
    {
        (Some(space), Some(embedder)) if embedder.space().space_id == space.space_id => {
            let q_text = raw_query.to_owned();
            let emb_res = tokio::task::spawn_blocking(move || embedder.embed_query(&q_text))
                .await
                .map_err(|e| ApiError::internal("TASK_JOIN_ERROR", e.to_string()))?;

            match emb_res {
                Ok(q_emb) => {
                    let d_hits = state
                        .store
                        .search_vectors_for_date(
                            space.space_id.clone(),
                            q_emb.dense,
                            candidate_limit,
                            facts_date,
                        )
                        .await?;
                    let s_hits = if q_emb.sparse.is_empty() {
                        Vec::new()
                    } else {
                        state
                            .store
                            .search_sparse_for_date(
                                space.space_id.clone(),
                                q_emb.sparse,
                                candidate_limit,
                                facts_date,
                            )
                            .await?
                    };
                    let dense_r: Vec<RankedHit> = d_hits
                        .into_iter()
                        .map(|h| RankedHit {
                            id: h.chunk_id,
                            score: f64::from(h.cosine),
                        })
                        .collect();
                    let sparse_r: Vec<RankedHit> = s_hits
                        .into_iter()
                        .map(|h| RankedHit {
                            id: h.chunk_id,
                            score: h.score,
                        })
                        .collect();
                    ("hybrid_rrf", Some(space.space_id), dense_r, sparse_r)
                }
                Err(err) => {
                    warnings.push(format!(
                        "query embedding failed ({err}); fell back to lexical FTS"
                    ));
                    ("lexical_fts", None, Vec::new(), Vec::new())
                }
            }
        }
        (Some(space), Some(embedder)) => {
            warnings.push(format!(
                "active embedding space '{}' does not match loaded embedder space '{}'; refusing cross-space mix, fell back to lexical FTS",
                space.space_id,
                embedder.space().space_id
            ));
            ("lexical_fts", None, Vec::new(), Vec::new())
        }
        (Some(space), None) => {
            warnings.push(format!(
                "active embedding space '{}' exists but server started without a local embedder; fell back to lexical FTS",
                space.space_id
            ));
            ("lexical_fts", None, Vec::new(), Vec::new())
        }
        (None, _) => ("lexical_fts", None, Vec::new(), Vec::new()),
    };

    if mode == "lexical_fts" {
        let mut out = Vec::new();
        for (idx, hit) in lex_hits.into_iter().take(limit).enumerate() {
            let breakdown = ScoreBreakdown {
                lexical_rank: Some(idx + 1),
                lexical_score: Some(hit.score),
                fused_rrf: hit.score,
                final_score: hit.score,
                ..ScoreBreakdown::default()
            };
            out.push((hit, breakdown));
        }
        return Ok(HybridSearchOutcome {
            retrieval_mode: mode,
            embedding_space_id: space_id,
            expanded_query,
            hits: out,
            warnings,
        });
    }

    let mut lex_map: std::collections::HashMap<String, SearchHitRecord> =
        std::collections::HashMap::with_capacity(lex_hits.len());
    let lex_ranked: Vec<RankedHit> = lex_hits
        .into_iter()
        .map(|h| {
            let id = h.chunk.chunk_id.to_string();
            let score = h.score;
            lex_map.insert(id.clone(), h);
            RankedHit { id, score }
        })
        .collect();

    let fused = rrf_fuse(
        &lex_ranked,
        &dense_ranked,
        &sparse_ranked,
        60.0,
        1.0,
        1.0,
        0.5,
    );
    let mut out = Vec::new();
    for cand in fused {
        if out.len() >= limit {
            break;
        }
        let hit_opt = if let Some(mut h) = lex_map.remove(&cand.id) {
            h.score = cand.scores.final_score;
            Some(h)
        } else {
            state
                .store
                .load_search_hit_by_chunk_id(cand.id.clone(), facts_date, cand.scores.final_score)
                .await?
        };
        if let Some(hit) = hit_opt {
            out.push((hit, cand.scores));
        }
    }

    Ok(HybridSearchOutcome {
        retrieval_mode: mode,
        embedding_space_id: space_id,
        expanded_query,
        hits: out,
        warnings,
    })
}

#[derive(Debug, Serialize)]
pub(crate) struct SearchHitDto {
    score: f64,
    applicability: SearchApplicability,
    #[serde(skip_serializing_if = "Option::is_none")]
    highlight_html: Option<String>,
    document: DocumentSummary,
    version: VersionDto,
    unit: UnitSummary,
    chunk: ChunkSummary,
    citation: CitationDto,
}

#[derive(Debug, Serialize)]
struct CitationDto {
    start_byte: u32,
    end_byte: u32,
    before: String,
    quote: String,
    after: String,
    truncated_before: bool,
    truncated_after: bool,
}

#[derive(Debug, Serialize)]
struct DocumentSummary {
    corpus: String,
    source_id: String,
    document_kind: String,
    parent_source_id: Option<String>,
    title: Option<String>,
    canonical_uri: Option<String>,
}

#[derive(Debug, Serialize)]
struct VersionDto {
    version_id: String,
    version_key: String,
    valid_from: Option<String>,
    valid_to: Option<String>,
    validity_state: String,
    publication_date: Option<String>,
    status: String,
    source_artifact_id: String,
}

#[derive(Debug, Serialize)]
struct UnitSummary {
    unit_id: String,
    unit_kind: String,
    ordinal: u32,
    title_context: Option<String>,
    display_text: String,
    source_path: String,
    source_element_path: String,
}

#[derive(Debug, Serialize)]
struct ChunkSummary {
    chunk_id: String,
    chunker_version: String,
    ordinal: u32,
    byte_start: u32,
    byte_end: u32,
    text: String,
}

#[derive(Debug, Serialize)]
struct DocumentResponse {
    document: DocumentSummary,
    versions: Vec<VersionDto>,
    units: Vec<UnitDto>,
    source: Option<SourceDto>,
    temporal: Option<TemporalSelection>,
}

#[derive(Debug, Serialize)]
struct UnitDto {
    unit_id: String,
    unit_kind: String,
    ordinal: u32,
    title_context: Option<String>,
    display_text: String,
    source_path: String,
    source_element_path: String,
    content_digest: String,
    chunks: Vec<ChunkSummary>,
}

#[derive(Debug, Serialize)]
struct SourceDto {
    artifact_id: String,
    source_key: String,
    source_url: String,
    sha256: String,
    byte_length: u64,
    retrieved_at: String,
    license_id: String,
    local_path: String,
}

#[derive(Debug, Serialize)]
struct VersionsResponse {
    document: DocumentSummary,
    versions: Vec<VersionDto>,
}

async fn search(
    State(state): State<AppState>,
    payload: Result<Json<SearchRequest>, JsonRejection>,
) -> Result<Json<SearchResponse>, ApiError> {
    let Json(request) = payload.map_err(|rejection| {
        ApiError::new(rejection.status(), "INVALID_REQUEST", rejection.body_text())
    })?;
    let query = request.query.trim().to_owned();
    if query.is_empty() {
        return Err(ApiError::bad_request(
            "EMPTY_QUERY",
            "query must not be empty",
        ));
    }
    if query.chars().count() > 500 {
        return Err(ApiError::bad_request(
            "QUERY_TOO_LONG",
            "query must be at most 500 characters",
        ));
    }

    let limit = request.limit.unwrap_or(10).clamp(1, 50);
    let offset = request.offset.min(500);
    let facts_date = match request.facts_date.as_deref() {
        Some(value) if !value.trim().is_empty() => Some(parse_date(value)?),
        _ => None,
    };
    let modified_since = match request.modified_since.as_deref() {
        Some(value) if !value.trim().is_empty() => Some(parse_date(value)?),
        _ => None,
    };
    let fetch_window = (offset + limit).clamp(limit, 120);

    // Preserve SQL pre-filtering for SearchFacets (zero rank-50 truncation).
    let mut outcome = run_hybrid_search_ext(
        &state,
        &query,
        fetch_window,
        facts_date,
        request.facets.as_ref(),
        request.expand_synonyms,
    )
    .await?;
    if let Some(ms) = modified_since {
        outcome.hits.retain(|(hit, _)| {
            hit.version
                .publication_date
                .or(hit.version.valid_from)
                .map(|d| d >= ms)
                .unwrap_or(false)
        });
    }
    let mut facet_counts = frenchadmin_retrieval::FacetCounts::default();
    for (hit, _) in &outcome.hits {
        facet_counts.record(hit.document.corpus.as_str(), &hit.version.raw_metadata);
    }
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
    }
    match request
        .sort
        .as_deref()
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("date_desc") => {
            outcome.hits.sort_by(|(a, _), (b, _)| {
                let da = a.version.publication_date.or(a.version.valid_from);
                let db = b.version.publication_date.or(b.version.valid_from);
                db.cmp(&da)
            });
        }
        Some("authority_tier") => {
            let tier = |c: &str| match c {
                "legi" => 0u8,
                "bofip" => 1,
                "jade" => 2,
                _ => 3,
            };
            outcome.hits.sort_by(|(a, _), (b, _)| {
                tier(a.document.corpus.as_str())
                    .cmp(&tier(b.document.corpus.as_str()))
                    .then_with(|| b.score.total_cmp(&a.score))
            });
        }
        _ => {}
    }
    let total_available = outcome.hits.len();
    let has_more = offset + limit < total_available;
    let paged_hits: Vec<SearchHitDto> = outcome
        .hits
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|(h, _)| {
            let hl =
                frenchadmin_retrieval::build_highlighted_html_snippet(&h.chunk.text, &query, 240);
            let mut dto = hit_to_dto(h);
            dto.highlight_html = Some(hl);
            dto
        })
        .collect();

    let supplementary_hits = if request.include_supplementary {
        let corp_filter: Vec<String> = request
            .facets
            .as_ref()
            .map(|f| f.corpora.clone())
            .unwrap_or_default();
        let wants_ext = corp_filter.is_empty()
            || corp_filter.iter().any(|c| {
                matches!(
                    c.to_ascii_lowercase().as_str(),
                    "rep_min" | "convention_fiscale" | "judilibre_cass"
                )
            });
        if wants_ext {
            let mut ext = state
                .store
                .search_ext_documents(query.clone(), None, limit.min(10))
                .await?;
            if !corp_filter.is_empty() {
                ext.retain(|h| {
                    corp_filter
                        .iter()
                        .any(|c| c.eq_ignore_ascii_case(&h.corpus))
                });
            }
            if let Some(d) = facts_date {
                let ds = d.to_string();
                ext.retain(|h| match (h.valid_from.as_deref(), h.valid_to.as_deref()) {
                    (Some(vf), Some(vt)) => ds.as_str() >= vf && ds.as_str() < vt,
                    (Some(vf), None) => ds.as_str() >= vf,
                    _ => false,
                });
            }
            ext
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };

    Ok(Json(SearchResponse {
        query,
        expanded_query: outcome.expanded_query,
        facts_date: facts_date.map(|date| date.to_string()),
        temporal_policy: if facts_date.is_some() {
            "strict"
        } else {
            "none"
        },
        retrieval_mode: outcome.retrieval_mode,
        embedding_space_id: outcome.embedding_space_id,
        total_available,
        offset,
        has_more,
        facet_counts,
        hits: paged_hits,
        supplementary_hits,
    }))
}

#[derive(Debug, Deserialize)]
struct DocumentQuery {
    #[serde(default)]
    facts_date: Option<String>,
}

async fn document(
    State(state): State<AppState>,
    Path((corpus, source_id)): Path<(String, String)>,
    Query(query): Query<DocumentQuery>,
) -> Result<Json<DocumentResponse>, ApiError> {
    let corpus = parse_corpus(&corpus)?;
    let view = state
        .store
        .get_document(corpus, source_id)
        .await?
        .ok_or_else(|| ApiError::not_found("DOCUMENT_NOT_FOUND", "document not found"))?;

    let temporal = match query.facts_date.as_deref() {
        Some(value) if !value.trim().is_empty() => {
            let date = parse_date(value)?;
            Some(
                state
                    .store
                    .select_as_of(view.document.document_id, date)
                    .await?,
            )
        }
        _ => None,
    };

    Ok(Json(DocumentResponse {
        document: document_summary(&view.document),
        versions: view.versions.iter().map(version_dto).collect(),
        units: view
            .units
            .iter()
            .map(|entry| UnitDto {
                unit_id: entry.unit.unit_id.to_string(),
                unit_kind: entry.unit.unit_kind.clone(),
                ordinal: entry.unit.ordinal,
                title_context: entry.unit.title_context.clone(),
                display_text: entry.unit.display_text.clone(),
                source_path: entry.unit.source_path.clone(),
                source_element_path: entry.unit.source_element_path.clone(),
                content_digest: entry.unit.content_digest.to_hex(),
                chunks: entry.chunks.iter().map(chunk_dto).collect(),
            })
            .collect(),
        source: view.source.as_ref().map(source_dto),
        temporal,
    }))
}

async fn document_versions(
    State(state): State<AppState>,
    Path((corpus, source_id)): Path<(String, String)>,
) -> Result<Json<VersionsResponse>, ApiError> {
    let corpus = parse_corpus(&corpus)?;
    let view = state
        .store
        .get_document(corpus, source_id)
        .await?
        .ok_or_else(|| ApiError::not_found("DOCUMENT_NOT_FOUND", "document not found"))?;

    Ok(Json(VersionsResponse {
        document: document_summary(&view.document),
        versions: view.versions.iter().map(version_dto).collect(),
    }))
}

pub(crate) fn hit_to_dto(hit: SearchHitRecord) -> SearchHitDto {
    let citation = citation_dto(&hit);
    SearchHitDto {
        score: hit.score,
        applicability: hit.applicability,
        highlight_html: None,
        document: document_summary(&hit.document),
        version: version_dto(&hit.version),
        unit: UnitSummary {
            unit_id: hit.unit.unit_id.to_string(),
            unit_kind: hit.unit.unit_kind.clone(),
            ordinal: hit.unit.ordinal,
            title_context: hit.unit.title_context.clone(),
            display_text: hit.unit.display_text.clone(),
            source_path: hit.unit.source_path.clone(),
            source_element_path: hit.unit.source_element_path.clone(),
        },
        chunk: chunk_dto(&hit.chunk),
        citation,
    }
}

fn citation_dto(hit: &SearchHitRecord) -> CitationDto {
    let text = &hit.unit.display_text;
    let start = (hit.chunk.byte_start as usize).min(text.len());
    let end = (hit.chunk.byte_end as usize).min(text.len());
    let start = floor_char_boundary(text, start);
    let end = ceil_char_boundary(text, end.max(start));

    let before_full = &text[..start];
    let quote = text[start..end].to_owned();
    let after_full = &text[end..];

    let (before, truncated_before) = tail_chars(before_full, 600);
    let (after, truncated_after) = head_chars(after_full, 600);

    CitationDto {
        start_byte: start as u32,
        end_byte: end as u32,
        before,
        quote,
        after,
        truncated_before,
        truncated_after,
    }
}

fn document_summary(document: &LegalDocument) -> DocumentSummary {
    DocumentSummary {
        corpus: document.corpus.to_string(),
        source_id: document.source_id.clone(),
        document_kind: document.document_kind.clone(),
        parent_source_id: document.parent_source_id.clone(),
        title: document.title.clone(),
        canonical_uri: document.canonical_uri.clone(),
    }
}

fn version_dto(version: &LegalVersion) -> VersionDto {
    VersionDto {
        version_id: version.version_id.to_string(),
        version_key: version.version_key.clone(),
        valid_from: version.valid_from.map(|value| value.to_string()),
        valid_to: version.valid_to.map(|value| value.to_string()),
        validity_state: version.validity_state.to_string(),
        publication_date: version.publication_date.map(|value| value.to_string()),
        status: version.status.clone(),
        source_artifact_id: version.source_artifact_id.0.clone(),
    }
}

fn chunk_dto(chunk: &frenchadmin_domain::Chunk) -> ChunkSummary {
    ChunkSummary {
        chunk_id: chunk.chunk_id.to_string(),
        chunker_version: chunk.chunker_version.clone(),
        ordinal: chunk.ordinal,
        byte_start: chunk.byte_start,
        byte_end: chunk.byte_end,
        text: chunk.text.clone(),
    }
}

fn source_dto(source: &frenchadmin_domain::SourceArtifact) -> SourceDto {
    SourceDto {
        artifact_id: source.artifact_id.0.clone(),
        source_key: source.source_key.clone(),
        source_url: source.source_url.clone(),
        sha256: source.sha256.to_hex(),
        byte_length: source.byte_length,
        retrieved_at: source.retrieved_at.to_rfc3339(),
        license_id: source.license_id.clone(),
        local_path: source.local_path.clone(),
    }
}

fn parse_corpus(value: &str) -> Result<Corpus, ApiError> {
    value
        .parse()
        .map_err(|_| ApiError::bad_request("UNKNOWN_CORPUS", format!("unknown corpus {value:?}")))
}

pub(crate) fn parse_date(value: &str) -> Result<NaiveDate, ApiError> {
    NaiveDate::parse_from_str(value, "%Y-%m-%d").map_err(|_| {
        ApiError::unprocessable(
            "INVALID_DATE",
            format!("facts_date must be an ISO date (YYYY-MM-DD), got {value:?}"),
        )
    })
}

fn floor_char_boundary(text: &str, mut index: usize) -> usize {
    index = index.min(text.len());
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn ceil_char_boundary(text: &str, mut index: usize) -> usize {
    index = index.min(text.len());
    while index < text.len() && !text.is_char_boundary(index) {
        index += 1;
    }
    index
}

fn tail_chars(text: &str, max: usize) -> (String, bool) {
    let mut chars: Vec<char> = text.chars().collect();
    if chars.len() <= max {
        return (text.to_owned(), false);
    }
    chars.drain(..chars.len() - max);
    (format!("…{}", chars.into_iter().collect::<String>()), true)
}

fn head_chars(text: &str, max: usize) -> (String, bool) {
    let mut chars = text.chars();
    let mut output = String::new();
    for _ in 0..max {
        match chars.next() {
            Some(character) => output.push(character),
            None => return (text.to_owned(), false),
        }
    }
    if chars.next().is_some() {
        output.push('…');
        (output, true)
    } else {
        (text.to_owned(), false)
    }
}

#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
    retryable: bool,
    details: Value,
}

impl ApiError {
    fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            retryable: false,
            details: Value::Null,
        }
    }

    fn bad_request(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, code, message)
    }

    fn unprocessable(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, code, message)
    }

    fn not_found(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, code, message)
    }

    fn unauthorized(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, code, message)
    }

    fn internal(code: &'static str, message: impl Into<String>) -> Self {
        let mut error = Self::new(StatusCode::INTERNAL_SERVER_ERROR, code, message);
        error.retryable = true;
        error
    }
}

impl From<StoreError> for ApiError {
    fn from(error: StoreError) -> Self {
        Self::internal("STORE_ERROR", error.to_string())
    }
}

impl From<AppStoreError> for ApiError {
    fn from(error: AppStoreError) -> Self {
        match error {
            AppStoreError::NotFound => Self::not_found("NOT_FOUND", "record not found"),
            other => Self::internal("STORE_ERROR", other.to_string()),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = json!({
            "code": self.code,
            "message": self.message,
            "request_id": Uuid::new_v4().to_string(),
            "retryable": self.retryable,
            "details": self.details,
        });
        (self.status, Json(body)).into_response()
    }
}
