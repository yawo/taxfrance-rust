# Embedding and vector index

## Purpose and interface

Generate vectors with reproducible model-space metadata and provide profile-specific dense/sparse candidate retrieval.

```rust
pub struct EmbeddingInput { pub chunk_id: ChunkId, pub text: String }
pub struct EmbeddingOutput { pub chunk_id: ChunkId, pub dense: Vec<f32>, pub sparse: Vec<(u32,f32)> }

pub trait Embedder {
    fn space(&self) -> EmbeddingSpace;
    async fn embed(&self, inputs: &[EmbeddingInput]) -> Result<Vec<EmbeddingOutput>, ModelError>;
}
```

## Current Python baseline (parity oracle)

`[INFERRED: `utils/chunking_and_embedding.py`, `database/database_manage.py`, `web/services/embedding.py`, `web/services/sparse_embedding.py`]` Current dense embeddings use Hugging Face `SentenceTransformer` with `AutoTokenizer` (default `BAAI/bge-m3`, 1024 dims), optional model-specific `passage: ` prefixes, truncation to the effective model token cap, non-finite validation and an optional fallback model. Dense vectors live in per-model columns `embeddings_<sanitized_model>` on uppercase `LEGI`/`JADE`/`BOFIP` chunk tables, with HNSW `m=16, ef_construction=128`; there is no `embedding_space` registry. Current sparse embeddings are generated separately by `add_sparse_embeddings` with FlagEmbedding `BGEM3FlagModel`, decoding top-256 positive lexical token weights to text tokens and storing JSONB `sparse_embedding` with a GIN index. Current query embedding uses the same model column selected by config (`EMBEDDING_COLUMN`). Target model-space isolation, versioned staging and SQLite `sqlite-vec` below replace this scheme.

## Model selection

`[INFERRED: `config/config.py`] Current default is BAAI/bge-m3; current reranker is BAAI/bge-reranker-v2-m3. `[VERIFIED, 2026-12-21; model card]` BGE-M3 is multilingual, dense dimension 1024, supports long inputs (8192 tokens) and offers dense/sparse/ColBERT modes. [BAAI model card](https://huggingface.co/BAAI/bge-m3).

`[DECISION]` First implement local BGE-M3 with FastEmbed/ONNX. Keep cross-encoder reranker behind a separate interface; do not change reranker during embedding parity. Do not choose a smaller model until query-labeled recall and latency benchmarks demonstrate it. Use CPU baseline and optional acceleration after parity. Quantization creates a separate space version and requires retrieval evaluation.

`[VERIFIED, 2026-12-21; FastEmbed 8.0.0 docs]` The crate exposes `Bgem3Embedding` using ONNX Runtime and exposes Qwen3 behind an optional Candle backend. The shared `Embedder` trait is necessary but does not make these the same inference runtime. `[DECISION]` No Jev head is enabled unless its exact encoder and head can run through the same BGE ONNX runtime; the known Qwen3/Candle route does not satisfy that requirement. Rejected: silently adding a second runtime just to make a local Jev-compatible model available.

## Storage

The schemas below are target design, not the current per-model column layout. PostgreSQL uses one table per pinned embedding dimension/space family; no mixed-space search:

```sql
CREATE TABLE embedding_space (
  space_id text PRIMARY KEY, model_name text NOT NULL, model_revision text NOT NULL,
  model_sha256 text NOT NULL, tokenizer_sha256 text NOT NULL, runtime text NOT NULL,
  runtime_version text NOT NULL, dimensions integer NOT NULL, normalized boolean NOT NULL,
  metric text NOT NULL, chunker_version text NOT NULL, input_template_version text NOT NULL,
  state text NOT NULL CHECK(state IN ('building','validated','active','retired'))
);
CREATE TABLE chunk_vector_bge_m3 (
  chunk_id uuid NOT NULL REFERENCES chunk(chunk_pk), space_id text NOT NULL REFERENCES embedding_space(space_id),
  embedding vector(1024) NOT NULL, PRIMARY KEY(chunk_id,space_id)
);
CREATE INDEX chunk_vector_bge_m3_hnsw ON chunk_vector_bge_m3 USING hnsw(embedding vector_cosine_ops);
```

Sparse vectors can be stored in pinned pgvector `sparsevec` only after a startup capability probe and model token-ID mapping test. Otherwise store top weighted sparse terms in a `(space_id, chunk_id, term_id, weight)` table and implement/benchmark sparse dot product. Do not assume BGE sparse output IDs map directly to an ordinary French word lexicon.

SQLite stores metadata in `embedding_space`, plus a `vec0` virtual table per dimension/space family. `sqlite-vec` stores an integer rowid, so keep an explicit map back to stable chunk and space IDs:

```sql
CREATE TABLE vector_row_lookup (
  vector_rowid INTEGER PRIMARY KEY,
  chunk_id TEXT NOT NULL,
  space_id TEXT NOT NULL,
  UNIQUE(chunk_id, space_id)
);
CREATE VIRTUAL TABLE chunk_vector_1024 USING vec0(embedding float[1024]);
```

Use the official Rust `sqlite-vec` crate to compile the C extension into the binary and register it with the SQLite connection at startup; do not use runtime extension loading. FTS5 rows remain separate. In filtered dev queries, apply corpus/version/date filters first and compute exact cosine over that reduced set; `vec0` KNN is an unfiltered candidate path and must not be joined after top-k in a way that can silently drop eligible results. If extension registration fails, startup fails with a capability error rather than advertising a working vector search.

## Algorithm and model lifecycle

1. Resolve exact local model artifact by pinned revision and digest; refuse remote model download in production startup.
2. Tokenize with matching tokenizer files; compare tokenizer IDs against Python golden input.
3. Batch by token count and device memory, not fixed rows alone; preserve input order and chunk ID.
4. Validate dimension, finite values, normalization and sparse token bounds; reject NaN/Inf.
5. Upsert into staging model space; verify count, sample checksums and nearest-neighbor spot checks.
6. Run retrieval evaluation; atomically activate only if the acceptance gate passes.

The same `Embedder` trait must serve BGE and any local Jev-compatible encoder adapter. A Jev head may only be selected if the exact model architecture and head run through the same pinned runtime/artifacts without introducing a second hidden inference stack. If not, it remains a research adapter and is not in the default pipeline.

## Config, failures, budgets and observability

Config: model ID/revision/digest, tokenizer digest, runtime/device, batch tokens, max input, pooling, normalize, prompt prefix, quantization, workers, memory budget and retry. Errors include unsupported operator, model checksum mismatch, tokenizer mismatch, OOM, output dimension mismatch and invalid vector. OOM reduces batch and retries once; it never switches model silently.

Measure tokens/s, batch latency, device memory, model load time, cache hit, invalid vectors, index build time/size and ANN recall vs exact baseline. Set throughput targets only after the hardware and model are known. PostgreSQL vector query must filter by active `space_id` and all legal filters before final top-k rerank.

## Test plan

Golden vectors for French legal strings (short identifier, long article, accented and non-Latin text), Python/Rust cosine parity, same-tokenizer IDs, finite/dimension checks, model digest validation, old/new space isolation and rollback. Compare exact KNN to SQLite and pgvector ANN; property-test sparse dot product against a simple reference implementation. Legacy import/parity tests must record the current `embeddings_<model>` column dimension, HNSW parameters, `passage: ` prefix behavior and top-256 JSONB sparse token mapping rather than assuming BGE-M3 has 384 dimensions.
