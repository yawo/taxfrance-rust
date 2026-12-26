//! Opt-in Google Cloud Vertex AI Decisions API backend (`gemini-decision-2`).
//!
//! Disabled by default (`RuleOnlyDecider` remains the safe local default).
//! Enable explicitly with `FRENCHADMIN_DECIDER_PROVIDER=gemini-decision-2`
//! (and `FRENCHADMIN_DECIDER_PROJECT` / `FRENCHADMIN_VERTEX_PROJECT` /
//! `GOOGLE_CLOUD_PROJECT`).
//!
//! Privacy seal:
//! - Implements `frenchadmin_decider::HostedJevAdapter`, which accepts ONLY
//!   `PublicIngestDecisionRequest` (`public_corpus_only == true` AND
//!   `allow_hosted_public_ingest == true`). It cannot be called with user
//!   queries, client facts, or private dossiers.
//! - Uses Vertex AI's global Decisions endpoint with IAM auth from the Cloud
//!   Run metadata server (zero stored API keys).

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use frenchadmin_decider::{
    DecisionError, DecisionKind, HostedJevAdapter, JevWireRequest, JevWireResponse, Probability,
    PublicIngestDecisionRequest, ScoreLevel,
};
use serde_json::{Value, json};

use crate::vertex_embed::{
    fetch_metadata_token, is_safe_segment, post_json_https, post_json_https_with_header_timeout,
};

pub const DEFAULT_GOOGLE_DECISION_MODEL: &str = "gemini-decision-2";
pub const GOOGLE_DECISION_PROTOCOL_REVISION: &str = "google-decisions-v1beta1";
pub const GEMINI_API_DECISIONS_URL: &str =
    "https://generativelanguage.googleapis.com/v1beta/decisions";

const TOKEN_REFRESH_MARGIN: Duration = Duration::from_secs(300);
const MAX_RETRIES: u32 = 3;
const MAX_INPUT_CHARS: usize = 120_000;

#[derive(Clone)]
pub struct GoogleDecisionConfig {
    pub project: String,
    pub model: String,
    /// When set (via `FRENCHADMIN_GEMINI_API_KEY` or `GEMINI_API_KEY`), routes
    /// through the Gemini Developer Decisions API (`x-goog-api-key`) instead of
    /// Vertex AI's shared preview endpoint. Redacted in `Debug`; never logged.
    pub gemini_api_key: Option<String>,
}

impl std::fmt::Debug for GoogleDecisionConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GoogleDecisionConfig")
            .field("project", &self.project)
            .field("model", &self.model)
            .field(
                "gemini_api_key",
                &self.gemini_api_key.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

impl GoogleDecisionConfig {
    pub fn new(
        project: impl Into<String>,
        model: impl Into<String>,
    ) -> Result<Self, DecisionError> {
        let project = project.into().trim().to_owned();
        let model = model.into().trim().to_owned();
        if !is_safe_segment(&project, true) {
            return Err(DecisionError::Unavailable(format!(
                "invalid GCP project id for Google Decision API: {project:?}"
            )));
        }
        if !is_safe_segment(&model, false) {
            return Err(DecisionError::Unavailable(format!(
                "invalid Google Decision model name: {model:?}"
            )));
        }
        Ok(Self {
            project,
            model,
            gemini_api_key: None,
        })
    }

    pub fn with_api_key(mut self, api_key: impl Into<String>) -> Self {
        let trimmed = api_key.into().trim().to_owned();
        if !trimmed.is_empty() {
            self.gemini_api_key = Some(trimmed);
        }
        self
    }

    pub fn from_env() -> Option<Result<Self, DecisionError>> {
        let provider = std::env::var("FRENCHADMIN_DECIDER_PROVIDER")
            .ok()
            .map(|v| v.trim().to_ascii_lowercase())
            .filter(|v| !v.is_empty())?;
        if provider != "gemini-decision-2" && provider != "google-decision" && provider != "google"
        {
            return None;
        }
        let api_key = std::env::var("FRENCHADMIN_GEMINI_API_KEY")
            .or_else(|_| std::env::var("GEMINI_API_KEY"))
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let project = match std::env::var("FRENCHADMIN_DECIDER_PROJECT")
            .or_else(|_| std::env::var("FRENCHADMIN_VERTEX_PROJECT"))
            .or_else(|_| std::env::var("GOOGLE_CLOUD_PROJECT"))
        {
            Ok(p) => p,
            Err(_) if api_key.is_some() => "gemini-api".to_owned(),
            Err(_) => {
                return Some(Err(DecisionError::Unavailable(
                    "FRENCHADMIN_DECIDER_PROJECT or GEMINI_API_KEY is required for gemini-decision-2"
                        .to_owned(),
                )));
            }
        };
        let model = std::env::var("FRENCHADMIN_DECIDER_MODEL")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_GOOGLE_DECISION_MODEL.to_owned());
        Some(Self::new(project, model).map(|cfg| match api_key {
            Some(k) => cfg.with_api_key(k),
            None => cfg,
        }))
    }

    pub fn decisions_url(&self) -> String {
        if self.gemini_api_key.is_some() {
            GEMINI_API_DECISIONS_URL.to_owned()
        } else {
            format!(
                "https://aiplatform.googleapis.com/v1beta1/projects/{}/locations/global/decisions",
                self.project
            )
        }
    }
}

struct CachedToken {
    token: String,
    expires_at: Instant,
}

pub struct GoogleDecisionAdapter {
    config: GoogleDecisionConfig,
    token_cache: Mutex<Option<CachedToken>>,
}

impl GoogleDecisionAdapter {
    pub fn new(config: GoogleDecisionConfig) -> Self {
        Self {
            config,
            token_cache: Mutex::new(None),
        }
    }

    pub fn from_env() -> Option<Self> {
        match GoogleDecisionConfig::from_env()? {
            Ok(cfg) => Some(Self::new(cfg)),
            Err(err) => {
                tracing::error!(error = %err, "Google Decision API configuration invalid; staying disabled");
                None
            }
        }
    }

    pub fn model(&self) -> &str {
        &self.config.model
    }

    fn access_token(&self, force_refresh: bool) -> Result<String, DecisionError> {
        if let Ok(explicit) = std::env::var("FRENCHADMIN_VERTEX_TOKEN") {
            let trimmed = explicit.trim();
            if !trimmed.is_empty() {
                return Ok(trimmed.to_owned());
            }
        }
        {
            let guard = self.token_cache.lock().unwrap_or_else(|e| e.into_inner());
            if !force_refresh
                && let Some(cached) = guard.as_ref()
                && Instant::now() < cached.expires_at
            {
                return Ok(cached.token.clone());
            }
        }
        let (token, ttl) =
            fetch_metadata_token().map_err(|e| DecisionError::Unavailable(e.to_string()))?;
        let expires_at = Instant::now() + ttl.saturating_sub(TOKEN_REFRESH_MARGIN);
        let mut guard = self.token_cache.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(CachedToken {
            token: token.clone(),
            expires_at,
        });
        Ok(token)
    }
}

impl HostedJevAdapter for GoogleDecisionAdapter {
    fn backend_id(&self) -> &str {
        &self.config.model
    }

    fn protocol_revision(&self) -> &str {
        GOOGLE_DECISION_PROTOCOL_REVISION
    }

    fn invoke_public_ingest(
        &self,
        request: &PublicIngestDecisionRequest,
    ) -> Result<JevWireResponse, DecisionError> {
        let inner = request.inner();
        let wire_req = JevWireRequest {
            decision_id: inner.decision_id.clone(),
            state_text: inner.state.text.clone(),
            question: inner.question.clone(),
            candidates: inner.candidates.clone(),
        };
        let payload = build_decisions_payload(&self.config.model, &wire_req)?;
        let body_bytes = serde_json::to_vec(&payload)
            .map_err(|e| DecisionError::Unavailable(format!("serialize decision payload: {e}")))?;
        let url = self.config.decisions_url();

        let timeout_secs = (inner.model_policy.timeout_ms.clamp(1_000, 60_000)).div_ceil(1_000);
        let mut force_refresh = false;
        let mut backoff_ms = 300u64;
        for attempt in 0..=MAX_RETRIES {
            let (status, resp_body) = if let Some(api_key) = self.config.gemini_api_key.as_deref() {
                post_json_https_with_header_timeout(
                    &url,
                    "x-goog-api-key",
                    api_key,
                    &body_bytes,
                    timeout_secs,
                )
                .map_err(|e| DecisionError::Unavailable(e.to_string()))?
            } else {
                let token = self.access_token(force_refresh)?;
                force_refresh = false;
                if timeout_secs == 60 {
                    post_json_https(&url, &token, &body_bytes)
                } else {
                    post_json_https_with_header_timeout(
                        &url,
                        "Authorization",
                        &format!("Bearer {token}"),
                        &body_bytes,
                        timeout_secs,
                    )
                }
                .map_err(|e| DecisionError::Unavailable(e.to_string()))?
            };
            match status {
                200..=299 => {
                    return parse_decisions_response(&resp_body, &wire_req);
                }
                401 if attempt == 0 && self.config.gemini_api_key.is_none() => {
                    force_refresh = true;
                    continue;
                }
                429 | 500..=599 if attempt < MAX_RETRIES => {
                    tracing::warn!(
                        status,
                        attempt,
                        backoff_ms,
                        "retrying transient Google Decision API error"
                    );
                    thread::sleep(Duration::from_millis(backoff_ms));
                    backoff_ms = (backoff_ms * 2).min(5_000);
                }
                _ => {
                    let snippet: String = String::from_utf8_lossy(&resp_body)
                        .chars()
                        .take(300)
                        .collect();
                    return Err(DecisionError::Unavailable(format!(
                        "Google Decision API HTTP {status}: {snippet}"
                    )));
                }
            }
        }
        Err(DecisionError::Unavailable(
            "Google Decision API exhausted retries".to_owned(),
        ))
    }
}

pub(crate) fn build_decisions_payload(
    model: &str,
    req: &JevWireRequest,
) -> Result<Value, DecisionError> {
    let q_obj = match req.question.kind {
        DecisionKind::Noul => json!({
            "type": "noul",
            "instructions": req.question.prompt,
        }),
        DecisionKind::Choice => {
            if req.candidates.is_empty() {
                return Err(DecisionError::MalformedResponse(
                    "Choice question requires at least one candidate".to_owned(),
                ));
            }
            let mut criteria = BTreeMap::new();
            for c in &req.candidates {
                criteria.insert(c.id.as_str(), c.label.as_str());
            }
            json!({
                "type": "choice",
                "instructions": req.question.prompt,
                "criteria": criteria,
            })
        }
        DecisionKind::Score => {
            if req.candidates.len() < 2 {
                return Err(DecisionError::MalformedResponse(
                    "Score question requires at least two ordered rubric levels".to_owned(),
                ));
            }
            let criteria: Vec<&str> = req.candidates.iter().map(|c| c.label.as_str()).collect();
            json!({
                "type": "score",
                "instructions": req.question.prompt,
                "criteria": criteria,
            })
        }
    };
    if req.state_text.chars().count() > MAX_INPUT_CHARS {
        return Err(DecisionError::Unavailable(format!(
            "state text exceeds maximum length of {MAX_INPUT_CHARS} characters"
        )));
    }
    Ok(json!({
        "model": model,
        "input": req.state_text,
        "questions": {
            "q": q_obj
        }
    }))
}

pub(crate) fn parse_decisions_response(
    body: &[u8],
    req: &JevWireRequest,
) -> Result<JevWireResponse, DecisionError> {
    let root: Value = serde_json::from_slice(body)
        .map_err(|e| DecisionError::MalformedResponse(format!("invalid JSON: {e}")))?;
    let ans = root
        .pointer("/answers/q")
        .ok_or_else(|| DecisionError::MalformedResponse("response missing answers.q".to_owned()))?;
    match req.question.kind {
        DecisionKind::Noul => {
            let p_yes = ans.get("noul").and_then(Value::as_f64).ok_or_else(|| {
                DecisionError::MalformedResponse("noul answer missing numeric field".to_owned())
            })? as f32;
            Ok(JevWireResponse::Noul { p_yes })
        }
        DecisionKind::Choice => {
            let selected = ans
                .get("choice")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    DecisionError::MalformedResponse(
                        "choice answer missing string field".to_owned(),
                    )
                })?
                .to_owned();
            let probs_obj = ans
                .get("probabilities")
                .and_then(Value::as_object)
                .ok_or_else(|| {
                    DecisionError::MalformedResponse(
                        "choice answer missing probabilities".to_owned(),
                    )
                })?;
            let allowed_ids: std::collections::BTreeSet<&str> =
                req.candidates.iter().map(|c| c.id.as_str()).collect();
            let mut probabilities = Vec::with_capacity(probs_obj.len());
            for (k, v) in probs_obj {
                if !allowed_ids.contains(k.as_str()) {
                    return Err(DecisionError::MalformedResponse(format!(
                        "choice probability key {k:?} is not in declared candidates"
                    )));
                }
                let p = v.as_f64().ok_or_else(|| {
                    DecisionError::MalformedResponse(format!(
                        "choice probability for {k:?} is not numeric"
                    ))
                })? as f32;
                probabilities.push(Probability { id: k.clone(), p });
            }
            probabilities.sort_by(|a, b| b.p.total_cmp(&a.p).then_with(|| a.id.cmp(&b.id)));
            let confidence = ans
                .get("confidence")
                .and_then(Value::as_f64)
                .map(|c| c as f32);
            Ok(JevWireResponse::Choice {
                selected,
                probabilities,
                confidence,
            })
        }
        DecisionKind::Score => {
            let expected_value = ans.get("score").and_then(Value::as_f64).ok_or_else(|| {
                DecisionError::MalformedResponse("score answer missing numeric score".to_owned())
            })? as f32;
            let probs_obj = ans
                .get("probabilities")
                .and_then(Value::as_object)
                .ok_or_else(|| {
                    DecisionError::MalformedResponse(
                        "score answer missing probabilities".to_owned(),
                    )
                })?;
            let ordered_levels: Vec<ScoreLevel> = req
                .candidates
                .iter()
                .enumerate()
                .map(|(i, c)| ScoreLevel {
                    level: i as i32,
                    label: c.label.clone(),
                })
                .collect();
            let allowed_ids: std::collections::BTreeSet<&str> =
                req.candidates.iter().map(|c| c.id.as_str()).collect();
            let mut probabilities = Vec::with_capacity(probs_obj.len());
            for (k, v) in probs_obj {
                if !allowed_ids.contains(k.as_str()) {
                    return Err(DecisionError::MalformedResponse(format!(
                        "score probability key {k:?} is not in declared candidates"
                    )));
                }
                let p = v.as_f64().ok_or_else(|| {
                    DecisionError::MalformedResponse(format!(
                        "score probability for {k:?} is not numeric"
                    ))
                })? as f32;
                probabilities.push(Probability { id: k.clone(), p });
            }
            probabilities.sort_by(|a, b| a.id.cmp(&b.id));
            let confidence = ans
                .get("confidence")
                .and_then(Value::as_f64)
                .map(|c| c as f32);
            Ok(JevWireResponse::Score {
                expected_value,
                ordered_levels,
                probabilities,
                confidence,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use frenchadmin_decider::{
        DecisionCandidate, DecisionQuestion, DecisionRequest, DecisionState, ModelPolicy,
        validate_wire_response,
    };

    fn sample_req(kind: DecisionKind, candidates: Vec<DecisionCandidate>) -> JevWireRequest {
        JevWireRequest {
            decision_id: "d-1".to_owned(),
            state_text: "Article 209 du CGI".to_owned(),
            question: DecisionQuestion {
                kind,
                prompt: "Evaluate".to_owned(),
                schema_digest: "abc".to_owned(),
            },
            candidates,
        }
    }

    #[test]
    fn builds_and_parses_live_noul_choice_score_shapes() {
        let cfg = GoogleDecisionConfig::new("crmhotep-482020", "gemini-decision-2").unwrap();
        assert_eq!(
            cfg.decisions_url(),
            "https://aiplatform.googleapis.com/v1beta1/projects/crmhotep-482020/locations/global/decisions"
        );

        let noul_req = sample_req(DecisionKind::Noul, vec![]);
        let noul_payload = build_decisions_payload("gemini-decision-2", &noul_req).unwrap();
        assert_eq!(noul_payload["questions"]["q"]["type"], "noul");
        let noul_resp = br#"{"answers":{"q":{"confidence":0.945,"noul":0.945,"type":"noul"}}}"#;
        let parsed = parse_decisions_response(noul_resp, &noul_req).unwrap();
        assert!(validate_wire_response(&noul_req, parsed).is_ok());

        let choice_req = sample_req(
            DecisionKind::Choice,
            vec![
                DecisionCandidate {
                    id: "legislation".to_owned(),
                    label: "Statute".to_owned(),
                    metadata: Value::Null,
                },
                DecisionCandidate {
                    id: "doctrine".to_owned(),
                    label: "BOFiP".to_owned(),
                    metadata: Value::Null,
                },
            ],
        );
        let choice_payload = build_decisions_payload("gemini-decision-2", &choice_req).unwrap();
        assert_eq!(
            choice_payload["questions"]["q"]["criteria"]["legislation"],
            "Statute"
        );
        let choice_resp = br#"{"answers":{"q":{"confidence":0.96,"choice":"legislation","probabilities":{"legislation":0.96,"doctrine":0.04},"type":"choice"}}}"#;
        let parsed = parse_decisions_response(choice_resp, &choice_req).unwrap();
        assert!(validate_wire_response(&choice_req, parsed).is_ok());

        let score_req = sample_req(
            DecisionKind::Score,
            vec![
                DecisionCandidate {
                    id: "0".to_owned(),
                    label: "none".to_owned(),
                    metadata: Value::Null,
                },
                DecisionCandidate {
                    id: "1".to_owned(),
                    label: "high".to_owned(),
                    metadata: Value::Null,
                },
            ],
        );
        let score_payload = build_decisions_payload("gemini-decision-2", &score_req).unwrap();
        assert_eq!(
            score_payload["questions"]["q"]["criteria"],
            json!(["none", "high"])
        );
        let score_resp = br#"{"answers":{"q":{"confidence":0.8,"score":0.9,"probabilities":{"0":0.1,"1":0.9},"legend":{"0":"none","1":"high"},"type":"score"}}}"#;
        let parsed = parse_decisions_response(score_resp, &score_req).unwrap();
        assert!(validate_wire_response(&score_req, parsed).is_ok());
    }

    #[test]
    fn privacy_seal_rejects_non_public_state() {
        let req = DecisionRequest {
            decision_id: "d-priv".to_owned(),
            state: DecisionState {
                text: "Private client dossier".to_owned(),
                corpus_snapshot: None,
                source_date: None,
                public_corpus_only: false,
            },
            question: DecisionQuestion {
                kind: DecisionKind::Noul,
                prompt: "Is private?".to_owned(),
                schema_digest: "x".to_owned(),
            },
            candidates: vec![],
            model_policy: ModelPolicy {
                policy_version: "v1".to_owned(),
                backend_digest: "gemini-decision-2".to_owned(),
                timeout_ms: 5000,
                allow_hosted_public_ingest: true,
            },
        };
        assert!(PublicIngestDecisionRequest::try_new(req).is_err());
    }

    #[test]
    fn redacts_api_key_in_debug_and_rejects_unknown_candidate_and_oversize_input() {
        let secret = "TEST_FAKE_API_KEY_DO_NOT_LEAK_12345";
        let cfg = GoogleDecisionConfig::new("crmhotep-482020", "gemini-decision-2")
            .unwrap()
            .with_api_key(secret);
        let rendered = format!("{cfg:?}");
        assert!(!rendered.contains(secret));
        assert!(rendered.contains("[REDACTED]"));

        let choice_req = sample_req(
            DecisionKind::Choice,
            vec![DecisionCandidate {
                id: "legislation".to_owned(),
                label: "Statute".to_owned(),
                metadata: Value::Null,
            }],
        );
        let bad_resp = br#"{"answers":{"q":{"choice":"legislation","probabilities":{"bogus":1.0},"type":"choice"}}}"#;
        assert!(parse_decisions_response(bad_resp, &choice_req).is_err());

        let mut big_req = sample_req(DecisionKind::Noul, vec![]);
        big_req.state_text = "a".repeat(MAX_INPUT_CHARS + 1);
        assert!(build_decisions_payload("gemini-decision-2", &big_req).is_err());
    }
}
