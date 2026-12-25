# Canonical corpus storage

## Purpose and public interface

Store source identity, legal/document versions, text units, provenance and temporal selection without conflating a document, its version, or a chunk.

```rust
pub trait DocumentStore {
    async fn put_source(&self, source: SourceArtifact) -> Result<(), StoreError>;
    async fn put_document_version(&self, document: LegalDocument, version: LegalVersion)
        -> Result<WriteOutcome, StoreError>;
    async fn put_text_units(&self, units: Vec<TextUnit>) -> Result<(), StoreError>;
    async fn get_document(&self, id: DocumentId) -> Result<Option<DocumentView>, StoreError>;
    async fn get_version(&self, id: VersionId) -> Result<Option<LegalVersion>, StoreError>;
    async fn select_as_of(&self, id: DocumentId, date: NaiveDate) -> Result<TemporalSelection, StoreError>;
    async fn list_versions(&self, id: DocumentId) -> Result<Vec<LegalVersion>, StoreError>;
    async fn select_period(&self, id: DocumentId, period: DateRange)
        -> Result<Vec<TemporalSegment>, StoreError>;
}
```

This is the canonical `DocumentStore` port from [Phase 2](../02-architecture.md). It returns all version segments across a period and never picks one date implicitly.

## Current Python storage baseline (migration input)

[INFERRED: `database/database_manage.py`, `database/cross_reference_manage.py`, `database/graph_manage.py`] The current database does not implement the canonical tables below. It has:

- Uppercase chunk tables `LEGI`, `JADE`, `BOFIP` with `chunk_id` PK, `doc_id`, `chunk_index`, `chunk_xxh64`, duplicated metadata, `text`, `chunk_text` and per-model `embeddings_<sanitized_model>` vector columns. There is no `legal_document`, `document_version`, `text_unit`, `chunk`, `source_artifact`, `embedding_space` or generation table.
- `chunk_tsv` tsvector maintained by trigger (`title` weight A, `chunk_text` weight B, `french` configuration) with GIN index; `sparse_embedding` JSONB with GIN; HNSW indexes with `m=16, ef_construction=128` on embedding columns; `doc_id` indexes. Model identity is encoded in column names, so spaces cannot be atomically isolated or switched.
- Cross-reference tables `legi_reference_catalog`, `cross_reference_legi_mentions` (PK `mention_hash`), `cross_reference_legi_edges` (PK `(source_type, source_doc_id, target_legi_doc_id)`) and `cross_reference_source_state` (`source_hash`, `catalog_hash`, `pipeline_version`, `graph_sync_ok`). Edges store the current aggregated result, while mention evidence is replaced per source document during inference.
- `insert_data()` deletes all rows for the source `doc_id`s in the batch and upserts by `chunk_id` in one PostgreSQL transaction. Chunk IDs are `{doc_id}_{ordinal}`, hashes are xxh64 seed 2025, and no raw source XML or prior chunk version remains. FalkorDB separately stores document nodes with chunk/embedding arrays; it is not transactionally coupled to PostgreSQL.

The DDL below is the target Rust schema. `rust import-legacy`/migration must read current rows as staged legacy input, preserving raw `doc_id`, metadata and historical counts while generating typed IDs, versions, source artifacts and new content-addressed chunks.

## PostgreSQL DDL (target)

```sql
CREATE TABLE legal_document (
  document_pk uuid PRIMARY KEY,
  corpus text NOT NULL CHECK (corpus IN ('legi','bofip','jade')),
  source_id text NOT NULL,
  document_kind text NOT NULL,
  parent_source_id text,
  title text,
  canonical_uri text,
  raw_metadata jsonb NOT NULL DEFAULT '{}',
  first_seen_at timestamptz NOT NULL,
  UNIQUE(corpus, source_id)
);
CREATE INDEX legal_document_parent ON legal_document(corpus, parent_source_id);
CREATE TABLE document_version (
  version_pk uuid PRIMARY KEY,
  document_pk uuid NOT NULL REFERENCES legal_document(document_pk) ON DELETE RESTRICT,
  version_key text NOT NULL,
  valid_from date,
  valid_to date,
  validity_state text NOT NULL CHECK(validity_state IN ('bounded','open_start','open_end','unbounded','unknown')),
  publication_date date,
  status text NOT NULL,
  source_artifact_id text NOT NULL REFERENCES source_artifact(artifact_id) ON DELETE RESTRICT,
  content_digest text NOT NULL,
  raw_metadata jsonb NOT NULL DEFAULT '{}',
  UNIQUE(document_pk, version_key, content_digest),
  CHECK(
    (validity_state = 'bounded' AND valid_from IS NOT NULL AND valid_to IS NOT NULL AND valid_to > valid_from) OR
    (validity_state = 'open_start' AND valid_from IS NULL AND valid_to IS NOT NULL) OR
    (validity_state = 'open_end' AND valid_from IS NOT NULL AND valid_to IS NULL) OR
    (validity_state = 'unbounded' AND valid_from IS NULL AND valid_to IS NULL) OR
    (validity_state = 'unknown' AND valid_from IS NULL AND valid_to IS NULL)
  )
);
CREATE INDEX document_version_asof ON document_version(document_pk, valid_from, valid_to);
CREATE TABLE text_unit (
  unit_pk uuid PRIMARY KEY,
  version_pk uuid REFERENCES document_version(version_pk) ON DELETE RESTRICT,
  document_pk uuid NOT NULL REFERENCES legal_document(document_pk) ON DELETE RESTRICT,
  unit_kind text NOT NULL,
  ordinal integer NOT NULL,
  source_path text NOT NULL,
  source_element_path text NOT NULL,
  source_member_digest text NOT NULL,
  raw_start bigint,
  raw_end bigint,
  title_context text,
  raw_text text,
  display_text text NOT NULL,
  content_digest text NOT NULL,
  normalizer_version text NOT NULL,
  UNIQUE(version_pk, unit_kind, ordinal, content_digest),
  CHECK((raw_start IS NULL AND raw_end IS NULL) OR
        (raw_start IS NOT NULL AND raw_end IS NOT NULL AND raw_end > raw_start))
);
CREATE INDEX text_unit_document_order ON text_unit(document_pk, version_pk, ordinal);
CREATE INDEX text_unit_digest ON text_unit(content_digest);
CREATE TABLE chunk (
  chunk_pk uuid PRIMARY KEY,
  unit_pk uuid NOT NULL REFERENCES text_unit(unit_pk) ON DELETE RESTRICT,
  chunker_version text NOT NULL,
  ordinal integer NOT NULL,
  byte_start integer NOT NULL,
  byte_end integer NOT NULL,
  chunk_digest text NOT NULL,
  text text NOT NULL,
  CHECK(byte_end > byte_start),
  UNIQUE(unit_pk, chunker_version, ordinal, chunk_digest)
);
```

## SQLite DDL (target dev profile)

```sql
PRAGMA foreign_keys=ON;
CREATE TABLE legal_document (
  document_pk TEXT PRIMARY KEY, corpus TEXT NOT NULL CHECK(corpus IN ('legi','bofip','jade')),
  source_id TEXT NOT NULL, document_kind TEXT NOT NULL, parent_source_id TEXT,
  title TEXT, canonical_uri TEXT, raw_metadata TEXT NOT NULL DEFAULT '{}', first_seen_at TEXT NOT NULL,
  UNIQUE(corpus, source_id)
);
CREATE INDEX legal_document_parent ON legal_document(corpus, parent_source_id);
CREATE TABLE document_version (
  version_pk TEXT PRIMARY KEY, document_pk TEXT NOT NULL REFERENCES legal_document(document_pk),
  version_key TEXT NOT NULL, valid_from TEXT, valid_to TEXT,
  validity_state TEXT NOT NULL CHECK(validity_state IN ('bounded','open_start','open_end','unbounded','unknown')),
  publication_date TEXT, status TEXT NOT NULL,
  source_artifact_id TEXT NOT NULL REFERENCES source_artifact(artifact_id), content_digest TEXT NOT NULL,
  raw_metadata TEXT NOT NULL DEFAULT '{}', UNIQUE(document_pk,version_key,content_digest),
  CHECK(
    (validity_state = 'bounded' AND valid_from IS NOT NULL AND valid_to IS NOT NULL AND valid_to > valid_from) OR
    (validity_state = 'open_start' AND valid_from IS NULL AND valid_to IS NOT NULL) OR
    (validity_state = 'open_end' AND valid_from IS NOT NULL AND valid_to IS NULL) OR
    (validity_state = 'unbounded' AND valid_from IS NULL AND valid_to IS NULL) OR
    (validity_state = 'unknown' AND valid_from IS NULL AND valid_to IS NULL)
  )
);
CREATE INDEX document_version_asof ON document_version(document_pk,valid_from,valid_to);
CREATE TABLE text_unit (
  unit_pk TEXT PRIMARY KEY, version_pk TEXT REFERENCES document_version(version_pk),
  document_pk TEXT NOT NULL REFERENCES legal_document(document_pk), unit_kind TEXT NOT NULL,
  ordinal INTEGER NOT NULL, source_path TEXT NOT NULL, source_element_path TEXT NOT NULL,
  source_member_digest TEXT NOT NULL, raw_start INTEGER, raw_end INTEGER,
  title_context TEXT, raw_text TEXT, display_text TEXT NOT NULL, content_digest TEXT NOT NULL,
  normalizer_version TEXT NOT NULL, UNIQUE(version_pk,unit_kind,ordinal,content_digest),
  CHECK((raw_start IS NULL AND raw_end IS NULL) OR
        (raw_start IS NOT NULL AND raw_end IS NOT NULL AND raw_end > raw_start))
);
CREATE TABLE chunk (
  chunk_pk TEXT PRIMARY KEY, unit_pk TEXT NOT NULL REFERENCES text_unit(unit_pk),
  chunker_version TEXT NOT NULL, ordinal INTEGER NOT NULL, byte_start INTEGER NOT NULL,
  byte_end INTEGER NOT NULL, chunk_digest TEXT NOT NULL, text TEXT NOT NULL,
  CHECK(byte_end > byte_start),
  UNIQUE(unit_pk,chunker_version,ordinal,chunk_digest)
);
```

SQLite uses `TEXT` ISO dates and UUID strings; application validates dates before query. In PostgreSQL, expose a view `active_text_unit` only after a generation switch; never encode “active” by deleting old versions.

## Algorithm and invariants

- `document_pk` is a deterministic UUIDv5 from `(corpus, exact source_id)` or a stored stable UUID; version key is source date/identifier + content digest.
- Keep raw metadata as received plus normalized fields. Schema-version metadata and source artifact link are mandatory.
- Every text unit has a stable locator `(source artifact digest, member path, source element path, unit id)`. Citation offsets are non-empty, half-open UTF-8 byte ranges `[start, end)` into the immutable `display_text` for that unit; raw-member byte offsets are optional and stored only when the parser can prove the mapping. Retain a versioned offset map when one exists. A citation remains verifiable when raw byte mapping is unavailable because its unit, normalized text digest, member digest and element path are immutable.
- Unique chunk IDs are content-addressed from unit/version, chunker version, boundaries and chunk digest. Do not rely on ordinal alone.
- `raw_start`/`raw_end` are optional source-member UTF-8 byte offsets using the same half-open convention. Chunk `byte_start`/`byte_end` are UTF-8 byte offsets in the unit's immutable `display_text`; APIs and citation validation use those canonical offsets.
- `validity_state` distinguishes a proven unbounded endpoint from missing or incomplete source dates. Keep partial source dates in `raw_metadata`; unknown interval rows have no normalized `valid_from`/`valid_to` and cannot prove an applicability match or a gap. Temporal selection returns `One`, `None`, `Ambiguous(Vec<Version>)`, or `UnknownValidity(Vec<Version>)`; caller chooses no implicit tie-break. Period selection returns ordered segments with the same status, and a potentially applicable unknown interval blocks a definitive period conclusion.

## Configuration, failures and observability

Config: ID namespace mapping, valid-date policy, allowed duplicate policy, raw-text retention and schema version. Reject ID collisions, missing source provenance, negative offsets, offset past member length, unparseable dates, overlapping effective versions marked as exclusive, and document kind mismatch. Record writes/no-op dedup, collisions, temporal gaps/overlaps, source generation and version count.

Performance goal: batched upsert, no per-unit round trips; benchmark throughput on medium fixture and full sample. Index build is separate from row import. Ensure queries for a known document/version and `as_of` are indexed.

## Test plan

Unit/property tests for typed ID canonicalization, interval edge boundaries, deterministic IDs, date gaps/overlaps, provenance and raw/display offset mapping. Run the same temporal and CRUD cases on both profiles. Snapshot test representative records from all corpora and differential-test normalized record fields against Python; approve JADE body-loss correction as a deliberate diff. Add legacy-import tests from uppercase `LEGI`/`JADE`/`BOFIP` rows + cross-reference tables verifying source IDs, metadata preservation, vector dimension/space capture and no silent conversion of current aggregated edges into reviewed relations.
