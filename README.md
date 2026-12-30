# FrenchAdmin (Rust Runtime)

Local-first, provenance-preserving GraphRAG runtime for French tax law across **LEGI** (legislation), **JADE** (administrative jurisprudence), and **BOFiP-Impôts** (tax doctrine), rewritten in Rust (MSRV **1.94.0**, edition **2024**) with dual storage profiles: **SQLite + FTS5** (`dev`) and **PostgreSQL 18 + pgvector** (`prod`).

> **Status:** M0–M6 and cutover steps 1–7 are implemented and verified (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, **230+ passing tests**, green `Rust CI` `52651286478` with live `pgvector:pg17` conformance, **LégiTaxe React 19 + TS + Tailwind v4 UI** in `web/` + standalone zero-CDN **`landing/`** page for `https://legitaxe.com`, both with self-hosted *Newsreader*/*Inter*/*JetBrains Mono* variable fonts, `4/4` Vitest + Playwright `0` errors). **Deployed & live at `https://app.legitaxe.com`** (Cloud Run IAP Google Auth, **`110,399` core docs** — full 7-tax-code **LEGI** `43,011` + active **BOFiP** `6,377` + full tax **JADE** `61,011` — plus **`1,550` supplementary docs** (`1,321` JO-published `rep_min` + `229` `convention_fiscale`), **`397,258`+ chunks & FTS rows**, **`397,876` active Vertex AI vectors (`100%` vectorized, `unembedded_remaining: false`)**, **`1,239,202` edges**, **`1,434,538` mentions**, **`db-custom-2-8192` (`2 vCPU / 8 GiB RAM`, `30 GB` SSD)**, `1.2 GB` verified pre-upgrade `pg_dump -Fc` drill + pre-upgrade Cloud SQL backup `03f5086e-6956-454f-961d-59fd00000033`, incremental daily Cloud Scheduler sync, 4 Monitoring alerts, repo kept **`PUBLIC`**). See [GCP.md](GCP.md) and [CUTOVER_PLAN.md](CUTOVER_PLAN.md).

---

## Table of Contents

1. [Core Guarantees & Design Principles](#core-guarantees--design-principles)
2. [Architecture & Workspace Layout](#architecture--workspace-layout)
3. [Prerequisites & Installation](#prerequisites--installation)
4. [Configuration Reference (`dev` vs `prod`)](#configuration-reference-dev-vs-prod)
5. [Development Setup (SQLite `dev` Profile)](#development-setup-sqlite-dev-profile)
6. [Production Setup (PostgreSQL 18 + pgvector `prod` Profile)](#production-setup-postgresql-18--pgvector-prod-profile)
7. [Data Strategy & Corpus Pipeline](#data-strategy--corpus-pipeline)
8. [Cross-Reference Engine & Relation Graph](#cross-reference-engine--relation-graph)
9. [Embeddings & Hybrid Retrieval Strategy](#embeddings--hybrid-retrieval-strategy)
10. [Decider Framework, Safety & Answer Contract](#decider-framework-safety--answer-contract)
11. [HTTP API (`/api/v1`), Embedded UI & MCP Server](#http-api-apiv1-embedded-ui--mcp-server)
12. [CLI Reference](#cli-reference)
13. [Testing, Parity Harness & CI](#testing-parity-harness--ci)
14. [Verified Pilot Benchmarks](#verified-pilot-benchmarks)
15. [Operations, Backup, Rollback & Troubleshooting](#operations-backup-rollback--troubleshooting)
16. [GCP Production Deployment & Access](#gcp-production-deployment--access)
17. [Documentation & Spec Index](#documentation--spec-index)

---

## Core Guarantees & Design Principles

| Invariant | How It Is Enforced |
|---|---|
| **Strict privacy boundary** | Hosted Jev-compatible calls are compile-time sealed behind `PublicIngestDecisionRequest` (immutable public corpus text at ingest only — never user queries, client facts, or derived state). Legacy remote synthesis (`POST /api/synthesize`, `POST /api/v1/synthesize`) permanently returns `410 Gone` (`REMOTE_SYNTHESIS_DISABLED`). |
| **Loopback-only by default** | `frenchadmin serve` binds `127.0.0.1:8080`. Non-loopback binds require `--allow-remote` **and** bearer-token auth (plus `privacy.tls_terminated_by_proxy = true` in `prod`). |
| **Content-addressed SHA-256 identity** | Every raw artifact, normalized text unit, chunk, and config revision is keyed by SHA-256 (never `xxh64` as target identity). Published MD5 digests from DILA are recorded only as provenance metadata. |
| **Temporal rigor** | Publication dates are strictly separated from validity intervals (`bounded`, `open_start`, `open_end`, `unbounded`, `unknown`). Sentinel end dates like `2999-01-01` normalize to `null` (`open_end`). Missing validity dates are **never invented**. |
| **No silent data loss** | JADE `BLOC_TEXTUEL/CONTENU` bodies are preserved alongside `SOMMAIRE/ANA`. Malformed BOFiP relations and orphaned `document.xml`/`data.html` pairs are quarantined explicitly rather than dropped. |
| **Zero cross-space vector mixing** | Every embedding is scoped to an isolated `embedding_space` pinned by `model_sha256`, `tokenizer_sha256`, `runtime`, `runtime_version`, `dimensions`, and `chunker_version`. Mismatched embedders refuse to mix vectors and fall back to lexical FTS with a warning. |
| **Deterministic safe defaults** | `RuleOnlyDecider` and `evidence_pack_no_generator` are active by default. No local Jev-compatible model or prose `AnswerGenerator` is promoted until held-out French legal labels pass provisional v1 floors (`precision >= 0.99`, 95% Wilson LCB `>= 0.97`, `ECE <= 0.05`). |
| **Append-only human review** | `review_event` enforces immutability via database `BEFORE UPDATE`/`BEFORE DELETE` triggers and `Idempotency-Key` deduplication on both SQLite and PostgreSQL. |

---

## Architecture & Workspace Layout

```mermaid
flowchart LR
  subgraph Sources["Public Open-Data Feeds"]
    LEGI["DILA LEGI<br/>(XML archives)"]
    JADE["DILA JADE<br/>(XML archives)"]
    BOFIP["DGFiP BOFiP<br/>(document.xml + data.html)"]
  end

  subgraph Ingest["Ingest & Parsing"]
    ART["corpus-dila<br/>ArtifactStore + bounded extract"]
    PAR["parser<br/>LEGI / JADE / BOFiP + chunker"]
    PIPE["pipeline<br/>content-addressed DAG + quarantine"]
  end

  subgraph Storage["Dual Storage (AppStore)"]
    SQL["store-sqlite (dev)<br/>Schema v4 + FTS5 + BLOB vectors"]
    PG["store-postgres (prod)<br/>Schema v4 + French GIN + pgvector HNSW"]
  end

  subgraph Intel["Graph, Retrieval & Safety"]
    XREF["crossref<br/>lexer/AST + A-E cascade"]
    EMB["embed-onnx<br/>BGE-M3 ONNX INT8 (local)"]
    RET["retrieval<br/>query expand + RRF + authority + citations"]
    DEC["decider<br/>RuleOnly + Jev text subset + sufficiency"]
  end

  subgraph Interfaces["Local Interfaces"]
    HTTP["server<br/>Axum /api/v1 + 8-tab UI + RBAC"]
    MCP["mcp<br/>stdio JSON-RPC 2.0 (7 tools)"]
    CLI["cli<br/>frenchadmin binary"]
  end

  Sources --> ART --> PAR --> PIPE --> Storage
  Storage --> XREF --> Storage
  EMB --> Storage
  Storage --> RET --> HTTP
  DEC --> HTTP
  Storage --> MCP
  CLI --> PIPE & XREF & EMB & HTTP & MCP
```

### Workspace Crates (15)

| Crate | Path | Responsibility |
|---|---|---|
| `frenchadmin-domain` | `crates/domain` | Canonical types (`Corpus`, `LegalDocument`, `LegalVersion`, `TextUnit`, `Chunk`, `SourceArtifact`), SHA-256 IDs, temporal interval logic (`select_as_of`, `applicability`). |
| `frenchadmin-parser` | `crates/parser` | Authentic XML/HTML parsers for LEGI, JADE (ANA + body), and BOFiP (`document.xml` + `data.html`), `m0-chars-v1` and opt-in `m2-legal-chars-v1` legal-separator chunkers. |
| `frenchadmin-corpus-dila` | `crates/corpus-dila` | Content-addressed `ArtifactStore`, bounded TAR/TAR.GZ/ZIP extraction (bomb protection, traversal checks, `stage_reader_buffered`), SHA-256 & MD5 verification. |
| `frenchadmin-config` | `crates/config` | Strict TOML config (`deny_unknown_fields`), `dev`/`prod` validation, redacted display, canonical config digest, per-source `[sources.<name>]` policies. |
| `frenchadmin-crossref` | `crates/crossref` | Backtracking-free, UTF-8-safe French legal lexer/AST, code alias table (CGI + annexes I–IV, LPF, CIBS, etc.), A–E cascade resolver, canonical relation taxonomy & `EvidenceKind`. |
| `frenchadmin-retrieval` | `crates/retrieval` | `Embedder` port, `EmbeddingSpace`, dense/sparse math & LE codecs, French tax acronym expansion, weighted RRF (`k=60`), conditional BOFiP authority profile, strict `EvidenceSpan` validator, Recall/MRR/nDCG. |
| `frenchadmin-decider` | `crates/decider` | Text-only Jev subset (`Choice`, `Score`, `Noul`), compile-time `PublicIngestDecisionRequest` seal, `RuleOnlyDecider`, calibration metrics (Brier, log loss, ECE, Wilson 95% bounds), 6-condition sufficiency checklist. |
| `frenchadmin-embed-onnx` | `crates/embed-onnx` | Local-only BGE-M3 ONNX Runtime embedder (`ort = 2.0.0-rc.15`, `tokenizers = 0.23.2`), SHA-256 verification at load, 1024-dim dense + top-256 sparse weights, zero network calls. |
| `frenchadmin-subset` | `crates/subset` | Deterministic seed-manifest builder (`frenchadmin.subset/v1`), BFS transitive closure with `closure_cuts`, hash-ranked distractors, strict verifier & diff tool. |
| `frenchadmin-parity` | `crates/parity` | Python ↔ Rust differential capture comparator, narrow versioned `expected-changes.toml` register, promotion gate checking reviewer signatures. |
| `frenchadmin-store-sqlite` | `crates/store-sqlite` | SQLite dev adapter (schema **v6**): canonical tables, FTS5 (`unicode61 remove_diacritics 2`), `chunk_vector` / `chunk_sparse_term`, recursive CTE graph, append-only `review_event` triggers, dossiers/notes/watchlists, online backup/restore, batched `crossref_index`. |
| `frenchadmin-store-postgres` | `crates/store-postgres` | PostgreSQL prod adapter (schema **v6**) on **`tokio-postgres 0.7.19`** (avoids `sqlx 0.9.1` ↔ `rusqlite 0.44` `libsqlite3-sys` workspace conflict): native `uuid`/`date`/`jsonb`, French `to_tsvector('french', ...)` + GIN, `vector(1024)` + HNSW `vector_cosine_ops`, `chunk_sparse_term`, recursive CTE graph, append-only trigger. |
| `frenchadmin-pipeline` | `crates/pipeline` | Content-addressed ingest DAG, node lease/resume, staging generations, per-member quarantine, allowlisted `fetch`. |
| `frenchadmin-server` | `crates/server` | Axum HTTP `/api/v1` server, shared `AppStore` enum (`Sqlite` / `Postgres`), hybrid RRF search, Cloud Run IAP `ES256` JWT auth (`iap.rs`), opt-in Vertex AI `gemini-embedding-001` embedder (`vertex_embed.rs`), RBAC (`reader`/`reviewer`/`admin`), practitioner/dossier routes, Prometheus `/metrics`, zero-CDN 8-tab embedded UI, stdio MCP server. |
| `frenchadmin-cli` | `crates/cli` | Unified `frenchadmin` binary exposing all runtime, ingest, embedding, graph, subset, parity, evaluation, and MCP commands. |

---

## Prerequisites & Installation

### System Requirements

- **Rust**: `1.94.0` (MSRV declared in `Cargo.toml`, edition `2024`) with `rustfmt` and `clippy`.
- **SQLite (`dev` profile)**: bundled via `rusqlite` (no system `libsqlite3-dev` required).
- **PostgreSQL 17/18 + `pgvector` (`prod` profile)**: e.g. `gzdaniel/postgres-for-rag:pg18-age-pgvector` (PG 18.4, `vector 0.8.2`) or `pgvector/pgvector:pg17` for CI.
- **Disk space**:
  - Small fixtures / daily delta pilot: `< 500 MB`.
  - Local BGE-M3 ONNX INT8 model: `~560 MB` (`model_quantized.onnx` 543.6 MB + `tokenizer.json` 16.3 MB).
  - Full historical DILA LEGI + JADE + BOFiP archives: plan **≥ 25–40 GB free** (compressed + artifact store + DB + indexes + backups).
- **Optional**: `python3` (with `langchain_text_splitters`, `onnxruntime`, `tokenizers`) for differential parity captures; `docker` for local PostgreSQL + backup drills; `sqlite3` CLI for ad-hoc inspection.

### Build from Source

```bash
cd /home/yawo/code/taxfrance-rust

# Debug build (fast iteration)
cargo build -p frenchadmin-cli

# Release build (recommended for ingest pilots & serving)
cargo build --release -p frenchadmin-cli

# Verify binary
./target/release/frenchadmin --version
```

### Local BGE-M3 ONNX Model (Zero Runtime Downloads)

FrenchAdmin **never** downloads ML models automatically at runtime. Point `--model-dir` at a pre-cached local directory containing `model_quantized.onnx` and `tokenizer.json`:

```bash
MODEL_DIR="$HOME/.cache/huggingface/hub/models--gpahal--bge-m3-onnx-int8/snapshots/2b34e84df040034d4b9eabb62383a87c18955822"

# Verify SHA-256 digests offline (network_calls: 0)
./target/release/frenchadmin models verify \
  --model "$MODEL_DIR/model_quantized.onnx" \
  --tokenizer "$MODEL_DIR/tokenizer.json" \
  --expected-model-sha256 16de7ea1146ca427e14938ec3e9abfdcaff0e6ac76434cd693ac35d761250bcb \
  --expected-tokenizer-sha256 249df0778f236f6ece390de0de746838ef25b9d6954b68c2ee71249e0a9d8fd4
```

If you need to fetch the model once on a connected workstation before moving it to an offline host:

```bash
hf download gpahal/bge-m3-onnx-int8 \
  --revision 2b34e84df040034d4b9eabb62383a87c18955822 \
  model_quantized.onnx tokenizer.json
```

---

## Configuration Reference (`dev` vs `prod`)

Configuration is strict TOML (`deny_unknown_fields`). Unknown keys fail validation immediately. Secrets (PostgreSQL password, bearer tokens) must be supplied through environment variables or secret managers — never committed in TOML.

Validate or inspect any config:

```bash
frenchadmin config validate --file config/dev.toml
frenchadmin config show --file config/prod.toml --json   # secrets redacted
```

### `dev` Profile (SQLite + FTS5)

```toml
# dev.toml
[storage]
profile = "dev"
sqlite_path = "./state/frenchadmin.sqlite3"
artifact_dir = "./state/artifacts"

[ingest]
require_checksum = false
allow_partial_generation = true   # DILA LEGI deltas include non-article LEGISCTA/LEGITEXT XMLs
worker_count = 2
batch_size = 16
retention_days = 30

[privacy]
bind = "127.0.0.1:8080"
allow_remote = false
require_auth_for_remote = true
hosted_generation_enabled = false
retain_user_queries = false

[retrieval]
default_max_hops = 1
require_facts_date_for_applicability = true
```

### `prod` Profile (PostgreSQL 18 + pgvector)

Production validation **enforces**:
- `storage.postgres_url` must be set (and `storage.sqlite_path` must **not** be set).
- `ingest.require_checksum = true` (every ingest must supply `--sha256`).
- Every `[sources.<name>]` entry must pin `feed_manifest_sha256` if used in strict prod manifests.
- Remote binding (`--allow-remote`) requires `privacy.auth_token_env` (or RBAC env vars) and `privacy.tls_terminated_by_proxy = true`.

```toml
# prod.toml
[storage]
profile = "prod"
postgres_url = "postgres://frenchadmin:CHANGE_ME@127.0.0.1:5432/frenchadmin"
artifact_dir = "/var/lib/frenchadmin/artifacts"

[ingest]
require_checksum = true
allow_partial_generation = false
worker_count = 4
batch_size = 32
retention_days = 90

[network]
allowed_hosts = ["echanges.dila.gouv.fr", "bofip.impots.gouv.fr"]
allow_http = false
timeout_seconds = 60
bytes_per_second = 5242880
max_download_bytes = 2147483648
retries = 3
retry_backoff_ms = 500

[privacy]
bind = "127.0.0.1:8080"
allow_remote = false
require_auth_for_remote = true
hosted_generation_enabled = false
retain_user_queries = false
auth_token_env = "FRENCHADMIN_TOKEN_ADMIN"
tls_terminated_by_proxy = true

[retrieval]
default_max_hops = 1
require_facts_date_for_applicability = true
```

> Global CLI flags `--config` (`env: FRENCHADMIN_CONFIG`) and `--db` (`env: FRENCHADMIN_DB`) override defaults. Note that `dev` rejects `storage.postgres_url` and `prod` rejects `storage.sqlite_path`.

---

## Development Setup (SQLite `dev` Profile)

End-to-end walkthrough using the 6 pinned golden fixtures (`fixtures/legi`, `fixtures/jade`, `fixtures/bofip`):

```bash
cd /home/yawo/code/taxfrance-rust
BIN=./target/release/frenchadmin
MODEL_DIR="$HOME/.cache/huggingface/hub/models--gpahal--bge-m3-onnx-int8/snapshots/2b34e84df040034d4b9eabb62383a87c18955822"

# 1. Initialize SQLite schema v6 and artifact directory
$BIN init

# 2. Ingest authentic LEGI & JADE XML fixtures
$BIN ingest --corpus legi --file fixtures/legi/LEGIARTI000020194702.xml --license Etalab-2.0
$BIN ingest --corpus legi --file fixtures/legi/LEGIARTI000006304057.xml --license Etalab-2.0
$BIN ingest --corpus jade --file fixtures/jade/CETATEXT000054993130.xml --license Etalab-2.0
$BIN ingest --corpus jade --file fixtures/jade/CETATEXT000054987858.xml --license Etalab-2.0

# 3. Package & ingest BOFiP document pairs (document.xml + data.html)
tar -czf /tmp/bofip-golden.tar.gz -C fixtures/bofip 3891-PGP 117-PGP
$BIN ingest --corpus bofip --archive /tmp/bofip-golden.tar.gz --license Etalab-2.0
rm -f /tmp/bofip-golden.tar.gz

# 4. Extract official DILA/BOFiP links + prose mentions & populate relation_edge
$BIN crossref-index

# 5. Compute local BGE-M3 dense + sparse embeddings and activate the space
$BIN embed --model-dir "$MODEL_DIR" --batch-size 16 --activate

# 6. Inspect health, counts & temporal search
$BIN status
$BIN doctor
$BIN search "taxe foncière" --facts-date 2025-06-01 --limit 5

# 7. Build & verify a deterministic subset
$BIN subset build --manifest subsets/tiny-golden.toml --out state/tiny-subset.json
$BIN subset verify --path state/tiny-subset.json

# 8. Serve HTTP API + embedded 8-tab UI with live hybrid RRF search
$BIN serve --addr 127.0.0.1:8080 --model-dir "$MODEL_DIR"
```

Open <http://127.0.0.1:8080> in a browser. Omit `--model-dir` on `serve` to run in pure lexical FTS mode without loading ONNX Runtime (~560 MB RAM saved).

### SQLite Online Backup & Restore

```bash
# Create verified online backup (prints SHA-256)
$BIN db backup --to state/backup-2026-12-25.sqlite3 --json

# Restore into a new file (requires expected SHA-256)
$BIN db restore \
  --from state/backup-2026-12-25.sqlite3 \
  --to state/restored.sqlite3 \
  --sha256 "<HEX_SHA256>"
```

---

## Production Setup (PostgreSQL 18 + pgvector `prod` Profile)

### 1. Start PostgreSQL 18 + pgvector

```bash
docker run -d --name frenchadmin-pg \
  -e POSTGRES_USER=frenchadmin \
  -e POSTGRES_PASSWORD="$PG_PASSWORD" \
  -e POSTGRES_DB=frenchadmin \
  -v frenchadmin_pgdata:/var/lib/postgresql/data \
  -p 127.0.0.1:5432:5432 \
  gzdaniel/postgres-for-rag:pg18-age-pgvector
```

Verify readiness:

```bash
docker exec frenchadmin-pg pg_isready -U frenchadmin -d frenchadmin
```

### 2. Initialize, Ingest (Checksum-Verified), Index & Embed

```bash
export FRENCHADMIN_CONFIG=/etc/frenchadmin/prod.toml
BIN=./target/release/frenchadmin
MODEL_DIR=/opt/models/bge-m3-onnx-int8

# Create extensions (pgvector) & migrate schema v6
$BIN init

# Ingest archives with mandatory SHA-256 checksums
LEGI_SHA="$(sha256sum LEGI_20261224-221423.tar.gz | awk '{print $1}')"
$BIN ingest --corpus legi \
  --archive LEGI_20261224-221423.tar.gz \
  --source-url "https://echanges.dila.gouv.fr/OPENDATA/LEGI/LEGI_20261224-221423.tar.gz" \
  --sha256 "$LEGI_SHA" \
  --license "Etalab-2.0" \
  --allow-partial

# Cross-reference extraction + graph edges
$BIN crossref-index

# Local dense (1024-dim vector + HNSW) + sparse embedding
$BIN embed --model-dir "$MODEL_DIR" --batch-size 16 --activate --json

# Health & privacy posture check
$BIN status
$BIN doctor --json
```

### 3. Role-Based Auth (RBAC) & TLS 1.3 Reverse Proxy

Set role-scoped bearer tokens in the environment before starting `serve`:

```bash
export FRENCHADMIN_TOKEN_READER="$(openssl rand -hex 32)"
export FRENCHADMIN_TOKEN_REVIEWER="$(openssl rand -hex 32)"
export FRENCHADMIN_TOKEN_ADMIN="$(openssl rand -hex 32)"

$BIN serve --addr 127.0.0.1:8080 --model-dir "$MODEL_DIR"
```

| Role | Env Variable | Allowed Endpoints |
|---|---|---|
| `reader` | `FRENCHADMIN_TOKEN_READER` | `GET /healthz`, `GET /readyz`, `GET /api/v1/corpora`, `POST /api/v1/search`, `POST /api/v1/search/debug`, `POST /api/v1/chat`, `GET /api/v1/graph/neighborhood`, `GET /api/v1/documents/...`, `GET /api/v1/decisions/...`, `GET /api/v1/reviews` |
| `reviewer` | `FRENCHADMIN_TOKEN_REVIEWER` | All `reader` permissions + `POST /api/v1/reviews/{item_id}` |
| `admin` | `FRENCHADMIN_TOKEN_ADMIN` (or `privacy.auth_token_env`) | All `reviewer` permissions + `GET /metrics` |

For remote access, pass `--allow-remote`, keep `privacy.tls_terminated_by_proxy = true`, and terminate TLS 1.3 at Caddy / nginx / Traefik forwarding to loopback. See [FRONTEND_DECISION.md](FRONTEND_DECISION.md) for full details and the legacy React SPA migration map.

### 4. PostgreSQL Backup & Restore Drill

```bash
# Full dump -> fresh restore DB -> row-count & SHA-256 verification -> cleanup
./scripts/pg_backup_drill.sh frenchadmin-pg frenchadmin frenchadmin

# Or TOC check against an external PostgreSQL URL
PG_URL="postgres://..." ./scripts/pg_backup_drill.sh
```

Note: `frenchadmin db backup`/`restore` are SQLite-only; on `prod` they intentionally direct operators to `pg_dump`/`pg_restore` via `scripts/pg_backup_drill.sh`.

---

## Data Strategy & Corpus Pipeline

### Official Open-Data Sources

All three corpora are published under **Etalab Open Licence 2.0**. Attribution obligations and provenance rules are documented in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

| Corpus | Publisher | Feed URL | Format | Key Parsing Guarantee |
|---|---|---|---|---|
| **LEGI** | DILA | `https://echanges.dila.gouv.fr/OPENDATA/LEGI/` | `.tar.gz` XML (`LEGIARTI`, `LEGISCTA`, `LEGITEXT`) | Preserves `DATE_DEBUT`/`DATE_FIN` intervals (`2999-01-01` → `null` open-end), title hierarchy, normalized DILA `LIEN` metadata. |
| **JADE** | DILA / Conseil d'État | `https://echanges.dila.gouv.fr/OPENDATA/JADE/` | `.tar.gz` XML (`CETATEXT`) | Extracts **both** `SOMMAIRE/ANA` abstracts and `BLOC_TEXTUEL/CONTENU` body without leaking `SCT`/`CITATION_JP`/`LIENS`. |
| **BOFiP-Impôts** | DGFiP | `https://bofip.impots.gouv.fr/opendata/flux/<N>` | `.tgz` pairs (`document.xml` + `data.html`) | Preserves `dc:relation` entries, handles CDATA titles, extracts clean HTML body text while stripping `<script>`/`<style>`/`<head>`/etc. |

### Artifact Retention & Archive Extraction

- Raw source bytes are stored verbatim under `<artifact_dir>/sha256/<hh>/<rest>`.
- Top-level source archives and single files are `fsync`'d (`stage_reader`).
- Extracted archive members use `stage_reader_buffered` (no per-member `fsync`, avoiding the ext4 ~16 files/sec bottleneck discovered during the pilot), while still enforcing `persist_noclobber` atomicity, compression-ratio limits, path-traversal rejection, symlink rejection, duplicate-path rejection, and nesting depth caps (max 4).
- Generation promotion is atomic in SQLite; non-article XMLs (`LEGISCTA`, `LEGITEXT`) are recorded in `quarantine_member` (`MISSING_FIELD | required source field is missing: META_COMMUN/ID`) so `--allow-partial` accepts the delta without silently dropping anything.

### Temporal Model

Every `document_version` stores a strict `CHECK`-validated `validity_state`:
- `bounded`: `valid_from IS NOT NULL AND valid_to IS NOT NULL AND valid_to > valid_from` (half-open `[valid_from, valid_to)`)
- `open_start`: `valid_from IS NULL AND valid_to IS NOT NULL`
- `open_end`: `valid_from IS NOT NULL AND valid_to IS NULL`
- `unbounded`: both `NULL` (explicitly always applicable)
- `unknown`: both `NULL` (never treated as safely applicable when `facts_date` is set!)

### Deterministic Subset Strategy (`crates/subset`)

For fast iteration, testing, and CI without storing full multi-GB historical dumps, use seed-manifest subsets (`frenchadmin.subset/v1`):

```bash
# Build a deterministic subset via BFS closure with recorded closure_cuts
frenchadmin subset build --manifest subsets/tiny-golden.toml --out state/tiny.json

# Verify closure invariants, ordering, and output fingerprint
frenchadmin subset verify --path state/tiny.json

# Diff two subset builds
frenchadmin subset diff --left state/tiny-a.json --right state/tiny-b.json
```

See [03-subset.md](03-subset.md) and [subsets/tiny-golden.toml](subsets/tiny-golden.toml).

---

## Cross-Reference Engine & Relation Graph

`frenchadmin-crossref` replaces fragile regex extraction with a **backtracking-free, UTF-8-safe French legal lexer/AST**:

- Recognizes explicit citations (`art.`, `article`, `L./R./D./A.`, suffixes `bis`/`ter`/`quater`), enumerations (`articles 201 et 202`), bounded ranges (`150 U à 150 UC`), relative discourse anchors (`le même article`, `au premier alinéa`, `ci-dessus`), and external EU law (`directive 2006/112/CE`, regulations, treaties, tax treaties).
- Exact byte-prefix code alias table covering CGI, CGI annexes I–IV, LPF, CIBS, Civil, Commerce, Travail, Pénal, Education, CJA, CSS, Douanes, CMF, Urbanisme, CCH, CGCT.
- **Cascade A–E resolution** with explicit `ScoreKind` (`RuleExact`, `RuleScoped`, `ModelProbability`, `UncalibratedScore`):
  - **A** (`A_exact_scoped`): exact scoped match in catalog (`0.99` explicit code, `0.96` temporal unique).
  - **B** (`B_loose_exact`): loose normalized exact match (`0.92` / `0.85`).
  - **C** (`C_family_prior`): tax-core family prior (`{CGI, LPF, CIBS}`), rejects generic `\d{1,2}(?: BIS|TER)?` (`0.84`).
  - **D** (`D_fuzzy_scoped`): scoped Levenshtein fuzzy match (min 96.0, top-2 delta ≥ 2.0 or single ≥ 99.0; base `0.78`).
  - **E** (`E_semantic_scoped`): optional semantic provider hook (disabled by default; base `0.65`).
- Canonical relation taxonomy: `CITES`, `REFERS_TO`, `MODIFIES`, `REPEALS`, `CODIFIES`, `CONCORDS_WITH`, `COMMENTS`, `APPLIES`, `INTERPRETS`, `ANNULS`, `CONFIRMS`, `REVERSES`, `REQUIRES` — separated by `EvidenceKind` (`source_metadata`, `extracted_mention`, `reviewed`).
- Ambiguous mentions are enqueued directly into `review_item` for human adjudication (append-only `review_event`).
- `crossref-index` batches writes inside cached-statement SQLite transactions and reports per-route counts (`route_counts`).

Quick CLI tests:

```bash
frenchadmin crossref --text "Articles 150 U à 150 UC du CGI et directive 2006/112/CE."
frenchadmin graph --seeds LEGIARTI000006420299 --depth 2 --facts-date 2025-06-01
```

---

## Embeddings & Hybrid Retrieval Strategy

### Local BGE-M3 ONNX INT8 (`crates/embed-onnx`)

- Model: `gpahal/bge-m3-onnx-int8` (revision `2b34e84df040034d4b9eabb62383a87c18955822`), run locally via `ort = 2.0.0-rc.15` and `tokenizers = 0.23.2` (note: `tokenizers 1.0.1` has a broken `regex` feature referencing unpublished `fancy-regex ^0.19`).
- Produces both:
  - **Dense**: L2-normalized `1024`-dim `f32` vector (`embedding_le` BLOB in SQLite; `vector(1024)` + HNSW `vector_cosine_ops` in PostgreSQL).
  - **Sparse**: top-`256` positive token weights (special tokens `0, 1, 2` excluded) stored in `chunk_sparse_term`.
- **Verified INT8 cross-runtime finding**: Python `tokenizers` vs Rust `tokenizers` have **100% exact token-ID match**. Dense cosine between Rust `ort 2.0.0-rc.15` and Python `onnxruntime 1.26.0` measures **`0.9846`** (Python `opt=ALL` vs `opt=DISABLE` alone produces `0.9862` due to dynamic INT8 quantization fusion). This is why `embedding_space` strictly pins `runtime`, `runtime_version`, `model_sha256`, and `tokenizer_sha256`. Supply FP32/FP16 ONNX weights only if `< 1e-4` cross-runtime cosine parity is required.
- **Resumability**: `frenchadmin embed` selects only unembedded chunks for `space_id`, writes dense + sparse inside batch transactions, and only transitions `state` to `active` when `--activate` is passed and zero unembedded chunks remain (retiring the previous active space atomically).

### Opt-In Google Cloud Vertex AI (`crates/server/src/vertex_embed.rs`)

For fast cloud deployments without CPU ONNX bottlenecks, opt in explicitly with `--embed-provider vertex` (or `FRENCHADMIN_EMBED_PROVIDER=vertex`); local BGE-M3 ONNX remains the default whenever unset or `onnx`:

- Uses Vertex AI **`gemini-embedding-001`** (`outputDimensionality: 1024`, L2-normalized to match `pgvector vector(1024)`), sending `task_type: "RETRIEVAL_DOCUMENT"` for corpus chunks and `task_type: "RETRIEVAL_QUERY"` for search queries.
- Authenticates via the Cloud Run metadata server IAM token (cached in memory, `roles/aiplatform.user`, zero API keys; `0600` temp header file deleted on drop, JSON sent via stdin).
- Uses an isolated space (`vertex-gemini-embedding-001-1024`, `runtime: "vertex-ai"`, `sparse: []` — empty sparse queries are skipped while PostgreSQL French GIN handles lexical retrieval in RRF).
- Retries transient `429`/`5xx` with exponential backoff and adaptively splits batches on HTTP `400` token-limit errors.
- **Measured speedup on 7,385 chunks:** **`479s` (`7m59s`)** on a `1 vCPU / 1 GiB` Cloud Run Job (vs. ~3.5 hours estimated on `4 vCPU` CPU `batch=1` BGE-M3 ONNX).
- **Privacy note:** public corpus chunks (LEGI/JADE/BOFiP) are open data; when `FRENCHADMIN_EMBED_PROVIDER=vertex` is opted in on `serve`, search query text is sent over HTTPS to `https://<location>-aiplatform.googleapis.com` inside your own GCP project under enterprise IAM terms (a startup `WARN` is logged whenever enabled; use local `onnx` to keep query embeddings strictly on-device). For `gemini-decision-2`, Vertex AI IAM is the default endpoint; setting `GEMINI_API_KEY` (Secret Manager) is a user-approved workaround for Vertex Public Preview `HTTP 429` exhaustion that routes strictly DB-verified public corpus units through `generativelanguage.googleapis.com/v1beta/decisions`.

### Hybrid Retrieval Pipeline (`POST /api/v1/search` & `/api/v1/search/debug`)

1. **Query normalization & tax acronym expansion** (`crates/retrieval/src/query.rs`): expands whole-word French tax acronyms (CGI, LPF, CIBS, IR, IS, TVA, IFI, TFPB, TFNB, CFE, CVAE, BIC, BNC, BA, PFU, CSG, CRDS, CIR, BOFiP) while preserving original tokens.
2. **Filtered-first candidate retrieval** (temporal `facts_date` filter applied *before* top-`k` truncation):
   - Lexical FTS: SQLite FTS5 BM25 (`dev`) or PostgreSQL `to_tsvector('french', ...)` `ts_rank_cd` (`prod`).
   - Dense KNN: exact cosine (`dev`) or pgvector HNSW (`prod`), scoped strictly to the active `embedding_space`.
   - Sparse dot product over `chunk_sparse_term`, scoped strictly to the active `embedding_space`.
3. **Weighted Reciprocal Rank Fusion** (`k = 60`, `w_lexical = 1.0`, `w_dense = 1.0`, `w_sparse = 0.5`), preserving every input rank and raw score in `ScoreBreakdown`.
4. **Authority profiles** (`crates/retrieval/src/authority.rs`): distinguishes primary legislation (LEGI), conditional administrative doctrine (BOFiP — never unconditionally binding; LPF L. 80 A note), and CE/CAA/TA jurisprudence (JADE).
5. **Citation integrity** (`crates/retrieval/src/citation.rs`): half-open UTF-8 byte spans validated against immutable `display_text` and unit SHA-256 digests.
6. **Graceful fallback**: if no active space exists or the server started without `--model-dir`, `/api/v1/search` cleanly runs in `lexical_fts` mode and reports `retrieval_mode: "lexical_fts"` with diagnostics in `warnings`.

---

## Decider Framework, Safety & Answer Contract

- **No prose hallucination by default**: `POST /api/v1/chat` returns `mode: "evidence_pack_no_generator"`, `remote_synthesis_allowed: false`, validated source spans, and a mandatory 6-condition `EvidenceSufficiencyChecklist` (including `MISSING_FACTS_DATE` refusal when `facts_date` is omitted).
- **Text-only Jev subset**: `crates/decider` supports `Choice`, `Score`, and `Noul` only (explicitly rejects `Box` and non-finite/invalid probabilities). Hosted adapters accept only `PublicIngestDecisionRequest`.
- **Promotion gate CLI**: before enabling any local Jev-compatible model, evaluate a **human-adjudicated** held-out French legal JSONL file (`{"probability": 0.994, "correct": true}` per line; see [eval/README.md](eval/README.md)):

```bash
frenchadmin eval decider \
  --samples eval/decider-labels.jsonl \
  --threshold 0.95 \
  --out state/decider-gate-report.json
```

Exits `0` only if `precision >= 0.99`, one-sided 95% Wilson LCB `>= 0.97`, and 10-bin `ECE <= 0.05`.

---

## HTTP API (`/api/v1`), Embedded UI & MCP Server

### HTTP Endpoints

| Method & Path | Role | Description |
|---|---|---|
| `GET /` | public / `reader` | Embedded zero-CDN, keyboard-accessible 8-tab local UI (Search, Debug, Evidence-Pack Chat, Graph, Reader, Review Queue, Decisions, Corpus & Metrics). |
| `GET /healthz`, `GET /readyz` | public / `reader` | Liveness/readiness including backend name, schema version, integrity, fingerprint. *(Note: Cloud Run GFE intercepts `/healthz` with `404` on `*.run.app`; use `/readyz` or `/api/v1/auth/me`.)* |
| `GET /api/v1/auth/me` | `reader` | Returns authenticated identity (`authenticated`, `role`, `email`, `method`: `iap` / `bearer` / `local`, `backend`). |
| `GET /api/v1/corpora`, `GET /api/v1/health/corpus` | `reader` | Per-corpus counts, freshness, and corpus health report. |
| `POST /api/v1/search` | `reader` | Hybrid RRF or lexical search with `facts_date`, `retrieval_mode`, `embedding_space_id`, and exact byte citations. |
| `POST /api/v1/search/debug` | `reader` | Full `ScoreBreakdown` (lexical/dense/sparse ranks & scores, `fused_rrf`), `normalized_query`, `authority`, `warnings`, `query_retained: false`. |
| `POST /api/v1/chat` | `reader` | Local evidence-pack response + 6-condition sufficiency checklist + refusal codes. |
| `GET /api/v1/graph/neighborhood` | `reader` | Recursive CTE expansion (`entity_ids`, `max_depth` 1–4, `max_rows` 1–500, `relation_types`, `evidence_kind`, `facts_date`). |
| `GET /api/v1/documents/{corpus}/{source_id}` (+ `/versions`, `/diff`, `/backlinks`, `/citations`, `/bundle`) | `reader` | Full canonical document, timeline, diffs, backlinks, citations, bundle, optional `facts_date` temporal selection. |
| `GET /api/v1/lookup`, `POST /api/v1/audit-citations`, `POST /api/v1/audit-opposability`, `POST /api/v1/export` | `reader` | Citation lookup, ephemeral draft/opposability audit (never persisted), and evidence-pack export. |
| `GET/POST/DELETE /api/v1/watchlists*`, `GET/POST /api/v1/calculators*`, `GET /api/v1/calendar*`, `POST /api/v1/procedure/ics`, `GET/POST /api/v1/templates*`, `GET /api/v1/ext-corpora*` | `reader` (`reviewer` for watchlist writes) | Veille fiscale watchlists/Atom feed, CGI calculators, fiscal calendar/ICS, legal templates, and supplementary open-data corpora. |
| `GET/POST/PUT/DELETE /api/v1/dossiers*`, `/api/v1/notes*` | `reviewer` | Private client dossiers and cabinet notes (restricted to `Reviewer+` for all HTTP methods). |
| `GET /api/v1/reviews` | `reader` | List human review queue items (`state`, `limit`). |
| `POST /api/v1/reviews/{item_id}` | `reviewer` | Append immutable `review_event` (supports `Idempotency-Key` header). |
| `GET /api/v1/decisions/{id}` | `reader` | Inspect stored `public_ingest` decision record. |
| `POST /api/v1/decisions/public-ingest` | `reviewer` | Evaluate an immutable public-corpus decision via opt-in **Gemini Decision 2** (`gemini-decision-2`, sealed behind `PublicIngestDecisionRequest`, persisted as `public_ingest`). |
| `GET /metrics` | `admin` | Prometheus text exposition format metrics. |
| `POST /api/synthesize`, `POST /api/v1/synthesize` | — | **Permanently disabled** (`410 Gone`, `REMOTE_SYNTHESIS_DISABLED`). |

### Stdio MCP Server (JSON-RPC 2.0)

Run against either SQLite (`dev`) or PostgreSQL (`prod`):

```bash
frenchadmin mcp
```

Exposes 7 typed tools: `search_legal_sources`, `get_document`, `get_document_versions`, `get_graph_neighborhood`, `get_corpus_status`, `list_review_items`, `submit_review`.

### Legacy React SPA (`../web/frontend/`)

Left unmodified so the Python app continues to run in parallel. See [FRONTEND_DECISION.md](FRONTEND_DECISION.md) for the exact `/api/*` → `/api/v1/*` migration table and `SettingsModal.tsx` cleanup plan.

---

## CLI Reference

| Command | Purpose |
|---|---|
| `frenchadmin init` | Create/migrate schema v6 (SQLite or PostgreSQL) and artifact directory. |
| `frenchadmin db migrate \| check \| backup \| restore` | Schema management, health checks, and verified online SQLite backup/restore. |
| `frenchadmin config validate \| show` | Validate TOML config or print effective redacted config (TOML/JSON). |
| `frenchadmin fetch <source> --url <URL> --filename <NAME> [--out <DIR>] [--sha256 <HEX>]` | Download official Open Licence 2.0 delta archives from allowlisted HTTPS domains with SHA-256 verification. |
| `frenchadmin ingest --corpus <legi\|jade\|bofip> (--file \| --archive) ...` | Ingest single file or bounded archive with SHA-256/MD5 provenance and quarantine. |
| `frenchadmin sync --corpus <CORPUS> --archive <FILE> [--model-dir <DIR>] [--run-watch]` | Incremental pipeline: `ingest` → `crossref-index` → optional `embed` → watch diff. |
| `frenchadmin crossref --text "<TEXT>"` | Run the French legal lexer/AST on an ad-hoc text string. |
| `frenchadmin crossref-index [--incremental]` | Build LEGI catalog, emit official DILA/BOFiP edges, resolve prose mentions (A–E), enqueue ambiguous review items. `--incremental` uses a 15-min overlap window on PostgreSQL (with automatic full-scan fallback on resolver/catalog changes); SQLite warns and runs a full scan. |
| `frenchadmin graph --seeds <IDS> --depth <1..4> [--facts-date YYYY-MM-DD]` | Traverse relation graph neighborhoods. |
| `frenchadmin models verify --model <FILE> --tokenizer <FILE> [...]` | Offline SHA-256 verification of local ONNX model assets. |
| `frenchadmin embed [--embed-provider <onnx\|vertex>] [--model-dir <DIR>] [--vertex-project <ID>] [--space-id <ID>] [--batch-size N] [--max-chunks N] [--exclude-corpus <CORPUS>] [--eval-queries <FILE> --min-recall 0.80] [--activate] [--json]` | Resumable dense (and ONNX sparse) embedding into an isolated `embedding_space`; `--eval-queries` gates `--activate` and exits non-zero on failure. |
| `frenchadmin search "<QUERY>" [--limit N] [--facts-date YYYY-MM-DD] [--json]` | Search the local index. |
| `frenchadmin serve [--addr HOST:PORT] [--allow-remote] [--embed-provider <onnx\|vertex>] [--model-dir <DIR>] [--vertex-project <ID>] [--space-id ID]` | Start HTTP `/api/v1` API, IAP/Bearer auth, embedded UI, and Prometheus `/metrics`. |
| `frenchadmin mcp` | Run local stdio MCP JSON-RPC 2.0 server. |
| `frenchadmin subset build \| verify \| diff` | Build, strictly verify, or diff deterministic corpus subsets. |
| `frenchadmin eval capture \| parity \| decider` | Capture Rust parity output, diff Python vs Rust captures, or evaluate decider JSONL labels against v1 floors. |
| `frenchadmin status [--json]` / `frenchadmin doctor [--json]` | Inspect DB counts, fingerprint, schema version, quarantine, FTS, and privacy posture. |

---

## Testing, Parity Harness & CI

### Full Test Suite

```bash
# Format, clippy (all targets, warnings denied), and all workspace tests (minus local ONNX model test)
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --exclude frenchadmin-embed-onnx

# Live BGE-M3 ONNX INT8 golden parity test (requires cached model)
cargo test -p frenchadmin-embed-onnx --test golden_parity

# Live PostgreSQL + pgvector conformance test
FRENCHADMIN_TEST_PG_URL="postgres://frenchadmin:frenchadmin@127.0.0.1:5432/frenchadmin" \
  cargo test -p frenchadmin-store-postgres --test conformance
```

### Python ↔ Rust Parser Parity Gate

System `python3` (with `langchain_text_splitters`) runs the Python oracle against the 6 pinned golden fixtures:

```bash
python3 parity/python_capture.py --manifest parity/manifest.toml --out state/py-capture.json
./target/release/frenchadmin eval capture --manifest parity/manifest.toml --out state/rs-capture.json
./target/release/frenchadmin eval parity \
  --manifest parity/manifest.toml \
  --python-run state/py-capture.json \
  --rust-run state/rs-capture.json \
  --out state/parity-report.json
```

All 11 narrow intentional differences in [parity/expected-changes.toml](parity/expected-changes.toml) (e.g., SHA-256 chunk identity, JADE body loss fix, BOFiP HTML/relation fixes) are human-signed. Last verified result: `302 checks · exact=156 · expected_change=90 · regression=0 · uncomparable=0 · missing_input=56 · unclassified=0 · gate: passed=true promotion_ready=true`.

### GitHub Actions CI

[rust-ci.yml](.github/workflows/rust-ci.yml) runs `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, workspace tests, live `pgvector/pgvector:pg17` conformance test, and CLI build on every PR/push.

---

## Verified Pilot Benchmarks

Measured 2026-12-25 in `--release` mode against live official open-data deltas (full logs in [CUTOVER_PLAN.md](CUTOVER_PLAN.md)):

| Workload | Source / Size | Result | Wall Time | Peak RSS |
|---|---|---|---|---|
| **LEGI ingest** | `LEGI_20261224-221423.tar.gz` (7.0 MB, 15,309 entries / 6,440 XMLs) | 3,975 articles, 6,431 chunks, 2,465 non-article `LEGISCTA`/`LEGITEXT` quarantined, **0 article failures** | **60.93 s** (65.2 docs/s, 105.5 chunks/s) | 552 MB |
| **JADE ingest** | `JADE_20261224-221423.tar.gz` (249 KB) | 71 decisions, 496 chunks, **0 failures** | **5.63 s** (12.6 docs/s) | 24.6 MB |
| **BOFiP ingest** | `bofip_flux_live_20261203_20261209.tgz` (23.5 KB) | 2 document pairs, 20 chunks, **0 failures** | **1.33 s** | 18.5 MB |
| **`crossref-index`** (batched TX) | 4,048 docs / 3,951 LEGI catalog entries | 127,431 metadata edges, 25,656 mentions (4,489 resolved: `A=3490`, `B=33`, `C=24`, `rel=871`, `range=71`; 899 ambiguous; 1,202 external), 4,545 mention edges | **44.91 s** | 340 MB |
| **Storage footprint** | Above 3-corpus pilot | SQLite DB `205 MB` · Artifact store `89 MB` · Total `305 MB` | — | — |
| **PG 18.4 backup drill** | `scripts/pg_backup_drill.sh` | Dump `214,647 B`, identical restore counts (`docs=7,vers=7,units=8,chunks=34,vecs=14,edges=22,mentions=92`) | — | — |

> For context, the historical Python baseline (`../data/perf_reports/process_legi_legi_20260428_185600.json`) ran at `1.19 docs/s` (including embedding + graph upsert).

---

## Operations, Backup, Rollback & Troubleshooting

- **`ingest.require_checksum: production requires source SHA-256 checksums`**: expected in `prod`. Pass `--sha256 "$(sha256sum file | awk '{print $1}')"`.
- **Archive fails due to quarantined members**: DILA LEGI deltas contain `LEGISCTA`/`LEGITEXT` XMLs without `META_COMMUN/ID`. Pass `--allow-partial` (or set `ingest.allow_partial_generation = true` in `dev`). Inspect failures with `sqlite3 state/frenchadmin.sqlite3 "SELECT error_code, COUNT(*) FROM quarantine_member GROUP BY 1;"`.
- **Hybrid search falls back to `lexical_fts`**: check `warnings` in `POST /api/v1/search/debug`. Common causes: no space is marked `active` (re-run `frenchadmin embed --activate`), server started without `--model-dir`, or `--space-id` does not match the active space in DB.
- **Schema version mismatch**: run `frenchadmin db migrate` (or `frenchadmin init` for a fresh DB).
- **PostgreSQL rollback**: restore the verified `pg_dump -Fc` backup created before cutover via `pg_restore`, or switch traffic back to the untouched Python service (`../`).
- **Large historical LEGI dump**: ensure ≥ 25–40 GB free disk space before ingesting the full DILA archive (compressed archive + content-addressed artifacts + canonical DB + HNSW index + backup).

---

## GCP Production Deployment & Access

FrenchAdmin (Rust, schema **v6**, `profile = "prod"`, hybrid **BGE-M3 ONNX INT8**) is deployed on Google Cloud Platform in project **`crmhotep-482020`**, region **`us-west1`**. All resources use the `frenchadmin-*` namespace and leave existing `ohada-pg`, `ohada-api`, and `xfactur` resources untouched. See [GCP.md](GCP.md) for the full runbook and rollout log.

> **Data-residency notice:** Deployed in `us-west1` (Oregon, USA). Before storing real GDPR-regulated French client *dossiers* or *notes cabinet*, consider migrating the Cloud Run service, Cloud SQL instance, and GCS bucket to an EU region (`europe-west9` Paris or `europe-west1` Belgium).

### Live Endpoints & Resources

| Component | Name / URL | Details |
|---|---|---|
| **API URL (custom domain)** | `https://app.legitaxe.com` | Cloud Run domain mapping (`CNAME ghs.googlehosted.com.`, Cloudflare DNS-only) + Google Trust Services TLS (`WR3`) + direct Cloud Run **IAP Google Auth** (`HTTP/2 302` → Google SSO) |
| **API URL (Cloud Run)** | `https://frenchadmin-api-349772428000.us-west1.run.app` | Managed HTTPS / TLS 1.3 + direct Cloud Run **IAP Google Auth** (`allUsers` removed; IAP verifies Google SSO and app verifies `ES256` JWT + email allowlist; Bearer RBAC still supported in-app) |
| **API URL (alt)** | `https://frenchadmin-api-hsultfyvsq-uw.a.run.app` | Auto-generated regional Cloud Run alias |
| **Cloud Run Service** | `frenchadmin-api` | **LégiTaxe React 19 UI** at `/app/web/dist` (`/legacy` fallback with full CSP/security headers); `2 vCPU` / `4 GiB`, Gen2, `minScale=0`, `maxScale=3`, Cloud SQL Auth Proxy v2 sidecar (`127.0.0.1:5432`, `--enable-builtin-metrics=false`), `FRENCHADMIN_EMBED_PROVIDER=vertex`, `FRENCHADMIN_DECIDER_PROVIDER=gemini-decision-2` (+ `GEMINI_API_KEY` secret + full-SHA256 `DecisionCacheKey` + `apply_thresholds`), `/models` mount removed, TCP `startupProbe` on `8080`, `iap-enabled: true` |
| **Cloud Run Jobs** | `frenchadmin-init`, `frenchadmin-ingest`, `frenchadmin-embed` | Schema **v6** + `pgvector`; populated with **`110,399`** core docs / **`397,258`+** chunks (**`43,011`** tax LEGI across all 7 tax codes, **`6,377`** BOFiP stock, **`61,011`** tax JADE) + **`1,550`** supplementary docs (`1,321` `rep_min`, `229` `convention_fiscale`), **`1,239,202`** edges, **`1,434,538`** mentions (**`602,913`** resolved = **`42.0%`**), **`218,142`** review items, and **`397,876`** active Vertex AI `1024`-dim vectors (`frenchadmin-embed-4j546`, `300,509` JADE chunks backfilled in `52m27s` at `95.5 chunks/s` avg with `--batch-size=16 --concurrency=16`) |
| **Automation & Alerts** | `frenchadmin-daily-sync` + 4 alert policies | Cloud Scheduler `30 4 * * *` `Europe/Paris` (`AUTO_DISCOVER=1`, `TAX_ONLY=1`, `RUN_CROSSREF=1`, `CROSSREF_INCREMENTAL=1`, `RUN_EMBED=1`, `FRENCHADMIN_EMBED_EXCLUDE_CORPORA` removed — all new LEGI/BOFiP/JADE chunks embedded automatically); Cloud Monitoring email alerts (`5xx`, SQL CPU > 80%, SQL Disk > 80%, sync job failure) |
| **Cloud SQL** | `frenchadmin-pg` (`crmhotep-482020:us-west1:frenchadmin-pg`) | `POSTGRES_17`, `enterprise`, `us-west1-b`, **`db-custom-2-8192`** (`2 vCPU / 8 GiB RAM`), **`30 GB` SSD** auto-increase, `maintenance_work_mem=1048576` (`1 GiB`), `max_parallel_maintenance_workers=2`, PITR + 7 daily backups, `0` public authorized networks |
| **Artifact Registry** | `us-west1-docker.pkg.dev/crmhotep-482020/frenchadmin/frenchadmin` | Current API tag: `:a73d147` (`:latest`, `node:24-slim` + `rust:1.94-trixie` → `debian:trixie-slim`, non-root UID `10001`; jobs on `:1a22018`) |
| **GCS Bucket** | `gs://crmhotep-482020-frenchadmin-data` | Versioned, uniform access, public access prevention; fallback local ONNX weights at `models/bge-m3-onnx-int8/` (`559.85 MiB`) |
| **Service Account** | `frenchadmin-run@crmhotep-482020.iam.gserviceaccount.com` | `roles/cloudsql.client`, `roles/secretmanager.secretAccessor`, `roles/aiplatform.user`, bucket `roles/storage.objectAdmin` |
| **Secrets** | Secret Manager (`crmhotep-482020`) | `frenchadmin-pg-password`, `frenchadmin-pg-url`, `frenchadmin-token-reader`, `frenchadmin-token-reviewer`, `frenchadmin-token-admin`, `GEMINI_API_KEY` |

### Live Corpus & Status Numbers (`frenchadmin-pg`)

| Metric | Live Value | Notes |
|---|---|---|
| **LEGI (7 French tax codes)** | **`43,011`** docs / **`64,629`** chunks | CGI, CGI Annexes I–IV, LPF, CIBS (`43,165` versions, `43,162` units, `skipped_non_tax: 0`) |
| **BOFiP-Impôts (active stock)** | **`6,377`** docs / **`30,494`** chunks | Full active DGFiP doctrine (`bofip_stock_live_20261216.tgz`, `6,378` versions, `6,328` units) |
| **JADE (tax jurisprudence)** | **`61,011`** docs / **`302,135`** chunks | Full `<SCT ...>19-` tax decisions (`jade_tax_global_20261108.tar.gz`, `61,014` versions, `71,124` units, `0` quarantined; **100% vectorized** via `frenchadmin-embed-4j546`) |
| **Total Corpus** | **`110,399`** docs / **`397,258`+** chunks & FTS rows | `110,557` versions, `120,614` units, `116,919` artifacts, schema **v6**, `integrity: "ok"`, **`db-custom-2-8192`** (`30 GB` SSD auto-increase) |
| **Active Embeddings** | **`397,876`** active vectors (`state: active`) | `vertex-gemini-embedding-001-1024` (`1024`-dim L2-normalized, **`100%`** of LEGI + BOFiP + JADE; `unembedded_remaining: false`, `FRENCHADMIN_EMBED_EXCLUDE_CORPORA` removed) |
| **Supplementary Corpora** | **`1,550`** docs (`1,321` `rep_min` + `229` `convention_fiscale`) | Official AN 16e+17e tax RM (all `1,321` `opposable_l80a`) + DGFiP BOFiP `INT-CVB` bilateral treaties (`judilibre_cass` awaits `PISTE_API_KEY`) |
| **Cross-Reference Graph** | **`1,434,538`** mentions / **`1,239,202`** edges | **`602,913`** resolved (**`42.0%`**), `218,142` ambiguous (`review_items`), `130,291` external, `483,192` unresolved (`523,331` metadata + `624,438` mention edges from the full 110k-doc pass; `91,433` retained from earlier runs via `ON CONFLICT DO NOTHING`); incremental daily `crossref-index --incremental` (15-min overlap window, `last_crossref_meta` fallback) |
| **Retrieval Smoke Eval (`n=10`)** | **`10/10` (`1.00`)** Recall@10 / **`0.833`** MRR@10 | Full 110k-doc DB `hybrid_rrf` (`bofip: 9/10`, `jade: 7/10`, `legi: 3/10`; `lexical_fts`: `9/10` / `0.783`, non-lawyer-signed); `jade_fts` p50 `1.41s`, `hnsw_dense` p50 `2.45s` over transatlantic proxy |
| **Backup Drill (`6.5 GB` DB)** | **`1.2 GB`** (`pg_dump -Fc`, **`113`** TOC entries) | Verified `861s`, SHA-256 `65444e0d3440dce965ca9b990f72dcb7a5c781c712dbe5c109882852f688d830` |
| **Decider Silver Eval (`n=99`)** | **`99/99` (`100%`)**, `approved: true` | `gemini-decision-2` (`wilson_lower_95: 0.9729`, `ece: 0.0253`, `349 ms` avg, `0` output tokens; `agent_silver_eval`) |
| **Repository & CI** | **`PUBLIC`** (`yawo/taxfrance-rust`) | `Rust CI` passing green (`230` tests + live `pgvector:pg17` conformance); kept public |

### How to Access the API

On Cloud Run, **Identity-Aware Proxy (IAP)** gates the edge (`allUsers` invoker removed; unauthenticated requests receive `302` to Google OAuth). Inside `frenchadmin`, requests are authenticated via verified `x-goog-iap-jwt-assertion` (`ES256`) **or** `Authorization: Bearer <token>` (Bearer takes precedence when present, for local/direct API coexistence). Retrieve role-scoped Bearer tokens from Secret Manager on demand (never commit or paste plaintext tokens into logs):

```bash
export FA_URL="https://app.legitaxe.com"

READER_TOKEN="$(gcloud secrets versions access latest --secret=frenchadmin-token-reader --project=crmhotep-482020)"
REVIEWER_TOKEN="$(gcloud secrets versions access latest --secret=frenchadmin-token-reviewer --project=crmhotep-482020)"
ADMIN_TOKEN="$(gcloud secrets versions access latest --secret=frenchadmin-token-admin --project=crmhotep-482020)"
```

| Role Secret | Permitted Endpoints |
|---|---|
| `frenchadmin-token-reader` | `GET /readyz`, `GET /`, `GET /api/v1/corpora`, `GET /api/v1/health/corpus`, `POST /api/v1/search`, `POST /api/v1/search/debug`, `POST /api/v1/chat`, `GET /api/v1/documents/...`, `GET /api/v1/graph/neighborhood`, `GET /api/v1/reviews`, calculators/templates/audit endpoints (`403` on `/api/v1/dossiers`, `/api/v1/notes`, `/metrics`) |
| `frenchadmin-token-reviewer` | All `reader` permissions + **all methods** (`GET`/`POST`/`PUT`/`DELETE`) on `/api/v1/dossiers` and `/api/v1/notes` + `POST /api/v1/reviews/{item_id}` + watchlist writes |
| `frenchadmin-token-admin` | All `reviewer` permissions + `GET /metrics` |

Quick `curl` verification commands:

```bash
# Readiness & schema check (use /readyz — Google Front End intercepts /healthz on *.run.app with 404)
curl -sS -H "Authorization: Bearer $ADMIN_TOKEN" "$FA_URL/readyz" | jq

# Search (live hybrid_rrf using active Vertex AI space vertex-gemini-embedding-001-1024)
curl -sS -X POST "$FA_URL/api/v1/search" \
  -H "Authorization: Bearer $READER_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"query":"taxe foncière","facts_date":"2025-06-01","limit":5}' | jq

# Corpus health & freshness
curl -sS -H "Authorization: Bearer $READER_TOKEN" "$FA_URL/api/v1/health/corpus" | jq

# Private client dossiers (Reviewer+ required; Reader receives 403)
curl -sS -H "Authorization: Bearer $REVIEWER_TOKEN" "$FA_URL/api/v1/dossiers" | jq

# Confirm remote synthesis stays permanently disabled (410 Gone)
curl -sS -o /dev/null -w "%{http_code}\n" -X POST "$FA_URL/api/v1/synthesize" \
  -H "Authorization: Bearer $READER_TOKEN" -H "Content-Type: application/json" -d '{}'

# Prometheus metrics (Admin only)
curl -sS -H "Authorization: Bearer $ADMIN_TOKEN" "$FA_URL/metrics" | head -n 30

# Clean up shell variables when finished
unset READER_TOKEN REVIEWER_TOKEN ADMIN_TOKEN
```

### How to Access the Embedded Web UI

Direct Cloud Run **Identity-Aware Proxy (IAP)** protects `https://app.legitaxe.com/` (and `https://frenchadmin-api-349772428000.us-west1.run.app/`):

1. **Browser Google SSO (default):** Open `$FA_URL/` in a browser and sign in with an allowlisted Google account (`roles/iap.httpsResourceAccessor` + `FRENCHADMIN_IAP_{ADMINS,REVIEWERS,READERS}`). After redirect, the embedded UI calls `GET /api/v1/auth/me` and displays `Google SSO : <email> (<role>)` with no Bearer token pasting needed.
2. **Manage allowlists:** Re-run [deploy/enable_iap.sh](deploy/enable_iap.sh) with updated `--admins`, `--reviewers`, and `--readers` lists (uses `^;^` env var delimiter so comma-separated emails are preserved).
3. **Note for CLI `curl`:** Unauthenticated requests are intercepted by the IAP edge (`302` to `accounts.google.com`). When testing with Bearer tokens directly, note that `allUsers` invoker has been removed in favor of IAP.

> **Important Cloud Run quirk:** Google Front End reserves paths ending in `/healthz` on `*.run.app` URLs and returns `404`. Always use `GET /readyz` or `GET /api/v1/auth/me` for health verification on the default Cloud Run URL.

### Direct PostgreSQL Access (Admin / Debugging Only)

`frenchadmin-pg` has **zero** public authorized networks — never open `0.0.0.0/0`. Connect locally via Cloud SQL Auth Proxy:

```bash
# Terminal 1: start local IAM-authenticated tunnel on 127.0.0.1:5433
cloud-sql-proxy --port=5433 crmhotep-482020:us-west1:frenchadmin-pg

# Terminal 2: connect using Secret Manager password
PGPASSWORD="$(gcloud secrets versions access latest --secret=frenchadmin-pg-password --project=crmhotep-482020)" \
  psql "postgres://frenchadmin@127.0.0.1:5433/frenchadmin?sslmode=disable"
```

### Rebuild, Redeploy, Logs & Rollback

```bash
# 1. Build & push via global Cloud Build pool (E2_HIGHCPU_8; ~3m48s)
#    Note: do not pass --region=us-west1 (hits regional E2_HIGHCPU_8 quota).
TAG="$(git rev-parse --short HEAD)"
gcloud builds submit . \
  --project=crmhotep-482020 \
  --config=cloudbuild.yaml \
  --substitutions="_REGION=us-west1,_REPO=frenchadmin,_TAG=${TAG}"

# 2. Update the live service image WITHOUT wiping IAP settings or FRENCHADMIN_IAP_* env vars
#    (If using `gcloud run services replace deploy/service.yaml`, re-run ./deploy/enable_iap.sh afterwards.)
gcloud run services update frenchadmin-api \
  --image="us-west1-docker.pkg.dev/crmhotep-482020/frenchadmin/frenchadmin:${TAG}" \
  --project=crmhotep-482020 --region=us-west1

# 3. Tail runtime logs
gcloud logging read \
  'resource.type="cloud_run_revision" AND resource.labels.service_name="frenchadmin-api"' \
  --project=crmhotep-482020 --limit=40 --order=desc \
  --format='value(timestamp,labels.container_name,textPayload)'

# 4. Instant rollback to a previous revision (current active: frenchadmin-api-00012-fj6)
gcloud run revisions list --service=frenchadmin-api --project=crmhotep-482020 --region=us-west1
gcloud run services update-traffic frenchadmin-api \
  --to-revisions=<PREV_REVISION>=100 --project=crmhotep-482020 --region=us-west1
```

### Remaining Operational Follow-Ups

- **Unfiltered historical DILA dumps:** Tax-filtered LEGI (`43,011` docs), BOFiP (`6,377` docs), and JADE (`61,011` docs) are all ingested and **100% vectorized** (`397,876` active vectors) on `db-custom-2-8192` (`8 GiB RAM`, `30 GB` SSD); only *unfiltered non-tax* historical `Freemium_legi_global` (`1.26 GB`) and `Freemium_jade_global` (`1.32 GB`) archives would require further scaling.
- **EU residency (optional):** run [deploy/migrate_region.sh](deploy/migrate_region.sh) `--target-region europe-west9` (Paris; `dry-run` default) before storing real GDPR-regulated client dossiers.
- **GitHub CI & decider calibration:** `yawo/taxfrance-rust` is **`PUBLIC`** with free GitHub Actions (`Rust CI` passing green). Live `gemini-decision-2` silver eval (`eval/decider-silver-*`, `n=99` real corpus excerpts, **`agent_silver_eval`**, NOT lawyer-adjudicated ground truth) scored `99/99` (`approved: true`, `wilson_lower_95: 0.9729`, `ece: 0.0253`, owner review deferred).
- **Retrieval smoke eval (`eval/retrieval-queries.json`, `n=10`, non-lawyer-signed):** Full 7-tax-code LEGI + BOFiP stock (**`49,522` docs / `95,974` chunks**): **`hybrid_rrf`** hit **`Recall@10 = 10/10 (1.00)` / `MRR@10 = 0.933`** (`legi_in_top10: 5/10`, `bofip_in_top10: 9/10`; rescued `q7` to rank #1), vs `lexical_fts` `9/10 (0.90)` / `MRR@10 = 0.850`. (Earlier 10.5k-doc BOFiP-stock smoke eval: `hybrid_rrf` `10/10` / `1.000`; pre-BOFiP baseline: `5/10` / `0.375`.)
- **JADE tax corpus policy:** `downloads/jade_tax_global_20261108.tar.gz` (`133.4 MB`, `60,877` `<SCT ...>19-` tax decisions) is **100% vectorized** (`frenchadmin-embed-4j546`, `300,509` chunks backfilled in `52m27s` at `95.5 chunks/s` avg with `--batch-size=16 --concurrency=16`) on `db-custom-2-8192` (`2 vCPU / 8 GiB RAM`, `30 GB` SSD). `FRENCHADMIN_EMBED_EXCLUDE_CORPORA` has been removed so daily sync embeds new JADE decisions automatically.

### Verified Rollout Gotchas (Fixed in Repo Files)

- `ort_sys 2.0.0-rc.15` requires `GLIBC_2.39` and `GLIBCXX_3.4.31`; [Dockerfile](Dockerfile) uses `rust:1.94-trixie` → `debian:trixie-slim` (Bookworm failed at link time).
- Cloud Run does not support TCP `livenessProbe`; [deploy/service.yaml](deploy/service.yaml) uses TCP `startupProbe` on `8080`.
- Cloud Run sidecar probes hit the container interface rather than `127.0.0.1`; `cloud-sql-proxy` stays bound to `127.0.0.1:5432` for PostgreSQL while exposing `--health-check --http-address=0.0.0.0 --http-port=9090` (`httpGet /readiness`).
- Direct Cloud Run IAP uses **`ES256`** JWTs (`iss: https://cloud.google.com/iap`, `aud: /projects/<NUM>/locations/<REGION>/services/<SERVICE>`) and `gcloud --update-env-vars` must use the **`^;^`** delimiter (never `,` or `@`) so comma-separated email lists stay intact.
- Google Front End reserves paths ending in `/healthz` on `*.run.app` (`404`); the UI calls `/api/v1/auth/me` and ops checks use `/readyz`.
- For routine Cloud Run image rollouts, prefer `gcloud run services update --image=...` so live IAP annotations and `FRENCHADMIN_IAP_*` env vars are preserved.
- Local CPU `BgeM3OnnxEmbedder` runs `batch=1` sequentially (`~0.58 chunks/s`, ~3.5h for 7,385 chunks on `4 vCPU`); opt-in Vertex AI `gemini-embedding-001` (`vertex-gemini-embedding-001-1024`) embedded all `7,385` chunks in **`479s`** on `1 vCPU / 1 GiB`.
- [scripts/docker-entrypoint.sh](scripts/docker-entrypoint.sh) renders a transient `0600 /tmp/prod.toml` from `FRENCHADMIN_POSTGRES_URL` (no secrets baked into images or Git) and passes `--addr "0.0.0.0:${PORT:-8080}"`.

---

## Documentation & Spec Index

### Project & Cutover Docs
- [GCP.md](GCP.md) — Live GCP Cloud Run + Cloud SQL PG17 deployment record, access, runbook & rollout fixes
- [CUTOVER_PLAN.md](CUTOVER_PLAN.md) — 7-step cutover tracker, verified metrics & remaining human/disk-gated items
- [FRONTEND_DECISION.md](FRONTEND_DECISION.md) — Embedded UI vs legacy React SPA decision, RBAC & TLS 1.3 requirements
- [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) — Apache-2.0, Etalab Open Licence 2.0 attribution & model/crate licenses
- [eval/README.md](eval/README.md) — Decider held-out JSONL schema, v1 promotion floors & FP32/INT8 note
- [coding-sessions/M0.md](coding-sessions/M0.md), [M2.md](coding-sessions/M2.md), [M3-M6.md](coding-sessions/M3-M6.md) — Milestone implementation logs

### Architecture & Module Specifications
1. [Executive summary](EXECUTIVE-SUMMARY.md)
2. [Phase 0 — Code audit](00-audit.md)
3. [Phase 1 — Corpus and domain model](01-domain.md)
4. [Phase 2 — Architecture](02-architecture.md)
5. [Phase 3 — Subset strategy](03-subset.md)
6. [Phase 4 — Detailed module specs](04-specs/README.md) (`ingestion`, `corpus-storage`, `parser-chunker`, `cross-reference`, `embedding-index`, `decider`, `decision-points`, `parity-evaluation`, `api-mcp`)
7. [Phase 5 — Retrieval and chat](05-retrieval.md)
8. [Phase 6 — Frontend and interfaces](06-frontend.md)
9. [Phase 7 — Quality, operations, delivery](07-ops.md)
10. [Phase 8 — Roadmap](08-roadmap.md)
