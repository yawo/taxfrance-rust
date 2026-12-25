//! Wire-level Jev-compatible protocol types (`Choice`, `Score`, `Noul` subset).
//! Explicitly rejects unsupported `Box` responses and invalid probabilities.

use serde::{Deserialize, Serialize};

use crate::policy::DecisionError;

pub const JEV_SUPPORTED_PROTOCOL_REVISION: &str = "jev-text-subset-v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionKind {
    Choice,
    Score,
    Noul,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionState {
    pub text: String,
    pub corpus_snapshot: Option<String>,
    pub source_date: Option<String>,
    /// True only for immutable public corpus artifacts during ingestion.
    pub public_corpus_only: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionQuestion {
    pub kind: DecisionKind,
    pub prompt: String,
    pub schema_digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionCandidate {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub metadata: serde_json::Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScoreLevel {
    pub level: i32,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Probability {
    pub id: String,
    pub p: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelPolicy {
    pub policy_version: String,
    pub backend_digest: String,
    pub timeout_ms: u64,
    pub allow_hosted_public_ingest: bool,
}

/// General decision request (local-only backends).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DecisionRequest {
    pub decision_id: String,
    pub state: DecisionState,
    pub question: DecisionQuestion,
    pub candidates: Vec<DecisionCandidate>,
    pub model_policy: ModelPolicy,
}

/// Type-enforced privacy wrapper: hosted Jev adapters accept ONLY this type,
/// which can only be constructed from verified public corpus text at ingest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PublicIngestDecisionRequest(DecisionRequest);

impl PublicIngestDecisionRequest {
    pub fn try_new(req: DecisionRequest) -> Result<Self, DecisionError> {
        if !req.state.public_corpus_only {
            return Err(DecisionError::PrivacyViolation(
                "hosted Jev only accepts immutable public corpus state at ingest".to_owned(),
            ));
        }
        if !req.model_policy.allow_hosted_public_ingest {
            return Err(DecisionError::PrivacyViolation(
                "hosted public-ingest Jev is disabled by policy".to_owned(),
            ));
        }
        Ok(Self(req))
    }

    pub fn inner(&self) -> &DecisionRequest {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DecisionResult {
    Choice {
        selected: String,
        probabilities: Vec<Probability>,
        confidence: Option<f32>,
    },
    Score {
        expected_value: f32,
        ordered_levels: Vec<ScoreLevel>,
        probabilities: Vec<Probability>,
        confidence: Option<f32>,
    },
    /// Binary proposition response: probability of yes/true, with no separate
    /// confidence field (per TypeSafe Jev primary documentation).
    Noul { p_yes: f32 },
    Abstain {
        reason: crate::policy::AbstainReason,
        candidates: Vec<DecisionCandidate>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JevWireRequest {
    pub decision_id: String,
    pub state_text: String,
    pub question: DecisionQuestion,
    pub candidates: Vec<DecisionCandidate>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum JevWireResponse {
    Choice {
        selected: String,
        probabilities: Vec<Probability>,
        confidence: Option<f32>,
    },
    Score {
        expected_value: f32,
        ordered_levels: Vec<ScoreLevel>,
        probabilities: Vec<Probability>,
        confidence: Option<f32>,
    },
    Noul {
        p_yes: f32,
    },
    /// Unsupported media-grounded response kind; must be explicitly rejected.
    Box {
        #[serde(default)]
        payload: serde_json::Value,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendHealth {
    pub backend_id: String,
    pub healthy: bool,
    pub message: String,
}

/// Wire-level adapter for local Jev-compatible backends.
pub trait JevProtocolAdapter: Send + Sync {
    fn backend_id(&self) -> &str;
    fn protocol_revision(&self) -> &str;
    fn invoke(
        &self,
        request: &JevWireRequest,
        policy: &ModelPolicy,
    ) -> Result<JevWireResponse, DecisionError>;
    fn health(&self) -> Result<BackendHealth, DecisionError>;
}

/// Hosted Jev adapter sealed behind `PublicIngestDecisionRequest`.
/// It is uncallable with user queries, client facts, or derived state.
pub trait HostedJevAdapter: Send + Sync {
    fn backend_id(&self) -> &str;
    fn protocol_revision(&self) -> &str;
    fn invoke_public_ingest(
        &self,
        request: &PublicIngestDecisionRequest,
    ) -> Result<JevWireResponse, DecisionError>;
}

/// Validate response shape, probability bounds, finiteness, and candidate match.
pub fn validate_wire_response(
    request: &JevWireRequest,
    response: JevWireResponse,
) -> Result<DecisionResult, DecisionError> {
    match response {
        JevWireResponse::Box { .. } => Err(DecisionError::UnsupportedKind(
            "Box media-grounded responses are not supported in text-only mode".to_owned(),
        )),
        JevWireResponse::Choice {
            selected,
            probabilities,
            confidence,
        } => {
            if request.question.kind != DecisionKind::Choice {
                return Err(DecisionError::MalformedResponse(
                    "response kind Choice does not match request".to_owned(),
                ));
            }
            if probabilities.is_empty() {
                return Err(DecisionError::MalformedResponse(
                    "Choice response missing probabilities".to_owned(),
                ));
            }
            for prob in &probabilities {
                check_prob(&prob.p, "choice probability")?;
            }
            if let Some(c) = confidence {
                check_prob(&c, "choice confidence")?;
            }
            if !request.candidates.is_empty()
                && !request.candidates.iter().any(|c| c.id == selected)
            {
                return Err(DecisionError::MalformedResponse(format!(
                    "selected candidate {selected:?} is not in candidate set"
                )));
            }
            Ok(DecisionResult::Choice {
                selected,
                probabilities,
                confidence,
            })
        }
        JevWireResponse::Score {
            expected_value,
            ordered_levels,
            probabilities,
            confidence,
        } => {
            if request.question.kind != DecisionKind::Score {
                return Err(DecisionError::MalformedResponse(
                    "response kind Score does not match request".to_owned(),
                ));
            }
            if !expected_value.is_finite() {
                return Err(DecisionError::MalformedResponse(
                    "Score expected_value is not finite".to_owned(),
                ));
            }
            if ordered_levels.is_empty() || probabilities.is_empty() {
                return Err(DecisionError::MalformedResponse(
                    "Score response requires ordered_levels and probabilities".to_owned(),
                ));
            }
            for prob in &probabilities {
                check_prob(&prob.p, "score probability")?;
            }
            if let Some(c) = confidence {
                check_prob(&c, "score confidence")?;
            }
            Ok(DecisionResult::Score {
                expected_value,
                ordered_levels,
                probabilities,
                confidence,
            })
        }
        JevWireResponse::Noul { p_yes } => {
            if request.question.kind != DecisionKind::Noul {
                return Err(DecisionError::MalformedResponse(
                    "response kind Noul does not match request".to_owned(),
                ));
            }
            check_prob(&p_yes, "noul p_yes")?;
            Ok(DecisionResult::Noul { p_yes })
        }
    }
}

fn check_prob(value: &f32, label: &str) -> Result<(), DecisionError> {
    if !value.is_finite() || !(0.0..=1.0).contains(value) {
        return Err(DecisionError::MalformedResponse(format!(
            "{label} out of [0, 1] or non-finite: {value}"
        )));
    }
    Ok(())
}
