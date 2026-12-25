# Phase 5 — retrieval and chat

## Query contract

`SearchRequest` contains natural-language query, explicit corpus filters, optional tax domain, and either a facts date or tax period. Search is allowed without a date; an answer about applicability is not. Never infer facts date from current conversation text unless the user states it.

```rust
pub struct QueryContext {
    pub query: String,
    pub corpora: Vec<Corpus>,
    pub domain: Vec<TaxDomain>,
    pub facts_date: Option<NaiveDate>,
    pub tax_period: Option<DateRange>,
    pub jurisdiction: Option<Jurisdiction>,
}
pub struct EvidenceHit {
    pub document: DocumentId,
    pub version: VersionId,
    pub chunk: ChunkId,
    pub source_span: EvidenceSpan,
    pub scores: ScoreBreakdown,
    pub authority: AuthorityProfile,
}
pub struct EvidenceSpan {
    pub text_unit: TextUnitId,
    pub display_text_digest: Digest,
    pub start_utf8_byte: u32,
    pub end_utf8_byte: u32,
    pub artifact_digest: Digest,
    pub member_path: String,
    pub element_path: String,
    pub raw_member_range: Option<ByteRange>,
}
```

Offsets in `EvidenceSpan` are non-empty half-open UTF-8 byte ranges `[start, end)` into the immutable normalized `display_text`. The artifact/member/element locator is mandatory; the raw-member byte range is optional when a parser can prove it. Citation validation checks the unit digest and UTF-8 boundaries, then resolves the locator. It never requires an HTML parser to invent raw source byte positions.

## Current Python baseline (parity oracle)

[INFERRED: `web/services/vector_search.py`, `retrieval.py`, `query_expansion.py`, `sparse_embedding.py`, `graph_search.py`, `synthesis.py`, `web/models/schemas.py`, `config/config.py`] Current search is `POST /api/search` with `query`, optional `source_types`, `top_k` (default 10, max 100), `date_start`/`date_end`, `min_confidence`. It has no facts-date, tax-period, version-selection, authority-profile, refusal or citation-span fields. Exact current behavior:

1. **Query expansion:** whole-word acronym/synonym map (`ENABLE_QUERY_EXPANSION=True`) applies to dense and FTS; sparse uses the original query.
2. **Dense retrieval:** embed query (default `BAAI/bge-m3`) and query each selected table with `max(3, top_k // len(targets) + 1)` per table. LEGI date filters are inclusive (`start_date::date >= date_start`, `end_date::date <= date_end`) and are applied only to dense vector search; FTS, sparse and graph ignore them. Merge per-table hits and keep top `top_k` after oversampling (`top_k * 4`).
3. **French FTS:** weighted `chunk_tsv` (title A, chunk_text B); `plainto_tsquery('french', word)` joined with `&&` or `||`. Auto mode ANDs ≤3 words and retries OR only on zero results; 4+ words use OR. `ts_rank_cd(..., 1)` ranks; LEGI deduplicates by `(category, number)`, JADE/BOFiP by `doc_id`; no date filter.
4. **Sparse retrieval:** FlagEmbedding BGE-M3 top-256 decoded token weights; JSONB `sparse_embedding ?| query_tokens` candidate lookup (candidates `per_table_k * 3`), score is sum of query_weight × document_weight for overlapping tokens; same LEGI/other dedup; no date filter.
5. **Fusion:** weighted RRF `k=60`, weights `[1.0, FTS_WEIGHT, SPARSE_WEIGHT]` (defaults 1.0), keyed by `(doc_id, chunk_id)`.
6. **Graph augmentation:** if FalkorDB is available, seed top 5 distinct `doc_id`s from results, expand relations `APPLIES_TO|INTERPRETS|REFERENCES` to at most 10 related docs, fetch each new doc's first chunk truncated to 500 chars with fixed similarity 0.3, merge and request subgraph for top 10 docs with `LIMIT 200`. `/api/graph/neighbors` accepts `hops` 1–3 but its query performs one hop; `/api/graph/context/{doc_id}` is `LIMIT 100`; `/api/graph/subgraph` is `LIMIT 200`; related-doc default is 20.
7. **Reranking:** `BAAI/bge-reranker-v2-m3`; raw score clamped to `[-500, 500]` then sigmoid into similarity; reranker failure falls back to existing order; filter `similarity >= 0.01` then `min_confidence`; return top `top_k`.
8. **Synthesis:** `/api/synthesize` (optional JWT) re-runs `graphrag_search` through the same `SearchRequest` without date filters, ignores `context_doc_ids`, builds context entries capped by `len(entry) // 4` up to `max_context_tokens` (default 6000), and calls an OpenAI-compatible endpoint using `API_URL` default `https://openrouter.ai/api/v1`, `LLM_MODEL=openrouter/hunter-alpha`, or the user's stored `model`/`base_url`/`api_key`. It streams free-form SSE `{content}` / `{error}` / `[DONE]` with no structured sentence citations, source artifacts, sufficiency gate, temporal refusal or local-only enforcement.

The target pipeline below replaces this: it adds half-open temporal segments and version IDs, structured score breakdowns, evidence spans, deterministic/local answer validation and a hard privacy boundary. Current search hits remain the retrieval differential baseline; current remote synthesis must not be used as a privacy or answer-quality oracle.

## Retrieval pipeline

1. **Parse query:** normalize legal abbreviations and article IDs; detect explicit code/corpus/date/domain filters. Keep original query for exact-text signal.
2. **Temporal scope:** if `facts_date` is set, apply it to LEGI version validity. If only a `tax_period` is set, split the requested half-open period at every relevant LEGI version boundary and return the ordered version segments; a gap, overlap or potentially applicable unknown interval in any segment blocks a single applicability conclusion. If both are supplied, validate that the date is inside the period or reject the request as contradictory. A tax period alone does not identify a rule-specific transaction or payment date, so ask for the legal triggering date when the rule requires one. For BOFiP, retrieve publication/version metadata and flag applicability conditions rather than inferring that the whole period is covered. JADE remains searchable by decision date; do not imply decision-date law is current law.
3. **Candidate retrieval:** run French PostgreSQL FTS, BGE-M3 dense, and BGE-M3 sparse (if exact output is supported and persisted). SQLite uses FTS5 + dense vector; lexical differences are disclosed and evaluated.
4. **Fusion:** initial Reciprocal Rank Fusion with fixed `k=60`, preserving source ranks. Per-query weighted fusion can follow only after qrels demonstrate improvement. Exact legal-ID matches are a separate boost with reason.
5. **Graph expansion:** seed from top 5 distinct parent documents. Expand one hop by default, optionally two only for explicit relation-oriented queries; require relation allowlist, date validity and source evidence. Do not mix inferred edges with official metadata silently.
6. **Deduplicate and diversify:** collapse overlapping chunks from same text unit; retain multiple versions when temporal ambiguity exists; reserve slots across code, BOFiP and JADE when relevant.
7. **Rerank:** use local cross-encoder `BAAI/bge-reranker-v2-m3` as current model candidate, version-pinned; run on top 50–100 candidates and preserve raw logit plus transformed display score. Evaluate it against query qrels before default. `[INFERRED: config and `web/services/retrieval.py`] This is the current configured reranker family.
8. **Evidence pack:** select top passages with exact source spans, temporal status, authority profile, link provenance and exclusions. No text without a source record enters generation.
9. **Sufficiency gate:** mandatory deterministic checks plus calibrated local classifier/Noul candidate (only after gate). If missing date, temporal conflict, weak citations or missing key facts, ask or refuse before generation.
10. **Answer and validate:** generate sentence-level claims and citations; validate each cited span ID and date against store; remove or block claims with invalid citations.

## Authority-aware ranking

Use source role and context, not a universal “source hierarchy” score. Legislation is primary text for statutory rule; BOFiP is administrative doctrine with conditional opposability; judgments interpret/apply law in their jurisdiction and procedural posture. A CE decision may carry greater interpretive weight in administrative law than an isolated lower-court decision, but source rank alone does not determine the answer.

`[VERIFIED, 2026-12-21; official BOFiP doctrine]` BOFiP opposability depends on statutory conditions and the status/content of the published interpretation. The ranking profile must preserve the relevant publication status and applicability interval; see [BOFiP opposability doctrine](https://bofip.impots.gouv.fr/bofip/616-PGP.html/identifiant=BOI-SJ-RES-10-10-20-20200304). UI shows “official doctrine” and conditions; it does not label every result “binding.”

`AuthorityProfile` factors are explicit fields: source kind, jurisdiction, formation/court, publication selection, date, formal status, version validity, directness to question, whether text explicitly cites the provision, whether BOFiP formal publication condition is known, and provenance quality. Store the raw factors and final score contribution for debugging.

## Chat prompt contract

`[DECISION]` Generation is local-only behind `AnswerGenerator`; the default deployment has no hosted generator. No local generation model/runtime is selected yet because the workspace has no hardware profile or French legal answer set. This does not block the search/evidence-pack path: when no approved local generator is installed, `/chat` returns cited passages, required missing facts and refusal state without prose synthesis. Select and pin a local model only after memory/latency measurement, artifact-license review and the answer-safety gates in `parity-evaluation.md` pass. There is no hosted fallback.

System instructions, assembled locally:

```text
You are a French tax-law research assistant. Use only the supplied evidence.
Treat facts_date as the date the stated facts occurred, not today's date.
Separate legislation, administrative doctrine, and judgments. Do not state that
all BOFiP doctrine is opposable. If evidence conflicts, dates overlap, a required
fact is missing, or a claim lacks a source span, say what is missing and ask a
focused question or refuse a conclusion. Every material factual/legal sentence
must cite one or more supplied source span IDs. Do not invent article numbers,
dates, holdings, citations, or source URLs. Explain uncertainty and distinguish
the source text from your inference. This is research support, not legal advice.
```

Output schema: `answer_sentences[] { text, claim_kind, citations[] { corpus, source_id, version_id, chunk_id, text_unit_id, display_text_digest, start_utf8_byte, end_utf8_byte, artifact_digest, member_path, element_path, raw_member_range? }, confidence_state }`, `uncertainties[]`, `missing_facts[]`, `facts_date_used`, `refusal_code`, `search_fingerprint`. Citation byte offsets are non-empty half-open `[start, end)` ranges in normalized UTF-8 text. Validate every ID, digest, locator and normalized-text span; a returned citation must resolve to the exact text rendered by the UI. Confidence is a policy state (`supported`, `qualified`, `insufficient`), not an LLM self-rated percentage.

## Refusal and uncertainty

- Ask for effective date/tax period when needed to resolve applicable law.
- Refuse a definitive answer for overlapping, absent or temporally unknown versions, unresolved material references, or unsupported material claims.
- Present multiple plausible interpretations with source spans when evidence is genuinely split; do not average conflict into one confident conclusion.
- If a model returns abstain, evidence checklist fails, or citation validator rejects a span, answer with a concise limitation and next needed fact.
- Never claim “no applicable rule exists” from absence in a partial/subset corpus.
- Avoid personal financial/tax advice language and actions. State limitations in product copy and each answer footer where warranted.

## Privacy and model routing

User query, client facts and any material derived from them stay on the controlled machine. Hosted Jev is permitted only as an explicit opt-in during ingestion of public source text; its full state must contain public text and public candidate metadata only. Hosted Jev and all hosted answer-generation paths are prohibited for query, answer, feedback, evaluation, and any derived data. No config override can enable those routes. If no approved local answer generator is installed, return the validated evidence pack or ask/refuse without generation.

[INFERRED: `config/config.py`, `web/services/synthesis.py`, `web/routers/synthesis.py`] Current Python violates this boundary: `API_URL` defaults to OpenRouter, `LLM_MODEL` defaults to `openrouter/hunter-alpha`, and per-user settings can supply any remote `base_url`/API key; `POST /api/synthesize` forwards query and retrieved context to that endpoint. This path must be disabled/replaced before any user facts are processed; it cannot be made compliant by documentation or an optional warning. Target configuration has no hosted answer setting at all.

## Retrieval configuration and budgets

Initial configuration: lexical top 100, dense top 100, sparse top 100, RRF top 100, graph one-hop cap 50 additions, rerank top 100, final evidence 8–12 passages. These are starting caps, not performance results. Enforce max query tokens, candidate count and wall-clock deadline. Profile p50/p95 per stage and results by corpus/date. Cache only public-corpus embedding/query plans keyed by model/index/source generation; user query cache is memory-only and short-lived unless explicitly opted in.

## Evaluation

Use `parity-evaluation.md`: Recall@k, MRR/nDCG, temporal accuracy, citation precision/coverage, faithfulness, false confident answer rate, per-corpus and per-period slices. Ablate lexical, dense, sparse, graph, authority and reranker individually. Do not let graph expansion increase recall while reducing citation precision unnoticed. Test current law, historical law, BOFiP opposability conditions, competing case-law authorities and insufficient evidence. Current Python has no retrieval/answer evaluation suite; the initial baseline is the differential harness over Python search results plus the historical `data/perf_reports` context only, with answer generation gated separately until a local model and citation validator exist.
