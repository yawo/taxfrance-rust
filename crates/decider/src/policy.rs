//! Application-owned thresholds, abstention policy, cache keys, and fallback chain.

use chrono::Utc;
use frenchadmin_domain::{CanonicalHasher, Sha256Digest};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::protocol::{
    DecisionCandidate, DecisionRequest, DecisionResult, JevProtocolAdapter, JevWireRequest,
    validate_wire_response,
};

#[derive(Debug, Error)]
pub enum DecisionError {
    #[error("privacy policy rejected request: {0}")]
    PrivacyViolation(String),
    #[error("unsupported Jev response kind: {0}")]
    UnsupportedKind(String),
    #[error("malformed Jev response: {0}")]
    MalformedResponse(String),
    #[error("backend unavailable: {0}")]
    Unavailable(String),
    #[error("decision timeout after {0} ms")]
    Timeout(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionTask {
    TargetResolution,
    RelationKind,
    DomainRoute,
    AnswerSufficiency,
    HumanReviewPriority,
}

impl DecisionTask {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TargetResolution => "target_resolution",
            Self::RelationKind => "relation_kind",
            Self::DomainRoute => "domain_route",
            Self::AnswerSufficiency => "answer_sufficiency",
            Self::HumanReviewPriority => "human_review_priority",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AbstainReason {
    NoApprovedBackend,
    EmptyCandidates,
    BelowProbabilityThreshold,
    InsufficientMargin,
    TemporalConflict,
    IdentityConflict,
    EvidenceChecklistFailed,
    BackendError,
}

impl AbstainReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoApprovedBackend => "no_approved_backend",
            Self::EmptyCandidates => "empty_candidates",
            Self::BelowProbabilityThreshold => "below_probability_threshold",
            Self::InsufficientMargin => "insufficient_margin",
            Self::TemporalConflict => "temporal_conflict",
            Self::IdentityConflict => "identity_conflict",
            Self::EvidenceChecklistFailed => "evidence_checklist_failed",
            Self::BackendError => "backend_error",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CacheScope {
    PublicIngest,
    LocalEphemeral,
    Disabled,
}

impl CacheScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PublicIngest => "public_ingest",
            Self::LocalEphemeral => "local_ephemeral",
            Self::Disabled => "disabled",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PolicyThresholds {
    pub min_probability: f32,
    pub min_margin: f32,
    pub calibration_approved: bool,
}

impl Default for PolicyThresholds {
    fn default() -> Self {
        // Conservative defaults: no ML auto-accept until calibration is approved.
        Self {
            min_probability: 0.99,
            min_margin: 0.10,
            calibration_approved: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DecisionOutcome {
    pub accepted: Option<String>,
    pub abstain_reason: Option<AbstainReason>,
    pub top_probability: Option<f32>,
    pub margin: Option<f32>,
    pub result: DecisionResult,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DecisionRecord {
    pub decision_id: String,
    pub task: DecisionTask,
    pub backend_id: String,
    pub backend_version: String,
    pub protocol_version: String,
    pub input_digest: String,
    pub candidate_digest: String,
    pub result_json: serde_json::Value,
    pub outcome: String,
    pub abstain_reason: Option<String>,
    pub threshold: Option<f32>,
    pub calibration_id: Option<String>,
    pub policy_version: String,
    pub created_at: String,
    pub duration_ms: u64,
    pub cache_scope: CacheScope,
}

/// Content-addressed decision cache key per `04-specs/decider.md`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DecisionCacheKey(pub Sha256Digest);

impl DecisionCacheKey {
    #[allow(clippy::too_many_arguments)]
    pub fn compute(
        backend_digest: &str,
        protocol_revision: &str,
        task: DecisionTask,
        state_text: &str,
        candidate_ids: &[String],
        policy_version: &str,
        schema_digest: &str,
        source_date: Option<&str>,
        corpus_snapshot: Option<&str>,
    ) -> Self {
        let mut hasher = CanonicalHasher::new("frenchadmin.decision_cache/v1");
        hasher
            .field_str("backend_digest", backend_digest)
            .field_str("protocol_revision", protocol_revision)
            .field_str("task", task.as_str())
            .field_str(
                "state_sha256",
                &Sha256Digest::of_bytes(state_text.as_bytes()).to_hex(),
            )
            .field_u64("candidate_count", candidate_ids.len() as u64);
        for cid in candidate_ids {
            hasher.field_str("candidate", cid);
        }
        hasher
            .field_str("policy_version", policy_version)
            .field_str("schema_digest", schema_digest)
            .field_opt_str("source_date", source_date)
            .field_opt_str("corpus_snapshot", corpus_snapshot);
        Self(hasher.finish())
    }

    pub fn to_hex(&self) -> String {
        self.0.to_hex()
    }
}

/// Primary decision trait consumed by application services.
pub trait Decider: Send + Sync {
    fn backend_id(&self) -> &str;
    fn decide(&self, req: &DecisionRequest) -> Result<DecisionResult, DecisionError>;
}

/// Safe default when no Jev-compatible model has passed French legal calibration:
/// deterministically abstains with `AbstainReason::NoApprovedBackend`.
#[derive(Clone, Debug, Default)]
pub struct RuleOnlyDecider;

impl Decider for RuleOnlyDecider {
    fn backend_id(&self) -> &str {
        "rule-only-default"
    }

    fn decide(&self, req: &DecisionRequest) -> Result<DecisionResult, DecisionError> {
        Ok(DecisionResult::Abstain {
            reason: AbstainReason::NoApprovedBackend,
            candidates: req.candidates.clone(),
        })
    }
}

/// Wraps a local `JevProtocolAdapter` with wire validation and application-owned
/// thresholds/abstention.
pub struct DecisionPolicyEngine<'a> {
    adapter: &'a dyn JevProtocolAdapter,
}

impl<'a> DecisionPolicyEngine<'a> {
    pub fn new(adapter: &'a dyn JevProtocolAdapter) -> Self {
        Self { adapter }
    }

    pub fn decide_with_policy(
        &self,
        task: DecisionTask,
        req: &DecisionRequest,
        thresholds: &PolicyThresholds,
        temporal_or_identity_conflict: Option<AbstainReason>,
        calibration_id: Option<&str>,
    ) -> Result<(DecisionOutcome, DecisionRecord), DecisionError> {
        let started = std::time::Instant::now();
        let cache_scope = if req.state.public_corpus_only {
            CacheScope::PublicIngest
        } else {
            CacheScope::LocalEphemeral
        };

        let outcome = if let Some(conflict) = temporal_or_identity_conflict {
            abstain_outcome(conflict, &req.candidates)
        } else if !thresholds.calibration_approved {
            abstain_outcome(AbstainReason::NoApprovedBackend, &req.candidates)
        } else if req.question.kind == crate::protocol::DecisionKind::Choice
            && req.candidates.is_empty()
        {
            abstain_outcome(AbstainReason::EmptyCandidates, &req.candidates)
        } else {
            let wire_req = JevWireRequest {
                decision_id: req.decision_id.clone(),
                state_text: req.state.text.clone(),
                question: req.question.clone(),
                candidates: req.candidates.clone(),
            };
            match self.adapter.invoke(&wire_req, &req.model_policy) {
                Ok(wire_res) => {
                    let parsed = validate_wire_response(&wire_req, wire_res)?;
                    apply_thresholds(parsed, &req.candidates, thresholds)
                }
                Err(error) => {
                    return Err(error);
                }
            }
        };

        let candidate_ids: Vec<&str> = req.candidates.iter().map(|c| c.id.as_str()).collect();
        let mut c_hasher = CanonicalHasher::new("frenchadmin.decision_candidates/v1");
        for id in candidate_ids {
            c_hasher.field_str("id", id);
        }

        let record = DecisionRecord {
            decision_id: req.decision_id.clone(),
            task,
            backend_id: self.adapter.backend_id().to_owned(),
            backend_version: req.model_policy.backend_digest.clone(),
            protocol_version: self.adapter.protocol_revision().to_owned(),
            input_digest: Sha256Digest::of_bytes(req.state.text.as_bytes()).to_hex(),
            candidate_digest: c_hasher.finish().to_hex(),
            result_json: serde_json::to_value(&outcome.result).unwrap_or(serde_json::Value::Null),
            outcome: if outcome.accepted.is_some() {
                "accepted".to_owned()
            } else {
                "abstain".to_owned()
            },
            abstain_reason: outcome.abstain_reason.map(|r| r.as_str().to_owned()),
            threshold: Some(thresholds.min_probability),
            calibration_id: calibration_id.map(str::to_owned),
            policy_version: req.model_policy.policy_version.clone(),
            created_at: Utc::now().to_rfc3339(),
            duration_ms: started.elapsed().as_millis() as u64,
            cache_scope,
        };
        Ok((outcome, record))
    }
}

fn abstain_outcome(reason: AbstainReason, candidates: &[DecisionCandidate]) -> DecisionOutcome {
    DecisionOutcome {
        accepted: None,
        abstain_reason: Some(reason),
        top_probability: None,
        margin: None,
        result: DecisionResult::Abstain {
            reason,
            candidates: candidates.to_vec(),
        },
    }
}

pub fn apply_thresholds(
    result: DecisionResult,
    candidates: &[DecisionCandidate],
    thresholds: &PolicyThresholds,
) -> DecisionOutcome {
    match &result {
        DecisionResult::Choice {
            selected,
            probabilities,
            ..
        } => {
            let mut sorted: Vec<f32> = probabilities.iter().map(|p| p.p).collect();
            sorted.sort_by(|a, b| b.total_cmp(a));
            let top = sorted.first().copied().unwrap_or(0.0);
            let second = sorted.get(1).copied().unwrap_or(0.0);
            let margin = top - second;
            if top < thresholds.min_probability {
                DecisionOutcome {
                    accepted: None,
                    abstain_reason: Some(AbstainReason::BelowProbabilityThreshold),
                    top_probability: Some(top),
                    margin: Some(margin),
                    result: DecisionResult::Abstain {
                        reason: AbstainReason::BelowProbabilityThreshold,
                        candidates: candidates.to_vec(),
                    },
                }
            } else if margin < thresholds.min_margin {
                DecisionOutcome {
                    accepted: None,
                    abstain_reason: Some(AbstainReason::InsufficientMargin),
                    top_probability: Some(top),
                    margin: Some(margin),
                    result: DecisionResult::Abstain {
                        reason: AbstainReason::InsufficientMargin,
                        candidates: candidates.to_vec(),
                    },
                }
            } else {
                DecisionOutcome {
                    accepted: Some(selected.clone()),
                    abstain_reason: None,
                    top_probability: Some(top),
                    margin: Some(margin),
                    result,
                }
            }
        }
        DecisionResult::Noul { p_yes } => {
            if *p_yes >= thresholds.min_probability {
                DecisionOutcome {
                    accepted: Some("yes".to_owned()),
                    abstain_reason: None,
                    top_probability: Some(*p_yes),
                    margin: None,
                    result,
                }
            } else {
                DecisionOutcome {
                    accepted: None,
                    abstain_reason: Some(AbstainReason::BelowProbabilityThreshold),
                    top_probability: Some(*p_yes),
                    margin: None,
                    result: DecisionResult::Abstain {
                        reason: AbstainReason::BelowProbabilityThreshold,
                        candidates: candidates.to_vec(),
                    },
                }
            }
        }
        DecisionResult::Score { expected_value, .. } => DecisionOutcome {
            accepted: Some(format!("{expected_value:.4}")),
            abstain_reason: None,
            top_probability: Some(*expected_value),
            margin: None,
            result,
        },
        DecisionResult::Abstain { reason, .. } => abstain_outcome(*reason, candidates),
    }
}
