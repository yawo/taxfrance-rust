# Phase 4 — detailed module specifications

Each module below defines its contract, storage, algorithm, configuration, failures, budgets, telemetry and validation plan. Shared profile behavior and conformance tolerances are in [Phase 2](../02-architecture.md); end-to-end search and answer rules are in [Phase 5](../05-retrieval.md).

Current Python behavior is recorded as a parity/migration baseline in each relevant spec; the DDL, APIs, model registry, temporal intervals and privacy rules in these specs are the Rust target, not a description of the existing Python schema or service. Modules share the canonical tables in [corpus-storage](corpus-storage.md) and the artifact/job tables in [ingestion](ingestion.md); DDL shown for one profile adapts identifiers, dates and JSON types as listed below.

| Module | Spec |
|---|---|
| Source acquisition, DAG and resumability | [ingestion.md](ingestion.md) |
| Canonical corpus storage | [corpus-storage.md](corpus-storage.md) |
| XML/HTML parsing and chunking | [parser-chunker.md](parser-chunker.md) |
| Reference extraction and relation graph | [cross-reference.md](cross-reference.md) |
| Embedding and vector index | [embedding-index.md](embedding-index.md) |
| Decision framework and Jev protocol | [decider.md](decider.md) |
| Per-decision-point verdicts | [decision-points.md](decision-points.md) |
| Evaluation and Python/Rust parity harness | [parity-evaluation.md](parity-evaluation.md) |
| HTTP, CLI and MCP service boundary | [api-mcp.md](api-mcp.md) |

## Shared public error and provenance rules

Every method returns a typed error with a stable machine code, retryability and safe diagnostic fields. Errors do not carry full source text or user prompts by default. Every derived record points to source artifact digest, source ID/member, transform name/version, and parent fingerprint. Mutation endpoints require idempotency keys and return a durable operation ID.

## Shared schema conventions

- PostgreSQL uses `uuid`, `date`, `timestamptz`, `bytea`, `jsonb`, `bigint`, `text`, `vector(n)` / `sparsevec(n)` (only after pinned-extension verification).
- SQLite uses `TEXT` for UUID/JSON/date, `INTEGER` for ordinal/counters, `BLOB` for digests/raw bytes, FTS5 for lexical data, and one `sqlite-vec` virtual table per embedding dimension/space family.
- Store dates in ISO-8601 / native `date`; never compare date strings lexically before parse validation.
- Use `ON DELETE RESTRICT` for source identity and versions. Explicit retention jobs create tombstone state; they do not cascade away evidence.
