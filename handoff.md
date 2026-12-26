# Session Handoff — `taxfrance-rust` (2026-12-25)

Start the next session directly in **`/home/yawo/code/taxfrance-rust`** (the previous agent session's `Command Working Directory` remained pinned to the deleted `/home/yawo/code/frenchadmin/rust` directory after the repo split, so `run_command` could not run the final IAP build/deploy steps).

---

## 1. Current State Summary

| Item | State |
|---|---|
| Standalone repo | `/home/yawo/code/taxfrance-rust` → `https://github.com/yawo/taxfrance-rust` (**PRIVATE**, `main` at `745555c`) |
| Parent repo | `/home/yawo/code/frenchadmin` (`origin` → `https://github.com/yawo/frenchadmin.git`); `rust/` removed locally in commit `9f5045a` (**not pushed**). Unrelated files (`mediatech.egg-info/PKG-INFO`, `uv.lock`, `.memsearch/`, `graphify-out/`) left untouched. |
| Local artifacts | `target/` and `state/` were moved into `/home/yawo/code/taxfrance-rust/`. Verified `target/release/frenchadmin --version` → `frenchadmin 0.1.0`. |
| Live GCP service | **Deployed & verified** (image `:c794f56`, active revision `frenchadmin-api-00002-nf8`) — currently running **Bearer RBAC only** (IAP not yet enabled, **no corpus ingested yet**). |
| Uncommitted IAP code | Written in `/home/yawo/code/taxfrance-rust/`, **NOT yet compiled, tested, committed, or deployed** (see Section 3). |

---

## 2. Live GCP Environment (`crmhotep-482020`, `us-west1`)

Existing `ohada-pg`, `ohada-api`, and `xfactur` resources in `crmhotep-482020` were left completely untouched.

| Resource | Value |
|---|---|
| Cloud Run Service | `frenchadmin-api` → `https://frenchadmin-api-349772428000.us-west1.run.app` (alt: `https://frenchadmin-api-hsultfyvsq-uw.a.run.app`) |
| Active Revision | `frenchadmin-api-00002-nf8` (`2 vCPU` / `4 GiB`, Gen2, `minScale=0`, `maxScale=3`, `allUsers` edge invoker until IAP runs) |
| Sidecar | `gcr.io/cloud-sql-connectors/cloud-sql-proxy:2` listening on `127.0.0.1:5432`, health-check `/readiness` on `0.0.0.0:9090` |
| Cloud Run Job | `frenchadmin-init` (succeeded — enabled `pgvector` + migrated schema **v6**) |
| Cloud SQL | `frenchadmin-pg` (`POSTGRES_17`, `enterprise`, `us-west1-b`, `db-g1-small`, `20GB` SSD auto-increase, PITR + 7 daily backups, `0` public authorized networks, connection `crmhotep-482020:us-west1:frenchadmin-pg`) |
| Artifact Registry | `us-west1-docker.pkg.dev/crmhotep-482020/frenchadmin/frenchadmin:c794f56` (`:latest`) |
| Last Cloud Build | `452fb322-dd51-4456-82f0-cda3cc8aa8ea` (`global` pool, `E2_HIGHCPU_8`, **3m48s**, `SUCCESS`) |
| GCS Bucket | `gs://crmhotep-482020-frenchadmin-data` (versioned, uniform access, public access prevention) |
| ONNX Model in GCS | `models/bge-m3-onnx-int8/` (`model_quantized.onnx` `569,958,496 B` + `tokenizer.json` `17,082,799 B` = `559.85 MiB`, SHA-256 verified offline, mounted read-only at `/models`) |
| Service Account | `frenchadmin-run@crmhotep-482020.iam.gserviceaccount.com` (`roles/cloudsql.client`, `roles/secretmanager.secretAccessor`, bucket `roles/storage.objectAdmin`) |
| Secret Manager (names only) | `frenchadmin-pg-password`, `frenchadmin-pg-url`, `frenchadmin-token-reader`, `frenchadmin-token-reviewer`, `frenchadmin-token-admin` |
| Verified live checks (`:c794f56`) | `401` unauth `/api/v1/dossiers`; `403` `reader` on `/api/v1/dossiers`, `/api/v1/notes`, `/metrics`; `410` `/api/v1/synthesize`; `200` `reader` `POST /api/v1/search` (`lexical_fts`, 0 hits until ingest), `reviewer` `/api/v1/dossiers` & `/api/v1/notes`, `admin` `/readyz` (`schema_version: 6`, `backend: "postgres"`, `integrity: "ok"`), `/api/v1/health/corpus`, `/metrics`, `/` (`106,261 B`); startup log: `backend="postgres" authenticated=true hybrid_embedder=true` |

> **Data-residency warning:** Deployed in `us-west1` (Oregon, USA) per user choice. Migrate to `europe-west9` (Paris) or `europe-west1` (Belgium) before storing real GDPR-regulated French client *dossiers*.

---

## 3. Uncommitted Changes Ready to Verify & Deploy

Direct Cloud Run **IAP Google Auth** (`x-goog-iap-jwt-assertion` ES256 verification → automatic email-to-role mapping, zero Bearer token pasting in the browser, Bearer RBAC still supported for CLI/API) was implemented but **never compiled or run**:

- `crates/server/Cargo.toml` — added pure-Rust `p256 = { version = "0.13", features = ["ecdsa"] }` (**requires updating `Cargo.lock` before Docker `--locked` build!**).
- `crates/server/src/iap.rs` — ES256 verifier against `https://www.gstatic.com/iap/verify/public_key-jwk` (fetched via `curl --proto =https`, 1h TTL cache + 60s refresh rate limit, strict `alg == "ES256"`, `kid`, `iss == "https://cloud.google.com/iap"`, exact `aud`, `exp`/`iat`/optional `nbf` with 30s skew, `email_verified != false`), strict unpadded base64url decoder, email allowlist → `Role` (default deny `403`), unit tests.
- `crates/server/src/lib.rs` — wired `IapVerifier::from_env()` in `serve_app_store`, added `AuthIdentity`, added `GET /api/v1/auth/me`, updated `require_auth` (`Bearer` takes precedence if `Authorization` header is present; else verified IAP JWT; `503` on JWKS outage; `dev` mode unchanged).
- `crates/server/src/static/index.html` — replaced boot-time `api('/healthz')` (which hits GFE `404` on `*.run.app`) with `api('/api/v1/auth/me')`, populates `#backend-pill`, displays `Google SSO : <email> (<role>)`, and closes `#auth-bar` under IAP.
- `crates/server/tests/iap.rs` — end-to-end Axum router tests (401 missing, 403 unlisted email, reader/reviewer/admin matrix, `/api/v1/auth/me`, `/` 200, Bearer coexistence).
- `deploy/enable_iap.sh` — enables `iap.googleapis.com`, enables `--iap` on `frenchadmin-api`, sets `FRENCHADMIN_IAP_AUDIENCE=/projects/349772428000/locations/us-west1/services/frenchadmin-api` and email allowlists using **`^;^`** delimiter (fixed from `^@^`, which would have split email addresses!), removes `allUsers` invoker, grants `roles/iap.httpsResourceAccessor`. Still needs `chmod +x`.
- `handoff.md` — this file.

### Quick Review Notes Before Running `cargo test`
- Check `crates/server/src/iap.rs` for any minor `rustc`/`clippy -D warnings` issue (especially `should_refresh` in `resolve_key` and `ToEncodedPoint` import inside `#[cfg(test)]`).
- Confirm `crates/server/tests/iap.rs` passes all assertions and `Cargo.lock` updates cleanly.
- Ensure `deploy/enable_iap.sh` runs cleanly (`gcloud beta iap web add-iam-policy-binding --resource-type=cloud-run ...`); note OAuth consent screen must exist in Cloud Console (**APIs & Services → OAuth consent screen**) if not already configured in `crmhotep-482020`.

### User-Provided IAP Email Allowlist
*(Redacted from version control; managed live via `./deploy/enable_iap.sh` and IAM bindings.)*
- **admins:** `<admin-email-1>,<admin-email-2>,<admin-email-3>,<admin-email-4>`
- **reviewers:** `<reviewer-email>`
- **readers:** `<reader-email>`

---

## 4. Exact Next Steps (Run in `/home/yawo/code/taxfrance-rust`)

```bash
set -euo pipefail

# 1. Update Cargo.lock for p256 and verify fmt, clippy, and tests
cargo test -p frenchadmin-server
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check

# 2. Commit & push to yawo/taxfrance-rust
git add Cargo.lock crates/server deploy/enable_iap.sh handoff.md
git commit -m "feat(auth): add verified Cloud Run IAP Google Auth"
git push

# 3. Build & push image via global Cloud Build pool (~4 min)
TAG="$(git rev-parse --short HEAD)"
gcloud builds submit . \
  --project=crmhotep-482020 \
  --config=cloudbuild.yaml \
  --substitutions="_REGION=us-west1,_REPO=frenchadmin,_TAG=${TAG}"

# 4. Update image tag in deploy/service.yaml and redeploy
sed -i -E "s|(frenchadmin/frenchadmin):[^[:space:]]+|\1:${TAG}|" deploy/service.yaml
gcloud run services replace deploy/service.yaml \
  --project=crmhotep-482020 \
  --region=us-west1

# 5. Enable direct Cloud Run IAP & bind Google accounts
chmod +x deploy/enable_iap.sh
./deploy/enable_iap.sh \
  --admins "mcguy2008@gmail.com,yawo.kpotufe@gmail.com,zwajapp@gmail.com,thepastorsun@gmail.com" \
  --reviewers "lupourvous.paris@gmail.com" \
  --readers "kpotufe.yawo.bcg@gmail.com"
```

After step 5:
1. Open `https://frenchadmin-api-349772428000.us-west1.run.app/` in a browser and verify Google Sign-In redirects cleanly into the UI showing `Google SSO : <email> (<role>)`.
2. Verify direct unauthenticated `curl` is blocked at the IAP edge (`302` to Google login or `401`) and update `GCP.md` & `README.md` with the new image tag, revision, and IAP access docs.

---

## 5. Key Gotchas Discovered This Session

1. **Debian Trixie required:** `ort_sys 2.0.0-rc.15` prebuilt static library needs `GLIBC_2.39` and `GLIBCXX_3.4.31`. `Dockerfile` uses `rust:1.94-trixie` → `debian:trixie-slim` (`bookworm` failed at link time).
2. **Cloud Build pool:** `E2_HIGHCPU_8` fails regional quota in `us-west1`. Submit to the **global** pool (omit `--region`) — completes in `~3m48s`.
3. **Cloud Run probes:** TCP `livenessProbe` is unsupported (removed); use TCP `startupProbe` on `8080`. Sidecar probes hit the container interface, not `127.0.0.1`, so `cloud-sql-proxy` keeps `--address=127.0.0.1` for PostgreSQL and exposes `--health-check --http-address=0.0.0.0 --http-port=9090` (`httpGet /readiness`).
4. **GFE `/healthz` reservation:** Google Front End intercepts `/healthz` on `*.run.app` and returns `404`. Use Bearer/IAP-authenticated `/readyz` or `/api/v1/auth/me`.
5. **Direct IAP JWT specifics:** `alg` is **`ES256`** (not RS256), `iss` is `https://cloud.google.com/iap`, `aud` for direct Cloud Run IAP is `/projects/349772428000/locations/us-west1/services/frenchadmin-api`, JWKS URL is `https://www.gstatic.com/iap/verify/public_key-jwk`.
6. **`gcloud --update-env-vars` delimiter:** Never use `,` (splits email lists) or `@` (inside emails); use `^;^`.
7. **`Dockerfile` uses `--locked`:** Always run `cargo test` / `cargo check` locally to update `Cargo.lock` before Cloud Build.
8. **`gcloud` command name:** Listing Cloud Run revisions is `gcloud run revisions list --service=frenchadmin-api` (not `services list-revisions`).
9. **Note on `PostgresStore`:** Single `Arc<Client>` with `NoTls` over proxy loopback — no auto-reconnect pool yet if Cloud SQL restarts during maintenance.

---

## 6. Backlog After IAP Is Live

- **Ingest & embed a corpus** into `frenchadmin-pg` via a Cloud Run Job (mirroring `deploy/init-job.yaml`, with `2 vCPU / 4 GiB` + read-only `/models` GCS FUSE mount) running `fetch` → `ingest --sha256 ... --allow-partial` → `crossref-index` → `embed --model-dir /models --activate` so `/api/v1/search` switches from `lexical_fts` to `hybrid_rrf`.
- **Cloud Scheduler** for daily delta sync + **GCP Billing Budget alert** + Cloud Monitoring alerts (`5xx`, Cloud SQL CPU/disk, sync job failure).
- **Optional EU migration** (`europe-west9` Paris or `europe-west1` Belgium) before storing real GDPR-regulated client dossiers.
- **Human/disk-gated items** tracked in `CUTOVER_PLAN.md` (full historical DILA dump, human-labelled JSONL for `eval decider`, optional FP32/FP16 BGE-M3 weights).
