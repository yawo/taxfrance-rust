# FrenchAdmin — Practitioner & Entrepreneur Expansion Plan (14 Items)

All 14 items are implemented with additive schema v5 (keeping the core `legal_document` CHECK constraint and 302-check parity fingerprint intact), verified by `cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, rebuilt into `target/release/frenchadmin`, and smoke-tested live. (Live PostgreSQL conformance against schema v5 remains pending a running PG container.)

## Completed Items

| # | Capability | Implementation | Status |
|---|---|---|---|
| 1 | Temporal version diff | `crates/domain/src/diff.rs` (deterministic line-level LCS diff, zero new deps) + `GET /api/v1/documents/{corpus}/{source_id}/diff` + Reader UI | `done` |
| 2 | Reverse citations ("Qui cite cet article ?") | `store-sqlite`/`store-postgres` incoming edges + metadata join filtered by `facts_date` + `GET /api/v1/documents/{corpus}/{source_id}/backlinks` + Reader panel | `done` |
| 3 | Direct citation jump (`Ctrl+K`) | `crates/retrieval/src/citation_lookup.rs` + `GET /api/v1/lookup?q=...` + UI `Ctrl+K` `<dialog>` modal | `done` |
| 4 | Client-ready Evidence Pack export | `crates/retrieval/src/export.rs` (Markdown + escaped print-ready HTML *Note de recherche fiscale*, zero LLM) + `POST /api/v1/export` + Chat UI buttons | `done` |
| 5 | Automated *veille fiscale* (watchlists & delta diff) | `watchlist_entry` table (SQLite + Postgres) + `watch_diff(since_run_id)` + `/api/v1/watchlists` + `frenchadmin watch` CLI + Outils UI | `done` |
| 6 | Richer MCP tools (11 total) | Added `diff_document_versions`, `get_reverse_citations`, `lookup_citation`, `build_evidence_pack` to `crates/server/src/mcp.rs` (SQLite + Postgres) | `done` |
| 7 | Extended crossref (BOFiP, CE/CAA/TA, rescrits, lois, UE) | Extended `crates/crossref/src/lexer.rs` & `model.rs` with `BofipRef`, `AdminCaseLaw`, `Rescrit`, `FinanceLaw` + `external_official_url(...)` | `done` |
| 8 | Jurisprudence search facets | Added `SearchFacets` (`corpora`, `jurisdiction`, `formation`, `publication_selection`, `outcome`) to `/api/v1/search`, `/api/v1/search/debug`, Search UI | `done` |
| 9 | Versioned entrepreneur calculators & *échéancier* | `crates/domain/src/calculators.rs` with CGI-cited 2025/2026 rules (IR, IS PME 15%/25%, TVA franchise, micro-BIC/BNC, PFU 30%/31.4% vs barème 40%, calendar) + API + `frenchadmin calc` CLI + Outils UI | `done` |
| 10 | Incremental post-ingest pipeline | `frenchadmin sync` CLI (ingest → `crossref-index` → optional `embed` → watch diff) + `scripts/sync_deltas.sh` + systemd service/timer templates | `done` |
| 11 | Réponses ministérielles (AN/Sénat, L. 80 A) | `supplementary_document` + FTS5/GIN (SQLite + Postgres) + `ExtCorpus::RepMin` parser (marks `opposable_l80a` strictly from explicit `jo_publication_date`/`date_jo`) + `fixtures/ext/README.md` + `ingest-ext` + API + UI | `done` |
| 12 | Bilateral tax treaties (*conventions fiscales*) | `ExtCorpus::ConventionFiscale` parser (country pair, OECD article, signature/effective/terminated dates) + storage + API + UI | `done` |
| 13 | Cour de cassation (Judilibre schema) | `ExtCorpus::JudilibreCass` parser (`{ "results": [...] }`, `PISTE_API_KEY` documented, no fake data) + storage + API + UI | `done` |
| 14 | Private cabinet annotations | Strictly isolated `cabinet_note` table (excluded from public corpus, `chunk_fts`, ingest, and Jev; `Reviewer+` gated when RBAC enabled) + `/api/v1/notes` + Reader panel | `done` |

## Statutory Sources Verified for Calculators (#9)

- **Barème IR 2026 (revenus 2025)** (`economie.gouv.fr` / `service-public.gouv.fr`, CGI art. 197): `0%` ≤ `11 600 €`, `11%` to `29 579 €`, `30%` to `84 577 €`, `41%` to `181 917 €`, `45%` above.
- **IS PME** (CGI art. 219 I-b): `15%` up to `42 500 €` (CA HT < 10 M€, capital ≥ 75% personnes physiques), `25%` above.
- **Franchise en base TVA 2025/2026** (`service-public.gouv.fr`, CGI art. 293 B): `85 000 €` / majoré `93 500 €` (ventes/hébergement); `37 500 €` / majoré `41 250 €` (services/libéral).
- **Micro-BIC / Micro-BNC 2026** (`impots.gouv.fr`, CGI art. 50-0 & 102 ter): `203 100 €` (`71%` abattement ventes), `83 600 €` (`50%` BIC services / `34%` BNC).
- **PFU dividendes/valeurs mobilières** (`economie.gouv.fr` / `service-public.gouv.fr`, CGI art. 200 A): `2025` = `30%` (`12.8%` IR + `17.2%` PS); `2026` = `31.4%` (`12.8%` IR + `18.6%` PS). Barème option applies `40%` abattement on dividends (CGI art. 158, 3-2°).

## Verification

- `cargo fmt --all -- --check`: passed
- `cargo clippy --workspace --all-targets -- -D warnings`: `No issues found`
- `cargo test --workspace`: **196 passed (38 suites, 12.82s)**
- `node` JS check on `crates/server/src/static/index.html`: `JS syntax OK, inline onclick=0`
- `cargo build --release -p frenchadmin-cli`: 15 crates compiled cleanly (`2m 08s`)
- Release binary smoke tests: `calc pfu` 2026 (`3140.0` / `0.314`), `calc ir` 2026 (`5103.99` / `0.3`), UI `75,481` bytes (`jump-modal`, `tab-tools`, `onclick=0`), `/healthz` `200`, `/api/v1/calculators` `200`, `/api/v1/calendar` `200`, `/api/v1/ext-corpora` `200`, `/api/v1/watchlists` `200`, `/api/v1/notes` `200`, `/api/v1/synthesize` `410`.
- Note: PostgreSQL live conformance against schema v5 was not re-run in this session (no Docker container started); unit compilation and `store-postgres` schema/extension/practitioner code all pass `clippy -D warnings`.
