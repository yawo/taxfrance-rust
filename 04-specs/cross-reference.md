# Cross-reference extraction and relation graph

## Purpose and interface

Extract explicit mentions, resolve them to typed versioned targets, and store evidence separately from accepted relationships.

```rust
pub trait ReferenceResolver {
    async fn resolve(&self, mentions: &[Mention], policy: &ResolutionPolicy)
        -> Result<Vec<Resolution>, ResolveError>;
}
```

Mention extraction is `Extractor::references` from [Phase 2](../02-architecture.md); do not add a competing `ReferenceExtractor` application port. `ReferenceResolver` is an internal cross-reference service that consumes those mentions.

Each `Mention` contains raw surface, a non-empty half-open UTF-8 byte range `[start, end)` into the immutable source unit `display_text`, sentence/paragraph ID, parsed expression, candidate IDs, resolver path, as-of date, status and provenance. Confidence is represented as `RuleExact`, `RuleScoped`, `ModelProbability(f32)`, or `UncalibratedScore(f32)`; never store the latter two in the same column without a `score_kind`.

## Current Python baseline (parity oracle)

`[INFERRED: crossreference/extractor.py`, `resolver.py`, `fuzzy_resolver.py`, `semantic_resolver.py`, `confidence.py`, `pipeline.py`, `_version.py`]` Current code is a chunk-text inference pipeline, stamped `PIPELINE_VERSION="2026.06.30-2"`. It refreshes a LEGI reference catalog, aggregates JADE/BOFiP documents, extracts mentions per chunk, resolves targets, deduplicates mentions into edges and optionally injects them into FalkorDB. Parity fixtures must preserve its output fields before deliberate fixes.

| Area | Current Python behavior |
|---|---|
| Extraction | Anchors on `article|articles|art\.` then an article-token regex; handles enumerations with `,|et|ou` and a trailing code-name clause after an immediate preposition; uses roughly a 200-character context window. No range parser and no discourse-relative (`le même article`, `au premier alinéa`, `ci-dessus`) parser; comments/qualifiers are limited to local regex/context heuristics. |
| A — exact scoped | Normalized article number + source date (`start_date <= source_date <= end_date`) + detected `parent_text_ids`, detected `code_family`, or `TAX_CORE_FAMILIES={CGI,LPF,CIBS}` scope. Never does unscoped full-corpus exact matching. Ambiguity is resolved by family/tier preference only when exactly one row remains. |
| B — loose exact | Repeats exact lookup on `normalized_number_loose`. |
| C — family prior | Only when no code family was detected; searches core tax families, preference `CGI`, `LPF`, `CIBS`, `OTHER_CODE`; rejects generic numbers matching `\d{1,2}(?:\s+BIS/TER)?`. |
| D — fuzzy scoped | `rapidfuzz` over scoped candidates; `FUZZY_MIN_SCORE=96`, top-2 delta ≥2 or single match ≥99, reject structural number/letter change. |
| E — semantic scoped | Embeds the context window and searches scoped LEGI vectors; cosine threshold ≥0.75 with alias and ≥0.85 without alias. |
| Confidence | Heuristic base scores: `exact_number_and_explicit_code` 0.99, `exact_number_and_temporal_unique` 0.96, `exact_loose_and_explicit_code` 0.92, `exact_loose` 0.85, `exact_number_core_family_only` 0.84, `fuzzy_scoped` 0.78, `semantic_scoped` 0.65, `unresolved` 0.0. Adjustments: JADE VU marker +0.05, repeated in multiple chunks +0.05, semantic similarity tier boosts 0.15–0.35, no alias −0.05, generic −0.10; clamp 0–1; edge acceptance threshold 0.55. Store `explain` with the score, not a calibrated probability. |
| Relations and persistence | PostgreSQL relation kinds are only `applies_to` (JADE→LEGI) and `interprets` (BOFiP→LEGI), mirrored to graph edges `APPLIES_TO`/`INTERPRETS`. Pipeline deletes/reinserts mentions and edges per source document, aggregates edges, records `source_hash`/`catalog_hash`/`pipeline_version`/`graph_sync_ok` in `cross_reference_source_state`, and injects graph edges separately. |

The algorithm and schema below are target designs: they add spans, review queue, broader relation taxonomy, ranges, relative anchors, calibration and local decision-model gating. Current chunks/text and resolver outputs are the differential oracle; JADE body-loss correction and BOFiP relation parsing correction are expected versioned diffs.

## Storage (both profiles)

The target schema below is not the current Python schema, which uses `legi_reference_catalog`, `cross_reference_legi_mentions`, `cross_reference_legi_edges` and `cross_reference_source_state` as summarized in [corpus-storage](corpus-storage.md). Legacy import maps chunk-level mention rows and aggregated edges into staged target records; it must not invent review events or byte spans that the legacy row did not prove.

```sql
CREATE TABLE reference_mention (
  mention_id TEXT PRIMARY KEY,
  source_unit_id TEXT NOT NULL REFERENCES text_unit(unit_pk),
  start_byte BIGINT NOT NULL, end_byte BIGINT NOT NULL,
  raw_surface TEXT NOT NULL, normalized_surface TEXT NOT NULL,
  expression_json TEXT NOT NULL,
  parse_status TEXT NOT NULL,
  resolver_version TEXT NOT NULL,
  resolution_status TEXT NOT NULL CHECK(resolution_status IN ('resolved','ambiguous','unresolved','external','reviewed')),
  target_document_id TEXT,
  target_version_id TEXT,
  score REAL,
  score_kind TEXT,
  decision_record_id TEXT,
  source_date TEXT,
  CHECK(end_byte > start_byte)
);
CREATE INDEX mention_source_span ON reference_mention(source_unit_id,start_byte,end_byte);
CREATE INDEX mention_target ON reference_mention(target_document_id,target_version_id);
CREATE TABLE relation_edge (
  edge_id TEXT PRIMARY KEY,
  source_entity_id TEXT NOT NULL,
  target_entity_id TEXT NOT NULL,
  relation_kind TEXT NOT NULL,
  mention_id TEXT REFERENCES reference_mention(mention_id),
  evidence_kind TEXT NOT NULL,
  source_artifact_digest TEXT NOT NULL,
  resolver_version TEXT NOT NULL,
  reviewed_by TEXT,
  reviewed_at TEXT,
  valid_from TEXT,
  valid_to TEXT,
  UNIQUE(source_entity_id,target_entity_id,relation_kind,mention_id,source_artifact_digest)
);
CREATE INDEX relation_out ON relation_edge(source_entity_id,relation_kind,target_entity_id);
CREATE INDEX relation_in ON relation_edge(target_entity_id,relation_kind,source_entity_id);
CREATE TABLE review_item (
  item_id TEXT PRIMARY KEY,
  item_kind TEXT NOT NULL CHECK(item_kind IN ('target_resolution','relation_classification')),
  mention_id TEXT NOT NULL REFERENCES reference_mention(mention_id),
  state TEXT NOT NULL CHECK(state IN ('pending','claimed','resolved','deferred')),
  priority REAL NOT NULL DEFAULT 0,
  input_digest TEXT NOT NULL,
  created_at TEXT NOT NULL,
  claimed_by TEXT,
  claimed_at TEXT
);
CREATE INDEX review_queue_state ON review_item(state, priority DESC, created_at);
CREATE TABLE review_event (
  event_id TEXT PRIMARY KEY,
  item_id TEXT NOT NULL REFERENCES review_item(item_id),
  reviewer_id TEXT NOT NULL,
  action TEXT NOT NULL CHECK(action IN ('accept','reject','correct','defer')),
  corrected_target_id TEXT,
  corrected_relation_kind TEXT,
  reason TEXT NOT NULL,
  input_digest TEXT NOT NULL,
  created_at TEXT NOT NULL
);
CREATE INDEX review_event_item ON review_event(item_id, created_at);
```

For PostgreSQL replace `TEXT` UUID identifiers with `uuid`, `REAL` with `double precision`, and JSON expression with `jsonb`; dates with `date`. SQLite uses the shown types. Store DILA source link records as `evidence_kind='source_metadata'`, not as an inferred mention. `review_event` is append-only: deny update/delete to the application role and derive current edge/mention state as a projection from accepted events. Queue only public-corpus target-resolution and relation-classification items. Never persist user query or client facts in this queue.

## Deterministic-first algorithm

1. Tokenize French legal forms (`art.`, `article`, `alinéa`, `L.`, `R.`, suffix letters, `n°`, ranges) with spans.
2. Parse into typed AST: code alias, number tokens, range endpoints, ordinal paragraph, explicit/relative mode and qualifiers.
3. Generate candidates using corpus/code hierarchy and aliases. Use date-of-source validity where available.
4. Resolve exact canonical ID and unique scoped candidate. Apply configured tax-family prior only after exact/scope checks.
5. For fuzzy/semantic residue, emit ranked candidates with reasons; call local Decider choice/abstain only when candidate recall policy is met. Never accept fuzzy match without threshold and calibration gate.
6. Relative mentions require discourse anchor and exact syntactic scope. Resolve `même article` to preceding eligible anchor; `au premier alinéa` to current article’s paragraph; `ci-dessus` to same document and valid preceding text. If multiple anchors, abstain.
7. Expand bounded ranges into separate mention-target edges while retaining original range mention. Store range cap and omitted members.
8. Preserve EU/treaty/foreign-code references as external typed entities.
9. Relation type is a separate classification; a citation alone proves `CITES`, not `INTERPRETS` or `APPLIES`.

## Configuration and failure cases

Rule pack includes alias map, regex/token grammar, number normalizer, range cap, relative scope, candidate-index fields, tax-family priors, exact/fuzzy thresholds and relation taxonomy. Each pack has semantic version and digest. Current Python constants to capture as parity inputs before making them configurable: `PIPELINE_VERSION="2026.06.30-2"`, `TAX_CORE_FAMILIES={CGI,LPF,CIBS}`, family preference `CGI/LPF/CIBS/OTHER_CODE`, fuzzy 96 / delta 2 / single-match 99, semantic 0.75 with alias / 0.85 without, confidence base scores and adjustments above, and edge acceptance 0.55. Fail closed on invalid spans, stale document catalog, temporal conflict, unseen code alias with no safe external type, and candidate count beyond cap. Surface unresolved/ambiguous rather than choose by arbitrary first row.

## Performance and observability

Target is one catalog lookup per explicit mention plus batch candidates; semantic fallback is batched and separately metered. Track mentions by parse status, exact/alias/fuzzy/semantic route, top-k candidate count, abstention rate, resolved target accuracy in reviewed sample, range expansion, relative-anchor failure and latency. Logs include mention ID and digest, not raw surrounding text unless debug opt-in on public corpus.

## Test plan

- Unit: aliases and abbreviations, code-specific number forms, date scope, relation direction.
- Property: parse→format→parse canonical AST, range ordering, span bounds and normalization idempotence.
- Fuzz: punctuation, Unicode combining marks, malformed `L.`, recursive clauses, huge range endpoints, nested citations and near-miss IDs.
- Golden: the `01-domain.md` hard cases, official DILA links, BOFiP relation metadata, JADE explicit cite/body.
- Differential: Python extractor/resolver on same subset, compare mention text/normalized expression, candidate sets, accepted target, route, confidence/explain and source-state skip/reprocess behavior. Differences (JADE body-loss fix, BOFiP relation parsing, new span/offset model, new relation kinds) must be classified as bug or deliberate versioned improvement.
- Evaluate relation type and resolution separately against hand labels; metrics in parity-evaluation.
