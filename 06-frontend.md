# Phase 6 — frontend and application interfaces

## Technology decision

[INFERRED: `web/frontend`] The project already has a React/Vite SPA with search, history, graph, cross-reference, document detail and settings surfaces. `[DECISION]` Keep the existing web frontend and let the Rust binary serve its built assets and JSON API. Rejected: Dioxus/Leptos rewrite (unnecessary loss of working UI and duplicates frontend effort); Tauri (desktop packaging is not required by the input); server-rendered Rust UI (does not improve existing interface). Keep Vite as the asset build step; production can package assets beside or embedded in the binary.

## Current Python frontend baseline (migration input)

[INFERRED: `web/frontend/src/App.tsx`, `src/api/client.ts`, `src/hooks/`, `src/components/`] Current SPA routes are `/login`, `/` (search/synthesis), `/graph`, `/crossrefs` and `/documents/:sourceType/:docId`; protected routes require JWT login. Components/surfaces are SearchBar/SearchPage, FilterPanel, ResultsPanel, SynthesisPanel, HistoryPanel, GraphVisualization, CrossRefTable, DocumentDetail, LoginPage, SettingsModal and Layout. The client calls `/api/search`, `/api/synthesize` (SSE), `/api/graph/neighbors`, `/api/graph/context/{doc_id}`, `/api/documents/{source_type}/{doc_id}`, `/api/crossrefs`, `/api/auth/*` and `/api/settings/llm`; there is no API client for `/api/v1`, jobs, reviews, decisions, eval or version timelines. SettingsModal edits user LLM model/base_url/API key, and current synthesis streams remote prose. The browser stores JWT under `frenchadmin_token` and up to 50 query/synthesis history entries under `frenchadmin_history` in `localStorage`; theme and onboarding state are also local. Current frontend tests are absent. The target screens and data contracts below are the migration requirements; replace history storage with retention-disabled/exportable local storage and remove remote-LLM settings before user data is handled.

## Screens and required behavior

| Screen | Spec |
|---|---|
| Config editor | Schema-driven fields with inline validation, secret references (never display stored secret), profile capability summary, privacy boundary warning for hosted public-text ingest. Save creates config revision and audit record. |
| Corpus manager | LEGI/BOFiP/JADE feed status, source snapshot, last verified artifact, jobs, quarantine, model/index generation, subset manifest and active generation. Show “not ingested” distinctly from “empty corpus.” |
| Chat | Facts date/tax period selector before applicability claims; sentence citations open a source drawer with source ID, exact span, version dates and source link. Hover/focus shows citation preview. Refusal and missing-fact states are first-class. |
| Graph explorer | Expand neighborhood, date slider, corpus and relation-kind filters, explicit vs inferred edge styles, provenance panel and path explanation. Limit depth and show truncation. |
| Document reader | Hierarchy navigation, raw/display toggle for admins, version timeline, effective-date range, publication date, source artifact provenance and side-by-side version diff. |
| Search debug | Query parse, temporal filters, candidate sets, lexical/dense/sparse ranks, fusion, reranker score, authority contribution, graph additions, exclusions and “why this result.” Admin-only. |
| Review queue | Show pending public-corpus target-resolution and relation-classification items, raw mention in context, candidates, evidence/route and version date. Accept/reject/correct/defer with reviewer and reason; save appends an immutable review event. User-specific answer sufficiency is never queued or retained. |
| Decision inspector | Task, candidate list/order, backend/model/policy versions, raw/calibrated probability, threshold, margin, outcome/abstain reason, cache hit and public-input digest. Never show private state unless locally authorized and explicitly retained. |
| Eval dashboard | Build/suite/model fingerprint, metrics and slices, calibration plot, parity diffs, accepted expected changes, regressions and report export. No aggregate-only green check. |
| Job monitor | DAG stage state, throughput, retries, artifacts, quarantine, logs by structured event, cancel/resume and active generation. No raw text in default logs. |

## Interaction, accessibility and design contract

- Preserve existing navigation and visual system; introduce a compact persistent scope bar for corpus + facts date.
- Use tables for relations/versions; display document identifiers in copyable monospaced text.
- Keyboard-operable citation popovers and graph controls; focus remains in dialogs; no hover-only legal evidence.
- Distinguish dates with labels (“effective from”, “published on”, “decision date”), never color alone.
- Show source/provenance and model-derived status as visible badges, with accessible descriptions.
- Long-running jobs and evals have progress states, not spinner-only UI. Support reduced motion.
- Source text is presented as source content; escape/strip active HTML and sanitize external URLs.

## HTTP and MCP surface

Use API routes and DTOs defined in [api-mcp.md](04-specs/api-mcp.md). UI never connects directly to model API or database. It calls target `/api/v1` with authenticated session and CSRF protection for state-changing requests; the current `/api/...` client is a migration baseline only. CLI and MCP share service contracts. Every screen surfaces stale generation / profile capability state.

## Data contracts and state

- Search hit: `document_id`, `version_id`, `chunk_id`, exact span, dates, source link, `scores{fts,dense,sparse,fused,rerank,graph,authority}`, and status flags.
- Citation: stable span ID, source title, corpus, source identifier, publication/effective dates, validity state, exact normalized-text snippet and source artifact/member/element locator; raw member offsets are shown only when proven.
- User chat history is local and retention-disabled by default; allow export/delete. Avoid storing client details in server logs or analytics.
- Review labels are versioned, attributable and exportable as eval fixtures. A reviewer’s label does not overwrite the system’s prior output.

## Frontend validation

Contract tests for response schemas, error/empty/loading states, authorization and settings validation; migration tests for current `/api` routes versus target `/api/v1`; accessibility checks for keyboard and screen-reader labels; visual checks for citation dates and diffs; end-to-end flows for search → source span, version diff, graph expansion, relation review, eval and job resume. Assert no settings field can configure a remote answer endpoint. These are acceptance requirements for implementation, not run as part of this spec authoring turn.
