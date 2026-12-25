# Decision framework and Jev-compatible protocol adapter

## Current Python baseline

[INFERRED: `crossreference/confidence.py`, `resolver.py`, `pipeline.py`] Current Python has no `Decider` abstraction, Jev protocol adapter, calibration profile or decision registry. Its only decision-like layer is the hand-coded reference cascade (exact scoped → loose exact → tax-family prior → fuzzy → semantic) with heuristic confidence base scores/adjustments and a fixed 0.55 edge threshold. Those numbers are implementation constants, not calibrated probabilities. The target traits, protocol adapter, calibration and evaluation below are new design, not a description of current behavior.

## What Jev is and what its protocol guarantees

`[VERIFIED, 2026-12-21; TypeSafe primary documentation]` Jev is TypeSafe’s structured decision API. Calls submit state and typed questions, and responses are structured decision values rather than unconstrained prose. `Choice` returns a selected option, option probabilities and confidence. `Score` returns a probability-weighted expected score, rubric levels, level probabilities and confidence. `Noul` (the protocol’s spelling; the user prompt’s “noul”) is a binary proposition response returning the probability of yes/true and has no separate confidence field; it is not an application abstention signal. The current API also exposes `Box` for media-grounded questions; this text-only system supports the Jev `Choice`/`Score`/`Noul` subset and must reject `Box` explicitly. The protocol specifies response shape; it does not guarantee truth, calibration on French tax law, or suitability for legal decisions. See [TypeSafe Jev repository/API](https://github.com/jev-ai/typesafe-ai-jev) and [official API docs](https://api.typesafe.ai/docs).

`[VERIFIED, 2026-12-21; TypeSafe release note]` TypeSafe announced Jev 1.16 as LTSafe on 2026-12-16, with a stated deprecation notice and lifespan for that release. This applies to TypeSafe’s own release policy, not third-party implementations. [Jev 1.16 announcement](https://typesafe.ai/blog/jev-1-16).

## Candidate implementation review

All local performance and French legal quality claims require validation on this project’s labeled data. Model repository license is not automatically the license for every base-weight artifact; inspect model card and base model terms per pinned weight.

| Candidate | Status, license and likely hardware | Maturity and decision |
|---|---|---|
| TypeSafe hosted Jev | `[VERIFIED, 2026-12-21; TypeSafe docs/release note]` Vendor-operated authenticated API; no local hardware required, hardware and availability are vendor-managed. Service/API is governed by vendor terms, not an open-source software license. Jev 1.16 was announced LTSafe on Dec 16, 2026. | Maintained vendor service with an explicit lifecycle statement for 1.16. Production-shaped protocol, but disallowed for user queries, client facts and derivatives. Optional public-text ingest experiment only. |
| Laya (`NandhaKishorM/laya`) | `[VERIFIED, 2026-12-21; upstream README and benchmark notes]` Apache-2.0 code. The repo now has classic encoder checkpoints (English and typed-decisions: 421M; multilingual: 322M, 1,024-token default configurable up to 8,192) and a newer Vega decision engine (0.8B default reader, with other backbones available). Exact CPU/GPU memory, weight terms and runtime compatibility need per-artifact verification. | Active public project, no LTS/support SLA. Its own typed-decisions benchmark reports classic base checkpoints at 0.362/0.352 accuracy against a 0.461 majority baseline; 0.766 is a fine-tuned result on that benchmark, without a committed result artifact. The base checkpoints are over-confident as shipped. New Vega results use different workflows and do not establish French legal quality. Benchmark candidate only after pinning the exact path and evaluating on held-out French labels. [Upstream README](https://github.com/NandhaKishorM/laya), [benchmark limits](https://github.com/NandhaKishorM/laya/blob/main/docs/benchmarks.md). |
| Von (`wfzyx/von`) | `[VERIFIED, 2026-12-21; upstream repo]` archived read-only on 2026-10-19, Apache-2.0, documented English-only; ModernBERT 395M and author reports ~3 GB weights. [Repo](https://github.com/wfzyx/von). | Reject for French and maintenance state. It is not “irrelevant” to target choice/relation decisions because the language is central. |
| JevEmbed (`HITsz-TMG/JevEmbed`) | `[VERIFIED, 2026-12-21; upstream project]` Apache-2.0 project/framework; lists multilingual Qwen3 embedding and other encoder/head candidates. Hardware depends on selected base (0.6B vs 4B/8B); base model license and VRAM are artifact-specific. | Public research/toolkit, not one stable model; 83 stars shown at review, no LTS/support SLA identified. Candidate only if exact model/head can run through the chosen FastEmbed ONNX runtime. That compatibility is `[UNVERIFIED]`. [Project](https://github.com/HITsz-TMG/JevEmbed). |
| CLM (`Contrastive-LM/CLM`) | `[VERIFIED, 2026-12-21; project and model card]` Apache-2.0 code/model card for CLM-v0.1-8B based on Qwen3-8B plus projection heads; large model requires substantial memory, exact production quantization and French ability are `[UNVERIFIED]`. | Public research code (11 commits displayed at review; no LTS/support SLA). Not an accepted production protocol/calibration guarantee. Defer: too large and no French legal evaluation. [Project](https://github.com/Contrastive-LM/CLM), [model card](https://huggingface.co/Contrastive-LM/CLM-v0.1-8B). |
| `zhihz/openjev` | `[VERIFIED, 2026-12-21; project README]` Independent, not affiliated with TypeSafe; research preview based on frozen Qwen3-4B-Instruct-2507. Author reports a T4 16GB evaluation; this is not a deployment guarantee. | Small research preview repository (3 commits displayed at review; no support SLA). Benchmark-only until artifact/license/runtime and French calibration are reviewed. [Project](https://github.com/zhihz/openjev). |
| `Zefan-Cai/Open-Jev` / Open-Jev-2B | `[VERIFIED, 2026-12-21; upstream repo/model card]` Separate project from `zhihz/openjev`; uses a 2B Qwen3.5 base with adapter/head, CUDA-oriented quick start; code MIT and adapter artifact Apache-2.0 per repository/card, base terms remain separate. | Public research prototype (152 commits displayed at review, no LTS/support SLA). Do not conflate with the other “Open-Jev”; CUDA instruction and model architecture require hardware/runtime review. [Repo](https://github.com/Zefan-Cai/Open-Jev), [model card](https://huggingface.co/ZefanCai/Open-Jev-2B). |

The TypeSafe text-decision subset is useful as a wire format and application abstraction. A JSON-compatible API does not make model probabilities comparable across implementations. Preserve `Choice`/`Score` probabilities and provider confidence separately; confidence fields can have different meanings between providers. Calibration is model-, domain-, label- and threshold-specific.

`[DECISION]` None of the listed local candidates is selected for the default pipeline. Laya is the first benchmark candidate on language coverage, but still must pass tokenizer/runtime constraints, licensing review for exact weights, French task metrics and calibration. FastEmbed’s optional Qwen3 Candle backend does not meet the user’s same-runtime constraint when BGE-M3 uses ONNX; no separate model stack is added just to meet protocol compatibility.

## Trait and policy

```rust
pub enum DecisionKind { Choice, Score, Noul }
pub struct DecisionRequest {
    pub decision_id: String,
    pub state: DecisionState,
    pub question: DecisionQuestion,
    pub candidates: Vec<DecisionCandidate>,
    pub model_policy: ModelPolicy,
}
pub enum DecisionResult {
    Choice { selected: String, probabilities: Vec<Probability>, confidence: Option<f32> },
    Score { expected_value: f32, ordered_levels: Vec<ScoreLevel>,
            probabilities: Vec<Probability>, confidence: Option<f32> },
    Noul { p_yes: f32 },
    Abstain { reason: AbstainReason, candidates: Vec<DecisionCandidate> },
}
pub trait Decider: Send + Sync {
    fn backend_id(&self) -> &str;
    async fn decide(&self, req: DecisionRequest) -> Result<DecisionResult, DecisionError>;
}

/// Wire-level protocol adapter shared by local and hosted Jev-compatible backends.
/// Local backends implement it in-process; the hosted adapter additionally requires
/// PublicIngestDecisionRequest and is unreachable for query/user state.
pub trait JevProtocolAdapter: Send + Sync {
    fn protocol_revision(&self) -> &str;
    async fn invoke(&self, request: JevWireRequest, policy: &ModelPolicy)
        -> Result<JevWireResponse, DecisionError>;
    async fn health(&self) -> Result<BackendHealth, DecisionError>;
}
```

`Decider` implementations translate owned requests into Jev wire messages through `JevProtocolAdapter`, validate response shape/probability bounds, and normalize `Choice`/`Score`/`Noul` into `DecisionResult`. The adapter layer is replaceable; the domain policy does not depend on a hosted client. Reject malformed or missing probabilities and unsupported `Box` responses as backend errors, never map them to confidence.

The core owns thresholds and abstention policy, never the backend. A returned winner is accepted only when: score is finite; candidate set is complete enough; calibrated probability meets per-task threshold; top-vs-second margin meets policy; and no temporal or identity conflict exists. Otherwise return `Abstain(reason)`. Store raw backend response encrypted only if explicitly enabled; always store normalized decision, version IDs, calibration profile and policy.

### Fallback chain

`deterministic grammar / exact rules → local Jev-compatible model → local general LLM (structured output only, optional) → human review queue`. The local LLM is not assumed to be accurate; it must meet the same labeled acceptance gate. Do not call hosted Jev on query state or anything derived from it.

The human fallback is scoped to public-corpus `target_resolution` and `relation_classification` items with an immutable review event and reviewer attribution, as defined in [cross-reference](cross-reference.md). It is not a review service for user-specific answers: answer-sufficiency failure returns a clarification/refusal and stores no user state. The local general LLM is also optional; if it is absent or not approved, skip directly to the applicable human queue or abstain.

### Cache

Cache key is SHA-256 of `(backend artifact digest, protocol revision, task name, normalized state digest, ordered candidate IDs, policy version, prompt/schema digest)`. Include source-date and corpus snapshot. Cache only immutable public text decisions. No user query/facts or derivatives cached to external services. Invalidate on any key component change.

## DDL (both profiles)

```sql
CREATE TABLE decision_record (
  decision_id TEXT PRIMARY KEY, task TEXT NOT NULL, backend_id TEXT NOT NULL,
  backend_version TEXT NOT NULL, protocol_version TEXT NOT NULL,
  input_digest TEXT NOT NULL, candidate_digest TEXT NOT NULL,
  result_json TEXT NOT NULL, outcome TEXT NOT NULL, abstain_reason TEXT,
  threshold REAL, calibration_id TEXT, policy_version TEXT NOT NULL,
  created_at TEXT NOT NULL, duration_ms INTEGER NOT NULL,
  cache_scope TEXT NOT NULL CHECK(cache_scope IN ('public_ingest','local_ephemeral','disabled'))
);
CREATE TABLE calibration_profile (
  calibration_id TEXT PRIMARY KEY, task TEXT NOT NULL, backend_id TEXT NOT NULL,
  model_digest TEXT NOT NULL, dataset_digest TEXT NOT NULL, method TEXT NOT NULL,
  thresholds_json TEXT NOT NULL, metrics_json TEXT NOT NULL, approved_at TEXT,
  state TEXT NOT NULL CHECK(state IN ('candidate','approved','retired'))
);
```

Same logical schema in SQLite and PostgreSQL; PG uses `jsonb`, `timestamptz`, UUID where appropriate. User-query decision payloads are ephemeral by default and not persisted in the public-ingest cache.

## Tests and operational gates

Protocol golden tests for Choice/Score/Noul, malformed and missing probabilities, reordered candidates, provider errors, timeout, cache invalidation and no-network privacy policy. Unit tests for application-owned thresholds, abstention and margin. Never promote a decision backend without labeled precision/recall, selective risk vs coverage, reliability/calibration plots and subgroup breakdown for code/corpus/date/task. See `parity-evaluation.md`.
