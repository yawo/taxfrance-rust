# Phase 2 — target architecture

## Architecture decision

[DECISION] Use ports and adapters with one domain model, one retrieval contract, and two storage profiles. Production graph data lives in PostgreSQL edge tables. Do not retain FalkorDB in the final production path. Rejected: Apache AGE (adds extension/PG-major compatibility and deployment concerns for shallow typed traversals), FalkorDB (another store and consistency boundary), and Memgraph (another store plus a source-available BSL license for current Community versions).

[INFERRED: `CROSSREFERENCE.md`, `database/graph_manage.py`, `web/services/retrieval.py`] A historical project snapshot lists 74,494 LEGI documents, 60,654 JADE documents and 6,309 BOFiP documents, roughly 141,457 total. It is dated 2026-04-27 and is not a current DB measurement. Existing query code expands from a small top-k set with shallow neighbors and temporal/source filters; no evidence shows long, arbitrary path analytics. Therefore indexed relational edges and bounded recursive CTEs fit the observed workload pending query-plan proof.

### Graph-store decision matrix

| Candidate | Query/model fit | Operational and license facts | Decision |
|---|---|---|---|
| PostgreSQL edge tables + recursive CTE | Excellent for 1–2 hop expansion, date predicates and joins to chunks in the same transaction | `[VERIFIED, 2026-12-21; PostgreSQL documentation]` Recursive `WITH` supports graph/path traversal; PostgreSQL project license is permissive. No separate sync. [Recursive query docs](https://www.postgresql.org/docs/current/queries-with.html), [license](https://www.postgresql.org/about/licence/). | **Choose.** Typed edges and B-tree indexes match current query shape. |
| Apache AGE | Cypher-like graph extension; possible if traversal patterns become much deeper | `[VERIFIED, 2026-12-21; Apache AGE releases and license]` Apache-2.0; current repo shows PostgreSQL-major-specific 1.8.0 release candidates, while stable branches vary by PG major. [Releases](https://github.com/apache/age/releases), [license](https://github.com/apache/age/blob/master/LICENSE). | Reject for v1: extension lifecycle and upgrade coupling are unjustified for measured graph size/patterns. |
| FalkorDB | Strong graph traversal and vector/fulltext capabilities | `[VERIFIED, 2026-12-21; official GitHub release page]` Actively released v6.4.0 on Dec 15, 2026; from 6.2 it is dual-licensed SSPLv1 or AGPLv3. [Releases and license](https://github.com/FalkorDB/FalkorDB/releases). | Keep only as migration comparison; second data store is not justified by shallow expansion. |
| Memgraph Community | Cypher, in-memory graph and streaming workloads | `[VERIFIED, 2026-12-21; official docs, GitHub license and releases]` Active v3.13.1 release page; Community is BSL 1.1 with Apache 2.0 change date defined per version, not an OSI open-source license today. [Releases](https://github.com/memgraph/memgraph/releases), [license FAQ](https://memgraph.com/docs/database/help-center/faq), [repository license](https://github.com/memgraph/memgraph/blob/master/LICENSE). | Reject: no query need that offsets an additional service and license review. |

Revisit only if production profiling shows CTE latency above the stated budget, graph traversal exceeds depth 2 as a normal query, or graph algorithms become a product feature. Benchmark with anonymized query shapes and real edge cardinality first.

This is a provisional v1 choice, not a result proven by the historical document count: edge cardinality, production query mix and PostgreSQL plans are missing. M3 must collect those measurements on the pinned subset and run the representative traversal suite before the production graph adapter is accepted. If it misses the latency/row budget, keep PostgreSQL as source of truth and evaluate a graph adapter behind `GraphStore` rather than silently promoting the CTE design.

## System diagram

```mermaid
flowchart TB
  subgraph bin[One Rust application binary]
    CLI[CLI commands]
    API[Axum HTTP API]
    MCP[MCP adapter]
    Jobs[Job runner / content-hash DAG]
    Domain[Typed domain and policy]
    Retrieval[Hybrid retrieval / temporal policy]
    Model[Embedder, Decider and local AnswerGenerator ports]
    UI[Existing React/Vite build served as static assets]
  end
  CLI --> Jobs
  API --> Retrieval
  MCP --> API
  API --> UI
  Jobs --> Domain
  Retrieval --> Domain
  Jobs --> Model
  Retrieval --> Model
  Domain --> SQLite[(SQLite + FTS5 + sqlite-vec)]
  Domain --> PostgreSQL[(PostgreSQL + pgvector)]
  Jobs --> DILA[DILA artifact feeds]
  Model --> Weights[Local pinned model files]
```

## Workspace and deployment profiles

```text
rust-workspace/
  crates/domain/                 IDs, temporal types, domain events
  crates/ports/                  async storage/model/corpus traits
  crates/pipeline/               job DAG, manifests, orchestration
  crates/corpus-dila/            HTTP feed and archive adapters
  crates/parser/                 XML/HTML normalizers, chunking, refs
  crates/embedding/              model-space registry and fastembed adapter
  crates/decider/                policy, protocol adapter and decision modules
  crates/generation/             local-only answer generation and citation validation
  crates/store-sqlite/           SQLite schema, FTS5, sqlite-vec, graph CTE
  crates/store-postgres/         PostgreSQL, pgvector, graph CTE
  crates/retrieval/              query plan, fusion, reranking
  crates/server/                 Axum routes and auth
  crates/mcp/                    tool surface over application services
  crates/cli/                    install, ingest, subset, verify, eval, serve
  web/                           existing React/Vite app; generated assets
```

| Profile | Contract |
|---|---|
| `dev` | One binary; SQLite file or `:memory:`; FTS5; statically registered `sqlite-vec` for dense vectors; adjacency tables for graph; bundled test data. No Docker. |
| `prod` | PostgreSQL + pgvector; relational graph tables; local model weights; Axum API and background jobs in the same binary or separate process roles using the same build. Object storage is optional for immutable source artifacts. |

Both profiles implement the same public ports. Configuration validation rejects profile-only options used with the wrong profile. No data migration is inferred from configuration alone: `rust migrate` writes a new schema and `rust import-legacy` creates a staged copy.

The target SQLite adapter uses `rusqlite` with bundled SQLite and the official `sqlite-vec` Rust crate statically registered at connection startup. `[UNVERIFIED]` The current upstream Rust example uses an extension-function transmute that predates `rusqlite`'s newer typed registration API. M0 must prove an ABI-safe registration shim against the pinned versions before the dev profile is accepted; until then, the adapter is a design target, not a demonstrated build. `rusqlite` operations run on a bounded blocking pool; they are not called directly from async executor threads. SQLx is the PostgreSQL adapter only. This avoids runtime extension loading and keeps the dev profile's vector capability explicit.

## Rust port signatures

The signatures are contracts; concrete DTO definitions live in `domain` and `ports`. Storage methods return owned domain records and explicit cursors. Use static generic dispatch in core code; adapter enum selection occurs at startup. `async_trait` may be used only if needed for trait objects, otherwise use associated future/GAT style.

```rust
pub trait DocumentStore: Send + Sync {
    async fn put_source(&self, source: SourceArtifact) -> Result<(), StoreError>;
    async fn put_document_version(&self, document: LegalDocument, version: LegalVersion)
        -> Result<WriteOutcome, StoreError>;
    async fn put_text_units(&self, units: Vec<TextUnit>) -> Result<(), StoreError>;
    async fn get_document(&self, id: DocumentId) -> Result<Option<DocumentView>, StoreError>;
    async fn get_version(&self, id: VersionId) -> Result<Option<LegalVersion>, StoreError>;
    async fn list_versions(&self, id: DocumentId) -> Result<Vec<LegalVersion>, StoreError>;
    async fn select_as_of(&self, id: DocumentId, date: NaiveDate) -> Result<TemporalSelection, StoreError>;
    async fn select_period(&self, id: DocumentId, period: DateRange)
        -> Result<Vec<TemporalSegment>, StoreError>;
}

pub trait VectorIndex: Send + Sync {
    async fn upsert(&self, space: EmbeddingSpaceId, rows: Vec<EmbeddedUnit>) -> Result<(), StoreError>;
    async fn search(&self, space: EmbeddingSpaceId, query: &[f32], filter: SearchFilter, limit: usize)
        -> Result<Vec<VectorHit>, StoreError>;
}

pub trait LexicalIndex: Send + Sync {
    async fn upsert(&self, rows: Vec<LexicalUnit>) -> Result<(), StoreError>;
    async fn search(&self, query: &NormalizedQuery, filter: SearchFilter, limit: usize)
        -> Result<Vec<LexicalHit>, StoreError>;
}

pub trait GraphStore: Send + Sync {
    async fn add_mentions(&self, mentions: Vec<Mention>) -> Result<(), StoreError>;
    async fn accept_relations(&self, edges: Vec<RelationEdge>) -> Result<(), StoreError>;
    async fn neighborhood(&self, seeds: &[EntityId], max_depth: u8, filter: GraphFilter)
        -> Result<Vec<GraphPath>, StoreError>;
}

pub trait Embedder: Send + Sync {
    fn space(&self) -> &EmbeddingSpace;
    async fn embed(&self, inputs: &[EmbeddingInput]) -> Result<Vec<EmbeddingOutput>, ModelError>;
}

pub trait Extractor: Send + Sync {
    fn parse_member(&self, input: &MemberReader, format: CorpusFormat) -> ParseReport;
    fn references(&self, text: &TextUnit, context: &ReferenceContext) -> Result<Vec<Mention>, ParseError>;
}

pub trait Decider: Send + Sync {
    async fn decide(&self, request: DecisionRequest) -> Result<DecisionResult, ModelError>;
}

/// Local-only generation. This port has no hosted implementation.
pub trait AnswerGenerator: Send + Sync {
    fn model_id(&self) -> &str;
    async fn generate(&self, request: AnswerRequest) -> Result<GeneratedAnswer, ModelError>;
}

pub trait ReviewQueue: Send + Sync {
    async fn list(&self, filter: ReviewFilter, limit: usize) -> Result<Vec<ReviewItem>, StoreError>;
    async fn submit(&self, event: ReviewSubmission) -> Result<ReviewEvent, StoreError>;
}

pub trait CorpusAdapter: Send + Sync {
    fn corpus(&self) -> Corpus;
    async fn list_artifacts(&self, cursor: Option<SourceCursor>) -> Result<ArtifactPage, SourceError>;
    async fn fetch(&self, artifact: &ArtifactRef) -> Result<VerifiedArtifact, SourceError>;
}
```

These are the canonical application ports. The parser module calls `Extractor::parse_member`; its `Chunker` is an internal pipeline component, not a second store/extraction port. Cross-reference parsing is `Extractor::references`; candidate resolution is a module service (`ReferenceResolver`) and is not an alias for extraction. `ReviewQueue` accepts only public-corpus target-resolution and relation-classification items. `AnswerGenerator` is local-only; if no validated local generator is installed, chat returns a cited evidence pack or asks/refuses rather than calling a hosted model.

## Embeddings and lexical model

`[VERIFIED, 2026-12-21; BAAI model card]` The configured model is `BAAI/bge-m3`; the model card gives 1024-dimensional dense embeddings, up to 8192 tokens and multilingual dense/sparse/ColBERT representations. See [model card](https://huggingface.co/BAAI/bge-m3). The repository’s 384-dimension README value conflicts with this. Before import, query actual stored dimensions and compare a golden Python vector. `[INFERRED: `database/database_manage.py`]` Current Python stores dense vectors in per-model columns `embeddings_<model>` directly on the chunk tables and sparse weights in JSONB, with no `embedding_space`; the model-space registry and separate space tables below are target design.

`[VERIFIED, 2026-12-21; fastembed-rs project and docs.rs]` `fastembed-rs` has current 8.0.0 docs and lists BGE-M3 support; the project is Apache-2.0 and had a 7.8.2 release on Dec 9 before the 8.0 line. See [crate docs](https://docs.rs/crate/fastembed/latest) and [upstream](https://github.com/Anush008/fastembed-rs). `[DECISION]` Use FastEmbed for the first local ONNX path, pinned by crate version, model artifact revision and SHA-256. CPU is required; GPU is an optional profile only after parity and build support are proven. Reject Candle/llama.cpp for embeddings in v1 because they add separate model behavior without a concrete model need.

Use the dense BGE-M3 vector for ANN and use its sparse output as a complement to French FTS. Keep FTS for exact codes, punctuation-rich references and user terms; BGE sparse lexical weights add synonym/semantic term coverage. Fuse with RRF initially, then evaluate weighted fusion. Do not use ColBERT in v1 because it stores a larger token-level representation and no observed retrieval gap justifies it.

`[DECISION]` Use pgvector only in the first production profile; do not add pgvectorscale yet. The historical corpus note is about 141k documents, but there are no live vector/chunk counts, query plans or vector p95 measurements to justify another index extension. Benchmark pgvector against exact search before revisiting.

`[DECISION]` New canonical chunk IDs and artifact fingerprints use SHA-256. Preserve Python’s xxh64 seed-2025 value as legacy metadata in import/parity reports, not as the new primary identity. That avoids treating a non-cryptographic, 64-bit hash as content identity and avoids a production dependency solely for one compatibility field.

### Embedding space identity

```text
space_id = sha256(
  model_repo + model_revision + model_file_digest + tokenizer_digest +
  pooling + normalization + input_prefix + chunker_version + canonicalizer_version
)
```

Store `space_id` on every vector row, plus dimension, distance metric, runtime version and quantization. New model or text construction gets a new space; build and validate alongside the old space, then atomically switch active alias. Never mix spaces in one ANN query. Re-embed when model weights, tokenizer, pooling, prefix, normalization, canonicalized source fields, or chunk boundaries change.

## Idempotent pipeline DAG

```mermaid
flowchart LR
  A[Discover manifest] --> B[Download and verify bytes]
  B --> C[Extract archive members]
  C --> D[Parse and normalize]
  D --> E[Chunk]
  E --> F[Embed per space]
  D --> G[Extract mentions]
  G --> H[Resolve / decide]
  F --> I[Build indexes]
  H --> I
  I --> J[Snapshot fingerprint and publish]
```

Each node is keyed by `(input_digest, transform_name, transform_version, config_digest, dependency_fingerprints)`. `run_id` is operational; it is not content identity. Persist node state `planned/running/succeeded/failed/skipped`, lease, attempt count, error code, outputs and output digest. Write output to a staging generation and promote only after validation. A retry of the same key is a no-op if output digest matches; otherwise quarantine as non-determinism.

### DILA update policy

- Discover remote manifests on every run; store listing snapshot and exact source cursor.
- Download to `.partial`, fsync, validate source MD5 when supplied (BOFiP), compute local SHA-256, then atomic rename.
- Treat a delta as an update event, not a deletion sweep. Deactivate only explicit upstream tombstones or a validated stock reconciliation.
- Stock reconciliation builds a new source generation; compare IDs, versions and hashes, then publish atomically.
- For BOFiP, parse real CSV with quoting; use monthly stock plus weekly fluxes per current DGFiP documentation.
- Keep tombstone/withdrawal provenance and never erase old version evidence.

[INFERRED: `download_and_processing/smart_process_tax.sh`, `files_processing.py`] Current Python instead runs a shell script once per process that deletes source archives, filters by hard-coded filename/content regexes into `data/selected`, and removes processed DILA XML files in `finally`; resume is an integer index JSON. The target DILA policy above deliberately retains raw bytes, records pinned manifests and uses content-addressed nodes/generations; those current destructive behaviors are not preserved.

## Configuration and extensibility

[DECISION] Use schema-validated TOML for deployment, subset manifests and versioned declarative rule packs for corpus mappings, reference patterns, retrieval weights, prompts, and thresholds. JSON is the wire/report format. No embedded scripting and no WASM plugin layer. Rejected: Rune/Rhai/Lua/WASM dynamic code because current variation is data/configuration; they add an execution/sandbox surface, debugging/versioning burden and hot-reload state for no needed behavior. Declarative rule packs have no arbitrary code execution (smallest sandbox), compile to typed Rust structs (typing and performance), fail with typed validation errors (debuggability), run against committed fixture suites in CI (testability), and hot reload is opt-in by atomically swapping a complete content-hashed validated revision. Rule packs are compiled into typed structs, validated against fixture suites, content-hashed, and activated as a named revision.

Example:

```toml
[storage]
profile = "dev"
sqlite_path = "./state/frenchadmin.sqlite3"

[models.embedding]
provider = "fastembed"
model = "BAAI/bge-m3"
revision = "PINNED_COMMIT_OR_TAG"
device = "cpu"
batch_size = 16

[privacy]
hosted_jev_ingest_enabled = false
retain_user_queries = false

[retrieval]
default_max_hops = 1
require_facts_date_for_applicability = true
```

Validation fails on an unpinned model revision in production, vector dimension mismatch, unsafe external URLs, unknown corpus mapping version, or a hosted Jev request outside public-text ingestion. There is no setting for hosted answer generation.

## Concurrency, errors and observability

- Bounded async worker pools per stage; CPU XML workers, independent model batch worker, and DB writer pool. Back-pressure is explicit; never queue unlimited source text or vectors in memory.
- Error classes: `Source`, `Integrity`, `Parse`, `Temporal`, `Model`, `Store`, `Policy`, `Cancelled`. Retry only transient network/serialization/deadlock errors; permanent parse errors go to quarantine with member hash and bounded excerpt.
- Structured logs include run, node, source, digest prefix and duration; do not log raw user query or client facts by default.
- Trace pipeline stages and interactive request spans. Metrics include bytes, docs, chunks, mentions, unresolved refs, throughput, retries, embedding latency, DB batch size, queue depth, retrieval stage latency and privacy-policy blocks.
- Cancellation is cooperative at artifact and batch boundaries. Shutdown drains DB transactions, persists job state, then exits.

## Conformance and unavoidable differences

Run the same trait-level suite against SQLite and PostgreSQL for identity, date selection, graph paths, writes, deletes/tombstones, and result DTO shape.

| Behavior | Difference | Allowed tolerance |
|---|---|---|
| FTS | SQLite FTS5 `unicode61`/porter does not match PostgreSQL French stemming | Exact result intersection and rank correlation measured on French fixtures; no universal equality assertion. FTS5 porter is English-oriented per [SQLite FTS5 docs](https://www.sqlite.org/fts5.html). |
| Dense vector | SQLite dev uses exact cosine over rows prefiltered by corpus/version/date; pgvector production uses ANN | Exact top-k in tiny mode; recall@k ≥ 0.98 for test corpus vs exact baseline in prod index, approved per index parameters |
| Sparse BGE | PG can use native sparse vector if pinned pgvector supports the required format; SQLite path can calculate sparse scores in adapter or skip behind a profile capability flag | Same result schema; score/rank deltas measured. Do not silently claim sparse parity if disabled |
| Floating point | BLAS/ONNX device kernels vary | Per-vector cosine delta ≤ 1e-4 CPU golden; GPU tolerance separately measured |
| Date range | SQLite and PG date types differ in coercion | Domain uses parsed `NaiveDate`; malformed dates rejected before adapter |

`[VERIFIED, 2026-12-21; SQLite FTS5 reference]` FTS5 defaults to Unicode tokenization and documents the Porter stemmer; it does not provide a French-specific stemmer. Dev is useful for workflows and deterministic tests, not as the production French lexical ranking oracle.
