# Phase 8 — implementation roadmap

## Walking skeleton

Build the smallest usable end-to-end path before broad corpus work: one pinned public LEGI sample → safe artifact inventory → parsed document/version → text unit/chunk → SQLite storage + FTS → local search endpoint → existing SPA shows exact source span and date. It must resume after forced termination and produce the same fingerprint twice. No answer generation, graph expansion, model-based resolution or full corpus ingest is needed for this first gate.

## Milestones

| Milestone | Work | Acceptance criteria |
|---|---|---|
| M0 — walking skeleton | Workspace, CLI, SQLite profile, one LEGI fixture, API/SPA source view, content hashes | Repeated run has stable IDs/fingerprint; forced stop resumes without duplicates; source span/date visible; no external model call |
| M1 — canonical corpus and safety | Artifact DAG, raw artifact registry, typed IDs/versions, archive/XML limits, config validation, backup snapshot | Checksum/hash verified; traversal/expansion attacks rejected; version selection returns One/None/Ambiguous; backup restore smoke passes |
| M2 — parser parity | LEGI, JADE and BOFiP adapters, safe HTML, separate body/abstract, chunk/tokenizer rules | Golden fixtures pass; parity report classifies every difference; JADE body-loss fix, BOFiP relation parsing fix, exact LEGI context/separator rules and fixed selection filters are explicit and versioned; no unexplained field/chunk diff |
| M3 — relations and graph | mention AST, deterministic resolver, graph tables/CTEs, BOFiP/JADE relation evidence, reviewer UI | Typed IDs/edge direction correct; hard negative/range/relative fixtures pass; graph endpoint checks and human corrections persist with provenance; Python cascade A–E parity and confidence/explain diff are classified |
| M4 — embedding and retrieval | BGE-M3 local FastEmbed, PG profile, dense/sparse+FTS, RRF, rerank, temporal filters | Python/Rust vector parity within declared tolerance; ANN recall@20 ≥ 0.98; retrieval and citation metrics meet the provisional v1 floors in [parity-evaluation](04-specs/parity-evaluation.md) on the held-out set and every required slice; old space rollback works; current vector-only inclusive date filters are replaced by version-aware temporal policy |
| M5 — answer safety and decisions | optional local-only generation adapter, evidence sufficiency gate, citation validation, decision interface, calibration dashboard and public-corpus review queue | Current remote OpenRouter/per-user `base_url` synthesis is unreachable; every returned citation resolves to its exact normalized-text span; missing/ambiguous date and insufficient evidence lead to clarification/refusal; generation meets faithfulness/false-confident floors or remains disabled; no model is promoted without task-specific calibration and precision gates |
| M6 — operations and rollout | user/auth policy, MCP, deployment, backup/restore, observability, staged legacy import and migration | Security/privacy egress tests pass (no wildcard CORS, unauthenticated search or remote synthesis); current `/api` frontend and legacy uppercase schema migration plan reviewed; restore and rollback drill; old/new shadow report reviewed; production cutover only after per-stage acceptance |

Milestones can be split into PR-sized work. Do not combine source parser, database migration and answer generation in one change.

## Risk register

| Risk | Probability / impact | Early signal | Mitigation / owner |
|---|---|---|---|
| DILA/schema values drift | Medium / high | New namespace/value or rising quarantine | Pin fixtures/schema and add mapping version; corpus adapter owner |
| Temporal interval interpretation wrong | Medium / critical | Overlaps or boundary mismatches in gold set | Preserve raw date semantics and require legal fixture review; domain owner |
| BGE runtime vectors differ | Medium / high | Low cosine or retrieval rank shift vs Python | Tokenizer/vector goldens and separate index generation; ML owner |
| Full rebuild too slow/large | Medium / high | Pilot estimates exceed refresh window | Stream, batch, staged indexes, measure source sizes, parallelize safe DAG nodes; ops owner |
| Local Jev models fail French task | High / medium | Low selective precision/calibration | Keep deterministic default; label actual tasks; remove model from scope if no gain; evaluation owner |
| PostgreSQL CTE graph too slow | Low/medium / medium | p95 expansion over budget, poor plan | Index endpoints, cap hops/rows, benchmark queries; reconsider graph engine only with evidence |
| Hosted service leaks derived/user text | High / critical during parity/migration because current Python synthesis defaults to OpenRouter and permits per-user remote `base_url` | Egress from `/api/synthesize`, remote API-key settings still configured | Disable current remote synthesis before user data; separate traits/configs, network allowlist, route-level egress tests; security owner |
| Legacy destructive preprocessing or parser defects silently persist | High / high | Golden diffs marked expected without owner; source archive missing after run | Retire deletion, JADE body-loss, BOFiP colon parsing and integer checkpoints in a versioned change register; retain raw artifacts; parity owner + legal-data owner |
| Label set is too small/biased | High / high | Confidence intervals broad, slice failures | Stratified annotation and adjudication; no threshold promotion; legal reviewer |
| Python/Rust parity scope explodes | Medium / high | Many undocumented diffs | Pin tiny then medium subset and version improvements individually; migration lead |
| Dependency/runtime breakage | Medium / high | ONNX RC or platform build failures | Pin/SBOM, CPU baseline, package smoke, fallback plan; platform owner |

## What to cut if time is short

1. Cut ColBERT and optional model providers; retain BGE dense + FTS, and sparse only if supported without custom scope.
2. Cut graph expansion beyond one hop and defer relation types that lack gold labels; keep explicit DILA/source links.
3. Cut hosted Jev entirely; deterministic extraction plus human review remains useful.
4. Cut local model-generated answers; ship search and evidence inspection with citations first.
5. Cut remote multi-user deployment; keep authenticated local use and avoid half-built tenancy.
6. Do not cut temporal versioning, source provenance, safe archive handling, parity report, rollback, or citation validation. Those protect legal correctness and data integrity.

## Definition of done for full migration

- All approved corpus artifacts are hash-pinned and updateable from DILA stock/deltas without reprocessing unchanged nodes; current fixed seven-ID LEGI/JADE `SCT` selection is replaced or explicitly represented by a versioned scope manifest, and no source archive or failed member is deleted during normal ingest.
- Canonical IDs, temporal selection, source versions, citations and relations satisfy reviewed fixtures; current uppercase schema/legacy rows are imported into staging with source provenance or quarantined with reasons.
- Rust and Python differences are fully classified; required retrieval, citation, faithfulness and decision floors from `parity-evaluation.md` pass by slice or the relevant model feature remains disabled; current remote synthesis is not an answer oracle or reachable fallback.
- Both profiles satisfy conformance contract with documented FTS/ANN tolerances.
- Production is a single Rust application/runtime path (plus supported PostgreSQL and model files), with current front-end build served by it; Python is no longer needed for routine ingest/query.
- Privacy boundaries (including no hosted query/answer/derived-data path, no wildcard CORS, no unauthenticated search and no legacy remote `base_url` setting), backup/restore, job resume, rollback, security and attribution have release evidence.
- Owner answers to the ranked Phase 1 questions are recorded as versioned config/product decisions.
