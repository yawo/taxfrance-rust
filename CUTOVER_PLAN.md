# FrenchAdmin Rust Migration — Remaining Steps for Full Cutover

This document tracks the 7 cutover steps following M0–M6 and the live PostgreSQL 18.4 / BGE-M3 ONNX INT8 bring-up.

| Priority | Remaining work | Current state / what's needed | Status |
|---|---|---|---|
| 1. Wire embed + vector search into CLI / API | `frenchadmin-embed-onnx` and `store-sqlite`/`store-postgres` vector tables exist and pass tests, but aren't yet wired into a `frenchadmin embed` CLI command or hybrid RRF search in `/api/v1/search`. | Added resumable `frenchadmin embed` CLI command (dense 1024-dim + sparse top-256 + `--activate`), optional `--model-dir`/`--space-id` on `frenchadmin serve`, and weighted RRF fusion (`k=60`, `w_lex=1.0`, `w_dense=1.0`, `w_sparse=0.5`) with strict space-isolation refusal in `/api/v1/search` and `/api/v1/search/debug`. Tested with mock & live BGE-M3 ONNX INT8. | `done` |
| 2. Wire `profile = "prod"` in CLI / server | `crates/cli/src/main.rs` still bails on `profile = "prod"` even though `frenchadmin-store-postgres` is built and tested. | Added `AppStore` enum (`Sqlite` / `Postgres`) in `crates/server/src/store.rs`, extended `frenchadmin-store-postgres` (`schema_v4` + `chunk_sparse_term`, `ingest_run`, `quarantine_member`, full document/search/embed/graph/review/crossref parity), and wired `init`, `status`, `doctor`, `ingest` (file + archive + BOFiP pairs), `search`, `serve`, `embed`, `crossref-index`, `graph`, `subset build`, and `mcp` for both profiles. Verified live on PostgreSQL 18.4 + pgvector 0.8.2 with byte-identical subset fingerprint (`1b192a5169c4f855...`). | `done` |
| 3. Run medium subset & full-feed ingest pilot | Only the 6-fixture tiny golden subset (`subsets/tiny-golden.toml`) has been ingested and parity-checked. | Downloaded and ingested live official DILA/DGFiP deltas (`LEGI_20261224-221423.tar.gz`, `JADE_20261224-221423.tar.gz`, `bofip_flux_live_20261203_20261209.tgz`) in `--release` mode. Uncovered & fixed per-member `fsync` bottleneck (`ArtifactStore::stage_reader_buffered`, cutting LEGI 6,440-XML delta from >4m19s to **60.93s / 65.2 docs/s**). Full multi-GB LEGI historical dump deferred until more disk is free (`/dev/sdb6` at 95%, ~11 GB free). | `done (delta pilot); full dump disk-gated` |
| 4. Fix crossref-index resolution on full catalog | On the 6-fixture tiny DB, 92 mentions extracted and 21 metadata edges wrote, but 0 prose mentions resolved because only 2 LEGI articles were in the catalog. | Batched `crossref-index` writes in cached-statement SQLite transactions and added `route_counts` telemetry. Re-ran on the real 4,048-doc pilot (**3,951** LEGI catalog entries): **44.91s**, **127,431** metadata edges, **25,656** mentions (**4,489** resolved, **899** ambiguous queued, **1,202** external, **4,545** mention edges). Fixed trailing `)` trimming in `scan_external_identifier`. Compared extraction against Python `crossreference/extractor.py` on 5 golden tax samples. | `done` |
| 5. Auth, TLS proxy & React SPA decision | `serve` has optional bearer token auth on `--allow-remote` and a working embedded 8-tab UI; `../web/frontend` still points at legacy `/api/*` and has remote-LLM settings. | Retained embedded zero-CDN 8-tab `/api/v1` UI (documented SPA migration map & TLS 1.3 reverse-proxy requirement in `FRONTEND_DECISION.md`; left `../web/frontend/` untouched so Python app stays runnable). Implemented optional RBAC (`Reader`, `Reviewer`, `Admin`) via `FRENCHADMIN_TOKEN_READER/REVIEWER/ADMIN` env vars with unit/integration tests. | `done` |
| 6. Optional ML / model gates | Safe deterministic defaults are active. | Added `frenchadmin eval decider --samples <jsonl> --threshold <f> --out <json>` wired to `evaluate_target_relation_gate` (`precision >= 0.99`, 95% Wilson LCB `>= 0.97`, `ECE <= 0.05`) plus dataset schema in `eval/README.md`. Kept safe deterministic defaults active; real human-labelled French legal dataset and optional FP32/FP16 BGE-M3 weights remain user/domain-owner gated. | `tooling done; labels human-gated` |
| 7. Ops & rollback drill | SQLite backup/restore & integrity checks exist and are tested. | Added & executed live `scripts/pg_backup_drill.sh` on PostgreSQL 18.4 (**passed**, identical row counts + SHA-256), added `.github/workflows/rust-ci.yml` (fmt, clippy, workspace tests, `pgvector` conformance service), and added `THIRD-PARTY-NOTICES.md` with Etalab Open Licence 2.0 attribution. | `done` |

## Verified Pilot Metrics (Step 3 & Step 4 — `--release` Build)

Official open-data archives downloaded 2026-12-25:
- **LEGI**: `LEGI_20261224-221423.tar.gz` (7.0 MB, 15,309 tar entries / 6,440 XMLs, SHA-256 `abad2e9a435e3643cea68eef4d34334ba0b78c2519fcb7e58cd3350a7938b328`)
  - `3,975` articles ingested (`6,431` chunks) in **60.93 s** (**65.2 docs/s**, **105.5 chunks/s**), peak RSS **552 MB**.
  - `2,465` non-article XMLs (`1,775 LEGISCTA` + `690 LEGITEXT`) cleanly quarantined (`MISSING_FIELD | required source field is missing: META_COMMUN/ID`); **0 article failures**.
  - Historical Python baseline (`data/perf_reports/process_legi_legi_20260428_185600.json`): `1.19 docs/s` (note: Python included embedding + graph upsert in total wall time; Rust ingest + `crossref-index` combined is `4,048 / 112.8s ≈ 35.9 docs/s` before embedding).
- **JADE**: `JADE_20261224-221423.tar.gz` (249 KB, SHA-256 `4e0d11028dbc067048b59bfcd5120662942bbf989f0b5af0aeaa09773cbed0cd`)
  - `71` decisions ingested (`496` chunks) in **5.63 s** (**12.6 docs/s**), peak RSS **24.6 MB**, **0 failures**.
- **BOFiP**: `bofip_flux_live_20261203_20261209.tgz` (23.5 KB, SHA-256 `ec65329ed8717fac8831613b1c1d83451afcd7e3d972f1842013870a9728af5c`)
  - `2` document pairs ingested (`20` chunks) in **1.33 s**, peak RSS **18.5 MB**, **0 failures**.
- **Sizes**: SQLite DB `205 MB` · Artifact store `89 MB` · Total pilot dir `305 MB`.
- **`crossref-index` (batched SQLite transactions)**: **44.91 s**, peak RSS **340 MB**:
  - `documents_scanned: 4048`, `catalog_entries: 3951`
  - `metadata_edges_written: 127431`, `mention_edges_written: 4545`
  - `mentions_extracted: 25656` (`resolved: 4489`, `ambiguous: 899`, `external: 1202`, `unresolved: 19066`)
  - `route_counts`: `A_exact_scoped: 3490`, `B_loose_exact: 33`, `C_family_prior: 24`, `relative_anchor: 871`, `range_expanded: 71`, `external: 1202`, `unresolved: 19965` (`19066 + 899`)
  - `review_items_enqueued: 899`

## Live PostgreSQL 18.4 + pgvector 0.8.2 + BGE-M3 ONNX INT8 Verification

- `frenchadmin --config prod.toml init/ingest/crossref-index/embed/status/doctor/search/subset build` verified live against `gzdaniel/postgres-for-rag:pg18-age-pgvector`.
- BGE-M3 ONNX INT8 embedder persisted `13 × 1024`-dim `pgvector` embeddings + `1,982` sparse terms into isolated active space `bge-m3-onnx-int8-ort2` (`65.6s` in debug build).
- Cross-backend parity: `tiny-golden.toml` produced identical subset fingerprint `1b192a5169c4f8552e9bd04cbf9b9c43e11757fbd65f86a430c0178b8ec96119` on both SQLite and PostgreSQL.
- `scripts/pg_backup_drill.sh` passed live (`schema=4,docs=7,vers=7,units=8,chunks=34,vecs=14,edges=22,mentions=92`, dump `214,647 bytes`, SHA-256 `4c81089277ff6b97373cba8789b0cdbe4af0600da5e415c42b992e6dd520a8fe`).
- `cargo test -p frenchadmin-store-postgres --test conformance` passed live (`0.28s`).
- **Schema v6 re-verification (2026-12-25, live PG 18.4 + pgvector):** fixed fresh-DB `schema_version()` check (`to_regclass('schema_meta') IS NOT NULL`), passed `cargo test -p frenchadmin-store-postgres --test conformance` (**1 passed, 4.63s**, covering `dossier`, `dossier_item`, `dossier_drift`, `dossiers_referencing_document`, and `corpus_health_report`), and passed `scripts/pg_backup_drill.sh` (`schema=6,docs=1,vers=1,units=1,chunks=1,vecs=1,edges=1,mentions=0,watches=0,ext=0,notes=0,dossiers=0,dossier_items=0`, dump `50,945 bytes`, SHA-256 `1ea08419c6c1ce8ad4f46245fe15e90fcd738be4e822f8224b5452a7fcda77c2`).

## Remaining External / Human-Gated Items (Before Retiring Python)

1. **Full tax-filtered DILA LEGI complete; JADE staged** — `legi_tax_global_20261108.tar.gz` (`43,009` XMLs across CGI/Annexes I–IV/LPF/CIBS) and `bofip_stock_live_20261216.tgz` (`6,377` docs) are ingested & embedded on GCP (`49,522` docs, `95,974` chunks/active Vertex AI vectors, `187,286` resolved mentions = `42.1%`, `806,927` edges, `2,994 MB` DB). `jade_tax_global_20261108.tar.gz` (`133.4 MB`, `60,877` tax decisions) is staged in GCS pending FTS-only vs subset vs Cloud SQL tier decision.
2. **Human-labelled French legal dataset** — opt-in Vertex AI `gemini-decision-2` (`PublicIngestDecisionRequest`-sealed) is wired in [crates/server/src/google_decider.rs](crates/server/src/google_decider.rs) (`POST /api/v1/decisions/public-ingest`), while `calibration_approved` stays `false` by default until `eval/decider-labels.jsonl` passes `frenchadmin eval decider`.
3. **Optional FP32/FP16 BGE-M3 ONNX weights** — only needed if local ONNX `< 1e-4` cross-runtime cosine parity vs Python is required (GCP production uses Vertex AI `gemini-embedding-001` at `1024` dims).
4. **EU residency cutover & legacy retirement** — use [deploy/migrate_region.sh](deploy/migrate_region.sh) before storing real GDPR-regulated French client dossiers; retire `../web/frontend/` and the parallel Python app only after sign-off.
5. **GitHub Actions CI & legacy break** — `yawo/taxfrance-rust` is temporarily `PUBLIC` with green `Rust CI` (switch back to `PRIVATE` after dev); parent repo `yawo/frenchadmin` removed `rust/` in pushed commit `9f5045a`. Latest local suite: **228 passed across 37 suites** + live `pgvector:pg17` conformance in CI.
