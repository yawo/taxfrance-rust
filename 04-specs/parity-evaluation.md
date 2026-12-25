# Evaluation and Python/Rust parity harness

## Purpose and public interface

Run the same pinned corpus subset, query set and decision labels through Python and Rust. Produce a machine-readable diff and a human-readable report that separates intentional fixes from regressions.

```rust
pub trait Evaluator {
    async fn run(&self, suite: EvaluationSuite, build: BuildRef) -> Result<EvaluationReport, EvalError>;
    async fn compare(&self, python: BuildRef, rust: BuildRef, suite: EvaluationSuite)
        -> Result<ParityReport, EvalError>;
}
```

## Current Python baseline and limits

[INFERRED: `tests/`, `data/perf_reports/`, `download_and_processing/`, `web/services/`] Current Python tests cover only `tests/crossreference/` (normalizer, alias detector, extractor, confidence, resolver ambiguity, catalog helpers). There are no committed golden XML fixtures, end-to-end parser/chunker tests, retrieval qrels, answer citation tests, API contract tests, frontend tests or pinned performance suite. `data/perf_reports/*.json` contains 34 historical April 2026 captures (one empty; mixed BGE-M3/lemone models; some error captures), useful only as directional baseline context, not a deterministic benchmark. The Python schema and parser behaviors in [Phase 0](../00-audit.md) are the differential oracle; the current remote OpenRouter synthesis has no structured sentence citations, refusal schema or local-only guarantee, so it is not an answer-parity or privacy-safe oracle. Never send user facts or private sessions to the current synthesis path; answer evaluation is licensed only after a local `AnswerGenerator` exists, otherwise generation stays disabled and the product returns evidence packs.

## Gold data and provenance

Each fixture has immutable ID, expected output, source URL/ID, source snapshot digest, text license attribution, annotator, adjudication state and task version. Queries/facts are synthetic or consented and redacted. Keep public-corpus labels separate from private user sessions. Split by document/version and time to prevent near-duplicate leakage.

Gold suites:

- Parser/normalizer: fields, spans, dates, hierarchy, body and abstract; include JADE `ANA`+body fixture, BOFiP relation colon/URI cases, LEGI conditional subtitle context and filename dispatch.
- Chunker: exact input text, token count, legal separators, boundaries, contextual prefix, underfill merge and legacy xxh64/chunk ID metadata.
- References: mention extraction, parse AST, candidate recall, target, relation kind, hard negative and expected abstain; include the current cascade routes A–E and confidence/explain fields.
- Retrieval: query, facts date, required supporting unit/version, qrels and exclusion traps; current baseline is dense/FTS/sparse RRF with vector-only inclusive LEGI date filters.
- Answer: expected claims, sentence citation spans, sufficient/insufficient evidence, refusal reason; current remote free-form SSE is excluded from parity and privacy tests.
- Operational: artifact inventory, duplicate/no-op behavior, resume state, generation fingerprint, current archive/selected-file deletion behavior (classified as intentional fix) and source-state catalog/pipeline versioning.

## Harness output

`rust eval parity --manifest ... --python-run ... --rust-run ... --out report.json` emits:

1. artifact and source ID sets: missing/extra/hash mismatch;
2. canonical document fields: field-by-field diff with source path;
3. version/date and hierarchy diffs;
4. chunk IDs, content digests, exact text, boundaries and model token counts;
5. mentions: spans, AST, candidates, route, target, relation type and status;
6. embeddings: dimension and cosine delta, model-space IDs and mismatch;
7. lexical/dense/fused/reranked top-k: candidate overlap, order, score and temporal filter;
8. graph paths: edge kind/direction, depth and date filter;
9. answers: claim segmentation, citation span presence, citation precision and refusal state;
10. runtime: per-stage duration, peak RSS, DB bytes and failures.

Diff classification is `exact`, `expected_change` (requires issue/link and version), `regression`, `uncomparable` (e.g. ANN tie within tolerance), or `missing_input`. CI fails on unclassified diff. Baseline Python captures must record `PIPELINE_VERSION`, embedding-space/model column, tokenizer/chunker version, source snapshot and whether selected files were produced by `smart_process_tax.sh`; comparisons against an adversarial or remote-synthesis run must never include private query content, and target privacy tests separately assert zero outbound answers/derived data.

## Metrics and gates

### Provisional v1 promotion floors

`[DECISION]` Use these as the default floors until a named legal reviewer and product owner ratify them before the holdout set is opened. They may be tightened; they may not be weakened after seeing holdout results. Missing labels means the corresponding feature stays disabled, not that the gate is waived.

| Area | Default floor |
|---|---|
| Deterministic parser, identity, temporal and citation integrity | 100% exact on approved golden fixtures; zero unclassified diffs; zero citation IDs/spans that fail structural validation; no gap, overlap or unknown validity silently resolved |
| Retrieval | Recall@20 ≥ 0.90, MRR@10 ≥ 0.70 and nDCG@10 ≥ 0.75 overall; each required corpus/date slice must not fall more than 2 percentage points below its approved Python baseline |
| Citation support | Human-adjudicated citation precision ≥ 0.98 and coverage ≥ 0.95 overall; no required corpus/date slice below 0.95 precision |
| Generated answers | Human faithfulness ≥ 0.98 and false-confident-answer rate ≤ 0.01; otherwise generation stays off and the product returns evidence packs/refusals |
| Auto-accepted target/relation decisions | Precision ≥ 0.99 at the selected threshold, with one-sided 95% lower confidence bound ≥ 0.97; otherwise candidate-only plus review/abstention |
| Answer-sufficiency auto-accept | False-accept rate ≤ 0.01 with a one-sided 95% upper confidence bound ≤ 0.02; otherwise no model can pass the deterministic evidence checklist |
| Calibration | ECE ≤ 0.05 and Brier score reported against the constant-rate baseline; if calibration is not supported on the held-out task set, probabilities remain advisory and cannot drive auto-accept |
| Production ANN | Recall@20 ≥ 0.98 against exact search on the pinned query suite |

Use stratified held-out labels and confidence intervals, not a single aggregate. Any required slice that lacks enough labels to evaluate the floor is not approved for model-based automation.

### Retrieval and citations

- Recall@5/10/20, MRR and nDCG@10 by corpus, domain and date.
- Citation precision: cited spans that directly support their attached claims; citation coverage: material claims with at least one source span.
- Faithfulness: independent human label of whether answer claims follow retrieved sources; do not substitute a model judge as sole gate.
- Temporal accuracy: correct effective version at facts date, including gaps/overlaps and fiscal-period queries.
- Measure no-answer/refusal quality and false confident answer rate.

### References and decision models

- Mention detection precision/recall/F1; target top-1 accuracy and candidate recall@k; relation-kind macro/micro precision/recall/F1.
- Selective precision/recall against abstention coverage, false acceptance rate, Brier score, log loss, ECE and reliability diagram.
- Calibrate on train/calibration split and report untouched test split. Threshold chosen for minimum acceptable precision in target resolution and answer sufficiency, not maximum aggregate F1.
- Slice by code family, article format, historical version, explicit/range/relative citation, JADE/BOFiP/LEGI, and common source abbreviations.

No Jev-compatible model enters the default pipeline until it passes the relevant floors above on the held-out French legal labels; report confidence intervals. Small-sample labels cannot justify fine threshold distinctions.

## Conformance tests and tolerances

Run all repository contract tests against SQLite and PostgreSQL. Exact deterministic identity, parser AST and date selection should match. FTS and ANN differences follow Phase 2 tolerances: rank-correlation/reporting for FTS; ANN recall ≥ 0.98 vs exact for the pinned query suite; dense CPU vector cosine delta ≤ 1e-4 on golden vectors. Any exception has an explicit per-profile expectation.

## Test plan

Unit tests for metric implementations and diff classification; property tests for deterministic fingerprints; snapshot tests of JSON report schema; integration tests against both storage profiles; fault-injected resume and failed-index-switch tests; differential runs against current Python on `tiny` and `medium`. A reviewer must sign every `expected_change` before promotion. No implementation is declared at parity based only on equal aggregate scores.
