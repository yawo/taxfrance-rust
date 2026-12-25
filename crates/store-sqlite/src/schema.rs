//! SQLite schema for the dev profile.
//!
//! The schema follows the target canonical tables in the specification. Dates
//! are ISO-8601 text validated by the application, IDs are UUID text, and FTS5
//! provides the dev lexical index with an explicit non-French-stemming
//! tokenizer.

pub const SCHEMA_VERSION: i64 = 6;

pub const SCHEMA_SQL: &str = r#"
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS schema_meta (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS source_artifact (
  artifact_id TEXT PRIMARY KEY,
  corpus TEXT NOT NULL,
  source_key TEXT NOT NULL,
  source_url TEXT NOT NULL,
  source_digest TEXT,
  sha256 TEXT NOT NULL,
  byte_length INTEGER NOT NULL CHECK(byte_length >= 0),
  retrieved_at TEXT NOT NULL,
  source_published_at TEXT,
  license_id TEXT NOT NULL,
  local_path TEXT NOT NULL,
  UNIQUE(corpus, source_key, sha256)
);

CREATE TABLE IF NOT EXISTS source_provenance (
  artifact_id TEXT NOT NULL REFERENCES source_artifact(artifact_id),
  corpus TEXT NOT NULL,
  source_key TEXT NOT NULL,
  source_url TEXT NOT NULL,
  source_digest TEXT,
  sha256 TEXT NOT NULL,
  byte_length INTEGER NOT NULL CHECK(byte_length >= 0),
  retrieved_at TEXT NOT NULL,
  source_published_at TEXT,
  license_id TEXT NOT NULL,
  local_path TEXT NOT NULL,
  PRIMARY KEY(artifact_id, corpus, source_key),
  UNIQUE(corpus, source_key, sha256)
);
CREATE INDEX IF NOT EXISTS source_provenance_digest
  ON source_provenance(sha256);

CREATE TABLE IF NOT EXISTS artifact_edge (
  parent_artifact_id TEXT NOT NULL REFERENCES source_artifact(artifact_id),
  child_artifact_id TEXT NOT NULL REFERENCES source_artifact(artifact_id),
  relation TEXT NOT NULL CHECK(relation IN ('contains')),
  created_at TEXT NOT NULL,
  PRIMARY KEY(parent_artifact_id, child_artifact_id, relation),
  CHECK(parent_artifact_id <> child_artifact_id)
);
CREATE INDEX IF NOT EXISTS artifact_edge_child
  ON artifact_edge(child_artifact_id);

CREATE TABLE IF NOT EXISTS legal_document (
  document_pk TEXT PRIMARY KEY,
  corpus TEXT NOT NULL CHECK(corpus IN ('legi','bofip','jade')),
  source_id TEXT NOT NULL,
  document_kind TEXT NOT NULL,
  parent_source_id TEXT,
  title TEXT,
  canonical_uri TEXT,
  raw_metadata TEXT NOT NULL DEFAULT '{}',
  first_seen_at TEXT NOT NULL,
  UNIQUE(corpus, source_id)
);
CREATE INDEX IF NOT EXISTS legal_document_parent
  ON legal_document(corpus, parent_source_id);

CREATE TABLE IF NOT EXISTS document_version (
  version_pk TEXT PRIMARY KEY,
  document_pk TEXT NOT NULL REFERENCES legal_document(document_pk),
  version_key TEXT NOT NULL,
  valid_from TEXT,
  valid_to TEXT,
  validity_state TEXT NOT NULL CHECK(validity_state IN
    ('bounded','open_start','open_end','unbounded','unknown')),
  publication_date TEXT,
  status TEXT NOT NULL,
  source_artifact_id TEXT NOT NULL REFERENCES source_artifact(artifact_id),
  content_digest TEXT NOT NULL,
  raw_metadata TEXT NOT NULL DEFAULT '{}',
  UNIQUE(document_pk, version_key, content_digest),
  CHECK(
    (validity_state = 'bounded' AND valid_from IS NOT NULL AND valid_to IS NOT NULL AND valid_to > valid_from) OR
    (validity_state = 'open_start' AND valid_from IS NULL AND valid_to IS NOT NULL) OR
    (validity_state = 'open_end' AND valid_from IS NOT NULL AND valid_to IS NULL) OR
    (validity_state = 'unbounded' AND valid_from IS NULL AND valid_to IS NULL) OR
    (validity_state = 'unknown' AND valid_from IS NULL AND valid_to IS NULL)
  )
);
CREATE INDEX IF NOT EXISTS document_version_asof
  ON document_version(document_pk, valid_from, valid_to);

CREATE TABLE IF NOT EXISTS text_unit (
  unit_pk TEXT PRIMARY KEY,
  version_pk TEXT REFERENCES document_version(version_pk),
  document_pk TEXT NOT NULL REFERENCES legal_document(document_pk),
  unit_kind TEXT NOT NULL,
  ordinal INTEGER NOT NULL CHECK(ordinal >= 0),
  source_path TEXT NOT NULL,
  source_element_path TEXT NOT NULL,
  source_member_digest TEXT NOT NULL,
  raw_start INTEGER CHECK(raw_start IS NULL OR raw_start >= 0),
  raw_end INTEGER CHECK(raw_end IS NULL OR raw_end >= 0),
  title_context TEXT,
  raw_text TEXT,
  display_text TEXT NOT NULL,
  content_digest TEXT NOT NULL,
  normalizer_version TEXT NOT NULL,
  UNIQUE(version_pk, unit_kind, ordinal, content_digest),
  CHECK((raw_start IS NULL AND raw_end IS NULL) OR
        (raw_start IS NOT NULL AND raw_end IS NOT NULL AND raw_end > raw_start))
);
CREATE INDEX IF NOT EXISTS text_unit_document_order
  ON text_unit(document_pk, version_pk, ordinal);
CREATE INDEX IF NOT EXISTS text_unit_digest
  ON text_unit(content_digest);

CREATE TABLE IF NOT EXISTS chunk (
  chunk_pk TEXT PRIMARY KEY,
  unit_pk TEXT NOT NULL REFERENCES text_unit(unit_pk),
  chunker_version TEXT NOT NULL,
  ordinal INTEGER NOT NULL CHECK(ordinal >= 0),
  byte_start INTEGER NOT NULL CHECK(byte_start >= 0),
  byte_end INTEGER NOT NULL CHECK(byte_end > byte_start),
  chunk_digest TEXT NOT NULL,
  text TEXT NOT NULL,
  CHECK(byte_end > byte_start),
  UNIQUE(unit_pk, chunker_version, ordinal, chunk_digest)
);
CREATE INDEX IF NOT EXISTS chunk_unit_order
  ON chunk(unit_pk, chunker_version, ordinal);

CREATE VIRTUAL TABLE IF NOT EXISTS chunk_fts USING fts5(
  chunk_pk UNINDEXED,
  title,
  body,
  tokenize='unicode61 remove_diacritics 2'
);

CREATE TABLE IF NOT EXISTS pipeline_node (
  node_key TEXT PRIMARY KEY,
  run_id TEXT NOT NULL,
  stage TEXT NOT NULL,
  input_digest TEXT NOT NULL,
  transform_version TEXT NOT NULL,
  config_digest TEXT NOT NULL,
  dependency_fingerprint TEXT NOT NULL,
  state TEXT NOT NULL CHECK(state IN ('planned','running','succeeded','failed','skipped')),
  output_digest TEXT,
  attempt INTEGER NOT NULL DEFAULT 0 CHECK(attempt >= 0),
  lease_until TEXT,
  error_code TEXT,
  started_at TEXT,
  finished_at TEXT
);
CREATE INDEX IF NOT EXISTS pipeline_node_run_state
  ON pipeline_node(run_id, state);

CREATE TABLE IF NOT EXISTS source_generation (
  generation_id TEXT PRIMARY KEY,
  corpus TEXT NOT NULL CHECK(corpus IN ('legi','bofip','jade')),
  manifest_digest TEXT NOT NULL,
  state TEXT NOT NULL CHECK(state IN ('building','validated','active','retired','failed')),
  created_at TEXT NOT NULL,
  activated_at TEXT
);
CREATE INDEX IF NOT EXISTS source_generation_active
  ON source_generation(corpus, state);

CREATE TABLE IF NOT EXISTS ingest_run (
  run_id TEXT PRIMARY KEY,
  corpus TEXT NOT NULL,
  started_at TEXT NOT NULL,
  finished_at TEXT,
  state TEXT NOT NULL,
  fingerprint TEXT,
  documents INTEGER NOT NULL DEFAULT 0 CHECK(documents >= 0),
  versions INTEGER NOT NULL DEFAULT 0 CHECK(versions >= 0),
  units INTEGER NOT NULL DEFAULT 0 CHECK(units >= 0),
  chunks INTEGER NOT NULL DEFAULT 0 CHECK(chunks >= 0)
);

CREATE TABLE IF NOT EXISTS quarantine_member (
  member_id TEXT PRIMARY KEY,
  artifact_id TEXT NOT NULL,
  source_path TEXT NOT NULL,
  member_digest TEXT,
  error_code TEXT NOT NULL,
  message TEXT NOT NULL,
  created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS backup_manifest (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);

-- M3: Cross-reference mentions, relation graph, and append-only human review queue.
CREATE TABLE IF NOT EXISTS reference_mention (
  mention_id TEXT PRIMARY KEY,
  source_unit_id TEXT NOT NULL REFERENCES text_unit(unit_pk),
  start_byte INTEGER NOT NULL,
  end_byte INTEGER NOT NULL,
  raw_surface TEXT NOT NULL,
  normalized_surface TEXT NOT NULL,
  expression_json TEXT NOT NULL,
  parse_status TEXT NOT NULL,
  resolver_version TEXT NOT NULL,
  resolution_status TEXT NOT NULL CHECK(resolution_status IN ('resolved','ambiguous','unresolved','external','reviewed')),
  target_document_id TEXT,
  target_version_id TEXT,
  score REAL,
  score_kind TEXT,
  decision_record_id TEXT,
  source_date TEXT,
  CHECK(end_byte > start_byte)
);
CREATE INDEX IF NOT EXISTS mention_source_span
  ON reference_mention(source_unit_id, start_byte, end_byte);
CREATE INDEX IF NOT EXISTS mention_target
  ON reference_mention(target_document_id, target_version_id);

CREATE TABLE IF NOT EXISTS relation_edge (
  edge_id TEXT PRIMARY KEY,
  source_entity_id TEXT NOT NULL,
  target_entity_id TEXT NOT NULL,
  relation_kind TEXT NOT NULL,
  mention_id TEXT REFERENCES reference_mention(mention_id),
  evidence_kind TEXT NOT NULL,
  source_artifact_digest TEXT NOT NULL,
  resolver_version TEXT NOT NULL,
  reviewed_by TEXT,
  reviewed_at TEXT,
  valid_from TEXT,
  valid_to TEXT,
  UNIQUE(source_entity_id, target_entity_id, relation_kind, mention_id, source_artifact_digest)
);
CREATE INDEX IF NOT EXISTS relation_out
  ON relation_edge(source_entity_id, relation_kind, target_entity_id);
CREATE INDEX IF NOT EXISTS relation_in
  ON relation_edge(target_entity_id, relation_kind, source_entity_id);

CREATE TABLE IF NOT EXISTS review_item (
  item_id TEXT PRIMARY KEY,
  item_kind TEXT NOT NULL CHECK(item_kind IN ('target_resolution','relation_classification')),
  mention_id TEXT NOT NULL REFERENCES reference_mention(mention_id),
  state TEXT NOT NULL CHECK(state IN ('pending','claimed','resolved','deferred')),
  priority REAL NOT NULL DEFAULT 0,
  input_digest TEXT NOT NULL,
  created_at TEXT NOT NULL,
  claimed_by TEXT,
  claimed_at TEXT
);
CREATE INDEX IF NOT EXISTS review_queue_state
  ON review_item(state, priority DESC, created_at);

CREATE TABLE IF NOT EXISTS review_event (
  event_id TEXT PRIMARY KEY,
  item_id TEXT NOT NULL REFERENCES review_item(item_id),
  reviewer_id TEXT NOT NULL,
  action TEXT NOT NULL CHECK(action IN ('accept','reject','correct','defer')),
  corrected_target_id TEXT,
  corrected_relation_kind TEXT,
  reason TEXT NOT NULL,
  input_digest TEXT NOT NULL,
  idempotency_key TEXT UNIQUE,
  created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS review_event_item
  ON review_event(item_id, created_at);

CREATE TRIGGER IF NOT EXISTS review_event_no_update
BEFORE UPDATE ON review_event
BEGIN
  SELECT RAISE(ABORT, 'review_event is append-only');
END;

CREATE TRIGGER IF NOT EXISTS review_event_no_delete
BEFORE DELETE ON review_event
BEGIN
  SELECT RAISE(ABORT, 'review_event is append-only');
END;

-- M4: Embedding spaces, dense BLOB vectors, and sparse term weights.
CREATE TABLE IF NOT EXISTS embedding_space (
  space_id TEXT PRIMARY KEY,
  model_name TEXT NOT NULL,
  model_revision TEXT NOT NULL,
  model_sha256 TEXT NOT NULL,
  tokenizer_sha256 TEXT NOT NULL,
  runtime TEXT NOT NULL,
  runtime_version TEXT NOT NULL,
  dimensions INTEGER NOT NULL CHECK(dimensions > 0),
  normalized INTEGER NOT NULL CHECK(normalized IN (0, 1)),
  metric TEXT NOT NULL,
  chunker_version TEXT NOT NULL,
  input_template_version TEXT NOT NULL,
  state TEXT NOT NULL CHECK(state IN ('building','validated','active','retired'))
);

CREATE TABLE IF NOT EXISTS chunk_vector (
  chunk_id TEXT NOT NULL REFERENCES chunk(chunk_pk),
  space_id TEXT NOT NULL REFERENCES embedding_space(space_id),
  embedding_le BLOB NOT NULL,
  PRIMARY KEY(chunk_id, space_id)
);

CREATE TABLE IF NOT EXISTS chunk_sparse_term (
  space_id TEXT NOT NULL REFERENCES embedding_space(space_id),
  chunk_id TEXT NOT NULL REFERENCES chunk(chunk_pk),
  term_id INTEGER NOT NULL,
  weight REAL NOT NULL,
  PRIMARY KEY(space_id, chunk_id, term_id)
);
CREATE INDEX IF NOT EXISTS chunk_sparse_term_lookup
  ON chunk_sparse_term(space_id, term_id);

-- M5: Public-ingest decision records and calibration profiles.
CREATE TABLE IF NOT EXISTS decision_record (
  decision_id TEXT PRIMARY KEY,
  task TEXT NOT NULL,
  backend_id TEXT NOT NULL,
  backend_version TEXT NOT NULL,
  protocol_version TEXT NOT NULL,
  input_digest TEXT NOT NULL,
  candidate_digest TEXT NOT NULL,
  result_json TEXT NOT NULL,
  outcome TEXT NOT NULL,
  abstain_reason TEXT,
  threshold REAL,
  calibration_id TEXT,
  policy_version TEXT NOT NULL,
  created_at TEXT NOT NULL,
  duration_ms INTEGER NOT NULL,
  cache_scope TEXT NOT NULL CHECK(cache_scope IN ('public_ingest','local_ephemeral','disabled'))
);

CREATE TABLE IF NOT EXISTS calibration_profile (
  calibration_id TEXT PRIMARY KEY,
  task TEXT NOT NULL,
  backend_id TEXT NOT NULL,
  model_digest TEXT NOT NULL,
  dataset_digest TEXT NOT NULL,
  method TEXT NOT NULL,
  thresholds_json TEXT NOT NULL,
  metrics_json TEXT NOT NULL,
  approved_at TEXT,
  state TEXT NOT NULL CHECK(state IN ('candidate','approved','retired'))
);

-- M6: Config revisions and append-only audit log.
CREATE TABLE IF NOT EXISTS config_revision (
  revision_id TEXT PRIMARY KEY,
  config_digest TEXT NOT NULL,
  config_toml TEXT NOT NULL,
  created_by TEXT NOT NULL,
  created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS audit_log (
  event_id TEXT PRIMARY KEY,
  actor TEXT NOT NULL,
  action TEXT NOT NULL,
  object_ids TEXT NOT NULL,
  before_digest TEXT,
  after_digest TEXT,
  created_at TEXT NOT NULL
);

-- Practitioner expansion: watchlists, supplementary corpora, and strictly isolated private cabinet notes.
CREATE TABLE IF NOT EXISTS watchlist_entry (
  watch_id TEXT PRIMARY KEY,
  kind TEXT NOT NULL CHECK(kind IN ('entity','bofip_series','keyword')),
  pattern TEXT NOT NULL,
  label TEXT NOT NULL,
  created_at TEXT NOT NULL,
  UNIQUE(kind, pattern)
);

CREATE TABLE IF NOT EXISTS supplementary_document (
  corpus TEXT NOT NULL CHECK(corpus IN ('rep_min','convention_fiscale','judilibre_cass')),
  source_id TEXT NOT NULL,
  title TEXT NOT NULL,
  body_text TEXT NOT NULL,
  publication_date TEXT,
  valid_from TEXT,
  valid_to TEXT,
  canonical_uri TEXT,
  opposable_l80a INTEGER NOT NULL DEFAULT 0,
  license_id TEXT NOT NULL,
  content_digest TEXT NOT NULL,
  metadata_json TEXT NOT NULL DEFAULT '{}',
  ingested_at TEXT NOT NULL,
  PRIMARY KEY(corpus, source_id)
);

CREATE VIRTUAL TABLE IF NOT EXISTS supplementary_fts USING fts5(
  corpus UNINDEXED,
  source_id UNINDEXED,
  title,
  body,
  tokenize='unicode61 remove_diacritics 2'
);

-- STRICT PRIVACY BOUNDARY: private cabinet notes are local-only and must NEVER
-- be joined into public corpus search, ingest, crossref, or hosted Jev requests.
CREATE TABLE IF NOT EXISTS cabinet_note (
  note_id TEXT PRIMARY KEY,
  entity_id TEXT NOT NULL,
  author TEXT NOT NULL,
  body TEXT NOT NULL,
  tags_json TEXT NOT NULL DEFAULT '[]',
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS cabinet_note_entity
  ON cabinet_note(entity_id, updated_at);

-- v6 STRICT PRIVACY BOUNDARY: private client dossiers are local-only and must NEVER
-- be joined into public corpus search, ingest, crossref, or hosted Jev requests.
CREATE TABLE IF NOT EXISTS dossier (
  dossier_id TEXT PRIMARY KEY,
  title TEXT NOT NULL,
  client_ref TEXT NOT NULL DEFAULT '',
  facts_date TEXT,
  summary TEXT NOT NULL DEFAULT '',
  created_by TEXT NOT NULL DEFAULT 'cabinet',
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS dossier_item (
  item_id TEXT PRIMARY KEY,
  dossier_id TEXT NOT NULL REFERENCES dossier(dossier_id) ON DELETE CASCADE,
  item_kind TEXT NOT NULL CHECK(item_kind IN ('document','ext_document','note','calculation')),
  corpus TEXT,
  source_id TEXT,
  pinned_version_id TEXT,
  pinned_content_digest TEXT,
  payload_json TEXT NOT NULL DEFAULT '{}',
  created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS dossier_item_dossier
  ON dossier_item(dossier_id, created_at);
CREATE INDEX IF NOT EXISTS dossier_item_doc
  ON dossier_item(corpus, source_id);
"#;
