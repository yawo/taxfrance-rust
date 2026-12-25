# Application API, CLI and MCP adapters

## Purpose and public interface

Expose typed search/chat/document/graph/jobs/evaluation actions to the existing UI, CLI users and agent clients. MCP wraps the same application service methods; it does not bypass authorization or privacy policy.

## Current Python surface (migration baseline)

[INFERRED: `web/app.py`, `web/routers/`, `web/frontend/src/api/client.ts`] Current routes use `/api`, not `/api/v1`: `GET /api/health`; `POST /api/auth/register|login`; `GET /api/auth/me`; `GET|PUT /api/settings/llm`; `POST /api/search` (no auth); `POST /api/graph/neighbors`; `GET /api/graph/subgraph|context/{doc_id}`; `GET /api/documents/{source_type}/{doc_id}`; `GET /api/crossrefs`; and `POST /api/synthesize` (optional JWT, SSE remote completion). There is no current jobs, config, corpus/subset management, search-debug, reviews, decisions, eval, citation-span, version-timeline, `/healthz`, `/readyz` or `/metrics` API, and no MCP adapter. CORS is currently `*` with credentials, search is unauthenticated, and `/api/synthesize` can forward user query/context to a user-configured remote LLM. The target `/api/v1` contract below is a breaking replacement; migration either serves both namespaces temporarily behind an explicit version adapter or updates the SPA contract before cutover, while removing the remote synthesis path.

## HTTP contract

Base path `/api/v1`; JSON request/response; errors use `{code,message,request_id,retryable,details}`. OpenAPI is generated from route DTOs and pinned in CI.

| Method and route | Input/output | Notes |
|---|---|---|
| `POST /search` | query, corpora, optional facts date/period, filters, top-k → ranked hits with score breakdown and citations | Search only; no answer synthesis |
| `POST /search/debug` | same request → query expansion, candidate sets, lexical/dense/sparse ranks, fusion, reranker, graph and authority contributions | Admin only; never retains private query text |
| `POST /chat` | conversation turn, date/facts, prior turn token → answer sentences with citations, uncertainty and follow-up fields | Local model path by default; no remote forwarding |
| `GET /documents/{corpus}/{source_id}` | ID + optional date → typed document/version, hierarchy, source provenance | Raw content bounded/paginated |
| `GET /documents/{corpus}/{source_id}/versions` | source ID → timeline and version diffs | Include date policy and temporal gaps |
| `GET /graph/neighborhood` | entity IDs, depth ≤ configured cap, relation/date filters → nodes/edges/paths | Enforce row and time budgets |
| `GET /config/schema` / `GET /config` / `PUT /config` | schema and current revision; validated patch → new named revision | Admin only; secrets are references only and never returned; audit record |
| `GET /corpora` / `GET /corpora/{corpus}` | feed/snapshot, last verified artifact, quarantine, active generation, subset membership, model status | Show not-ingested distinctly from empty |
| `GET /subsets` / `POST /subsets` | list/select manifests; build or verify subset job | Admin write; manifest and output digest pinned |
| `POST /jobs` / `GET /jobs/{id}` / `POST /jobs/{id}/cancel` | job spec/status | Authenticated admin role for ingestion |
| `GET /decisions/{id}` | decision inspector result | Public-ingest decision only; no user-state payload by default |
| `GET /reviews` | state, kind, corpus and priority filters → pending public-corpus review items | Only target-resolution and relation-classification items; no user-state queue |
| `POST /reviews/{item_id}` | accept/reject/correct/defer + reason and optional corrected target/relation | Append-only review event; update current projection transactionally |
| `POST /eval/runs` / `GET /eval/runs/{id}` | suite/build → run/report | Admin only |
| `GET /healthz`, `/readyz`, `/metrics` | readiness/metrics | Metrics restricted to trusted network |

All outputs use stable source IDs, version IDs, non-empty half-open UTF-8 byte spans `[start, end)` into immutable normalized text, the source artifact/member/element locator, human-readable source links and publication/effective dates. Raw-member offsets are optional and are returned only when proven. Pagination uses opaque cursor tied to query fingerprint. Accept `Idempotency-Key` on job/review writes.

## MCP tools

Initial tool names and typed schemas:

- `search_legal_sources(query, corpora, facts_date, period, filters, limit)`
- `get_document(corpus, source_id, facts_date)`
- `get_document_versions(corpus, source_id)`
- `get_graph_neighborhood(entity_ids, relation_types, max_depth, facts_date)`
- `get_ingest_job(job_id)` and `get_corpus_status(corpus?)`
- `list_review_items(state, kind, corpus, limit)` and `submit_review(item_id, decision, corrected_target, relation_kind, note)`
- `run_eval(suite_id)` (admin only)

MCP server uses local transport by default. Remote transport requires authenticated TLS and explicit operator configuration. Tool descriptions require the caller to pass facts date when giving applicability conclusions. No MCP resource may expose raw private query history unless an authenticated local user explicitly opts in.

## CLI

`rust serve`, `rust ingest plan|run|resume`, `rust corpus status`, `rust subset build|verify|diff`, `rust config validate|show`, `rust db migrate|check`, `rust eval run|parity`, `rust models verify`, and `rust doctor`. `doctor` checks schema version, model digest, tokenizer, profile capabilities, FTS/vec extension and privacy configuration; it makes no network request unless requested. CLI/API mutations use the same validated application services and audit path; CLI never prints stored secrets.

## Storage and operations

API job/review history uses the schemas from `ingestion.md` and `decider.md`, plus an audit table with actor, action, object IDs, timestamp and before/after digest. SQLite is single-host; concurrent writer queue is serialized. PostgreSQL uses transaction boundaries and row-level access checks for shared deployments.

## Failure, performance and telemetry

Return `409` for stale document version/review, `422` for invalid dates/filter/schema, `429` for bounded queue saturation, `503` for unavailable model/index, `504` for timeout, and stable error codes. Apply query and result byte limits, request deadline, graph-depth cap, top-k cap and per-user token budget. Trace route, plan stages and storage profile; redact query text and facts from logs/traces.

## Test plan

OpenAPI schema snapshots, route validation, auth/role matrix, idempotency/replay, cursor mismatch, oversized payload, UTF-8 spans, MCP schema/transport contract, no-hosted-network policy tests, and service conformance with both storage profiles. Add compatibility tests for migrating the current `/api/...` frontend calls and explicit rejection of legacy remote-synthesis forwarding. Test cancellation and rate-limited queue behavior. No public admin endpoint without explicit auth.
