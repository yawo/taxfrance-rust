# Executive summary

## Rewrite verdict

[INFERRED: `download_and_processing/files_processing.py`, `utils/chunking_and_embedding.py`, `database/`, `web/services/`, `data/perf_reports/`] Rust can improve the reliability and operability of artifact ingestion, XML parsing, hashing, cross-reference normalization, typed temporal data, and the long-running job model. It will not make transformer inference fast by itself: BGE-M3 inference is likely the dominant cost, and it currently runs through Python libraries backed by native ML kernels. The April 2026 telemetry files in `data/perf_reports/` (34 captures, one empty, mixed models and some error runs) are consistent with embedding dominating but are directional only, not a pinned benchmark. A full rewrite has a substantial parity and legal-data risk.

[DECISION] Use a strangler migration in production: build the Rust ingest/index/API core and prove it against Python on frozen subsets; keep Python as the parity oracle and fallback until acceptance gates pass. The target architecture is fully Rust, as requested, but do not switch all users or rebuild the corpus before measured parity. Rejected: a speed-only rewrite; inference and database I/O, not Python dispatch, determine the major runtime cost.

## Five highest-impact decisions

1. **Keep the document identity and time axis explicit.** LEGI article identity, article version, BOFiP publication/version, JADE decision, and text chunk are separate entities. Query by the date of the facts/tax period, not only the document publication date.
2. **Use PostgreSQL as the production graph store.** Store typed, provenance-bearing edges alongside documents and use indexed recursive CTE expansion with a bounded depth. The historical 2026-04-27 note counts about 141k documents, and current code expands only a shallow neighborhood; there is no current DB measurement or live edge count. Keep FalkorDB only during migration/parity.
3. **Use one inference interface and one local runtime.** Start with BGE-M3 (1024-dimension dense plus its learned sparse output) behind `Embedder`; benchmark it against the current Python vectors before switching. Local Jev-compatible decisions are opt-in and gated on a French legal gold set, exact runtime support, and calibration.
4. **Do not send query state to a hosted model.** A hosted Jev request contains its full state. The only permitted call is explicitly enabled, during ingest, for public text. No user query, client facts, or derived material may cross that boundary.
5. **Replace offset-based checkpoints with a content-hash DAG.** Every artifact, parsed record, chunk set, embedding space, and relation extraction gets an immutable input fingerprint, versioned output, and transactional publication state.

## Five biggest risks

1. **Temporal legal errors:** confusing current consolidated text, effective date, publication date, and tax period can produce plausible but wrong answers.
2. **Silent parser drift:** current XML assumptions, JADE body handling, BOFiP versions, and reference grammar are not covered by end-to-end gold fixtures.
3. **Embedding parity and model migration:** the current default is BGE-M3, but README dimension text conflicts with the model's actual 1024 dimensions. Changing text construction or tokenization requires re-embedding.
4. **Uncalibrated decisions:** current hand-assigned resolution confidence is not a probability; a typed Jev response is not a guarantee of calibration or correctness.
5. **Operational scale and privacy during migration:** the checkout contains no current corpus/DB snapshot, pinned hardware benchmark, production query mix or selected local answer-generation model, and current `/api/synthesize` defaults to remote OpenRouter with per-user remote `base_url`/API-key settings. That path violates the target privacy boundary and must be disabled before user data is handled. Until a local generator passes the faithfulness gate, the safe v1 behavior is cited retrieval/evidence packs with no generated prose.

## What this spec assumes

[DECISION] Include CGI, Annexes I–IV, LPF, and CIBS in the default legal scope, matching the seven fixed `LEGITEXT` families in current selection while replacing that filename/regex filter with a versioned scope manifest. Include BOFiP and the actual JADE dataset. Keep other linked public texts in a broader reference namespace. The source listing and exact input artifacts must be recorded before the first full ingest.

[DECISION] Dev uses SQLite + FTS5 + `sqlite-vec` and relational graph tables. Production uses PostgreSQL + pgvector and relational graph tables. Both expose the same traits and conformance contract; lexical tokenization and ANN ranking will have declared, measured differences.

## Evidence and status

The repository is the evidence for implementation behavior; see [the audit](00-audit.md). External corpus and library claims have dated primary-source links in the relevant phase documents. Current Python behavior is documented separately from the Rust target in each phase: notably, current storage uses uppercase `LEGI`/`JADE`/`BOFIP` chunk tables and per-model `embeddings_<model>` columns, current preprocessing deletes source archives/processed XML, current JADE parsing prefers `ANA` over the body, and current synthesis sends query/context to a remote OpenAI-compatible endpoint. There is no sample DILA XML in `data/`, no current database dump, no pinned hardware/model/feed benchmark and no committed golden corpus suite; `data/perf_reports/` contains only 34 historical April 2026 telemetry captures. Treat the old ~141k-document note and those timings as historical only.
