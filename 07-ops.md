# Phase 7 — quality, operations and delivery

## Release quality gates

An artifact cannot become active until the source digest is verified, parse/quarantine report reviewed, duplicate and temporal integrity checks pass, and required golden fixtures pass. A model/index cannot become active until space metadata is pinned, retrieval metrics pass, parity report has no unclassified diffs, and the previous generation remains available for rollback.

[INFERRED: `tests/`, `data/perf_reports/`, `web/services/synthesis.py`] Current Python release evidence is only cross-reference unit tests plus historical April 2026 perf telemetry JSONs (34 files, one empty, mixed embedding models and some error runs). There is no parser golden suite, retrieval qrels, citation validation, privacy test or current benchmark. Current `/api/synthesize` defaults to remote OpenRouter and allows per-user remote `base_url`; it fails the target privacy gate and must be disabled before migration exposes user queries/facts.

### Evaluation baseline

- Golden questions are versioned and grouped by corpus, domain, facts date, question type and evidence sufficiency.
- Required metrics: recall@k, MRR, nDCG@10, temporal version accuracy, citation precision/coverage, human faithfulness rating, relation precision/recall, decision calibration, abstention coverage and false confident answer rate.
- Include legal adversarial cases: article number collisions, pre/post amendment, missing effective date, BOFiP status/conditions, conflicting JADE decisions, missing corpus coverage and prompt injection inside source text.
- Each production release compares to the prior approved corpus/model snapshot; no aggregate metric may conceal a failing date or corpus slice.

## Observability

Use structured tracing with IDs and fingerprints, not raw prompt logging. Expose counters/histograms/gauges for:

- source bytes, artifacts, members, checksum failures and quarantine;
- documents, versions, chunks, parser warnings, relations by type and resolution route;
- pipeline stage duration, queue depth, retries, lease recovery and generation switch;
- model load/inference latency, tokens/s, batch size, memory, invalid vectors and space ID;
- retrieval per-stage latency, candidate counts, rank overlap, graph additions, temporal gaps/overlaps and citation-validation failures;
- user request latency/error, refused/qualified answers and local model backend.

Trace IDs are random; metric labels must not include source body, document text, user query, client name or unbounded IDs. Exporting OpenTelemetry data is disabled by default; local logs/metrics remain on host. Enabling a collector requires endpoint, data-field review and egress allowlist.

Implementation mapping: `tracing` + `tracing-subscriber` provide local spans/JSON logs; `metrics` + `metrics-exporter-prometheus` expose the scrape endpoint on loopback by default. `tracing-opentelemetry` + `opentelemetry`/SDK/OTLP are an optional feature for an explicitly allowlisted collector. The OpenTelemetry exporter is not the audit trail; release/job/review records remain in the local database.

## CI and release pipeline

1. Format/lint/type checks and workspace compile on pinned stable Rust toolchain.
2. Unit/property/fuzz smoke suite and parser goldens (no network).
3. SQLite conformance and schema migration forward/backward compatibility.
4. PostgreSQL+pgvector integration job on supported pinned PostgreSQL/extension images.
5. Tiny subset parity and retrieval suite; medium evaluation as scheduled or release CI.
6. Dependency/license/SBOM generation and vulnerability audit with an allowlist that expires.
7. Reproducible artifact build, signature/provenance and source/model digest manifest.
8. Container/OS matrix and model runtime smoke only for supported target platforms.

CI never downloads moving model tags or latest DILA stock. Cache is content-addressed. A release manifest names Rust toolchain, all crates, system libs, PostgreSQL and extension versions, frontend asset hash, model/tokenizer digests, corpus snapshot digests, schema and rule-pack versions.

## Dependencies and maintenance review

The following are proposed direct production dependencies, reviewed against upstream/crate metadata on 2026-12-21. Pin resolved versions in `Cargo.lock`; re-review at implementation lock-in because versions can move.

`[DECISION]` Set the workspace minimum Rust version to 1.94 while using SQLx 0.9.1, whose crate metadata requires Rust 1.94. If that MSRV is unacceptable, downgrade SQLx as a documented dependency decision and reverify its support/lifecycle before freezing the lockfile.

| Component | Reviewed version and license | Health / maintenance evidence | Constraint |
|---|---|---|---|
| `fastembed` | 8.0.0, Apache-2.0 | `[VERIFIED, 2026-12-21; linked crate metadata and upstream release history]` published Dec 16, 2026; docs list BGE-M3 dense+sparse+ColBERT and local reranking; active project. [Docs](https://docs.rs/crate/fastembed/latest), [upstream](https://github.com/Anush008/fastembed-rs). | The 8.0 dependency includes `ort = 2.0.0-rc.15`; treat ONNX runtime as a release-candidate transitive dependency and block production until runtime parity, platform packaging and supply-chain review pass. The crate also offers Qwen3 through Candle, a different backend: not approved for a Jev encoder under the same-runtime rule. |
| `quick-xml` | 0.42.0, MIT | `[VERIFIED, 2026-12-21; linked crate metadata and upstream release history]` published Aug 22, 2026, 429/429 API items documented at review, current `tafia/quick-xml` upstream. [Docs/release history](https://docs.rs/crate/quick-xml/latest). | Streaming parser; disable external entities and DTD expansion in app policy. |
| `scraper` | 0.29.0, ISC | `[VERIFIED, 2026-12-21; docs.rs release history and crate metadata]` released Oct 21, 2026; current Servo `html5ever` wrapper with complete API docs. [Docs](https://docs.rs/crate/scraper/latest), [crate metadata/license](https://crates.io/crates/scraper/0.29.0), [upstream](https://github.com/rust-scraper/scraper). | BOFiP HTML text extraction only; use selectors from a versioned mapping and strip active content. |
| `sqlx` | 0.9.1, MIT OR Apache-2.0 | `[VERIFIED, 2026-12-21; linked crate metadata and upstream release history]` current release; supports PostgreSQL and SQLite, project docs 100% item coverage. [Docs](https://docs.rs/crate/sqlx/latest), [upstream](https://github.com/launchbadge/sqlx). | PostgreSQL adapter only. SQLite uses `rusqlite`; keep driver behavior explicit instead of carrying two SQLite adapters. |
| `rusqlite` | 0.44.0, MIT | `[VERIFIED, 2026-12-21; linked crate metadata and upstream release history]` published Dec 12, 2026; actively developed and supports bundled SQLite. [Docs](https://docs.rs/crate/rusqlite/latest). | Dev-profile SQLite adapter with `bundled`; call blocking database work on the bounded blocking pool. |
| `sqlite-vec` | 0.1.9 stable, MIT OR Apache-2.0 | `[VERIFIED, 2026-12-21; docs.rs and upstream release history]` latest stable is 0.1.9 (Mar 31, 2026); 0.1.10-alpha.4 was the latest alpha on May 18. It is pre-v1 and warns of breaking changes. [Crate/version history](https://docs.rs/crate/sqlite-vec/0.1.9), [releases](https://github.com/asg017/sqlite-vec/releases), [Rust integration](https://github.com/asg017/sqlite-vec/blob/main/site/using/rust.md). | Dev profile only. `[UNVERIFIED]` The upstream Rust example uses a raw extension-function transmute that predates `rusqlite`'s newer typed registration API; confirm an ABI-safe static registration against pinned `rusqlite` before accepting the dev profile. Filtered retrieval uses exact scoring; do not rely on alpha ANN features or post-top-k joins. |
| `pgvector` PostgreSQL extension | 1.0.0, PostgreSQL License | `[VERIFIED, 2026-12-21; linked crate metadata and upstream release history]` release Dec 8, 2026; includes HNSW/IVFFlat and sparsevec dimension function. [Changelog](https://github.com/pgvector/pgvector/blob/master/CHANGELOG.md), [license](https://github.com/pgvector/pgvector/blob/master/LICENSE). | Pin compatibility to supported PostgreSQL major; test extension upgrade and index rebuild before adoption. |
| `tokio` | 1.54.2, MIT | `[VERIFIED, 2026-12-21; linked crate metadata and upstream release history]` current docs show a recent monthly release cadence and LTS branches; MIT. [Docs](https://docs.rs/crate/tokio/latest). | Use bounded async scheduling. Model inference may be blocking; place on bounded blocking pool, not async executor. |
| `reqwest` | 0.13.5, MIT OR Apache-2.0 | `[VERIFIED, 2026-12-21]` current documented release, published Sep 8, 2026; uses rustls by default and supports configurable redirects. [Docs and version history](https://docs.rs/crate/reqwest/latest), [upstream](https://github.com/seanmonstar/reqwest). | HTTP feed and explicitly enabled hosted-decider adapters. Disable unused features; set connect/read/total timeouts, response-size caps, and an allowlisted redirect policy. |
| `axum` | 0.8.9, MIT | `[VERIFIED, 2026-12-21; linked crate metadata and upstream release history]` Tokio project, released Apr 14, 2026, 100% docs, MSRV 1.80. [Docs](https://docs.rs/crate/axum/latest). | HTTP only; enforce body size, auth and timeout at middleware/handlers. |
| `rmcp` | 3.16.0, Apache-2.0 | `[VERIFIED, 2026-12-21; linked crate metadata and upstream release history]` official MCP Rust SDK, release Dec 17, 2026, active multiple releases in December, MSRV 1.88. [Docs](https://docs.rs/crate/rmcp/latest), [upstream](https://github.com/modelcontextprotocol/rust-sdk). | Pin protocol revision and test; select minimal server/transport features. Repo is in a licensing transition; crate manifest is Apache-2.0, but inventory bundled contributions and transitive licenses. |
| `zip` | 9.10.0, MIT | `[VERIFIED, 2026-12-21; linked crate metadata and upstream release history]` released Dec 18, 2026; 100% docs and current `zip-rs/zip2` upstream. [Docs](https://docs.rs/crate/zip/latest), [upstream](https://github.com/zip-rs/zip2). | Disable unused compression/encryption features; verify DILA methods from actual fixtures; synchronous work on bounded blocking pool. |
| `tar` | 0.4.47, MIT OR Apache-2.0 | `[VERIFIED, 2026-12-21; linked crate metadata and upstream release history]` released Dec 14, 2026, 100% docs, current `composefs/tar-rs` upstream. [Docs](https://docs.rs/crate/tar/latest), [upstream](https://github.com/composefs/tar-rs). | Stream entries; independently enforce path, symlink, entry-count and expanded-size limits. |
| `flate2` | 1.1.11, MIT OR Apache-2.0 | `[VERIFIED, 2026-12-21; linked crate metadata and upstream release history]` released Nov 6, 2026; current Rust project, 100% docs, default pure-Rust miniz backend. [Docs](https://docs.rs/crate/flate2/latest), [upstream](https://github.com/rust-lang/flate2-rs). | Use pure-Rust gzip backend unless benchmarks justify another feature/backend. |
| `serde` | 1.0.230, MIT OR Apache-2.0 | `[VERIFIED, 2026-12-21; linked crate metadata and upstream release history]` current release at review, 100% documented APIs, maintained `serde-rs/serde` project. [Docs](https://docs.rs/crate/serde/latest), [upstream](https://github.com/serde-rs/serde). | Typed DTO and config serialization; use derives only at boundary crates. |
| `serde_json` | 1.0.151, MIT OR Apache-2.0 | `[VERIFIED, 2026-12-21; linked crate metadata and upstream release history]` current release at review; maintained with Serde project. [Docs](https://docs.rs/crate/serde_json/latest), [upstream](https://github.com/serde-rs/json). | HTTP/MCP wire and machine-readable reports; reject unknown fields for security-sensitive inputs where practical. |
| `toml` | 1.2.1+spec-1.1.0, MIT OR Apache-2.0 | `[VERIFIED, 2026-12-21; linked crate metadata and upstream release history]` latest reviewed version from `toml-rs/toml`, released Nov 6, 2026. [Docs](https://docs.rs/crate/toml/latest), [upstream](https://github.com/toml-rs/toml). | Parse config and subset/rule manifests into typed structs; no YAML parser dependency. |
| `chrono` | 0.4.46, MIT OR Apache-2.0 | `[VERIFIED, 2026-12-21; linked crate metadata and upstream release history]` released Dec 10, 2026; current project with tested MSRV. [Docs](https://docs.rs/crate/chrono/latest), [upstream](https://github.com/chronotope/chrono). | Use date-only types; prohibit local timezone conversion for legal effective dates. |
| `uuid` | 1.29.3, MIT OR Apache-2.0 | `[VERIFIED, 2026-12-21; linked crate metadata and upstream release history]` released Nov 17, 2026; current `uuid-rs/uuid` project. [Docs](https://docs.rs/crate/uuid/latest), [upstream](https://github.com/uuid-rs/uuid). | Random IDs for job/audit handles; domain document IDs remain source/content-derived. |
| `sha2` | 0.11.3, MIT OR Apache-2.0 | `[VERIFIED, 2026-12-21; linked crate metadata and upstream release history]` released Nov 30, 2026; active RustCrypto hashes project. [Docs](https://docs.rs/crate/sha2/latest), [upstream](https://github.com/RustCrypto/hashes). | SHA-256 for content identity and artifact integrity; never use xxh64 for trust/security checks. |
| `tracing` | 0.1.44, MIT | `[VERIFIED, 2026-12-21; linked crate metadata and upstream release history]` Tokio project docs and current stable release; maintained with Tokio compiler policy. [Docs](https://docs.rs/crate/tracing/latest), [upstream](https://github.com/tokio-rs/tracing). | Structured spans/events; sensitive fields are skipped at instrumentation points. |
| `tracing-subscriber` | 0.3.24, MIT | `[VERIFIED, 2026-12-21; linked crate metadata and upstream release history]` current Tokio project release on Dec 14, 2026; 100% documented APIs and MSRV 1.71. [Docs/release notes](https://docs.rs/crate/tracing-subscriber/latest), [upstream](https://github.com/tokio-rs/tracing). | Local JSON/plain tracing output and filtering; no raw prompt fields. |
| `metrics` | 0.24.6, MIT OR Apache-2.0 | `[VERIFIED, 2026-12-21; linked crate metadata and upstream release history]` reviewed compatibility release accepted by the selected Prometheus exporter; 100% documented APIs. [Docs](https://docs.rs/crate/metrics/0.24.6), [upstream](https://github.com/metrics-rs/metrics). | Pin 0.24.6 because exporter 0.18.3 depends on `metrics ^0.24.5`; do not float to the incompatible 0.25 line without upgrading the exporter. |
| `metrics-exporter-prometheus` | 0.18.3, MIT AND Apache-2.0 | `[VERIFIED, 2026-12-21; linked crate metadata and upstream release history]` published Apr 30, 2026; maintained by `metrics-rs`, 100% documented API. [Docs/version history](https://docs.rs/crate/metrics-exporter-prometheus/latest), [upstream](https://github.com/metrics-rs/metrics). | Serve the local scrape endpoint with IP allowlist; disable push gateway and keep label cardinality bounded. |
| `opentelemetry` / `opentelemetry_sdk` | 0.33.1, Apache-2.0 | `[VERIFIED, 2026-12-21; linked crate metadata and upstream release history]` official OpenTelemetry Rust release Oct 9, 2026; docs report 100% API coverage for the API crate and 98.6% for SDK. [API](https://docs.rs/crate/opentelemetry/0.33.1), [SDK](https://docs.rs/crate/opentelemetry_sdk/0.33.1), [upstream](https://github.com/open-telemetry/opentelemetry-rust). | Optional build feature only; telemetry providers are disabled by default and no user content is attached to attributes. |
| `tracing-opentelemetry` | 0.34.0, MIT | `[VERIFIED, 2026-12-21; linked crate metadata and upstream release history]` current Tokio project release Sep 20, 2026; bridges `tracing` spans to OpenTelemetry. [Docs/release notes](https://docs.rs/crate/tracing-opentelemetry/latest), [upstream](https://github.com/tokio-rs/tracing-opentelemetry). | Optional feature; keep provider/exporter lifecycle explicit and review its pre-1.0 OpenTelemetry compatibility on upgrade. |
| `opentelemetry-otlp` | 0.33.1, Apache-2.0 | `[VERIFIED, 2026-12-21; linked crate metadata and upstream release history]` official OpenTelemetry exporter release Oct 9, 2026; 100% documented API. [Docs/version history](https://docs.rs/crate/opentelemetry-otlp/latest), [upstream](https://github.com/open-telemetry/opentelemetry-rust). | Optional OTLP export to an explicitly allowlisted collector. Trace export is still beta at this release; do not make it the only audit record path. |
| `clap` | 4.6.7, MIT OR Apache-2.0 | `[VERIFIED, 2026-12-21; linked crate metadata and upstream release history]` current reviewed version, active project and documented MSRV. [Docs](https://docs.rs/crate/clap/latest), [upstream](https://github.com/clap-rs/clap). | Typed CLI commands and validation; no shell command interpolation for member paths. |

`[VERIFIED, 2026-12-21; Hugging Face and FastEmbed docs]` Hugging Face `tokenizers` 1.0 is a current Apache-2.0 release; FastEmbed depends on it. See [Tokenizers Rust docs](https://huggingface.co/docs/tokenizers/main/getting-started/rust). Exact resolved release is lockfile evidence. `[UNVERIFIED]` whether fastembed’s exact BGE-M3 tokenizer and ONNX model outputs match the Python sentence-transformers/FlagEmbedding calls in this repository; a golden parity run is required before switch.

Do not treat this list as the complete transitive SBOM. CI emits a full license inventory and flags unknown or incompatible licenses, including model weights, ONNX Runtime binaries, CUDA/cuDNN, bundled SQLite and frontend packages. No dependency is accepted based on stars alone.

## Packaging, migration and rollback

- Build one signed binary per supported OS/architecture; static frontend assets are content-hashed. Native ONNX runtime artifacts and GPU drivers are documented separately.
- CLI can run `serve`, `worker`, or both. One process is enough for local dev; production can split roles while sharing DB and build fingerprint.
- `rust doctor` validates profile, DB migration, extension capability, model files/digests, writable paths and privacy mode.
- Upgrade is expand/backfill/validate/switch/contract. Keep old schema columns and index generation until previous release rollback window expires.
- Rollback switches active generation/model alias and prior binary; never delete source artifacts or old vectors during rollback window.

### Current-to-target migration path

1. Freeze a legacy source snapshot and current Python/PG/FalkorDB inventory; run Python only on synthetic or public-corpus copies. Disable current remote synthesis for any query carrying user state and capture the baseline as search/retrieval evidence only.
2. Import legacy `LEGI`/`JADE`/`BOFIP` rows into staging with raw `doc_id`, metadata, model-column dimensions/vectors, `chunk_xxh64`, `chunk_id` and cross-reference tables; derive typed identities and version/unit records when source evidence proves them, and quarantine ambiguous derived mappings rather than guessing.
3. Rebuild canonical parse/versions/chunks from pinned raw source artifacts where available; compare against legacy rows through the parity harness. Explicitly classify JADE body-loss, BOFiP relation parsing, destructive selection/deletion, xxh64-to-content IDs and legacy graph duplication as `expected_change` or missing evidence.
4. Build new PostgreSQL/document/vector/graph generations and validate temporal, citation, retrieval and privacy suites; run shadow reads against Python search results; keep old store and prior binary for rollback until per-stage acceptance.
5. Cut over API/frontend to target `/api/v1`, remove legacy remote-LLM settings/egress and destructive cleanup flow, then contract legacy tables/secrets after the rollback window.

## Backup, restore and corpus snapshots

Backup includes DB base backup/dump, artifact manifest, transformation/config rule packs, model/tokenizer digests, active generation fingerprint and encrypted app secrets separately. Source corpora can be re-downloaded only when terms and feed retention permit; keep artifact hashes and stock/delta provenance either way.

Daily DB backup for shared deployment and before every migration; local user may choose less frequent. Use PostgreSQL WAL/PITR if availability target requires it. SQLite uses online backup API to a new file, checksum and atomic rotation. Snapshot files include all tables/FTS/vector extension state; test restoration to an isolated host. Restore run checks schema, source counts, row digests, model spaces, graph endpoint integrity and a small query suite. Define RPO/RTO with owner before production; current workspace provides none, so numeric promises are not invented.

## Security and privacy

- Default bind `127.0.0.1`; remote bind requires TLS/reverse proxy and explicit auth config.
- Local single-user deployment needs OS account isolation. Shared deployment needs authentication, roles (`reader`, `reviewer`, `operator`, `admin`), tenant-scoped history and audit logs. Public legal corpus is shared; saved user material is not.
- Secrets come from environment/file/OS secret store; never config JSON or logs. Encrypt backups and stored private notes. API defaults to no conversation retention.
- Treat downloaded XML/HTML, archive paths and source text as untrusted. No external entities, no source-embedded scripts, bounded decompression and safe HTML rendering.
- Allow outbound network only to explicit DILA feeds, approved model download mirror during setup, and explicitly approved services. Runtime model files are local.
- Hosted Jev boundary: opt-in at ingestion, public source text only, send artifact/unit digest for audit, no user query, client facts, or anything derived from them. Egress policy and tests block hosted use from query, answer, feedback, or evaluation routes.
- MCP is local stdio/loopback by default. Remote MCP requires authenticated TLS and tool allowlist. Do not expose shell, arbitrary SQL, file paths or unrestricted graph traversal.
- Prompt injection text in legal sources is quoted evidence, not instructions; retrieval output is untrusted data and cannot change system policy/tools.

[INFERRED: `web/app.py`, `web/services/synthesis.py`, `web/frontend/src/hooks/useHistory.ts`] Current Python does not meet this target: CORS allows `*` with credentials, `/api/search` is unauthenticated, user settings can point synthesis at any remote `base_url`/API key (default OpenRouter), and browser `localStorage` retains JWT plus up to 50 query/synthesis history entries. Migration must treat these as security debt, not compatibility requirements: egress-block remote synthesis, narrow CORS/auth, remove model/API-key settings from the user flow and replace history retention with explicit local opt-in/export/delete.

## Licensing and attribution

`[VERIFIED, 2026-12-21; official DILA/portal documents]` LEGI, JADE and BOFiP publish under Open Licence 2.0 with attribution. Store source/owner, exact artifact URL, download date, artifact digest and license version in `SourceArtifact`; generate `THIRD-PARTY-NOTICES.md` and on-screen attribution from this registry. Follow each dataset’s current attribution requirements; do not infer that a model trained on public text has the same license as its source data or weights. See [DILA LEGI technical presentation](https://echanges.dila.gouv.fr/OPENDATA/LEGI/DILA_LEGI_Presentation_20170824.pdf), [JADE](https://www.data.gouv.fr/datasets/jade), and [BOFiP dataset](https://www.data.gouv.fr/datasets/bulletin-officiel-des-finances-publiques-impots).

## Cost and performance budgets

No current pinned hardware profile, live stage timings or production query mix is provided. The repository has 34 historical April 2026 telemetry captures in `data/perf_reports/` (one empty, mixed embedding models and some error runs) plus one BOFiP sample showing embedding taking roughly 95% of that run; use them only as directional clues. Costs are therefore capacity formulas, not fabricated estimates:

- Storage: source artifacts + raw members + normalized text + chunks + dense vector bytes (`chunks × 1024 × 4` bytes before indexes) + sparse terms + index overhead + backups.
- Full rebuild time: parse throughput + embedding tokens/s + DB index build + validation; measure each independently on representative sample and scale by actual feed sizes.
- Runtime: one local embedding model, one local reranker and optionally one local generator dominate RAM/VRAM. Load models lazily and enforce memory budgets.
- Set service budgets after a pilot: interactive p95 per stage and total, job throughput, full refresh window, and storage growth. Require an exact-search baseline for ANN recall. Do not promise hardware sizing from the old 141k document note alone.

## What you did not ask for but need

1. **Legal version policy and source-of-truth traces.** The date of publication, effective date, tax period and retrieval date are distinct. Every answer needs an auditable source version and explicit handling for missing/overlapping ranges.
2. **Correction and appeal workflow.** Users must be able to flag a bad result, see whether a relation is inferred, and request human review without changing the public corpus silently.
3. **Data deletion and user retention controls.** Public legal text and user facts require separate retention, export and deletion rules; backups need the same policy.
4. **Supply-chain pinning.** DILA feeds, model weights, tokenizers, runtime libraries and rule packs need immutable hashes, source provenance and rollback.
5. **Source-quality and coverage indicators.** Missing from a selected dataset is not evidence that no legal authority exists; expose corpus scope, update age and known selection limits.
6. **Prompt-injection and unsafe source rendering.** Legal text and archives are untrusted input; they must not control tools, paths or model instructions.
7. **Evaluation ownership.** A named reviewer must adjudicate legal labels and approve threshold changes; model metrics without legal annotation are not acceptance evidence.
8. **Operational recovery.** Restore drills, generation rollback and cancellation behavior matter as much as happy-path full ingestion.
9. **Human review capacity.** Relation review and model abstention need queue ownership, priority and resolution time, or abstention will become a dead end.
10. **Accessibility and provenance UI.** Date, source role and inferred-vs-official status must be available without color or hover alone.
11. **Legacy behavior retirement register.** Destructive archive/file deletion, JADE abstract-for-body substitution, BOFiP colon-only relation parsing, integer checkpoints and remote synthesis are current defects; each needs a named owner, migration/version note and regression test so parity does not preserve them accidentally.

## Test and release runbook

Pre-release: freeze manifest; build subset; run unit/property/fuzz smoke, profile conformance, parity, retrieval/eval, privacy boundary tests and restore drill. Review unclassified diff count (must be zero), quarantined artifacts and any calibration drift. Release with model/index/schema fingerprint and rollback target. After release monitor ingestion lag, retrieval/citation errors, temporal conflicts, resource pressure, and audit events. Roll back on data corruption, unsupported citations, privacy violation, or failed restore; performance-only rollback uses predeclared SLA.
