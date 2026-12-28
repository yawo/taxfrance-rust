//! PostgreSQL prod-profile schema with native `uuid`, `date`, `jsonb`,
//! French `tsvector` FTS + GIN, `pgvector` HNSW cosine index, recursive CTE
//! graph tables, and append-only `review_event` triggers.

pub const PG_SCHEMA_VERSION: i64 = 6;

pub const PG_SCHEMA_STATEMENTS: &[&str] = &[
    "CREATE EXTENSION IF NOT EXISTS vector",
    "CREATE TABLE IF NOT EXISTS schema_meta (
        key text PRIMARY KEY,
        value text NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS source_artifact (
        artifact_id text PRIMARY KEY,
        corpus text NOT NULL,
        source_key text NOT NULL,
        source_url text NOT NULL,
        source_digest text,
        sha256 text NOT NULL,
        byte_length bigint NOT NULL CHECK (byte_length >= 0),
        retrieved_at timestamptz NOT NULL,
        source_published_at timestamptz,
        license_id text NOT NULL,
        local_path text NOT NULL,
        UNIQUE (corpus, source_key, sha256)
    )",
    "CREATE INDEX IF NOT EXISTS source_artifact_retrieved_at ON source_artifact (retrieved_at)",
    "CREATE TABLE IF NOT EXISTS legal_document (
        document_pk uuid PRIMARY KEY,
        corpus text NOT NULL CHECK (corpus IN ('legi','bofip','jade')),
        source_id text NOT NULL,
        document_kind text NOT NULL,
        parent_source_id text,
        title text,
        canonical_uri text,
        raw_metadata jsonb NOT NULL DEFAULT '{}'::jsonb,
        first_seen_at timestamptz NOT NULL,
        UNIQUE (corpus, source_id)
    )",
    "CREATE INDEX IF NOT EXISTS legal_document_parent ON legal_document (corpus, parent_source_id)",
    "CREATE TABLE IF NOT EXISTS document_version (
        version_pk uuid PRIMARY KEY,
        document_pk uuid NOT NULL REFERENCES legal_document(document_pk) ON DELETE RESTRICT,
        version_key text NOT NULL,
        valid_from date,
        valid_to date,
        validity_state text NOT NULL CHECK (validity_state IN ('bounded','open_start','open_end','unbounded','unknown')),
        publication_date date,
        status text NOT NULL,
        source_artifact_id text NOT NULL REFERENCES source_artifact(artifact_id) ON DELETE RESTRICT,
        content_digest text NOT NULL,
        raw_metadata jsonb NOT NULL DEFAULT '{}'::jsonb,
        UNIQUE (document_pk, version_key, content_digest),
        CHECK (
            (validity_state = 'bounded' AND valid_from IS NOT NULL AND valid_to IS NOT NULL AND valid_to > valid_from) OR
            (validity_state = 'open_start' AND valid_from IS NULL AND valid_to IS NOT NULL) OR
            (validity_state = 'open_end' AND valid_from IS NOT NULL AND valid_to IS NULL) OR
            (validity_state = 'unbounded' AND valid_from IS NULL AND valid_to IS NULL) OR
            (validity_state = 'unknown' AND valid_from IS NULL AND valid_to IS NULL)
        )
    )",
    "CREATE INDEX IF NOT EXISTS document_version_asof ON document_version (document_pk, valid_from, valid_to)",
    "CREATE TABLE IF NOT EXISTS text_unit (
        unit_pk uuid PRIMARY KEY,
        version_pk uuid REFERENCES document_version(version_pk) ON DELETE RESTRICT,
        document_pk uuid NOT NULL REFERENCES legal_document(document_pk) ON DELETE RESTRICT,
        unit_kind text NOT NULL,
        ordinal integer NOT NULL CHECK (ordinal >= 0),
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
        UNIQUE (version_pk, unit_kind, ordinal, content_digest)
    )",
    "CREATE INDEX IF NOT EXISTS text_unit_document_order ON text_unit (document_pk, version_pk, ordinal)",
    "CREATE INDEX IF NOT EXISTS text_unit_version_fk ON text_unit (version_pk) WHERE version_pk IS NOT NULL",
    "CREATE TABLE IF NOT EXISTS chunk (
        chunk_pk uuid PRIMARY KEY,
        unit_pk uuid NOT NULL REFERENCES text_unit(unit_pk) ON DELETE RESTRICT,
        chunker_version text NOT NULL,
        ordinal integer NOT NULL CHECK (ordinal >= 0),
        byte_start integer NOT NULL CHECK (byte_start >= 0),
        byte_end integer NOT NULL CHECK (byte_end > byte_start),
        chunk_digest text NOT NULL,
        text text NOT NULL,
        UNIQUE (unit_pk, chunker_version, ordinal, chunk_digest)
    )",
    "CREATE TABLE IF NOT EXISTS chunk_search_text (
        chunk_pk uuid PRIMARY KEY REFERENCES chunk(chunk_pk) ON DELETE RESTRICT,
        title text NOT NULL DEFAULT '',
        body text NOT NULL,
        search_vector tsvector GENERATED ALWAYS AS (
            setweight(to_tsvector('french', coalesce(title, '')), 'A') ||
            setweight(to_tsvector('french', coalesce(body, '')), 'B')
        ) STORED
    )",
    "CREATE INDEX IF NOT EXISTS chunk_search_vector_gin ON chunk_search_text USING GIN (search_vector)",
    "CREATE TABLE IF NOT EXISTS embedding_space (
        space_id text PRIMARY KEY,
        model_name text NOT NULL,
        model_revision text NOT NULL,
        model_sha256 text NOT NULL,
        tokenizer_sha256 text NOT NULL,
        runtime text NOT NULL,
        runtime_version text NOT NULL,
        dimensions integer NOT NULL CHECK (dimensions > 0),
        normalized boolean NOT NULL,
        metric text NOT NULL,
        chunker_version text NOT NULL,
        input_template_version text NOT NULL,
        state text NOT NULL CHECK (state IN ('building','validated','active','retired'))
    )",
    "CREATE TABLE IF NOT EXISTS chunk_vector_bge_m3 (
        chunk_pk uuid NOT NULL REFERENCES chunk(chunk_pk) ON DELETE RESTRICT,
        space_id text NOT NULL REFERENCES embedding_space(space_id) ON DELETE RESTRICT,
        embedding vector(1024) NOT NULL,
        PRIMARY KEY (chunk_pk, space_id)
    )",
    "CREATE INDEX IF NOT EXISTS chunk_vector_bge_m3_hnsw ON chunk_vector_bge_m3 USING hnsw (embedding vector_cosine_ops)",
    "CREATE TABLE IF NOT EXISTS chunk_sparse_term (
        space_id text NOT NULL REFERENCES embedding_space(space_id) ON DELETE RESTRICT,
        chunk_pk uuid NOT NULL REFERENCES chunk(chunk_pk) ON DELETE RESTRICT,
        term_id bigint NOT NULL,
        weight double precision NOT NULL,
        PRIMARY KEY (space_id, chunk_pk, term_id)
    )",
    "CREATE INDEX IF NOT EXISTS chunk_sparse_term_lookup ON chunk_sparse_term (space_id, term_id)",
    "CREATE TABLE IF NOT EXISTS ingest_run (
        run_id text PRIMARY KEY,
        corpus text NOT NULL,
        started_at timestamptz NOT NULL,
        finished_at timestamptz,
        state text NOT NULL,
        fingerprint text,
        documents bigint NOT NULL DEFAULT 0 CHECK (documents >= 0),
        versions bigint NOT NULL DEFAULT 0 CHECK (versions >= 0),
        units bigint NOT NULL DEFAULT 0 CHECK (units >= 0),
        chunks bigint NOT NULL DEFAULT 0 CHECK (chunks >= 0)
    )",
    "CREATE INDEX IF NOT EXISTS ingest_run_corpus_ts ON ingest_run (corpus, finished_at DESC, started_at DESC)",
    "CREATE TABLE IF NOT EXISTS quarantine_member (
        member_id text PRIMARY KEY,
        artifact_id text NOT NULL,
        source_path text NOT NULL,
        member_digest text,
        error_code text NOT NULL,
        message text NOT NULL,
        created_at timestamptz NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS reference_mention (
        mention_id uuid PRIMARY KEY,
        source_unit_id uuid NOT NULL REFERENCES text_unit(unit_pk) ON DELETE RESTRICT,
        start_byte bigint NOT NULL,
        end_byte bigint NOT NULL CHECK (end_byte > start_byte),
        raw_surface text NOT NULL,
        normalized_surface text NOT NULL,
        expression_json jsonb NOT NULL,
        parse_status text NOT NULL,
        resolver_version text NOT NULL,
        resolution_status text NOT NULL CHECK (resolution_status IN ('resolved','ambiguous','unresolved','external','reviewed')),
        target_document_id uuid,
        target_version_id uuid,
        score double precision,
        score_kind text,
        decision_record_id text,
        source_date date
    )",
    "CREATE INDEX IF NOT EXISTS reference_mention_source_unit_fk ON reference_mention (source_unit_id)",
    "CREATE TABLE IF NOT EXISTS relation_edge (
        edge_id text PRIMARY KEY,
        source_entity_id text NOT NULL,
        target_entity_id text NOT NULL,
        relation_kind text NOT NULL,
        mention_id uuid REFERENCES reference_mention(mention_id) ON DELETE RESTRICT,
        evidence_kind text NOT NULL,
        source_artifact_digest text NOT NULL,
        resolver_version text NOT NULL,
        reviewed_by text,
        reviewed_at timestamptz,
        valid_from date,
        valid_to date,
        UNIQUE (source_entity_id, target_entity_id, relation_kind, mention_id, source_artifact_digest)
    )",
    "CREATE INDEX IF NOT EXISTS relation_out ON relation_edge (source_entity_id, relation_kind, target_entity_id)",
    "CREATE INDEX IF NOT EXISTS relation_in ON relation_edge (target_entity_id, relation_kind, source_entity_id)",
    "CREATE INDEX IF NOT EXISTS relation_mention_fk ON relation_edge (mention_id) WHERE mention_id IS NOT NULL",
    "CREATE TABLE IF NOT EXISTS review_item (
        item_id text PRIMARY KEY,
        item_kind text NOT NULL CHECK (item_kind IN ('target_resolution','relation_classification')),
        mention_id uuid NOT NULL REFERENCES reference_mention(mention_id) ON DELETE RESTRICT,
        state text NOT NULL CHECK (state IN ('pending','claimed','resolved','deferred')),
        priority double precision NOT NULL DEFAULT 0,
        input_digest text NOT NULL,
        created_at timestamptz NOT NULL,
        claimed_by text,
        claimed_at timestamptz
    )",
    "CREATE INDEX IF NOT EXISTS review_item_mention_fk ON review_item (mention_id)",
    "CREATE TABLE IF NOT EXISTS review_event (
        event_id uuid PRIMARY KEY,
        item_id text NOT NULL REFERENCES review_item(item_id) ON DELETE RESTRICT,
        reviewer_id text NOT NULL,
        action text NOT NULL CHECK (action IN ('accept','reject','correct','defer')),
        corrected_target_id text,
        corrected_relation_kind text,
        reason text NOT NULL,
        input_digest text NOT NULL,
        idempotency_key text UNIQUE,
        created_at timestamptz NOT NULL
    )",
    "CREATE INDEX IF NOT EXISTS review_event_item_fk ON review_event (item_id)",
    "CREATE OR REPLACE FUNCTION deny_review_event_mutation() RETURNS trigger AS $$
    BEGIN
        RAISE EXCEPTION 'review_event is append-only';
    END;
    $$ LANGUAGE plpgsql",
    "DROP TRIGGER IF EXISTS review_event_append_only ON review_event",
    "CREATE TRIGGER review_event_append_only
        BEFORE UPDATE OR DELETE ON review_event
        FOR EACH ROW EXECUTE FUNCTION deny_review_event_mutation()",
    "CREATE TABLE IF NOT EXISTS decision_record (
        decision_id text PRIMARY KEY,
        task text NOT NULL,
        backend_id text NOT NULL,
        backend_version text NOT NULL,
        protocol_version text NOT NULL,
        input_digest text NOT NULL,
        candidate_digest text NOT NULL,
        result_json jsonb NOT NULL,
        outcome text NOT NULL,
        abstain_reason text,
        threshold double precision,
        calibration_id text,
        policy_version text NOT NULL,
        created_at timestamptz NOT NULL,
        duration_ms bigint NOT NULL,
        cache_scope text NOT NULL CHECK (cache_scope IN ('public_ingest','local_ephemeral','disabled'))
    )",
    "CREATE TABLE IF NOT EXISTS audit_log (
        event_id uuid PRIMARY KEY,
        actor text NOT NULL,
        action text NOT NULL,
        object_ids jsonb NOT NULL,
        before_digest text,
        after_digest text,
        created_at timestamptz NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS watchlist_entry (
        watch_id text PRIMARY KEY,
        kind text NOT NULL CHECK (kind IN ('entity','bofip_series','keyword')),
        pattern text NOT NULL,
        label text NOT NULL,
        created_at timestamptz NOT NULL,
        UNIQUE (kind, pattern)
    )",
    "CREATE TABLE IF NOT EXISTS supplementary_document (
        corpus text NOT NULL CHECK (corpus IN ('rep_min','convention_fiscale','judilibre_cass')),
        source_id text NOT NULL,
        title text NOT NULL,
        body_text text NOT NULL,
        publication_date date,
        valid_from date,
        valid_to date,
        canonical_uri text,
        opposable_l80a boolean NOT NULL DEFAULT false,
        license_id text NOT NULL,
        content_digest text NOT NULL,
        metadata_json jsonb NOT NULL DEFAULT '{}'::jsonb,
        ingested_at timestamptz NOT NULL,
        search_vector tsvector GENERATED ALWAYS AS (
            setweight(to_tsvector('french', coalesce(title, '')), 'A') ||
            setweight(to_tsvector('french', coalesce(body_text, '')), 'B')
        ) STORED,
        PRIMARY KEY (corpus, source_id)
    )",
    "CREATE INDEX IF NOT EXISTS supplementary_document_gin ON supplementary_document USING GIN (search_vector)",
    "CREATE TABLE IF NOT EXISTS cabinet_note (
        note_id text PRIMARY KEY,
        entity_id text NOT NULL,
        author text NOT NULL,
        body text NOT NULL,
        tags_json jsonb NOT NULL DEFAULT '[]'::jsonb,
        created_at timestamptz NOT NULL,
        updated_at timestamptz NOT NULL
    )",
    "CREATE INDEX IF NOT EXISTS cabinet_note_entity ON cabinet_note (entity_id, updated_at)",
    "CREATE TABLE IF NOT EXISTS dossier (
        dossier_id text PRIMARY KEY,
        title text NOT NULL,
        client_ref text NOT NULL DEFAULT '',
        facts_date date,
        summary text NOT NULL DEFAULT '',
        created_by text NOT NULL DEFAULT 'cabinet',
        created_at timestamptz NOT NULL,
        updated_at timestamptz NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS dossier_item (
        item_id text PRIMARY KEY,
        dossier_id text NOT NULL REFERENCES dossier(dossier_id) ON DELETE CASCADE,
        item_kind text NOT NULL CHECK (item_kind IN ('document','ext_document','note','calculation')),
        corpus text,
        source_id text,
        pinned_version_id text,
        pinned_content_digest text,
        payload_json jsonb NOT NULL DEFAULT '{}'::jsonb,
        created_at timestamptz NOT NULL
    )",
    "CREATE INDEX IF NOT EXISTS dossier_item_dossier ON dossier_item (dossier_id, created_at)",
    "CREATE INDEX IF NOT EXISTS dossier_item_doc ON dossier_item (corpus, source_id)",
];
