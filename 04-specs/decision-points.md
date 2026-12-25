# Decision-point specs and model verdicts

[INFERRED: `crossreference/`, `web/services/`] Current Python has no Jev-compatible or general model at these decision points; it uses the hard-coded reference cascade and heuristic confidence for target selection, a cross-encoder for reranking, and a remote free-form LLM for synthesis. The table and policies below are the target verdicts; current behavior is the baseline that must be measured and, where it violates privacy or lacks calibration, replaced.

## Decision table

| Decision point | Default owner | Jev-compatible verdict | Why / fallback |
|---|---|---|---|
| Select target article from explicit citation | Deterministic grammar + typed exact lookup | **Not default.** Choice only for residual candidate sets after candidate recall is validated | Exact identifier/code/date rules are auditable. Ambiguous or low margin → abstain/review |
| Resolve target of relative citation | Deterministic discourse anchor | **Not relevant** for first pass | Model can help classify residue only after parser has an anchor candidate; no model gets to invent a target |
| Expand article range | Deterministic ordered series | **Not relevant** | Range endpoint and code-series validation are deterministic; cap and record truncated expansion |
| Classify relation kind (`CITES`, `COMMENTS`, `APPLIES`, `INTERPRETS`, `ANNULS`) | Rules for explicit metadata/verbs; supervised model for residue | Local Jev Choice/Noul may be evaluated | “Cites” does not imply “interprets”; relation accuracy requires sentence context and labels |
| Detect no target / abstain | Rule invariants + calibrated selective classifier | **Potential Noul** (`P(yes)` proposition such as “target is correct”) | Abstention is a product policy, not provider default. Non-overlap/temporal conflict forces abstain regardless of score |
| Duplicate/canonical document identity | Deterministic ID/hash rules | **Not relevant** | Never ask a model to merge IDs; collision goes to quarantine |
| Choose corpus/domain route (IR, TVA, IS, etc.) | Rules + lightweight classical classifier | Jev Score/Choice only if it beats simple routing on labels | Route is query understanding. Keep multi-route when scores are close; do not hide cross-domain results |
| Score chunk relevance | Dense/lexical retrieval + cross-encoder reranker | Jev Score as evaluated alternative only | Reranker is trained for pair relevance and is the current code path. Do not replace it on protocol aesthetics |
| Decide evidence sufficient for answer | Deterministic citation/coverage checks + calibrated local Noul/Score candidate | **Relevant but gated** | Need coverage of every material claim and correct temporal source. Uncertain → ask for facts date or refuse |
| Decide whether answer is current-law vs historical-law | Deterministic date policy | **Not relevant** | Ask/require facts date; model must never infer an unstated effective date |
| Decide source authority/opposability | Typed legal policy + source metadata | **Not relevant** as final authority judgment | Rank source role; BOFiP opposability is conditional; model may extract conditions for review, not determine legal effect unaided |
| Decide whether model may be called / data may leave host | Deterministic privacy policy | **Not relevant** | Hard allowlist: hosted Jev only for public source text at ingest; all user state stays local |
| Decide whether a human should review relation/output | Threshold, ambiguity and risk rules | Optional local probability informs queue priority | Uncertain/legal high-impact examples go to human review; no automatic action |

## Per-module policy

### Article target selection

Input must include parsed code alias, normalized article label, source date, nearest source hierarchy and bounded candidate IDs. The deterministic path wins on exact target. Residual choice model gets only public source span and candidate metadata, never client facts. Accept only if top calibrated probability ≥ task threshold, top-2 margin ≥ margin threshold, and the target exists in the source-date catalog. Otherwise preserve `ambiguous` with candidates.

### Relation classification

Metadata edges remain official metadata. Literal citation becomes `CITES`. Relation types `COMMENTS`, `APPLIES`, `INTERPRETS`, `ANNULS`, `CONFIRMS`, `REVERSES` require supporting evidence span (such as BOFiP explanation or dispositive/reasoning text) and are separate multi-class tasks. Model output may propose; reviewer or calibrated policy accepts. Never manufacture official status.

### Corpus and domain routing

Rule signals include code names, tax abbreviations, form/subject names and explicitly selected filters. A small classifier may provide multi-label domain scores. If two domains are within configured margin, search both. The model cannot narrow a user’s explicit corpus filter.

### Relevance scoring

Use separate scores from dense, sparse, FTS and cross-encoder. Relevance model inputs may include query and public corpus passage locally. Candidate Jev Score is evaluated on the same qrels and latency budget; it does not replace the reranker unless it improves quality or cost without citation regression.

### Evidence sufficiency

Create an explicit checklist: (1) facts date is known, (2) applicable law version resolved without conflict, (3) each material answer claim has one or more cited spans, (4) code/doctrine/judgment roles are labeled, (5) no missing key fact changes the rule, (6) source coverage was not truncated. Any failed mandatory condition returns `insufficient` regardless of model score. A local Noul can estimate “the retrieved evidence supports a complete answer”; calibrate by domain/date and use it to trigger clarification or refusal, not to waive the checklist.

## Remaining decision points

### Abstention policy

`Abstain` is an application outcome, not a Jev wire response kind. The backend may answer a correctly framed `Noul` proposition such as “does this candidate target match the citation?” with `P(yes)`; it may not return a generic “confidence” that bypasses the policy. Empty candidates, incomplete candidate recall, temporal gap/overlap, invalid identity or failed evidence checklist force abstention. Persist the reason and candidate digest for public-ingest tasks; user-query outcomes remain ephemeral. Evaluate false-accept rate and abstention coverage by task and corpus.

### Canonical identity and duplicate detection

The input is the source corpus namespace, exact source ID, member path and content digest. Deterministic identity rules either produce one canonical identity or quarantine a collision; a model is never called to merge documents. Preserve exact duplicate/no-op and same-ID/different-content cases separately. Evaluate collision handling and duplicate decisions with fixture counts, exact expected IDs and zero silent merges.

### Temporal mode selection

Inputs are facts date, half-open tax period, source version intervals and (when known) the rule-specific triggering event. Deterministic policy selects one version for a date or splits a period at version boundaries; models cannot infer an unstated effective date or collapse a period to one endpoint. A gap, overlap or potentially applicable unknown interval produces an explicit unresolved status. Persist selected version IDs and interval policy with the search fingerprint. Evaluate all boundary, gap, overlap, unknown-validity and cross-amendment period fixtures at 100% exact agreement.

### Authority and BOFiP status

Inputs are corpus type, court/jurisdiction, publication or formal status, dates, source evidence and the cited provision. Deterministic metadata labels source role and known publication conditions. A model may extract candidate conditions for review but cannot decide legal opposability or assign a final legal hierarchy. Persist raw authority factors and the ranking contribution. Evaluate classification on an adjudicated source-role set and require zero results falsely labeled “binding”; do not turn authority rank into a claim of legal effect.

### Privacy and backend routing

Input is a typed task class and data classification, not a model score. Deterministic allowlist permits hosted Jev only for public source text during ingestion; query, answer, feedback, evaluation and every derivative are local-only. A hosted adapter accepts only `PublicIngestDecisionRequest`, not general `DecisionRequest`; misuse fails before network I/O. Persist public artifact digest and backend ID only. Evaluate with route-level egress tests and a deny-by-default network policy.

### Human-review routing

Queue only public-corpus target-resolution and relation-classification items when abstention, ambiguity or an enabled model candidate needs adjudication. Each item references a mention and input digest; each reviewer action appends an immutable `review_event`. Corrections create a new resolution/edge projection and never overwrite model output. User-specific answer sufficiency is not queued or retained; it returns a clarification/refusal. Evaluate queue completeness, reviewer attribution, replay/idempotency and label export against golden fixtures.

## Config and thresholds

Thresholds are task-specific and stored with calibration profile: `target_resolution`, `relation_kind`, `domain_route`, `answer_sufficiency`, `human_review_priority`. No numeric threshold is shipped as a claim about quality. Initial thresholds are conservative and use no ML acceptance until labels are sufficient. Keep provider score, calibrated probability, policy outcome and reason in separate fields.

## Tests and observability

For every point: golden input with exact expected candidate/outcome; boundary values around thresholds and margin; empty/duplicate/cross-code candidates; date gap/overlap; model timeout/malformed payload; privacy boundary test. Track acceptance, abstention, review override, false acceptance, calibration drift, per-corpus and per-time-period metrics. A rising abstention rate can be acceptable; a false confident citation is not.
