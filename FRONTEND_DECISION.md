# Frontend, Auth & TLS Proxy Decision (Step 5)

## Decision

1. **Primary UI for Rust runtime (`frenchadmin serve`):** Retain the embedded,
   zero-CDN, keyboard-accessible 8-tab local UI served at `/`
   ([`crates/server/src/static/index.html`](crates/server/src/static/index.html)).
   It already consumes `/api/v1/*` directly and covers Search, Search Debug,
   Local Evidence-Pack Chat, Graph Explorer, Document Reader, Human Review
   Queue, Decision Inspector, and Corpus & Prometheus Metrics — with zero
   remote LLM settings and zero external CDN dependencies.
2. **Legacy React SPA (`../web/frontend/`):** Left unmodified while the Python
   app remains runnable in parallel (per migration safety rules). When Python
   is retired, migrate or archive `../web/frontend/` using the mapping below.

## Legacy React SPA → Rust `/api/v1` Migration Map

| Legacy (`../web/frontend/src/api/client.ts`) | Rust `/api/v1` Replacement | Notes |
|---|---|---|
| `POST /api/search` | `POST /api/v1/search` | Adds `retrieval_mode`, `embedding_space_id`, `temporal_policy`, exact half-open byte citations |
| `POST /api/graph/neighbors` | `GET /api/v1/graph/neighborhood?entity_ids=...&max_depth=...` | Enforces hop cap (`1..=4`), row cap, relation allowlist, `facts_date` |
| `GET /api/graph/context/{docId}` | `GET /api/v1/graph/neighborhood?entity_ids={docId}&max_depth=1` | Unified recursive CTE traversal |
| `GET /api/documents/{sourceType}/{docId}` | `GET /api/v1/documents/{corpus}/{source_id}` | Adds version timeline & SHA-256 provenance |
| `POST /api/synthesize` | **Permanently disabled (`410 Gone`)** | Replace with `POST /api/v1/chat` (local evidence-pack + sufficiency checklist) |
| `GET/PUT /api/settings/llm` | **Remove (`SettingsModal.tsx`)** | Remove `llm_base_url`, `llm_api_key`, `openrouter.ai` placeholders completely |
| `POST /api/auth/*` | Bearer token / RBAC (`reader`, `reviewer`, `admin`) | Enforced whenever `--allow-remote` is set |

## Role-Based Auth (RBAC)

`frenchadmin serve` supports both:
- Single bearer token via `privacy.auth_token_env` (defaults to `admin` role for
  backward compatibility).
- Role-scoped bearer tokens via environment variables:
  - `FRENCHADMIN_TOKEN_READER` — `GET /healthz`, `GET /readyz`, `GET /api/v1/corpora`,
    `POST /api/v1/search`, `POST /api/v1/search/debug`, `POST /api/v1/chat`,
    `GET /api/v1/graph/neighborhood`, `GET /api/v1/documents/...`, `GET /api/v1/decisions/...`,
    `GET /api/v1/reviews`.
  - `FRENCHADMIN_TOKEN_REVIEWER` — all `reader` permissions plus `POST /api/v1/reviews/{item_id}`.
  - `FRENCHADMIN_TOKEN_ADMIN` — all `reviewer` permissions plus `GET /metrics`.

## TLS Reverse Proxy Requirement

`frenchadmin serve` binds `127.0.0.1:8080` (loopback only) by default. Any
remote deployment must:
1. Pass `--allow-remote` and configure `privacy.tls_terminated_by_proxy = true`.
2. Terminate TLS 1.3 at a reverse proxy (Caddy, nginx, or Traefik) forwarding
   to loopback.
3. Supply bearer tokens only through environment variables, never in TOML or
   client-side source code.
