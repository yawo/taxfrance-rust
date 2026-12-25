# FrenchAdmin — v6 Practitioner, Entrepreneur & Power-User Plan

Follow-on plan to [PRACTITIONER_PLAN.md](file:///home/yawo/code/frenchadmin/rust/PRACTITIONER_PLAN.md) (schema v5, commit `177bd46`). Every item below is **non-human-gated**, deterministic, local-first, and built on the existing 15-crate workspace. Items are ordered strictly as proposed.

## Global Invariants (Apply to Every Step)

- **Privacy boundary:** `cabinet_note`, `dossier*` (private client matters), and any pasted draft in `audit-citations` stay strictly local-only. They must **never** enter `legal_document`, `chunk_fts`, `supplementary_fts`, `ingest`, `crossref-index`, or any remote/hosted call. Remote synthesis (`/api/synthesize`, `/api/v1/synthesize`) stays `410 Gone`. When RBAC is enabled (`FRENCHADMIN_TOKEN_*`), private matter/note endpoints require `Role::Reviewer` for **all** HTTP methods (`GET`/`POST`/`PUT`/`DELETE`).
- **Schema compatibility:** Any DB additions use additive schema **v6** (`SCHEMA_VERSION` in [crates/store-sqlite/src/schema.rs](file:///home/yawo/code/frenchadmin/rust/crates/store-sqlite/src/schema.rs) and `PG_SCHEMA_VERSION` in [crates/store-postgres/src/schema.rs](file:///home/yawo/code/frenchadmin/rust/crates/store-postgres/src/schema.rs)). Do **not** alter the `legal_document` CHECK constraint or break the 302-check parity fingerprint. Update hardcoded schema version assertions in `crates/cli/tests/m1.rs`, `crates/store-sqlite/tests/m1.rs`, and `crates/store-postgres/tests/conformance.rs`.
- **Temporal & statutory honesty:** Separate `publication_date` from `valid_from`/`valid_to`. Never invent statutory rates, deadlines, URSSAF parameters, or validity dates. Verify every newly coded statutory threshold/percentage against `legifrance.gouv.fr`, `service-public.gouv.fr`, `impots.gouv.fr`, or `economie.gouv.fr` during implementation and attach exact CGI/LPF citations.
- **No synthetic legal rulings & no silent ML promotion:** Optional corpora and fetchers store only official open-data payloads with SHA-256 provenance.
- **Parity across backends:** Every store capability ships in both `store-sqlite` and `store-postgres`, exposed through `AppStore` in [crates/server/src/store.rs](file:///home/yawo/code/frenchadmin/rust/crates/server/src/store.rs).
- **Verification gate per phase:** `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, targeted + workspace tests, JS syntax check (`onclick=0`) when touching [index.html](file:///home/yawo/code/frenchadmin/rust/crates/server/src/static/index.html), and commit per cohesive milestone.

---

## Execution Order

### Part 1 — Tax Professionals (*avocats fiscalistes* & *experts-comptables*)

#### 1. Draft Citation Auditor (`POST /api/v1/audit-citations` + UI / CLI / MCP)
- **Goal:** Paste a client memo, tax return note, or AI-generated draft and receive a deterministic citation-by-citation audit report anchored to `facts_date`.
- **Reuse:** [crates/crossref/src/lexer.rs](file:///home/yawo/code/frenchadmin/rust/crates/crossref/src/lexer.rs) (`extract_mentions` already emits UTF-8 `ReferenceSpan { start, end }`), [crates/crossref/src/resolver.rs](file:///home/yawo/code/frenchadmin/rust/crates/crossref/src/resolver.rs), and `external_official_url` in [crates/crossref/src/model.rs](file:///home/yawo/code/frenchadmin/rust/crates/crossref/src/model.rs).
- **Files:**
  - `crates/retrieval/src/audit.rs` (new): `CitationAuditRequest`, `CitationAuditItem`, `CitationAuditStatus` (`active`, `modified_since_facts_date`, `abrogated`, `not_yet_in_force`, `retroactive_publication`, `ambiguous`, `external_only`, `unresolved`), `CitationAuditSummary`.
  - `crates/server/src/routes_practitioner.rs` & `crates/server/src/lib.rs`: `POST /api/v1/audit-citations` (enforce body size cap, e.g. 256 KiB; do **not** persist pasted draft text).
  - `crates/cli/src/main.rs`: `frenchadmin audit --file <path> --facts-date YYYY-MM-DD [--format json|md]`.
  - `crates/server/src/mcp.rs`: add `audit_citations` tool (with `inputSchema` in both `tools/list` branches).
  - `crates/server/src/static/index.html`: **Audit de citations** sub-panel in Outils tab with color-coded status badges, span excerpts, clickable Reader jumps, and official URLs.
- **Checks:** Unit + integration tests covering active CGI article, abrogated/replaced version, `publication_date > facts_date` retroactivity warning, ambiguous bare mention, external BOFiP/CE/rescrit URL, and payload-size rejection (`400`/`413`).

#### 2. Opposability & *L. 80 A / L. 80 B* Audit Report
- **Goal:** Given a list of cited `(corpus, source_id)` items (including `rep_min` / `convention_fiscale` / `judilibre_cass`) and a `facts_date`, emit a deterministic opposability & temporal audit report.
- **Files:**
  - `crates/retrieval/src/opposability.rs` (new): evaluates per-item applicability and opposability:
    - `legi`: exact version active on `facts_date`, whether later version modified/abrogated it, and retroactivity flag (`publication_date > facts_date`).
    - `bofip`: doctrine version active on `facts_date` (`opposable_l80a`) vs superseded/withdrawn doctrine.
    - `rep_min`: inherits `opposable_l80a` strictly from explicit `jo_publication_date`/`date_jo` and reports gap vs `facts_date`.
    - `jade` / `judilibre_cass`: publication tier (`Publié` / `Mentionné` / `Inédit`, using `meta_juri_admin.publi_recueil`) and later citing/distinguishing rulings from backlinks.
    - `convention_fiscale`: effective/terminated date check against `facts_date`.
  - `crates/server/src/routes_practitioner.rs`: `POST /api/v1/audit-opposability` (also reusable from Item 1 and Item 3).
  - `crates/retrieval/src/export.rs`: optional opposability summary table embedded in Markdown/HTML Evidence Packs.
  - `crates/server/src/mcp.rs`: `check_opposability` tool (with `inputSchema`).
- **Checks:** Tests confirming `rep_min` without `date_jo` is never marked opposable, superseded BOFiP doctrine triggers non-opposable warning, and retroactive LEGI publication is flagged.

#### 3. Private *Dossier client* Workspaces (Schema v6, Local-Only, `Reviewer+` Gated)
- **Goal:** Upgrade flat `cabinet_note` entries into named client matters pinning `facts_date`, cited documents, notes, and calculator snapshots, with SHA-256-fingerprinted re-export and stale/modified-source alerting after ingest.
- **Schema v6 (additive in SQLite + Postgres):**
  - `dossier`: `(dossier_id PK, title, client_ref, facts_date, summary, created_by, created_at, updated_at)`.
  - `dossier_item`: `(item_id PK, dossier_id FK, item_kind CHECK('document','ext_document','note','calculation'), corpus, source_id, pinned_version_id, pinned_content_digest, payload_json, created_at)`.
  - Document strictly as **private local-only** alongside `cabinet_note` (never joined into public corpus/FTS/ingest/crossref/Jev).
- **Files:**
  - `crates/store-sqlite/src/schema.rs` & `crates/store-postgres/src/schema.rs`: bump `SCHEMA_VERSION` / `PG_SCHEMA_VERSION` to `6`.
  - `crates/store-sqlite/src/dossiers.rs` & `crates/store-postgres/src/dossiers.rs` (new) + `crates/server/src/store.rs` `AppStore` methods.
  - `crates/server/src/routes_dossiers.rs` (new) + `lib.rs` routes (all `Role::Reviewer` gated when RBAC enabled):
    - `GET / POST /api/v1/dossiers`
    - `GET / PUT / DELETE /api/v1/dossiers/{dossier_id}`
    - `POST /api/v1/dossiers/{dossier_id}/items` & `DELETE /api/v1/dossiers/{dossier_id}/items/{item_id}`
    - `GET /api/v1/dossiers/{dossier_id}/drift` (compares pinned `pinned_version_id`/`pinned_content_digest` against latest ingested version/digest)
    - `POST /api/v1/dossiers/{dossier_id}/export` (Markdown + print-ready HTML with SHA-256 dossier digest + opposability table from Item 2).
  - `crates/server/src/static/index.html`: **Dossiers** tab (or section) + "Épingler au dossier" action in Reader, Search, and Calculators.
  - Update hardcoded `schema_version == 5` assertions in `crates/cli/tests/m1.rs`, `crates/store-sqlite/tests/m1.rs`, and `crates/store-postgres/tests/conformance.rs`.
- **Checks:** RBAC test verifying `Reader` is denied (`403`) on every HTTP method for `/api/v1/dossiers*`; drift detection test after ingesting a newer version of a pinned article; privacy test confirming dossier text never appears in `/api/v1/search`.

#### 4. LPF Litigation & *Prescription* Calculator + `.ics` Export
- **Goal:** Add deterministic procedural deadline & penalty calculations and export both recurring *échéancier* and case-specific litigation deadlines as RFC 5545 `.ics` files.
- **Statutory verification checkpoint (before coding):** Confirm exact current rules on `legifrance.gouv.fr` / `bofip.impots.gouv.fr`:
  - *Droit de reprise* (LPF art. L. 169–L. 176): IR/IS 3 ans, activité occulte 10 ans, IFI 6 ans, TVA, CFE/CVAE, droits d'enregistrement.
  - *Réclamation contentieuse* (LPF art. R.\* 196-1 / R.\* 196-2) & *sursis de paiement* note (art. L. 277).
  - *Réponse à proposition de rectification* (LPF art. L. 57: 30 jours + prorogation 30 jours en contradictoire; 30 jours fixe en taxation d'office).
  - *Intérêt de retard* (CGI art. 1727: 0,20 %/mois) & *majorations* (CGI art. 1728–1729: 10 % / 40 % / 80 %).
- **Files:**
  - `crates/domain/src/procedure.rs` (new, exported via `crates/domain/src/lib.rs`): `calculate_reprise`, `calculate_reclamation_deadline`, `calculate_rectification_deadline`, `calculate_penalties`. Reject invalid dates, negative bases, or `NaN`/infinite inputs.
  - `crates/domain/src/ics.rs` (new): deterministic RFC 5545 `VCALENDAR`/`VEVENT` serializer (escaped text, folded lines ≤ 75 octets, stable SHA-256-derived `UID`, `DTSTART;VALUE=DATE`, CGI/LPF `DESCRIPTION`).
  - `crates/server/src/routes_practitioner.rs`: add procedural kinds to `POST /api/v1/calculators/{kind}`, plus `GET /api/v1/calendar.ics` and `POST /api/v1/procedure/ics`.
  - `crates/cli/src/main.rs`: `frenchadmin calc reprise|reclamation|rectification|penalties` and `frenchadmin calc calendar --format ics`.
  - `crates/server/src/static/index.html`: add procedural calculator modes and **Exporter .ics** button in Outils tab.
- **Checks:** Unit tests for each statutory rule (including leap years, weekend/bank-holiday notice, and prorogation flag), plus RFC 5545 formatting validation test.

#### 5. Deterministic Procedural Templates (Zero LLM)
- **Goal:** Populate structured, citation-backed Markdown/HTML drafts directly from a dossier (or explicit `(corpus, source_id)` list) and `facts_date`—no prose generation, no invented facts, clear `[À COMPLÉTER]` placeholders for client-specific narrative fields.
- **Templates:**
  - `rescrit_l80b`: *Projet de rescrit fiscal général* (LPF art. L. 80 B)
  - `reclamation_r190`: *Réclamation contentieuse* (LPF art. R.\* 190-1 / R.\* 196-1)
  - `observations_l57`: *Observations sur proposition de rectification* (LPF art. L. 57)
  - `note_client`: *Note de synthèse client* (entrepreneur-readable layout + `facts_date` + statutory citations + opposability flags).
- **Files:**
  - `crates/retrieval/src/templates.rs` (new): template catalog, HTML-escaped renderer, SHA-256 fingerprint of inputs + citations.
  - `crates/server/src/routes_practitioner.rs`: `GET /api/v1/templates` and `POST /api/v1/templates/{template_id}/render`.
  - `crates/server/src/static/index.html`: template selector inside Dossiers and Outils tabs with Markdown/HTML download & print view.
- **Checks:** XSS escaping test for malicious client/dossier strings; determinism test confirming identical inputs yield byte-identical output and digest; verification that every template emits `[À COMPLÉTER]` instead of fabricated facts.

---

### Part 2 — Entrepreneur Upgrades

#### 6. French Tax Concept & Acronym Dictionary (`crates/retrieval`)
- **Goal:** Transparent, inspectable query expansion mapping everyday entrepreneur terms to statutory equivalents without any ML model.
- **Files:**
  - `crates/retrieval/src/synonyms.rs` (new): versioned static table (e.g., `flat tax` ↔ `PFU` / `200 A`, `auto-entrepreneur` ↔ `micro-entrepreneur` / `50-0` / `102 ter`, `apport-cession` ↔ `150-0 B ter` / `report d'imposition`, `Dutreil` ↔ `787 B`, `BSPCE` ↔ `163 bis G`, `LMNP` ↔ `loueur en meublé non professionnel`, `SCI à l'IS`, `IFI`, `TVA intracom`, `CEHR`). Expose `expand_query(raw) -> ExpandedQuery { original, added_terms, matched_concepts, dictionary_version }`.
  - `crates/retrieval/src/query.rs` & `crates/server/src/routes_v1.rs`: opt-out toggle `expand_synonyms: bool` (default `true`) on `SearchRequest`; expose `expanded_query` explicitly inside `/api/v1/search/debug` (and lightweight note in Search UI when terms were expanded).
- **Checks:** Unit tests confirming acronym expansion never injects unrelated statutes and `expand_synonyms=false` restores exact prior query behavior.

#### 7. Richer Statutory Calculators (CGI-Cited, Transparent Inputs)
- **Goal:** Close the main gaps entrepreneurs hit when modeling compensation, IR, and TVA cash flow.
- **Statutory verification checkpoint (before coding):** Verify 2026 rules on `service-public.gouv.fr` / `economie.gouv.fr` / `impots.gouv.fr` before hardcoding:
  - **IR completeness** ([crates/domain/src/calculators.rs](file:///home/yawo/code/frenchadmin/rust/crates/domain/src/calculators.rs)): **décote** (CGI art. 197 I-4), **plafonnement du quotient familial** (CGI art. 197 I-2), and **CEHR** (CGI art. 223 sexies: 3 % / 4 %).
  - **TVA *régime réel simplifié* acomptes** (CGI art. 287: 55 % juillet / 40 % décembre, dispenses/seuils).
  - **Micro vs EURL (IS) vs SASU (IS) net-cash comparison:** social-contribution rates (`taux_cotisations_tns`, `taux_charges_patronales`, `taux_charges_salariales`, `taux_micro_social`) are **explicit, editable request parameters** with conservative labeled defaults (no unverified URSSAF edge-case ceilings silently hardcoded). Output shows every line item (CA, frais, rémunération, cotisations, IS 15%/25%, dividendes, PFU 31.4% 2026 vs barème 40%, net total).
- **Files:** `crates/domain/src/calculators.rs`, `crates/server/src/routes_practitioner.rs`, `crates/cli/src/main.rs` (`calc tva-acomptes`, `calc structure`), `crates/server/src/static/index.html`.
- **Checks:** Hand-checked fixture tests citing official worked examples, plus `NaN`/negative/out-of-range rejection tests.

---

### Part 3 — Search, Reader & *Veille* Power-User UX

#### 8. 360° "Dossier d'article" View
- **Goal:** One call/panel aggregating everything tied to a CGI/LPF article ordered by French legal hierarchy:
  1. Applicable *texte* (current version + prior/next timeline summary)
  2. *Doctrine opposable* (BOFiP backlinks + matching `rep_min` L. 80 A)
  3. *Jurisprudence* (JADE + Judilibre)
  4. *Conventions fiscales* referencing the concept/article
  5. *Notes privées du cabinet* (omitted or `403`-safe when RBAC denies `Reviewer+`).
- **Files:**
  - `crates/server/src/routes_practitioner.rs`: `GET /api/v1/documents/{corpus}/{source_id}/bundle?facts_date=...`.
  - `crates/server/src/store.rs` (+ SQLite/Postgres helpers to batch backlinks + supplementary matches).
  - `crates/server/src/static/index.html`: **Vue 360°** sub-tab/panel in Reader.
  - `crates/server/src/mcp.rs`: `get_article_bundle` tool (note: private `cabinet_note` excluded from public MCP response unless explicitly authorized).
- **Checks:** Integration test verifying hierarchy grouping, `facts_date` filtering, and RBAC exclusion of private notes for `Reader`.

#### 9. Inline Clickable Citations in Reader
- **Goal:** Render lexer-detected citations inside Reader prose as interactive links jumping directly to the internal target (`/api/v1/lookup`) or opening the official external URL, with a hover/focus tooltip showing `valid_from` / status when resolved locally.
- **Files:**
  - `crates/server/src/routes_practitioner.rs`: extend `GET /api/v1/documents/{corpus}/{source_id}/citations` (or add `?spans=true`) to return sorted, non-overlapping `{ start, end, raw, resolved_target, status, valid_from, official_url }`.
  - `crates/server/src/static/index.html`: safe DOM text-node splicing (never raw `innerHTML` on untrusted corpus text; zero inline `onclick=`), preserving exact character offsets via UTF-16 conversion or server-provided pre-split segments.
- **Checks:** Test covering multi-byte French UTF-8 characters (`é`, `à`, `°`, `§`, `«»`) so offsets never slice mid-codepoint or drift; XSS safety check.

#### 10. Search Facet Counts, Sorting, Pagination & `<mark>` Highlighting
- **Goal:** Full practitioner-grade search ergonomics pushed into SQL on both backends.
- **Files:**
  - `crates/server/src/lib.rs` (`SearchRequest` / `SearchResponse`), `crates/retrieval/src/facets.rs`, `crates/store-sqlite/src/practitioner.rs`, `crates/store-postgres/src/practitioner.rs`:
    - `sort`: `relevance` (default) | `date_desc` | `authority_tier`.
    - `offset`: pagination integer + `total_estimated` / `has_more`.
    - `modified_since`: optional ISO date filter (`publication_date >= ?` or `valid_from >= ?`).
    - `facet_counts`: counts per `corpus`, `jurisdiction`, `formation`, `publication_selection`, `outcome` computed over the pre-filter match set.
    - `highlights`: deterministic multi-snippet extraction wrapping query terms (safe escaped fragments rendered as `<mark>`).
  - `crates/server/src/static/index.html`: clickable count badges, sort dropdown, pagination controls, `modified_since` date input, `<mark>` snippet styling.
- **Checks:** Regression test verifying SQLite and Postgres return matching `facet_counts`, deterministic `sort` order, non-overlapping pagination slices, and safe HTML escaping around `<mark>`.

#### 11. Actionable *Veille fiscale* (Atom Feed, Digest & Affected Dossiers)
- **Goal:** Turn `watchlists` + `watch_diff` into a self-hosted subscription workflow with inline diffs and dossier impact links.
- **Files:**
  - `crates/retrieval/src/watch_digest.rs` (new): Atom 1.0 XML renderer + Markdown/HTML briefing renderer embedding `diff_words` snippets from `crates/domain/src/diff.rs` and listing affected `dossier` IDs (for HTML/CLI local output only; public Atom feed omits private dossier titles when unauthenticated/non-Reviewer).
  - `crates/server/src/routes_practitioner.rs`: `GET /api/v1/watchlists/feed.xml` (`application/atom+xml; charset=utf-8`).
  - `crates/cli/src/main.rs`: `frenchadmin watch digest [--since <run_id>] --format atom|md|html [--out <path>]`.
- **Checks:** Well-formed XML test (proper escaping of `<`, `&`, `"`), inline word-diff presence, privacy check that private dossier names do not leak into unauthenticated Atom feed.

#### 12. Corpus Trust & Freshness Panel
- **Goal:** Make data quality and coverage immediately visible so practitioners know what they can rely on.
- **Files:**
  - `crates/store-sqlite/src/practitioner.rs` & `crates/store-postgres/src/practitioner.rs` + `crates/server/src/store.rs`: `corpus_health_report()` computing:
    - per-corpus doc count, latest `publication_date`, latest `ingest_run` timestamp, days since last ingest
    - % of documents missing `valid_from` / `valid_to`
    - crossref resolution rate (`resolved`, `ambiguous`, `external`, `unresolved` counts)
    - optional corpora status (`rep_min`, `convention_fiscale`, `judilibre_cass`: loaded count vs empty)
    - active embedding space (`space_id`, embedded chunk count vs total chunk count, `%` coverage, `FTS-only` vs `hybrid RRF`).
  - `crates/server/src/routes_practitioner.rs`: `GET /api/v1/health/corpus`.
  - `crates/cli/src/main.rs`: include summary in `frenchadmin doctor`.
  - `crates/server/src/static/index.html`: **Fiabilité & fraîcheur** cards in the Corpora tab.
- **Checks:** Integration test verifying counts match DB fixtures, including empty optional corpora and FTS-only state.

---

### Part 4 — Operational Loose Ends (No Human Labels Needed)

#### 13. Live PostgreSQL 18.4 Conformance & Backup Drill on Schema v6
- **Goal:** Re-validate live Postgres + `pgvector` after schema v5 → v6 changes (was last run live on v4).
- **Steps:**
  - Start local `pgvector` container (`gzdaniel/postgres-for-rag:pg18-age-pgvector` or matching CI image).
  - Run `cargo test -p frenchadmin-store-postgres --test conformance`.
  - Run `scripts/pg_backup_drill.sh` and confirm row counts + SHA-256 parity across `dossier`, `dossier_item`, `cabinet_note`, `watchlist_entry`, `supplementary_document`, and core tables.
  - Record exact verified metrics in [CUTOVER_PLAN.md](file:///home/yawo/code/frenchadmin/rust/CUTOVER_PLAN.md) and shut down container if temporary.

#### 14. No-Key Public Delta Fetcher (`frenchadmin fetch`)
- **Goal:** Automate downloading official open-data delta archives with SHA-256 verification into `state/downloads/` (offline-first default remains unchanged; fetching only runs when explicitly invoked).
- **Files:**
  - `crates/pipeline/src/fetch.rs` (new, reusing existing HTTP client dependency if present or adding minimal gated feature):
    - `fetch dila-deltas`: fetches latest `LEGI` and `JADE` tarballs from `echanges.dila.gouv.fr` with retry/backoff, size cap, and SHA-256 sidecar manifest (`.sha256`).
    - `fetch bofip`: fetches latest `bofip_flux_live_*.tgz` from official DGFiP/data.economie.gouv.fr open-data listing.
    - `fetch judilibre`: optional, cleanly fails with clear message if `PISTE_API_KEY` is unset (no fake data, no retry loops).
  - `crates/cli/src/main.rs`: `frenchadmin fetch dila-deltas|bofip|judilibre --out state/downloads [--then-sync]`.
  - Update [scripts/sync_deltas.sh](file:///home/yawo/code/frenchadmin/rust/scripts/sync_deltas.sh) with optional `AUTO_FETCH=1` hook.
- **Checks:** Mock-server integration tests verifying manifest generation, atomic `.part` → rename download, SHA-256 mismatch rejection, max-size guard, and missing `PISTE_API_KEY` error message.

#### 15. Disk Cleanup & Release Binary Verification
- **Goal:** Reclaim regrown `target/debug` space on `/dev/sdb6` (currently ~18 GB free / 90% used) once tests pass, rebuild `target/release/frenchadmin`, run final live smoke checks across all new routes/CLI commands, and update status in this file.
- **Steps:**
  - `cargo build --release -p frenchadmin-cli`
  - Smoke-test new CLI (`audit`, `calc reprise`, `calc structure`, `watch digest`, `doctor`) and HTTP endpoints (`/api/v1/audit-citations`, `/api/v1/audit-opposability`, `/api/v1/dossiers`, `/api/v1/calendar.ics`, `/api/v1/templates`, `/api/v1/documents/{c}/{id}/bundle`, `/api/v1/watchlists/feed.xml`, `/api/v1/health/corpus`).
  - `rm -rf target/debug` (preserving `target/release/frenchadmin`) and record reclaimed disk space with `df -h`.

---

## Tracking Table

| # | Item | Schema | Backend Parity | Status |
|---|---|---|---|---|
| 1 | Draft Citation Auditor | none | SQLite + PG | `done` |
| 2 | Opposability & L. 80 A / L. 80 B Report | none | SQLite + PG | `done` |
| 3 | Private *Dossier client* Workspaces | **v6** | SQLite + PG | `done` |
| 4 | LPF Litigation / *Prescription* + `.ics` | none | domain/API/CLI | `done` |
| 5 | Deterministic Procedural Templates | none | domain/API/UI | `done` |
| 6 | French Tax Concept & Acronym Dictionary | none | SQLite + PG | `done` |
| 7 | Richer Calculators (IR, TVA, Micro/EURL/SASU) | none | domain/API/CLI/UI | `done` |
| 8 | 360° "Dossier d'article" View | none | SQLite + PG | `done` |
| 9 | Inline Clickable Citations in Reader | none | SQLite + PG | `done` |
| 10 | Search Facet Counts, Sort, Pagination, `<mark>` | none | SQLite + PG | `done` |
| 11 | *Veille* Atom Feed, Digest & Affected Dossiers | none | SQLite + PG | `done` |
| 12 | Corpus Trust & Freshness Panel | none | SQLite + PG | `done` |
| 13 | Live PostgreSQL 18.4 Conformance & Backup Drill (v6) | v6 | PG live | `done` |
| 14 | No-Key Public Delta Fetcher (`frenchadmin fetch`) | none | pipeline/CLI | `done` |
| 15 | Disk Cleanup & Release Verification | — | release binary | `done` |

## Verification Summary (2026-12-25)

- `cargo fmt --all -- --check`: passed
- `cargo clippy --workspace --all-targets -- -D warnings`: `No issues found` (all 15 crates)
- `index.html` JS check: `JS OK onclick=0` (`106,261` bytes served)
- Verified tests (**216 passed, 0 failed** across all executed suites):
  - `cli`, `config`, `corpus-dila`, `crossref`, `decider`, `domain`, `embed-onnx`, `parity`, `parser`, `pipeline` (incl. `fetch`), `retrieval` (14), `server::{api,practitioner,v1_mcp}`: **188 passed** (18 suites)
  - `server::v6`: **3 passed** (`0.07s`)
  - `store-postgres::conformance` (live PostgreSQL 18.4 + `pgvector`, schema v6): **1 passed** (`4.63s`) — caught & fixed fresh-DB `schema_version()` check (`to_regclass('schema_meta') IS NOT NULL`)
  - `store-sqlite` + `subset`: **24 passed** (6 suites, `9.84s`)
- `scripts/pg_backup_drill.sh fa-v6-pg-drill frenchadmin frenchadmin`: **DRILL PASSED** (`schema=6,docs=1,vers=1,units=1,chunks=1,vecs=1,edges=1,mentions=0,watches=0,ext=0,notes=0,dossiers=0,dossier_items=0`, `50,945` bytes, `sha256:1ea08419c6c1ce8ad4f46245fe15e90fcd738be4e8224b5452a7fcda77c2`)
- Release binary (`cargo build --release -p frenchadmin-cli`, `2m 15s`): live CLI smoke tests (`audit`, `calc reprise`, `calc ir-complete`, `calc tva-acomptes`, `calc structure`, `calc calendar --format ics`, `watch digest --format atom`, `doctor`, `fetch judilibre` missing-key guard) and HTTP smoke tests (`GET` 200 on `/healthz`, `/api/v1/dossiers`, `/api/v1/templates`, `/api/v1/health/corpus`, `/api/v1/calculators`, `/api/v1/calendar.ics`, `/api/v1/watchlists/feed.xml`; `POST` 200 on `/api/v1/audit-citations`, `/api/v1/audit-opposability`, `/api/v1/templates/rescrit_l80b/render`; `POST /api/v1/synthesize` → `410`).
- Disk reclaimed via `rm -rf target/debug`: `/dev/sdb6` **`15G` → `24G` free** (`92%` → `87%`).
- Statutory sources verified prior to implementation: `service-public.gouv.fr` / `impots.gouv.fr` / `legifrance.gouv.fr` (2026 IR décote `1 982 €`/`3 277 €`, `45,25 %`; QF cap `1 807 €`; CEHR `223 sexies` 3 %/4 %; TVA acomptes `287` 55 %/40 %; LPF `L. 169–L. 186`, `R.* 196-1/2`, `L. 57`, `L. 277`; CGI `1727/1728/1729`).

## Explicit Out-of-Scope (Remains Human/External-Gated)
- Full multi-GB historical DILA/BOFiP dump (requires ≥ 25–40 GB free disk).
- Human-labelled French legal JSONL for promoting Jev/prose `AnswerGenerator` gates.
- Optional FP32/FP16 BGE-M3 ONNX weights (INT8 parity is currently `0.9846`).
- Retiring/migrating legacy `../web/frontend/`.
- Pushing local commits to a remote repository (only on explicit request).
