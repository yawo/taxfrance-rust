# Deploying FrenchAdmin (Rust) on Google Cloud Platform

This document is the deployment plan, architecture spec, and execution runbook for deploying the FrenchAdmin Rust runtime (`crates/cli` → `frenchadmin` binary, schema **v6**, `profile = "prod"`) to **Google Cloud Platform (GCP)**.

> **Status:** **DEPLOYED, FULLY VECTORIZED (`397,876` active vectors = 100% LEGI + BOFiP + JADE), SCHEDULED & MONITORED** in project `crmhotep-482020`, region `us-west1` (existing `ohada-pg`, `ohada-api`, and `xfactur` untouched). Runs **LégiTaxe React 19 UI** at **`https://app.legitaxe.com`** (Cloud Run **IAP Google Auth**, `/legacy` fallback with full CSP/security headers), **Vertex AI `gemini-embedding-001`** (`1024`-dim, `frenchadmin-embed-4j546` backfilled `300,509` JADE chunks in `52m27s` at `95.5 chunks/s` avg), hardened **Gemini Decision 2**, incremental transactional `UNNEST` `crossref-index` (`110,399` core docs + `1,550` supplementary docs), **`db-custom-2-8192`** (`2 vCPU / 8 GiB RAM`, `30 GB` SSD, pre-upgrade backup `03f5086e-6956-454f-961d-59fd00000033`), daily Cloud Scheduler sync, and 4 Cloud Monitoring alerts. See [Section 12](#12-live-deployment-record-2026-12-25) for full evidence.

> [!WARNING]
> **Data-residency note:** Deployed to `us-west1` (Oregon, USA) per user selection. For real French client *dossiers* or *notes cabinet* subject to GDPR, consider migrating the service, Cloud SQL instance, and GCS bucket to an EU region (`europe-west9` Paris or `europe-west1` Belgium).

---

## 1. Existing Environment Audit (Read-Only Snapshot)

Observed locally via `gcloud` (`596.0.2`) and binary inspection on `2026-12-25`:

| Item | Finding |
|---|---|
| Active `gcloud` account | `thepastorsun@gmail.com` (also credentialed: `zwajapp@gmail.com`) |
| Open billing account | `01C97C-0996FE-BF0B19` (`yawokpotufe`, `OPEN: True`) |
| Active default project | `crmhotep-482020` (`europe-west1` empty; `us-west1` hosts existing `ohada-api`, `xfactur`, and Cloud SQL `ohada-pg`) |
| Other GCP projects | `crmhotep`, `gen-lang-client-0727871428`, `project-895e3b2d-ca73-4463-b84`, `project-ed12ac6f-7571-4d59-b3a` |
| Existing `ohada-pg` DB | `POSTGRES_17`, `db-f1-micro`, `us-west1-a`, public IP only — **do not reuse** (wrong region for French tax data, shared with OHADA, under-sized for HNSW + French GIN) |
| Release binary | `target/release/frenchadmin` (`47.6 MB`), links only `libstdc++.so.6`, `libgcc_s.so.1`, `libm.so.6`, `libc.so.6` (`ort` is statically linked — no external `libonnxruntime.so` needed) |
| Local BGE-M3 ONNX model | Not currently cached in `$HOME/.cache/huggingface` on this machine (~560 MB when fetched: `model_quantized.onnx` + `tokenizer.json`) |
| Local Docker | `28.2.2` available |
| Local disk | `/dev/sdb6` at `87%` (`24 GB` free) — prefer **Cloud Build** for container builds |
| Repo deploy files | Initially none; now self-contained in this standalone repo (`Dockerfile`, `.dockerignore`, `cloudbuild.yaml`, `scripts/docker-entrypoint.sh`, `deploy/*`). |

---

## 2. Codebase Findings That Shape the GCP Deployment

Every point below was verified directly against the current repository source:

1. **PostgreSQL driver (`crates/store-postgres/src/lib.rs`)**:
   - Uses `tokio_postgres::connect(database_url, NoTls)` with a single `Arc<Client>` (no TLS, no connection pool, no automatic reconnect on DB maintenance restart).
   - **Implication:** On Cloud SQL, always connect through the **Cloud SQL Auth Proxy** sidecar on `127.0.0.1:5432` (proxy handles mTLS + IAM encryption; `NoTls` stays strictly on container loopback).
   - **Optional hardening (recommended before heavy multi-user traffic):** add a small `deadpool-postgres` / reconnect wrapper or `tokio-postgres-rustls` if Cloud SQL maintenance restarts shouldn't trigger container restart/recovery.
2. **Auth middleware (`crates/server/src/lib.rs`)**:
   - When `auth_token` or RBAC (`FRENCHADMIN_TOKEN_READER` / `REVIEWER` / `ADMIN`) is enabled, **every** route — including `GET /healthz`, `GET /readyz`, and `GET /` — requires `Authorization: Bearer <token>`.
   - Existing test `crates/server/tests/v1_mcp.rs:321` explicitly asserts `GET /healthz` returns `401 Unauthorized` without a token.
   - **Implication:** Keep `require_auth` strict and configure Cloud Run startup/liveness probes as **TCP probes** (`tcpSocket` on port `8080`), **not** unauthenticated HTTP probes.
   - Note: the embedded UI (`crates/server/src/static/index.html`) already supports pasting a Bearer token into `#auth-token-input` (`sessionStorage` only). If users should open the UI directly in a browser without Cloud Run IAM/IAP, either front it with IAP/Caddy or explicitly decide to exempt `GET /` (empty static HTML shell containing zero corpus or private data) and update the auth test/doc.
3. **CLI port & config handling (`crates/cli/src/main.rs`, `crates/config/src/lib.rs`)**:
   - `frenchadmin serve` accepts `--addr HOST:PORT`, **not** a `PORT` env var. Container entrypoint passes `--addr "0.0.0.0:${PORT:-8080}"`.
   - `AppConfig` requires literal `storage.postgres_url` inside TOML (no `${VAR}` expansion yet). Container entrypoint renders a `0600 /tmp/prod.toml` at startup from `FRENCHADMIN_POSTGRES_URL` (injected via Secret Manager) so no credentials ever touch Git, Docker layers, or logs.
   - `profile = "prod"` enforces `ingest.require_checksum = true`, forbids `sqlite_path`, requires `privacy.auth_token_env` and `privacy.tls_terminated_by_proxy = true` when `--allow-remote` is set, and requires `feed_manifest_sha256` on any `[sources.<name>]` table.
4. **Artifact storage (`storage.artifact_dir`)**:
   - Top-level source archives use `fsync` (`stage_reader`) + `persist_noclobber`; extracted members use buffered staging.
   - On stateless Cloud Run, `/tmp` is ephemeral RAM-backed storage. Mount a **GCS bucket** for durable source archives and backup dumps, and either run ingest/sync jobs with a durable staging dir (GCS bucket) or use a persistent SSD (Option B) for multi-GB historical DILA dumps.
5. **Runtime binaries needed inside the container**:
   - `frenchadmin` (`47.6 MB`), `ca-certificates` (HTTPS fetches), `curl` (used by `frenchadmin fetch`), `libstdc++6` (ONNX Runtime C++ runtime).
   - No Python, no Node, no CDN assets, no `libonnxruntime.so`.
6. **Hard privacy invariants (unchanged on GCP)**:
   - `POST /api/synthesize` and `POST /api/v1/synthesize` remain permanently `410 Gone`.
   - `hosted_generation_enabled = false`, `retain_user_queries = false`.
   - Private `cabinet_note` and `dossier` / `dossier_item` tables require `Role::Reviewer+` for **all** HTTP methods (`GET`/`POST`/`PUT`/`DELETE`).
   - Draft text posted to `POST /api/v1/audit-citations` is ephemeral (256 KiB cap, never persisted).
   - Public MCP (`frenchadmin mcp`) excludes private notes and dossiers.

---

## 3. Architecture Options (EU Data Residency)

Both options deploy in an **EU region** (`europe-west9` Paris — closest to French users/DILA, or `europe-west1` Belgium — slightly broader service tiers and historically lower pricing for some SKUs).

### Option A — Managed Serverless: Cloud Run + Cloud SQL `pgvector` *(Recommended for API & low ops)*

```mermaid
flowchart LR
  User["Browser / Cabinet Client<br/>(TLS 1.3)"] --> CR["Cloud Run Service<br/>frenchadmin-api (port 8080)<br/>+ Cloud SQL Auth Proxy sidecar"]
  CR -->|"127.0.0.1:5432 (loopback)"| SQL["Cloud SQL PostgreSQL 17<br/>(pgvector + French GIN + HNSW)<br/>schema v6"]
  CR -.->|"Secrets (env)"| SM["Secret Manager<br/>PG URL + RBAC Tokens"]
  CR -.->|"Optional read-only<br/>GCS FUSE mount"| GCS_M["GCS Bucket<br/>models/ (BGE-M3 ONNX INT8)"]
  Sched["Cloud Scheduler<br/>(daily cron)"] --> Job["Cloud Run Job<br/>frenchadmin-sync<br/>(fetch -> ingest -> crossref -> embed)"]
  Job --> SQL
  Job --> GCS_A["GCS Bucket<br/>artifacts/ & backups/"]
  CB["Cloud Build"] --> AR["Artifact Registry<br/>frenchadmin:<sha>"] --> CR & Job
```

- **Pros:** Managed HTTPS/TLS 1.3, zero OS patching, automatic scale-to-zero when idle (with `min-instances=0`), native Secret Manager & IAM, clean separation between serving API and batch ingest jobs.
- **Cons:** Fixed monthly floor from Cloud SQL (always-on unless stopped on schedule); cold start (~1–2 s lexical FTS, longer if loading 560 MB ONNX from GCS FUSE — use `min-instances=1` if hybrid latency matters); Cloud SQL `NoTls` requires Auth Proxy sidecar.
- **Indicative monthly cost range** *(order-of-magnitude only; verify exact quotes in GCP Pricing Calculator before scaling)*:
  - Pilot / tiny corpus (`db-f1-micro` or `db-g1-small`, Cloud Run scale-to-zero, lexical FTS): low tens of EUR/month.
  - Real cabinet / medium–full LEGI (`db-custom-2-7680` or `4-15360` + SSD, Cloud Run 1–2 vCPU / 2–4 GiB if ONNX enabled): ~€120–€350+/month depending on HA, storage, and `min-instances`.

### Option B — Single VM: Compute Engine + Docker Compose + Caddy *(Lowest fixed cost for full historical ingest + local ONNX)*

```mermaid
flowchart LR
  User["Browser / Client<br/>(TLS 1.3)"] --> Caddy["Caddy<br/>(auto TLS 1.3)"]
  Caddy -->|"127.0.0.1:8080"| App["frenchadmin container<br/>(serve + sync timer)"]
  App --> PG["pgvector/pgvector:pg17<br/>(or pg18) container<br/>Persistent Balanced SSD"]
  App --> Disk["/var/lib/frenchadmin<br/>artifacts/ + models/"]
  App -.->|"nightly pg_dump -Fc"| GCS["GCS Bucket<br/>backups/ (versioned)"]
```

- **Pros:** Lowest fixed cost for running PostgreSQL + HNSW + BGE-M3 ONNX 24/7; native POSIX filesystem for full multi-GB DILA archives (`fsync` + `persist_noclobber` with zero GCS FUSE quirks); supports PG 18 (`gzdaniel/postgres-for-rag:pg18-age-pgvector` or official `pgvector/pgvector:pg17`).
- **Cons:** You own OS/Docker security updates, disk resizing, Caddy domain DNS, and automated backup monitoring.
- **Indicative monthly cost range** *(order-of-magnitude only; verify in GCP Pricing Calculator)*:
  - `e2-standard-2` (2 vCPU, 8 GB RAM) + `100 GB` balanced PD + nightly GCS dumps: typically ~€60–€90/month (less with `e2-medium` for tiny lexical pilots, more with `e2-standard-4` for full historical DILA + ONNX).

> **Recommendation:** Start with **Option A (Cloud Run + Cloud SQL PG 17 + `pgvector`)** in a **dedicated GCP project** (`frenchadmin-prod`) and EU region (`europe-west9` or `europe-west1`) if you want managed TLS, zero VM ops, and clean Cloud Run Job scheduling — **or** **Option B (GCE VM + Docker Compose + Caddy)** if minimizing fixed cost while running full multi-GB historical LEGI dumps and local BGE-M3 ONNX is your top priority.

---

## 4. Implemented Deployment & Integration Files

All deployment files live directly in this standalone repo (`yawo/taxfrance-rust`):

1. [.dockerignore](.dockerignore) — excludes `target/`, `state/`, `fixtures/bge-m3-*`, `.git/`, `*.sqlite3*`, `*.tar.gz`.
2. [Dockerfile](Dockerfile) — multi-stage build (`rust:1.94-trixie` → `debian:trixie-slim`, required by `ort_sys 2.0.0-rc.15` for `GLIBC_2.39` / `GLIBCXX_3.4.31`), installing only `ca-certificates`, `curl`, `libstdc++6`, `libgcc-s1`, non-root user `frenchadmin` (UID `10001`), `EXPOSE 8080`.
3. [scripts/docker-entrypoint.sh](scripts/docker-entrypoint.sh) — writes transient `0600 /tmp/prod.toml` (`umask 077`, cleaned up by `EXIT` trap for oneshot commands) from `FRENCHADMIN_POSTGRES_URL`, handles `serve` (supporting `FRENCHADMIN_EMBED_PROVIDER=onnx|vertex`) and all CLI subcommands.
4. [cloudbuild.yaml](cloudbuild.yaml) — builds on the Cloud Build `global` pool (`E2_HIGHCPU_8`), pushing `:$_TAG` and `:latest` to Artifact Registry.
5. [deploy/service.yaml](deploy/service.yaml) — base Cloud Run service template (`2 vCPU / 4 GiB`, Cloud SQL Auth Proxy v2 sidecar, TCP `startupProbe` on `8080`, read-only `/models` GCS FUSE mount).
6. [deploy/init-job.yaml](deploy/init-job.yaml) — schema **v6** + `pgvector` migration job (`frenchadmin-init`).
7. [deploy/ingest-job.yaml](deploy/ingest-job.yaml) — reusable LEGI/JADE/BOFiP `fetch` → `ingest --sha256 --allow-partial` → `crossref-index` → `status --json` job (`frenchadmin-ingest`).
8. [deploy/embed-job.yaml](deploy/embed-job.yaml) — resumable Vertex AI `gemini-embedding-001` embedding job (`frenchadmin-embed`, `1 vCPU / 1 GiB`).
9. [deploy/enable_iap.sh](deploy/enable_iap.sh) — enables `iap.googleapis.com` + `--iap`, writes `FRENCHADMIN_IAP_{AUDIENCE,ADMINS,REVIEWERS,READERS}` using `^;^`, removes `allUsers`, grants `roles/iap.httpsResourceAccessor`.
10. [crates/server/src/iap.rs](crates/server/src/iap.rs) & [crates/server/src/vertex_embed.rs](crates/server/src/vertex_embed.rs) — verified `ES256` Cloud Run IAP JWT verifier and opt-in Vertex AI `gemini-embedding-001` (`1024`-dim) embedder.

---

## 5. Step-by-Step Execution Plan (Option A — Cloud Run + Cloud SQL)

### Phase 0 — Confirm Decisions & Pre-Flight Hardening
- Decisions recorded in [Section 11](#11-decisions-confirmed).
- Code notes:
  1. `crates/store-postgres/src/lib.rs`: optional connection retry/reconnect helper for Cloud SQL maintenance restarts (otherwise Cloud Run restarts the container on connection drop).
  2. `crates/server/src/lib.rs`: `require_auth` remains strict, supporting both verified Cloud Run IAP JWTs (`x-goog-iap-jwt-assertion` via [crates/server/src/iap.rs](crates/server/src/iap.rs)) and Bearer RBAC tokens (`GET /api/v1/auth/me` exposes active identity).

### Phase 1 — GCP Project, APIs & IAM Setup
```bash
export PROJECT_ID="frenchadmin-prod"        # or confirmed existing project
export REGION="europe-west9"                # Paris (or europe-west1 Belgium)
export BILLING_ID="01C97C-0996FE-BF0B19"
export REPO="frenchadmin"
export SQL_INSTANCE="frenchadmin-pg"
export DB_NAME="frenchadmin"
export DB_USER="frenchadmin"
export BUCKET="${PROJECT_ID}-data"

# If creating a new dedicated project:
gcloud projects create "$PROJECT_ID" --name="FrenchAdmin"
gcloud billing projects link "$PROJECT_ID" --billing-account="$BILLING_ID"
gcloud config set project "$PROJECT_ID"

# Enable required APIs
gcloud services enable \
  run.googleapis.com \
  sqladmin.googleapis.com \
  artifactregistry.googleapis.com \
  cloudbuild.googleapis.com \
  secretmanager.googleapis.com \
  cloudscheduler.googleapis.com \
  storage.googleapis.com \
  logging.googleapis.com \
  monitoring.googleapis.com

# Dedicated least-privilege runtime service account
gcloud iam service-accounts create frenchadmin-run \
  --display-name="FrenchAdmin Runtime (Cloud Run Service & Job)"
export RUN_SA="frenchadmin-run@${PROJECT_ID}.iam.gserviceaccount.com"

gcloud projects add-iam-policy-binding "$PROJECT_ID" \
  --member="serviceAccount:${RUN_SA}" --role="roles/cloudsql.client"
gcloud projects add-iam-policy-binding "$PROJECT_ID" \
  --member="serviceAccount:${RUN_SA}" --role="roles/secretmanager.secretAccessor"
```

### Phase 2 — Artifact Registry, GCS Bucket & Secrets
```bash
# Artifact Registry repository
gcloud artifacts repositories create "$REPO" \
  --repository-format=docker \
  --location="$REGION" \
  --description="FrenchAdmin Rust runtime images"

# Versioned EU bucket (artifacts, optional ONNX weights, pg_dump backups)
gcloud storage buckets create "gs://${BUCKET}" \
  --location="$REGION" \
  --uniform-bucket-level-access \
  --public-access-prevention
gcloud storage buckets update "gs://${BUCKET}" --versioning
gcloud storage buckets add-iam-policy-binding "gs://${BUCKET}" \
  --member="serviceAccount:${RUN_SA}" --role="roles/storage.objectAdmin"

# Secrets (generate strong tokens; never print or commit)
PG_PASS="$(openssl rand -hex 24)"
printf '%s' "$PG_PASS" | gcloud secrets create frenchadmin-pg-password --data-file=-
printf 'postgres://%s:%s@127.0.0.1:5432/%s' "$DB_USER" "$PG_PASS" "$DB_NAME" \
  | gcloud secrets create frenchadmin-pg-url --data-file=-
openssl rand -hex 32 | tr -d '\n' | gcloud secrets create frenchadmin-token-reader --data-file=-
openssl rand -hex 32 | tr -d '\n' | gcloud secrets create frenchadmin-token-reviewer --data-file=-
openssl rand -hex 32 | tr -d '\n' | gcloud secrets create frenchadmin-token-admin --data-file=-
unset PG_PASS
```

> Retrieve tokens later only when needed via `gcloud secrets versions access latest --secret=frenchadmin-token-admin`.

### Phase 3 — Cloud SQL for PostgreSQL 17 (`pgvector`)
```bash
# Pilot sizing: db-g1-small (1.7 GB RAM) or db-custom-2-7680 for real LEGI + HNSW.
gcloud sql instances create "$SQL_INSTANCE" \
  --database-version=POSTGRES_17 \
  --region="$REGION" \
  --tier=db-g1-small \
  --storage-type=SSD \
  --storage-size=20GB \
  --storage-auto-increase \
  --backup-start-time=03:00 \
  --enable-point-in-time-recovery \
  --retained-backups-count=7 \
  --database-flags=cloudsql.iam_authentication=on

gcloud sql databases create "$DB_NAME" --instance="$SQL_INSTANCE"
PG_PASS="$(gcloud secrets versions access latest --secret=frenchadmin-pg-password)"
gcloud sql users create "$DB_USER" --instance="$SQL_INSTANCE" --password="$PG_PASS"
unset PG_PASS
```
*(Schema migration `CREATE EXTENSION IF NOT EXISTS vector;` runs automatically via `frenchadmin init` in Phase 5 — verify `vector` is allowed on the Cloud SQL PG17 instance; standard Cloud SQL PG17 supports `pgvector` natively.)*

> **Security hardening note:** Keep Cloud SQL authorized networks empty (`0` allowed external IPs). Only the IAM-authenticated Cloud SQL Auth Proxy connects. For full enterprise hardening, add Private Service Connect / Private IP so there is no public IP on the SQL instance at all.

### Phase 4 — Optional BGE-M3 ONNX INT8 Model Upload (Hybrid Search Mode)
Skip this phase if starting in **lexical FTS mode** (faster cold starts, lower RAM).
```bash
# One-time fetch on a workstation with >= 2 GB free, verify SHA-256 offline, then upload:
hf download gpahal/bge-m3-onnx-int8 \
  --revision 2b34e84df040034d4b9eabb62383a87c18955822 \
  model_quantized.onnx tokenizer.json --local-dir /tmp/bge-m3

frenchadmin models verify \
  --model /tmp/bge-m3/model_quantized.onnx \
  --tokenizer /tmp/bge-m3/tokenizer.json \
  --expected-model-sha256 16de7ea1146ca427e14938ec3e9abfdcaff0e6ac76434cd693ac35d761250bcb \
  --expected-tokenizer-sha256 249df0778f236f6ece390de0de746838ef25b9d6954b68c2ee71249e0a9d8fd4

gcloud storage cp /tmp/bge-m3/model_quantized.onnx /tmp/bge-m3/tokenizer.json \
  "gs://${BUCKET}/models/bge-m3-onnx-int8/"
rm -rf /tmp/bge-m3
```

### Phase 5 — Build Image (Cloud Build), Migrate Schema v6 & Smoke-Test Seed Data
```bash
export IMAGE="${REGION}-docker.pkg.dev/${PROJECT_ID}/${REPO}/frenchadmin:$(git rev-parse --short HEAD)"
export SQL_CONN="$(gcloud sql instances describe "$SQL_INSTANCE" --format='value(connectionName)')"

# Build inside GCP Cloud Build (fast E2_HIGHCPU_8, keeps local disk clean)
gcloud builds submit . \
  --project=crmhotep-482020 \
  --config=cloudbuild.yaml \
  --substitutions="_REGION=us-west1,_REPO=frenchadmin,_TAG=$(git rev-parse --short HEAD)"

# Create one-shot / scheduled Cloud Run Job for init, ingest, crossref-index, embed, sync
gcloud run jobs create frenchadmin-init \
  --image="$IMAGE" \
  --region="$REGION" \
  --service-account="$RUN_SA" \
  --set-cloudsql-instances="$SQL_CONN" \
  --set-secrets="FRENCHADMIN_POSTGRES_URL=frenchadmin-pg-url:latest" \
  --args="init" \
  --cpu=1 --memory=1Gi --task-timeout=300s --max-retries=1

gcloud run jobs execute frenchadmin-init --region="$REGION" --wait
```
Verify `schema v6` migrated cleanly via a `doctor` job (or Cloud SQL Studio / temporary proxy check).

### Phase 6 — Deploy Cloud Run API Service
Using the Cloud SQL Auth Proxy sidecar (via `--add-cloudsql-instances`? **Important:** Cloud Run's built-in `--add-cloudsql-instances` mounts a Unix socket at `/cloudsql/<CONN>`, **not** TCP `127.0.0.1:5432`. Because `tokio_postgres::connect` receives `FRENCHADMIN_POSTGRES_URL`, either run a `gcr.io/cloud-sql-connectors/cloud-sql-proxy` sidecar container listening on `127.0.0.1:5432` **or** verify `host=/cloudsql/<CONN>` URI parsing in `tokio-postgres` during smoke test!).

Recommended: explicit **Cloud SQL Auth Proxy v2 sidecar** listening on `127.0.0.1:5432` in the Cloud Run service YAML ([deploy/service.yaml](deploy/service.yaml)), guaranteeing `postgres://user:pass@127.0.0.1:5432/db` works out of the box with `NoTls` over loopback:
- Container 1 (`frenchadmin`, ingress port `8080`):
  - `1 vCPU / 1 GiB` for lexical FTS (or `2 vCPU / 4 GiB` if `FRENCHADMIN_MODEL_DIR` hybrid ONNX is enabled)
  - TCP startup & liveness probes on port `8080`
  - Secrets: `FRENCHADMIN_POSTGRES_URL`, `FRENCHADMIN_TOKEN_READER`, `FRENCHADMIN_TOKEN_REVIEWER`, `FRENCHADMIN_TOKEN_ADMIN`
  - Optional GCS FUSE volume mounted read-only at `/models` if hybrid ONNX is enabled
- Container 2 (`cloud-sql-proxy`, image `gcr.io/cloud-sql-connectors/cloud-sql-proxy:2`):
  - Args: `["--structured-logs", "--port=5432", "--address=127.0.0.1", "${SQL_CONN}"]`
  - Runs as non-root, `0.25 vCPU / 256 MiB`, startup probe on TCP `5432`.

### Phase 7 — Verification, Scheduled Sync & Rollback Drill
1. **HTTP & security smoke test** (all with TLS HTTPS URL):
   - Unauthenticated `GET /api/v1/dossiers` → `401 Unauthorized`
   - `reader` token `GET /api/v1/dossiers` → `403 Forbidden` (private dossiers restricted to `Reviewer+`)
   - `reader` token `POST /api/v1/search` → `200 OK`
   - `reader` token `POST /api/v1/synthesize` → `410 Gone`
   - `reviewer` token `GET /api/v1/dossiers` → `200 OK`
   - `admin` token `GET /readyz` → `200 OK` (`schema_version: 6`, `backend: "postgres"`)
   - `admin` token `GET /metrics` → `200 OK`
   - `reader` token `GET /metrics` → `403 Forbidden`
2. **Scheduled delta sync**: Cloud Run Job (`frenchadmin-sync`) triggered by Cloud Scheduler (e.g., daily `04:30 Europe/Paris`) running `fetch` (with SHA-256 verification) → `sync --allow-partial --run-watch` (plus `--model-dir` if hybrid enabled).
3. **Backup & restore drill**: Confirm Cloud SQL PITR + automated daily backup, plus test an out-of-band `pg_dump -Fc` restore to a temporary DB using `scripts/pg_backup_drill.sh` (verifying identical row counts across all 13 tables including `dossier` and `dossier_item`).
4. **Alerts & budgets**:
   - GCP Billing Budget alert (e.g., €25 / €50 / €100 thresholds emailed to billing owner).
   - Cloud Monitoring alert on HTTP `5xx` rate, Cloud SQL CPU > 80%, storage > 80%, and `frenchadmin-sync` job failures.
5. **Custom domain (optional)**: Map custom domain via Cloud Run domain mapping or External HTTPS Load Balancer + Cloud Armor (recommended if exposing publicly with `--allow-unauthenticated`).

---

## 6. Alternative Quickstart (Option B — Single GCE VM + Docker Compose + Caddy)

If Option B is selected:
1. Reserve a static regional IP in `europe-west9-a` (or `europe-west1-b`).
2. Create an `e2-standard-2` VM (Ubuntu 24.04 LTS, `100 GB` balanced PD, firewall allowing only `80/443` + IAP SSH `22` — **never** expose `5432` or `8080`).
3. Install Docker Engine + Compose plugin.
4. Pull `frenchadmin` image from Artifact Registry (or build via Cloud Build).
5. Run `docker compose` with:
   - `postgres` (`pgvector/pgvector:pg17` or `gzdaniel/postgres-for-rag:pg18-age-pgvector`, loopback-only on internal Docker network)
   - `frenchadmin` (loopback `127.0.0.1:8080`, mounted `/var/lib/frenchadmin` + `/models` read-only, env file `0600` populated from Secret Manager)
   - `caddy` (automatic Let's Encrypt TLS 1.3 → `reverse_proxy frenchadmin:8080`)
6. Systemd timer running `scripts/sync_deltas.sh` (`AUTO_FETCH=1`) and nightly `pg_dump -Fc` uploaded to `gs://${BUCKET}/backups/` (with 30-day lifecycle).

---

## 7. Security, Privacy & Licensing Checklist

- [ ] EU region only (`europe-west9` or `europe-west1`) for French tax & *dossier client* data
- [ ] Zero secrets in Git, TOML files, Dockerfiles, or Cloud Build substitutions
- [ ] Distinct random 256-bit Bearer tokens for `reader`, `reviewer`, `admin`
- [ ] `POST /api/v1/synthesize` & `POST /api/synthesize` verified `410 Gone`
- [ ] `GET/POST/PUT/DELETE /api/v1/dossiers` and `/api/v1/notes` return `403` for `reader`
- [ ] Cloud SQL has zero `0.0.0.0/0` authorized networks (Proxy / IAM only)
- [ ] TLS 1.3 enforced end-to-end (`privacy.tls_terminated_by_proxy = true`)
- [ ] `ingest.require_checksum = true` enforced in `prod`
- [ ] Etalab Open Licence 2.0 attribution retained (`THIRD-PARTY-NOTICES.md`)
- [ ] GCP Billing Budget alert configured before running sustained workloads
- [ ] Legacy Python stack (`../cloudbuild.yaml`, `ohada-api`, `xfactur`, `ohada-pg`) left completely untouched

---

## 8. Rollback & Recovery Plan

- **Bad app release:** `gcloud run services update-traffic frenchadmin-api --to-revisions=<PREV_REV>=100 --region="$REGION"` (instant, zero downtime).
- **Bad data ingest / schema issue:** Cloud SQL Point-in-Time Recovery (PITR) to a timestamp immediately before the failing `ingest_run`, or restore the latest `pg_dump -Fc` from `gs://${BUCKET}/backups/` into a clean DB and swap.
- **Secret compromise:** Add new Secret Manager version, redeploy revision (`latest` ref), disable old secret version immediately.
- **Complete teardown (if aborting pilot):** Delete Cloud Run service/jobs, Cloud SQL instance (disable deletion protection first if enabled), Artifact Registry repo, bucket, and secrets — zero residual billing.

---

## 9. Estimated Timeline

| Phase | Effort |
|---|---|
| Add `Dockerfile`, `.dockerignore`, `docker-entrypoint.sh`, `cloudbuild.yaml`, deploy config | ~20–30 min |
| Provision project/APIs/AR/GCS/Secrets/Cloud SQL PG17 | ~15–20 min (Cloud SQL creation takes ~5–10 min) |
| Cloud Build release image (`frenchadmin-cli`, LTO thin) | ~8–15 min |
| Schema v6 `init` + deploy Cloud Run service + smoke tests | ~10 min |
| Optional: upload BGE-M3 ONNX INT8 + ingest pilot delta + `crossref-index` + `embed` | ~15–30 min |

---

## 10. Non-Goals / Deferred Items

- Retiring `../web/frontend/` or the legacy Python app (stays untouched in parallel).
- Promoting any local Jev-compatible model or prose `AnswerGenerator` (still human-label gated per `eval/README.md`).
- Full multi-decade historical DILA/BOFiP dump on Day 1 (validate deployment on delta pilot first, then scale Cloud SQL storage/CPU intentionally).

---

## 11. Decisions Confirmed

1. **GCP project:** `crmhotep-482020` (isolated `frenchadmin-*` resources; `ohada-*` and `xfactur` untouched).
2. **Region:** `us-west1`.
3. **Architecture:** **Option A** — Cloud Run + Cloud SQL PG 17 (`pgvector`, `enterprise`, `db-g1-small`) + Cloud SQL Auth Proxy v2 sidecar.
4. **Search / embedding mode:** Opt-in **Google Cloud Vertex AI `gemini-embedding-001`** (`outputDimensionality: 1024`, L2-normalized, `RETRIEVAL_DOCUMENT` / `RETRIEVAL_QUERY`, IAM auth via Cloud Run metadata server, active space `vertex-gemini-embedding-001-1024`). Local BGE-M3 ONNX INT8 remains the default whenever `FRENCHADMIN_EMBED_PROVIDER` is unset or `onnx`. *(Note: when Vertex AI is enabled on `serve`, search query text is sent over HTTPS to `us-west1-aiplatform.googleapis.com` inside `crmhotep-482020` under enterprise GCP IAM terms.)*
5. **Access & UI exposure:** Direct Cloud Run **Identity-Aware Proxy (IAP)** enabled (`allUsers` removed; only `service-349772428000@gcp-sa-iap.iam.gserviceaccount.com` holds `roles/run.invoker`), with cryptographic `ES256` `x-goog-iap-jwt-assertion` verification + email-to-role allowlists inside `frenchadmin` (Bearer RBAC tokens remain supported for CLI/API coexistence; TCP `startupProbe` on `8080`).

---

## 12. Live Deployment Record (2026-12-25)

### Deployed Resources (`crmhotep-482020`, `us-west1`)

| Resource | Value |
|---|---|
| Cloud Run Service | `frenchadmin-api` (`https://app.legitaxe.com` custom domain + `https://frenchadmin-api-349772428000.us-west1.run.app`, alt `https://frenchadmin-api-hsultfyvsq-uw.a.run.app`) |
| Custom Domain | `app.legitaxe.com` (`CNAME ghs.googlehosted.com.`, Cloudflare DNS-only / grey cloud; Cloud Run domain mapping `Ready=True`, `CertificateProvisioned=True`, Google Trust Services `WR3` TLS cert valid `2026-12-29` → `2027-03-29`, verified `HTTP/2 302` → Google SSO IAP) |
| Active Revision | `frenchadmin-api-00012-fj6` (`:a73d147`, 100% traffic, **LégiTaxe React 19 UI** at `/app/web/dist` + `/legacy` fallback, `run.googleapis.com/iap-enabled: 'true'`, `FRENCHADMIN_EMBED_PROVIDER=vertex`, `FRENCHADMIN_DECIDER_PROVIDER=gemini-decision-2`, `GEMINI_API_KEY` secret ref, `/models` mount removed, `--enable-builtin-metrics=false`) |
| Cloud Run Jobs | `frenchadmin-init` (schema **v6** + `pgvector`), `frenchadmin-ingest` (`frenchadmin-ingest-cr7pc` succeeded — full BOFiP stock + batched `crossref-index` in **`2m37s`** + Vertex AI embed), `frenchadmin-embed` (standalone backfill job) |
| Cloud Scheduler | `frenchadmin-daily-sync` (`30 4 * * *`, `Europe/Paris`, `ENABLED`, invokes `frenchadmin-ingest:run` as `frenchadmin-run` with `roles/run.invoker`, `AUTO_DISCOVER=1`, `RUN_CROSSREF=1`, `RUN_EMBED=1`) |
| Cloud Monitoring | Channel `projects/crmhotep-482020/notificationChannels/8630983485558955683` (`thepastorsun@gmail.com`) + 4 alert policies: API `5xx` (`637645651976974968`), Cloud SQL CPU > 80% (`14617466720818679749`), Cloud SQL Disk > 80% (`5330272002710640477`), Sync Job Failure (`5330272002710640194`) |
| Billing Budget | Existing account-wide budget `cloud run` (`1433553f-a97f-4f61-925f-6ffebecf8db4`, **`€30/mo`**, `50%`/`90%`/`100%` thresholds; `billingbudgets.googleapis.com` enabled) |
| Cloud SQL Instance | `frenchadmin-pg` (`POSTGRES_17`, `enterprise`, `us-west1-b`, **`db-custom-2-8192`**, `2 vCPU / 8 GiB RAM`, **`30GB` SSD** auto-increase, `maintenance_work_mem=1048576`, `max_parallel_maintenance_workers=2`, PITR + 7 daily backups, `0` public authorized networks, pre-upgrade backup `03f5086e-6956-454f-961d-59fd00000033`) |
| Cloud SQL Connection | `crmhotep-482020:us-west1:frenchadmin-pg` (accessed strictly via Auth Proxy v2 sidecar on `127.0.0.1:5432`) |
| Artifact Registry | `us-west1-docker.pkg.dev/crmhotep-482020/frenchadmin/frenchadmin:a73d147` (`:latest`; prior `:1a22018` / `00011-bjv`, `:b90fc76` / `00010-ckh`, `:e8f0624`, `:c17c923`, `:b9b2fbc` / `00009-mn7`, `:fd53ee8` / `00008-5tz`, `:b950e1a` / `00007-44f`, `:23b7a0b` / `00006-x9m`) |
| Cloud Build | `2bc0da85-c7a1-422d-bdd4-6b6c8b344451` (`global` pool, `E2_HIGHCPU_8`, **5m1s**, `SUCCESS`, `node:24-slim` + `rust:1.94-trixie`; prior `fe261dc1-...`, `c8073cb7-...`, `d6d6a87a-...`) |
| Service Account | `frenchadmin-run@crmhotep-482020.iam.gserviceaccount.com` (`roles/cloudsql.client`, `roles/secretmanager.secretAccessor`, `roles/aiplatform.user`, bucket `roles/storage.objectAdmin`, job `roles/run.invoker` on `frenchadmin-ingest`) |
| Cloud Run Invoker | `service-349772428000@gcp-sa-iap.iam.gserviceaccount.com` only (`allUsers` removed) |
| IAP Audience | `/projects/349772428000/locations/us-west1/services/frenchadmin-api` (`roles/iap.httpsResourceAccessor` bound to the 6 allowlisted Google accounts) |
| GCS Bucket | `gs://crmhotep-482020-frenchadmin-data` (versioned, uniform access, public access prevention; fallback local ONNX weights retained at `models/bge-m3-onnx-int8/`) |
| Active Embedding Space | `vertex-gemini-embedding-001-1024` (`vertex-ai` `gemini-embedding-001`, `1024`-dim L2-normalized, **`397,876` vectors**, `state: "active"`, `unembedded_remaining: false`; **`frenchadmin-embed-4j546`** backfilled **`300,509`** chunks in **`52m27s`** at `95.5 chunks/s` avg with `--batch-size=16 --concurrency=16`; `FRENCHADMIN_EMBED_EXCLUDE_CORPORA` removed) |
| Hosted Public-Ingest Decider | `gemini-decision-2` (Vertex AI IAM default; live uses Secret Manager `GEMINI_API_KEY` on `generativelanguage.googleapis.com/v1beta/decisions` to avoid Vertex Preview `429`s, `Debug`-redacted, `Role::Admin` + DB-provenance + `DecisionCacheKey` + `apply_thresholds` + `audit_log` seal at `POST /api/v1/decisions/public-ingest`) |
| Populated Corpus | **110,399** core docs (**43,011** tax LEGI across all 7 tax codes, **6,377** BOFiP stock, **61,011** tax JADE FTS-only) + **1,550** supplementary docs (**1,321** JO-published `rep_min` all `opposable_l80a`, **229** `convention_fiscale` from BOFiP `INT-CVB`), **110,557** versions, **120,614** units, **397,258** chunks & FTS rows, **1,239,202** edges, **1,434,538** mentions (**602,913** resolved = **42.0%**), **218,142** review items, `integrity: "ok"`, `1.2 GB` `pg_dump -Fc` verified (`113` TOC entries, SHA-256 `65444e0d3440dce965ca9b990f72dcb7a5c781c712dbe5c109882852f688d830`) |
| Secret Manager | `frenchadmin-pg-password`, `frenchadmin-pg-url`, `frenchadmin-token-reader`, `frenchadmin-token-reviewer`, `frenchadmin-token-admin` |

### Deployment & Cloud Integration Files

- [.dockerignore](.dockerignore)
- [Dockerfile](Dockerfile) (`rust:1.94-trixie` → `debian:trixie-slim`, non-root UID `10001`)
- [scripts/docker-entrypoint.sh](scripts/docker-entrypoint.sh) (writes `0600 /tmp/prod.toml` from `FRENCHADMIN_POSTGRES_URL`, handles `serve` with `onnx`/`vertex` provider & oneshot CLI modes)
- [cloudbuild.yaml](cloudbuild.yaml) (`global` pool, `E2_HIGHCPU_8`)
- [deploy/service.yaml](deploy/service.yaml) (base Cloud Run Service template with Auth Proxy v2 sidecar + read-only GCS FUSE `/models` + TCP `startupProbe` on `8080`)
- [deploy/init-job.yaml](deploy/init-job.yaml) (Cloud Run Job for schema **v6** + `pgvector` migration)
- [deploy/ingest-job.yaml](deploy/ingest-job.yaml) (reusable Cloud Run Job for LEGI/JADE/BOFiP `fetch` → `ingest` → `crossref-index` → `status --json`)
- [deploy/embed-job.yaml](deploy/embed-job.yaml) (resumable Cloud Run Job for Vertex AI `gemini-embedding-001` embeddings, `1 vCPU / 1 GiB`)
- [deploy/enable_iap.sh](deploy/enable_iap.sh) (direct Cloud Run IAP setup, `^;^` env delimiter, `allUsers` removal, `roles/iap.httpsResourceAccessor` bindings)
- [deploy/migrate_region.sh](deploy/migrate_region.sh) (parameterized EU migration script, dry-run default; `europe-west9` and `europe-west1` verified HTTP 200 for `gemini-embedding-001`)
- [crates/server/src/iap.rs](crates/server/src/iap.rs) & [crates/server/tests/iap.rs](crates/server/tests/iap.rs) (ES256 IAP JWT verification + end-to-end role tests)
- [crates/server/src/vertex_embed.rs](crates/server/src/vertex_embed.rs) (opt-in Vertex AI `gemini-embedding-001` embedder)
- [crates/server/src/google_decider.rs](crates/server/src/google_decider.rs) (opt-in Vertex AI `gemini-decision-2` `HostedJevAdapter` sealed behind `PublicIngestDecisionRequest`)
- [eval/retrieval-queries.json](eval/retrieval-queries.json) (curated 10-query French tax smoke-eval set)

### Verified Live Smoke Checks

**Full BOFiP Stock, Batched Crossref, Decision 2 & Hardening (`:23b7a0b`, `frenchadmin-api-00006-x9m`):**

| Check | Expected | Result |
|---|---|---|
| `frenchadmin-ingest-cr7pc` (`bofip_stock_live_20261216.tgz`) | `6,373` BOFiP + batched `crossref-index` + embed | `exit 0`: `6,373` docs (`30,482` chunks, `1,196` quarantined), `crossref-index` **`2m37s`** (`10,524` docs, `203,508` mentions — **>11× faster** than row-by-row `29m35s`), **`+30,443` vectors in `1,314s`**, **`37,828/37,828` active**, `integrity: "ok"` |
| Startup log (`00006-x9m`) | PG + RBAC + IAP + Vertex + Decision 2 | `backend="postgres" authenticated=true iap_enabled=true hybrid_embedder=true google_decider=true` (TCP probe attempt 1, zero GCSFuse delay, zero proxy metrics warnings) |
| Live `gemini-decision-2` probe (`locations/global/decisions`) | `noul`/`choice`/`score`, 0 output tokens | HTTP `200`, `total_output_tokens: 0` (`is_tax: 0.945`, `corpus_kind: legislation 0.966`, `relevance: 2.40`) |
| Live PG17 conformance + reconnect test | `UNNEST` batch + dedup + `pg_terminate_backend` | `1 passed` (`1.57s`); full workspace `223 passed` (`37 suites`) |
| Out-of-band `pg_dump -Fc` backup drill | Dump + TOC verify | **`49 MB`**, **`108` TOC entries**, SHA-256 `8472e0eeff5bdd5d1243a60396d82d93d77f2959baea3ac4f5475a71710ec428` |
| Retrieval smoke eval (`eval/retrieval-queries.json`, `n=10`) | Post-BOFiP vs baseline | Baseline `hybrid_rrf`: `5/10 (0.50)` / MRR `0.375` → **Post-BOFiP `hybrid_rrf`: `10/10 (1.00)` / MRR `1.000`** (`lexical_fts`: `9/10` / `0.900`) |
| Inactive vector cleanup | Remove partial `bge-m3-onnx-int8-ort2` | Deleted `32,852` sparse terms, `274` vectors, `1` space row (`vertex-gemini-embedding-001-1024` untouched) |
| Unauthenticated `GET /` | `302` to Google OAuth | `302` (`iap-enabled: true` preserved) |

**Live Corpus, Crossref & Vertex AI Embedding (`:8bcd93e`, `frenchadmin-api-00005-kzc`):**

| Check | Expected | Result |
|---|---|---|
| `frenchadmin-ingest-dpkpv` | 7 delta archives + `crossref-index` | `exit 0` (`4,154` docs, `7,385` chunks/FTS rows, `127,503` metadata edges, `4,553` mention edges, `899` review items, `integrity: "ok"`) |
| `frenchadmin-embed-8z7f8` | All chunks embedded & space `active` | `exit 0` (`7,385 / 7,385` vectors in `479s` on `1 vCPU / 1 GiB`, `state: "active"`, `unembedded_remaining: false`) |
| Unauthenticated `GET /` | `302` to Google OAuth | `302` (`iap-enabled: true` preserved across rollout) |
| Startup log (`00005-kzc`) | PG + RBAC + IAP + Vertex | `backend="postgres" authenticated=true iap_enabled=true hybrid_embedder=true` (TCP probe passed attempt 1) |

**IAP Edge & Revision (`:de01dce`, `frenchadmin-api-00004-xfz`):**

| Check | Expected | Result |
|---|---|---|
| Unauthenticated `GET /` | `302` to Google OAuth / `401` | `302` to `accounts.google.com/o/oauth2/v2/auth` (`x-goog-iap-generated-response: true`, `Invalid IAP credentials: empty token`) |
| Unauthenticated `GET /api/v1/auth/me` | `302` to Google OAuth / `401` | `302` to `accounts.google.com/o/oauth2/v2/auth` (`x-goog-iap-generated-response: true`) |
| Cloud Run IAM `roles/run.invoker` | IAP service agent only | `service-349772428000@gcp-sa-iap.iam.gserviceaccount.com` only (`allUsers` removed) |
| Startup log | PG + RBAC + IAP + ONNX | `backend="postgres" authenticated=true iap_enabled=true hybrid_embedder=true` |
| `FRENCHADMIN_IAP_*` env vars | Intact comma-separated lists | Verified exact audience + 4 admins, 1 reviewer, 1 reader |

**App RBAC Matrix (prior revision `:c794f56`, pre-IAP edge; same RBAC code):**

| Check | Expected | Result |
|---|---|---|
| Unauthenticated `GET /api/v1/dossiers` | `401` | `401` |
| `reader` `GET /api/v1/dossiers` | `403` | `403` |
| `reader` `GET /api/v1/notes` | `403` | `403` |
| `reader` `GET /metrics` | `403` | `403` |
| `reader` `POST /api/v1/search` (`{"query":"CGI"}`) | `200` | `200` (`lexical_fts` until corpus ingested & embedded) |
| `reader` `POST /api/v1/synthesize` | `410` | `410` |
| `reviewer` `GET /api/v1/dossiers` | `200` | `200` |
| `reviewer` `GET /api/v1/notes` | `200` | `200` |
| `admin` `GET /readyz` | `200` | `200` (`schema_version: 6`, `backend: "postgres"`, `integrity: "ok"`) |
| `admin` `GET /api/v1/health/corpus` | `200` | `200` |
| `admin` `GET /metrics` | `200` | `200` |
| `admin` `GET /` | `200` | `200` (`106,261` bytes) |
| Startup log | ONNX + PG | `backend="postgres" authenticated=true hybrid_embedder=true` |
| Existing resources | untouched | `ohada-pg`, `ohada-api`, `xfactur` all present & untouched |

### Issues Encountered & Fixed During Rollout

1. **Regional Cloud Build quota:** `E2_HIGHCPU_8` in `us-west1` failed precondition — submitting to the `global` Cloud Build pool succeeded in `3m48s`.
2. **glibc / libstdc++ mismatch with `ort_sys 2.0.0-rc.15`:** `rust:1.94-bookworm` (glibc 2.36 / GCC 12) failed linking (`GLIBC_2.39`, `GLIBCXX_3.4.31`, `__isoc23_strtoll`, `_M_replace_cold`). Switched builder & runtime to `rust:1.94-trixie` / `debian:trixie-slim` (glibc 2.41 / GCC 14).
3. **Cloud Run TCP `livenessProbe` unsupported:** Removed `livenessProbe` from `deploy/service.yaml`, keeping TCP `startupProbe` on port `8080`.
4. **Cloud SQL Auth Proxy sidecar probe:** Cloud Run probes the container interface rather than `127.0.0.1`. Kept `--address=127.0.0.1` for PostgreSQL and enabled `--health-check --http-address=0.0.0.0 --http-port=9090` with `httpGet /readiness`.
5. **Google Front End `/healthz` reservation:** `GET /healthz` returns `404` from GFE on `*.run.app` URLs; use `GET /readyz` or `GET /api/v1/auth/me` for health verification on the default Cloud Run URL.
6. **Direct Cloud Run IAP specifics:** `alg` is **`ES256`**, `iss` is `https://cloud.google.com/iap`, `aud` is `/projects/349772428000/locations/us-west1/services/frenchadmin-api`, and `gcloud --update-env-vars` must use `^;^` delimiter (never `,` or `@`) to keep comma-separated email lists intact.
7. **CPU BGE-M3 ONNX vs. Vertex AI `gemini-embedding-001`:** Local `BgeM3OnnxEmbedder` runs `batch=1` sequentially (`~0.58 chunks/s`, ~3.5h estimated for 7,385 chunks on `4 vCPU / 8 GiB`). Opt-in Vertex AI `gemini-embedding-001` (`outputDimensionality: 1024`, L2-normalized) embedded all **`7,385` chunks in `479s` (`7m59s`)** on `1 vCPU / 1 GiB`.
8. **`PostgresStore::index_cross_references` batching (fixed in `:23b7a0b`):** Row-by-row inserts took `29m35s` for `4,157` docs / `36.9k` mentions. Rewritten with `500`-row `UNNEST` batches (FK-ordered mentions → edges → review items) and batched `put_embedding_batch`: `10,524` docs / `203.5k` mentions / `156.6k` edges finished in **`2m37s`** (**>11× faster wall-clock**).
9. **Preserving IAP on image rollouts:** Use `gcloud beta run services update frenchadmin-api --container=frenchadmin --image=...` for routine deploys; `gcloud run services replace deploy/service.yaml` overwrites `iap-enabled` and `FRENCHADMIN_IAP_*` env vars unless [deploy/enable_iap.sh](deploy/enable_iap.sh) is re-run.
10. **`cloud-sql-proxy` built-in metrics warning (fixed in `:23b7a0b`):** Silenced across `service.yaml`, `init-job.yaml`, `ingest-job.yaml`, and `embed-job.yaml` via `--enable-builtin-metrics=false`.
11. **Gemini Decision 2 endpoint specifics:** Served on the **global** Vertex AI Decisions endpoint (`https://aiplatform.googleapis.com/v1beta1/projects/<PROJECT>/locations/global/decisions`, NOT regional `us-west1` which returns `501 UNIMPLEMENTED`), using `instructions` (all types) and `criteria` (object for `choice`, ordered array for `score`).
12. **Multi-container `gcloud run jobs execute --update-env-vars`:** Requires `--container=frenchadmin` and `gcloud beta run jobs execute` when combined with `--wait`.
13. **GitHub Actions CI (resolved):** `yawo/taxfrance-rust` is kept **`PUBLIC`** for free GitHub Actions (`Rust CI` passing green).

### Remaining Human / Cost-Gated Steps

1. **Full tax-filtered LEGI, BOFiP, and JADE complete & 100% vectorized:** `legi_tax_global_20261108.tar.gz` (`43,009` XMLs, `frenchadmin-ingest-pfrtm`), `bofip_stock_live_20261216.tgz` (`6,377` docs, `cr7pc`), and `jade_tax_global_20261108.tar.gz` (`60,877` `<SCT ...>19-` tax decisions, `frenchadmin-ingest-9qcqw`, `3h37m30s`, `0` quarantined, `0` skipped) are all ingested AND embedded on `frenchadmin-pg`: **`110,399` docs**, **`397,258`+ chunks & FTS rows**, **`397,876` active Vertex AI vectors (`100%`, `unembedded_remaining: false`)**, **`1,434,538` mentions** (`602,913` resolved = `42.0%`), **`1,239,202` edges**, on upgraded **`db-custom-2-8192`** (`2 vCPU / 8 GiB RAM`, `30 GB` SSD). Note: account-wide `cloud run` billing alert budget is currently `€30/mo` — consider raising to ~`€120–€140/mo` to match the upgraded Cloud SQL tier (`~$106–$110/mo`).
2. **Billing budget:** Account-wide `cloud run` budget raised from `€20/month` → **`€30/month`** (`50%`/`90%`/`100%`).
3. **EU residency migration (before real client dossiers):** Run [deploy/migrate_region.sh](deploy/migrate_region.sh) `--target-region europe-west9 --apply` (Paris; `europe-west1` Belgium also verified HTTP 200 for `gemini-embedding-001`) once you approve region & downtime/cost.
4. **GitHub CI & legacy Python repo:** `yawo/taxfrance-rust` is kept **`PUBLIC`** with green `Rust CI`. Parent repo `yawo/frenchadmin` pushed commit `9f5045a` removing `rust/` (161 files deleted).
5. **Human-signed decider labels:** Populate `eval/decider-labels.jsonl` and run `frenchadmin eval decider` before enabling ML auto-acceptance thresholds (`calibration_approved` stays `false` by default; policy env vars `FRENCHADMIN_DECIDER_MIN_PROB`, `FRENCHADMIN_DECIDER_MIN_MARGIN`, `FRENCHADMIN_DECIDER_CALIBRATION_APPROVED`, and optional `FRENCHADMIN_DECIDER_CALIBRATION_ID` are validated at server startup and hashed into the full 64-hex SHA-256 cache key).
6. **Hardened schema & incremental sync (live on `:1a22018`):** `frenchadmin-init-dc9qx` created `source_artifact_retrieved_at` and `ingest_run_corpus_ts` indexes; `PgConn` enforces exclusive `RwLock` write locking across `BEGIN`/`COMMIT` blocks; `crossref-index --incremental` uses a 15-minute overlap window, `LEFT JOIN` for orphan units, transactional metadata edge flushes, and `last_crossref_meta` fallback on resolver/catalog changes.
7. **Retrieve tokens locally when needed** (never commit or paste into logs):
   ```bash
   gcloud secrets versions access latest --secret=frenchadmin-token-reader --project=crmhotep-482020
   gcloud secrets versions access latest --secret=frenchadmin-token-reviewer --project=crmhotep-482020
   gcloud secrets versions access latest --secret=frenchadmin-token-admin --project=crmhotep-482020
   ```
