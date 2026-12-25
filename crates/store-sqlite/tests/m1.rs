use std::fs;
use std::path::Path;

use chrono::{Duration, NaiveDate, Utc};
use frenchadmin_domain::{
    ArtifactId, Corpus, LegalDocument, LegalVersion, Sha256Digest, SourceArtifact,
    TemporalSelection, TextUnit, ValidityState, WriteOutcome, chunk_id, document_content_digest,
    document_id, unit_content_digest, unit_id, version_content_digest, version_id,
};
use frenchadmin_parser::{ChunkSpec, ParseLimits, ParsedDocument, chunk_unit, parse_member};
use frenchadmin_store_sqlite::{
    GenerationBundle, IngestRun, NodeClaim, NodeCompletion, PipelineNode, QuarantineRecord,
    SearchApplicability, SqliteStore, StoreError, restore_database,
};
use rusqlite::{Connection, OptionalExtension};
use serde_json::json;

fn date(value: &str) -> NaiveDate {
    NaiveDate::parse_from_str(value, "%Y-%m-%d").unwrap()
}

fn artifact(bytes: &[u8], source_key: &str) -> SourceArtifact {
    let sha256 = Sha256Digest::of_bytes(bytes);
    SourceArtifact {
        artifact_id: ArtifactId::from_digest(sha256),
        corpus: Corpus::Legi,
        source_key: source_key.to_owned(),
        source_url: format!("file://{source_key}"),
        source_digest: None,
        sha256,
        byte_length: bytes.len() as u64,
        retrieved_at: Utc::now(),
        source_published_at: None,
        license_id: "Open Licence 2.0".to_owned(),
        local_path: source_key.to_owned(),
    }
}

fn document(corpus: Corpus, source_id: &str) -> LegalDocument {
    let content_digest =
        document_content_digest(corpus, source_id, "Article", None, Some("Titre"), None);
    LegalDocument {
        document_id: document_id(corpus, source_id),
        corpus,
        source_id: source_id.to_owned(),
        document_kind: "Article".to_owned(),
        parent_source_id: None,
        title: Some("Titre".to_owned()),
        canonical_uri: None,
        raw_metadata: json!({}),
        first_seen_at: Utc::now(),
        content_digest,
    }
}

fn version(
    document: &LegalDocument,
    artifact_id: &ArtifactId,
    key: &str,
    from: &str,
    to: &str,
) -> LegalVersion {
    let valid_from = Some(date(from));
    let valid_to = Some(date(to));
    let raw_metadata = json!({});
    let content_digest = version_content_digest(
        document.document_id,
        key,
        valid_from,
        valid_to,
        ValidityState::Bounded,
        None,
        "VIGUEUR",
        artifact_id,
        &raw_metadata,
    );
    LegalVersion {
        version_id: version_id(document.document_id, key, content_digest),
        document_id: document.document_id,
        version_key: key.to_owned(),
        valid_from,
        valid_to,
        validity_state: ValidityState::Bounded,
        publication_date: None,
        status: "VIGUEUR".to_owned(),
        source_artifact_id: artifact_id.clone(),
        content_digest,
        raw_metadata,
    }
}

fn seeded_store(path: &Path) -> SqliteStore {
    let store = SqliteStore::open(path).unwrap();
    store.migrate().unwrap();
    let bytes = include_bytes!("../../../fixtures/legi/LEGIARTI000020194702.xml");
    let source = artifact(bytes, "LEGIARTI000020194702.xml");
    store.put_source(&source).unwrap();
    let report = parse_member(
        Corpus::Legi,
        bytes,
        &source.source_key,
        &source,
        source.retrieved_at,
        &ChunkSpec::default(),
        &ParseLimits::default(),
    )
    .unwrap();
    for parsed in &report.documents {
        store.put_parsed_document(parsed).unwrap();
    }
    store
}

fn document_with(
    corpus: Corpus,
    source_id: &str,
    document_kind: &str,
    parent_source_id: Option<&str>,
    title: Option<&str>,
    canonical_uri: Option<&str>,
    raw_metadata: serde_json::Value,
) -> LegalDocument {
    let content_digest = document_content_digest(
        corpus,
        source_id,
        document_kind,
        parent_source_id,
        title,
        canonical_uri,
    );
    LegalDocument {
        document_id: document_id(corpus, source_id),
        corpus,
        source_id: source_id.to_owned(),
        document_kind: document_kind.to_owned(),
        parent_source_id: parent_source_id.map(str::to_owned),
        title: title.map(str::to_owned),
        canonical_uri: canonical_uri.map(str::to_owned),
        raw_metadata,
        first_seen_at: Utc::now(),
        content_digest,
    }
}

#[allow(clippy::too_many_arguments)]
fn version_with(
    document: &LegalDocument,
    artifact_id: &ArtifactId,
    key: &str,
    validity_state: ValidityState,
    valid_from: Option<NaiveDate>,
    valid_to: Option<NaiveDate>,
    raw_metadata: serde_json::Value,
) -> LegalVersion {
    let content_digest = version_content_digest(
        document.document_id,
        key,
        valid_from,
        valid_to,
        validity_state,
        None,
        "VIGUEUR",
        artifact_id,
        &raw_metadata,
    );
    LegalVersion {
        version_id: version_id(document.document_id, key, content_digest),
        document_id: document.document_id,
        version_key: key.to_owned(),
        valid_from,
        valid_to,
        validity_state,
        publication_date: None,
        status: "VIGUEUR".to_owned(),
        source_artifact_id: artifact_id.clone(),
        content_digest,
        raw_metadata,
    }
}

fn parsed_with_text(
    document: &LegalDocument,
    version: &LegalVersion,
    member_digest: Sha256Digest,
    display_text: &str,
) -> ParsedDocument {
    let content_digest = unit_content_digest(
        "body",
        1,
        "member.xml",
        "/ARTICLE",
        member_digest,
        display_text,
        "legi-v1",
    );
    let unit_id = unit_id(version.version_id, "body", 1, content_digest);
    let chunks = chunk_unit(unit_id, display_text, &ChunkSpec::default()).unwrap();
    ParsedDocument {
        document: document.clone(),
        version: version.clone(),
        units: vec![TextUnit {
            unit_id,
            version_id: Some(version.version_id),
            document_id: document.document_id,
            unit_kind: "body".to_owned(),
            ordinal: 1,
            source_path: "member.xml".to_owned(),
            source_element_path: "/ARTICLE".to_owned(),
            source_member_digest: member_digest,
            raw_start: Some(0),
            raw_end: Some(display_text.len() as u64),
            title_context: Some("Titre".to_owned()),
            raw_text: Some(display_text.to_owned()),
            display_text: display_text.to_owned(),
            content_digest,
            normalizer_version: "legi-v1".to_owned(),
        }],
        chunks,
    }
}

fn raw_connection(path: &Path) -> Connection {
    let conn = Connection::open(path).unwrap();
    conn.execute_batch("PRAGMA foreign_keys = OFF; PRAGMA ignore_check_constraints = ON;")
        .unwrap();
    conn
}

fn seed_parsed_store(path: &Path) -> (SqliteStore, SourceArtifact, ParsedDocument) {
    let store = SqliteStore::open(path).unwrap();
    store.migrate().unwrap();
    let source = artifact(b"parsed member payload", "parsed.xml");
    store.put_source(&source).unwrap();
    let document = document(Corpus::Legi, "PARSED");
    let version = version(
        &document,
        &source.artifact_id,
        "v1",
        "2020-01-01",
        "2022-01-01",
    );
    let parsed = parsed_with_text(&document, &version, source.sha256, "éabc");
    store.put_parsed_document(&parsed).unwrap();
    (store, source, parsed)
}

fn pipeline_node(node_key: &str, lease_until: Option<String>) -> PipelineNode {
    PipelineNode {
        node_key: node_key.to_owned(),
        run_id: "run-1".to_owned(),
        stage: "extract".to_owned(),
        input_digest: "input".to_owned(),
        transform_version: "v1".to_owned(),
        config_digest: "config".to_owned(),
        dependency_fingerprint: "deps".to_owned(),
        state: "planned".to_owned(),
        output_digest: None,
        attempt: 0,
        lease_until,
        error_code: None,
        started_at: None,
        finished_at: None,
    }
}

fn assert_backup_rejected(dir: &tempfile::TempDir, name: &str, statements: &[&str]) {
    let path = dir.path().join(format!("{name}.sqlite3"));
    let (store, _, _) = seed_parsed_store(&path);
    drop(store);
    {
        let conn = raw_connection(&path);
        for statement in statements {
            conn.execute_batch(statement).unwrap();
        }
    }
    let store = SqliteStore::open(&path).unwrap();
    let destination = dir.path().join(format!("{name}-backup.sqlite3"));
    let error = store.backup_to(&destination).unwrap_err();
    assert!(
        matches!(error, StoreError::InvalidBackup { .. }),
        "{name}: {error}"
    );
    assert!(
        !destination.exists(),
        "{name}: rejected backup left a destination file"
    );
}

#[test]
fn artifact_edges_form_a_traversable_dag() {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::open(dir.path().join("dag.sqlite3")).unwrap();
    store.migrate().unwrap();

    let parent = artifact(b"archive bytes", "archive.tar.gz");
    let child = artifact(b"member bytes", "member.xml");
    store.put_source(&parent).unwrap();
    store.put_source(&child).unwrap();

    store
        .put_artifact_edge(&parent.artifact_id, &child.artifact_id, "contains")
        .unwrap();
    store
        .put_artifact_edge(&parent.artifact_id, &child.artifact_id, "contains")
        .unwrap();

    let children = store.artifact_children(&parent.artifact_id).unwrap();
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].artifact_id, child.artifact_id);
    let parents = store.artifact_parents(&child.artifact_id).unwrap();
    assert_eq!(parents.len(), 1);
    assert_eq!(parents[0].artifact_id, parent.artifact_id);
    assert_eq!(store.artifact_edge_count().unwrap(), 1);
}

#[test]
fn store_temporal_selection_returns_one_none_and_ambiguous() {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::open(dir.path().join("temporal.sqlite3")).unwrap();
    store.migrate().unwrap();

    let source = artifact(b"temporal", "temporal.xml");
    store.put_source(&source).unwrap();

    let continuous = document(Corpus::Legi, "CONTINUOUS");
    for (key, from, to) in [
        ("2020", "2020-01-01", "2022-01-01"),
        ("2022", "2022-01-01", "2024-01-01"),
    ] {
        let version = version(&continuous, &source.artifact_id, key, from, to);
        store.put_document_version(&continuous, &version).unwrap();
    }
    match store
        .select_as_of(continuous.document_id, date("2021-06-01"))
        .unwrap()
    {
        TemporalSelection::One(version) => assert_eq!(version.version_key, "2020"),
        other => panic!("expected One, got {other:?}"),
    }
    assert_eq!(
        store
            .select_as_of(continuous.document_id, date("2024-06-01"))
            .unwrap(),
        TemporalSelection::None
    );

    let overlapping = document(Corpus::Legi, "OVERLAPPING");
    for (key, from, to) in [
        ("A", "2020-01-01", "2023-01-01"),
        ("B", "2022-01-01", "2024-01-01"),
    ] {
        let version = version(&overlapping, &source.artifact_id, key, from, to);
        store.put_document_version(&overlapping, &version).unwrap();
    }
    match store
        .select_as_of(overlapping.document_id, date("2022-06-01"))
        .unwrap()
    {
        TemporalSelection::Ambiguous(versions) => assert_eq!(versions.len(), 2),
        other => panic!("expected Ambiguous, got {other:?}"),
    }
}

#[test]
fn backup_and_restore_preserve_counts_and_fingerprint() {
    let dir = tempfile::tempdir().unwrap();
    let store = seeded_store(&dir.path().join("source.sqlite3"));
    let before = store.database_status().unwrap();

    let backup_path = dir.path().join("backup.sqlite3");
    let backup = store.backup_to(&backup_path).unwrap();
    assert_eq!(backup.integrity, "ok");
    assert_eq!(backup.schema_version, 6);
    assert_eq!(backup.sha256.len(), 64);
    assert_eq!(
        backup.byte_length,
        std::fs::metadata(&backup_path).unwrap().len()
    );

    let backup_store = SqliteStore::open(&backup_path).unwrap();
    backup_store.ensure_migrated().unwrap();
    let backed_up = backup_store.database_status().unwrap();
    assert_eq!(backed_up.documents, before.documents);
    assert_eq!(backed_up.versions, before.versions);
    assert_eq!(backed_up.chunks, before.chunks);
    assert_eq!(backed_up.fingerprint, before.fingerprint);

    let restored_path = dir.path().join("restored.sqlite3");
    let expected = Sha256Digest::parse_hex(&backup.sha256).unwrap();
    let restored = restore_database(&backup_path, &restored_path, expected).unwrap();
    assert_eq!(restored.sha256, backup.sha256);
    assert_eq!(restored.byte_length, backup.byte_length);

    let restored_store = SqliteStore::open(&restored_path).unwrap();
    restored_store.ensure_migrated().unwrap();
    let after = restored_store.database_status().unwrap();
    assert_eq!(after.documents, before.documents);
    assert_eq!(after.versions, before.versions);
    assert_eq!(after.units, before.units);
    assert_eq!(after.chunks, before.chunks);
    assert_eq!(after.fts_rows, before.fts_rows);
    assert_eq!(after.fingerprint, before.fingerprint);
}

#[test]
fn restore_rejects_a_wrong_checksum() {
    let dir = tempfile::tempdir().unwrap();
    let store = seeded_store(&dir.path().join("source.sqlite3"));
    let backup_path = dir.path().join("backup.sqlite3");
    store.backup_to(&backup_path).unwrap();

    let wrong = Sha256Digest::of_bytes(b"not the backup");
    let error =
        restore_database(&backup_path, &dir.path().join("restored.sqlite3"), wrong).unwrap_err();
    assert!(error.to_string().contains("checksum mismatch"), "{error}");
}

#[test]
fn migrate_is_atomic_and_rejects_future_schema_versions() {
    let dir = tempfile::tempdir().unwrap();

    let broken_path = dir.path().join("broken.sqlite3");
    {
        let conn = Connection::open(&broken_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE source_provenance (artifact_id TEXT NOT NULL);",
        )
        .unwrap();
    }
    let broken = SqliteStore::open(&broken_path).unwrap();
    assert!(matches!(
        broken.migrate().unwrap_err(),
        StoreError::Sqlite(_)
    ));
    drop(broken);
    let conn = Connection::open(&broken_path).unwrap();
    let leftover: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'source_artifact'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(leftover, 0);
    let stored_version: Option<String> = conn
        .query_row(
            "SELECT value FROM schema_meta WHERE key = 'schema_version'",
            [],
            |row| row.get(0),
        )
        .optional()
        .unwrap();
    assert!(stored_version.is_none());
    let user_version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(user_version, 0);
    drop(conn);

    let fresh_path = dir.path().join("fresh.sqlite3");
    let fresh = SqliteStore::open(&fresh_path).unwrap();
    assert_eq!(fresh.schema_version().unwrap(), None);
    assert!(matches!(
        fresh.ensure_migrated().unwrap_err(),
        StoreError::NotMigrated
    ));
    assert_eq!(fresh.migrate().unwrap(), 6);
    assert_eq!(fresh.migrate().unwrap(), 6);
    fresh.ensure_migrated().unwrap();
    assert_eq!(fresh.schema_version().unwrap(), Some(6));
    drop(fresh);

    let future_path = dir.path().join("future.sqlite3");
    let future_setup = SqliteStore::open(&future_path).unwrap();
    future_setup.migrate().unwrap();
    drop(future_setup);
    {
        let conn = Connection::open(&future_path).unwrap();
        conn.execute(
            "UPDATE schema_meta SET value = '7' WHERE key = 'schema_version'",
            [],
        )
        .unwrap();
    }
    let future = SqliteStore::open(&future_path).unwrap();
    assert!(matches!(
        future.migrate(),
        Err(StoreError::SchemaVersionMismatch {
            found: Some(7),
            expected: 6
        })
    ));
    assert!(matches!(
        future.ensure_migrated(),
        Err(StoreError::SchemaVersionMismatch {
            found: Some(7),
            expected: 6
        })
    ));
    let future_backup = dir.path().join("future-backup.sqlite3");
    let error = future.backup_to(&future_backup).unwrap_err();
    assert!(matches!(error, StoreError::InvalidBackup { .. }), "{error}");
    assert!(!future_backup.exists());
}

#[test]
fn artifacts_preserve_duplicate_provenance_and_reject_conflicts() {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::open(dir.path().join("artifacts.sqlite3")).unwrap();
    store.migrate().unwrap();

    let bytes = b"identical source bytes";
    let published = chrono::DateTime::parse_from_rfc3339("2024-01-02T03:04:05Z")
        .unwrap()
        .with_timezone(&Utc);
    let mut first = artifact(bytes, "first.xml");
    first.local_path = "blobs/shared".to_owned();
    first.source_digest = Some("md5:d41d8cd98f00b204e9800998ecf8427e".to_owned());
    first.source_published_at = Some(published);
    store.put_source(&first).unwrap();

    let mut second = artifact(bytes, "second.xml");
    second.local_path = "blobs/shared".to_owned();
    store.put_source(&second).unwrap();

    let mut third = artifact(bytes, "first.xml");
    third.corpus = Corpus::Jade;
    third.local_path = "blobs/shared".to_owned();
    store.put_source(&third).unwrap();

    assert_eq!(store.database_status().unwrap().artifacts, 1);
    let provenance = store.source_provenance(&first.artifact_id).unwrap();
    assert_eq!(provenance.len(), 3);
    assert!(provenance.iter().any(|entry| {
        entry.corpus == Corpus::Legi
            && entry.source_key == "first.xml"
            && entry.source_digest.as_deref() == Some("md5:d41d8cd98f00b204e9800998ecf8427e")
            && entry.source_published_at == Some(published)
    }));
    assert!(
        provenance
            .iter()
            .any(|entry| entry.corpus == Corpus::Legi && entry.source_key == "second.xml")
    );
    assert!(
        provenance
            .iter()
            .any(|entry| entry.corpus == Corpus::Jade && entry.source_key == "first.xml")
    );
    let stored = store
        .get_source_artifact(&first.artifact_id)
        .unwrap()
        .unwrap();
    assert_eq!(stored.source_digest, first.source_digest);
    assert_eq!(stored.source_published_at, Some(published));
    assert_eq!(stored.byte_length, bytes.len() as u64);

    let mut idempotent = first.clone();
    idempotent.retrieved_at = Utc::now();
    store.put_source(&idempotent).unwrap();

    let mut conflict = first.clone();
    conflict.local_path = "blobs/other".to_owned();
    let error = store.put_source(&conflict).unwrap_err();
    assert!(
        matches!(error, StoreError::ArtifactConflict { .. }),
        "{error}"
    );

    let mut length_conflict = first.clone();
    length_conflict.byte_length += 1;
    let error = store.put_source(&length_conflict).unwrap_err();
    assert!(
        matches!(error, StoreError::ArtifactConflict { .. }),
        "{error}"
    );

    let mut provenance_conflict = first.clone();
    provenance_conflict.source_url = "file://elsewhere.xml".to_owned();
    let error = store.put_source(&provenance_conflict).unwrap_err();
    assert!(
        matches!(error, StoreError::ArtifactConflict { .. }),
        "{error}"
    );

    let mut invalid_id = first.clone();
    invalid_id.artifact_id = ArtifactId("sha256:0000".to_owned());
    let error = store.put_source(&invalid_id).unwrap_err();
    assert!(
        matches!(
            error,
            StoreError::InvalidRecord {
                entity: "source_artifact",
                ..
            }
        ),
        "{error}"
    );

    let mut huge = first.clone();
    huge.byte_length = u64::MAX;
    let error = store.put_source(&huge).unwrap_err();
    assert!(
        matches!(
            error,
            StoreError::InvalidRecord {
                entity: "source_artifact",
                ..
            }
        ),
        "{error}"
    );
}

#[test]
fn stored_document_version_unit_and_chunk_conflicts_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("conflicts.sqlite3");
    let store = SqliteStore::open(&path).unwrap();
    store.migrate().unwrap();
    let source = artifact(b"conflict payload", "conflict.xml");
    store.put_source(&source).unwrap();
    let doc = document(Corpus::Legi, "CONFLICT");
    let ver = version(&doc, &source.artifact_id, "v1", "2020-01-01", "2022-01-01");
    let parsed = parsed_with_text(&doc, &ver, source.sha256, "éabc");
    assert_eq!(
        store.put_parsed_document(&parsed).unwrap(),
        WriteOutcome::Inserted
    );
    assert_eq!(
        store.put_parsed_document(&parsed).unwrap(),
        WriteOutcome::Unchanged
    );

    let mut bad_doc_id = doc.clone();
    bad_doc_id.document_id = document_id(Corpus::Legi, "ELSEWHERE");
    let error = store.put_document_version(&bad_doc_id, &ver).unwrap_err();
    assert!(
        matches!(error, StoreError::DocumentConflict { .. }),
        "{error}"
    );

    let mut bad_doc_digest = doc.clone();
    bad_doc_digest.title = Some("Different".to_owned());
    let error = store
        .put_document_version(&bad_doc_digest, &ver)
        .unwrap_err();
    assert!(
        matches!(error, StoreError::DocumentConflict { .. }),
        "{error}"
    );

    let mut bad_version_id = ver.clone();
    bad_version_id.version_id = version_id(doc.document_id, "other", ver.content_digest);
    let error = store
        .put_document_version(&doc, &bad_version_id)
        .unwrap_err();
    assert!(
        matches!(error, StoreError::VersionConflict { .. }),
        "{error}"
    );

    let mut bad_version_digest = ver.clone();
    bad_version_digest.content_digest = Sha256Digest::of_bytes(b"wrong version digest");
    let error = store
        .put_document_version(&doc, &bad_version_digest)
        .unwrap_err();
    assert!(
        matches!(error, StoreError::VersionConflict { .. }),
        "{error}"
    );

    let raw = raw_connection(&path);

    raw.execute(
        "UPDATE legal_document SET raw_metadata = ?1 WHERE document_pk = ?2",
        rusqlite::params!["{\"tampered\":true}", doc.document_id.to_string()],
    )
    .unwrap();
    let error = store.put_parsed_document(&parsed).unwrap_err();
    assert!(
        matches!(error, StoreError::DocumentConflict { .. }),
        "{error}"
    );
    raw.execute(
        "UPDATE legal_document SET raw_metadata = ?1 WHERE document_pk = ?2",
        rusqlite::params!["{}", doc.document_id.to_string()],
    )
    .unwrap();

    raw.execute(
        "UPDATE document_version SET raw_metadata = ?1 WHERE version_pk = ?2",
        rusqlite::params!["{\"tampered\":true}", ver.version_id.to_string()],
    )
    .unwrap();
    let error = store.put_parsed_document(&parsed).unwrap_err();
    assert!(
        matches!(error, StoreError::VersionConflict { .. }),
        "{error}"
    );
    raw.execute(
        "UPDATE document_version SET raw_metadata = ?1 WHERE version_pk = ?2",
        rusqlite::params!["{}", ver.version_id.to_string()],
    )
    .unwrap();

    raw.execute(
        "UPDATE text_unit SET raw_text = ?1 WHERE unit_pk = ?2",
        rusqlite::params!["tampered", parsed.units[0].unit_id.to_string()],
    )
    .unwrap();
    let error = store.put_parsed_document(&parsed).unwrap_err();
    assert!(matches!(error, StoreError::UnitConflict { .. }), "{error}");
    raw.execute(
        "UPDATE text_unit SET raw_text = ?1 WHERE unit_pk = ?2",
        rusqlite::params!["éabc", parsed.units[0].unit_id.to_string()],
    )
    .unwrap();

    raw.execute(
        "UPDATE chunk SET text = ?1 WHERE chunk_pk = ?2",
        rusqlite::params!["zzzz", parsed.chunks[0].chunk_id.to_string()],
    )
    .unwrap();
    let error = store.put_parsed_document(&parsed).unwrap_err();
    assert!(matches!(error, StoreError::ChunkConflict { .. }), "{error}");
    raw.execute(
        "UPDATE chunk SET text = ?1 WHERE chunk_pk = ?2",
        rusqlite::params!["éabc", parsed.chunks[0].chunk_id.to_string()],
    )
    .unwrap();

    let mut bad_unit_digest = parsed.clone();
    bad_unit_digest.units[0].content_digest = Sha256Digest::of_bytes(b"wrong unit digest");
    let error = store.put_parsed_document(&bad_unit_digest).unwrap_err();
    assert!(matches!(error, StoreError::UnitConflict { .. }), "{error}");

    let mut bad_unit_id = parsed.clone();
    bad_unit_id.units[0].unit_id =
        unit_id(ver.version_id, "body", 2, parsed.units[0].content_digest);
    let error = store.put_parsed_document(&bad_unit_id).unwrap_err();
    assert!(matches!(error, StoreError::UnitConflict { .. }), "{error}");

    let mut wrong_document_unit = parsed.clone();
    wrong_document_unit.units[0].document_id = document_id(Corpus::Legi, "OTHER");
    let error = store.put_parsed_document(&wrong_document_unit).unwrap_err();
    assert!(matches!(error, StoreError::UnitConflict { .. }), "{error}");

    let identity_path = dir.path().join("identity.sqlite3");
    let identity_store = SqliteStore::open(&identity_path).unwrap();
    identity_store.migrate().unwrap();
    identity_store.put_source(&source).unwrap();
    {
        let raw = raw_connection(&identity_path);
        raw.execute(
            "INSERT INTO legal_document
             (document_pk, corpus, source_id, document_kind, parent_source_id, title,
              canonical_uri, raw_metadata, first_seen_at)
             VALUES (?1, 'legi', 'IDENTITY', 'Article', NULL, 'Titre', NULL, '{}', ?2)",
            rusqlite::params![
                "00000000-0000-4000-8000-000000000001",
                Utc::now().to_rfc3339()
            ],
        )
        .unwrap();
    }
    let identity_doc = document(Corpus::Legi, "IDENTITY");
    let identity_version = version(
        &identity_doc,
        &source.artifact_id,
        "v1",
        "2020-01-01",
        "2022-01-01",
    );
    let identity_parsed =
        parsed_with_text(&identity_doc, &identity_version, source.sha256, "identity");
    let error = identity_store
        .put_parsed_document(&identity_parsed)
        .unwrap_err();
    assert!(
        matches!(error, StoreError::DocumentIdentityConflict { .. }),
        "{error}"
    );
}

#[test]
fn parsed_document_chunk_bounds_and_identity_are_validated() {
    let store = SqliteStore::open_in_memory().unwrap();
    store.migrate().unwrap();
    let source = artifact(b"validation payload", "validation.xml");
    store.put_source(&source).unwrap();
    let doc = document(Corpus::Legi, "VALIDATION");
    let ver = version(&doc, &source.artifact_id, "v1", "2020-01-01", "2022-01-01");
    let parsed = parsed_with_text(&doc, &ver, source.sha256, "éabc");
    assert_eq!(parsed.chunks.len(), 1);
    assert_eq!(parsed.chunks[0].text, "éabc");

    let mut bounds_equal = parsed.clone();
    bounds_equal.chunks[0].byte_end = bounds_equal.chunks[0].byte_start;
    let error = store.put_parsed_document(&bounds_equal).unwrap_err();
    assert!(
        matches!(
            error,
            StoreError::InvalidChunkBounds {
                start: 0,
                end: 0,
                len: 5
            }
        ),
        "{error}"
    );

    let mut bounds_past_end = parsed.clone();
    bounds_past_end.chunks[0].byte_end = 6;
    let error = store.put_parsed_document(&bounds_past_end).unwrap_err();
    assert!(
        matches!(
            error,
            StoreError::InvalidChunkBounds {
                start: 0,
                end: 6,
                len: 5
            }
        ),
        "{error}"
    );

    let mut bounds_mid_char = parsed.clone();
    bounds_mid_char.chunks[0].byte_start = 1;
    let error = store.put_parsed_document(&bounds_mid_char).unwrap_err();
    assert!(
        matches!(
            error,
            StoreError::InvalidChunkBounds {
                start: 1,
                end: 5,
                len: 5
            }
        ),
        "{error}"
    );

    let mut text_mismatch = parsed.clone();
    text_mismatch.chunks[0].text = "éabd".to_owned();
    let error = store.put_parsed_document(&text_mismatch).unwrap_err();
    assert!(
        matches!(error, StoreError::InvalidChunkContent { .. }),
        "{error}"
    );

    let mut digest_mismatch = parsed.clone();
    digest_mismatch.chunks[0].content_digest = Sha256Digest::of_bytes(b"wrong chunk digest");
    let error = store.put_parsed_document(&digest_mismatch).unwrap_err();
    assert!(
        matches!(error, StoreError::InvalidChunkContent { .. }),
        "{error}"
    );

    let mut id_mismatch = parsed.clone();
    id_mismatch.chunks[0].chunk_id = chunk_id(
        id_mismatch.chunks[0].unit_id,
        &id_mismatch.chunks[0].chunker_version,
        9,
        id_mismatch.chunks[0].content_digest,
    );
    let error = store.put_parsed_document(&id_mismatch).unwrap_err();
    assert!(
        matches!(error, StoreError::InvalidChunkContent { .. }),
        "{error}"
    );

    let mut unit_digest_mismatch = parsed.clone();
    unit_digest_mismatch.units[0].content_digest = Sha256Digest::of_bytes(b"wrong unit digest");
    let error = store
        .put_parsed_document(&unit_digest_mismatch)
        .unwrap_err();
    assert!(matches!(error, StoreError::UnitConflict { .. }), "{error}");

    let mut unit_id_mismatch = parsed.clone();
    unit_id_mismatch.units[0].unit_id =
        unit_id(ver.version_id, "body", 9, parsed.units[0].content_digest);
    let error = store.put_parsed_document(&unit_id_mismatch).unwrap_err();
    assert!(matches!(error, StoreError::UnitConflict { .. }), "{error}");

    let mut offsets_reversed = parsed.clone();
    offsets_reversed.units[0].raw_start = Some(5);
    offsets_reversed.units[0].raw_end = Some(3);
    let error = store.put_parsed_document(&offsets_reversed).unwrap_err();
    assert!(
        matches!(
            error,
            StoreError::InvalidRecord {
                entity: "text_unit",
                ..
            }
        ),
        "{error}"
    );

    let mut offsets_overflow = parsed.clone();
    offsets_overflow.units[0].raw_end = Some(u64::MAX);
    let error = store.put_parsed_document(&offsets_overflow).unwrap_err();
    assert!(
        matches!(
            error,
            StoreError::InvalidRecord {
                entity: "text_unit",
                ..
            }
        ),
        "{error}"
    );

    let mut unit_wrong_document = parsed.clone();
    unit_wrong_document.units[0].document_id = document_id(Corpus::Legi, "OTHER");
    let error = store.put_parsed_document(&unit_wrong_document).unwrap_err();
    assert!(matches!(error, StoreError::UnitConflict { .. }), "{error}");

    let empty_source_id = document(Corpus::Legi, "");
    let empty_source_id_version = version(
        &empty_source_id,
        &source.artifact_id,
        "v1",
        "2020-01-01",
        "2022-01-01",
    );
    let error = store
        .put_document_version(&empty_source_id, &empty_source_id_version)
        .unwrap_err();
    assert!(
        matches!(
            error,
            StoreError::InvalidRecord {
                entity: "legal_document",
                ..
            }
        ),
        "{error}"
    );

    let empty_kind = document_with(
        Corpus::Legi,
        "EMPTY_KIND",
        "",
        None,
        Some("Titre"),
        None,
        json!({}),
    );
    let empty_kind_version = version(
        &empty_kind,
        &source.artifact_id,
        "v1",
        "2020-01-01",
        "2022-01-01",
    );
    let error = store
        .put_document_version(&empty_kind, &empty_kind_version)
        .unwrap_err();
    assert!(
        matches!(
            error,
            StoreError::InvalidRecord {
                entity: "legal_document",
                ..
            }
        ),
        "{error}"
    );

    let status_doc = document(Corpus::Legi, "EMPTY_STATUS");
    let mut empty_status_version = version(
        &status_doc,
        &source.artifact_id,
        "v1",
        "2020-01-01",
        "2022-01-01",
    );
    empty_status_version.status.clear();
    empty_status_version.content_digest = version_content_digest(
        status_doc.document_id,
        &empty_status_version.version_key,
        empty_status_version.valid_from,
        empty_status_version.valid_to,
        empty_status_version.validity_state,
        empty_status_version.publication_date,
        &empty_status_version.status,
        &empty_status_version.source_artifact_id,
        &empty_status_version.raw_metadata,
    );
    empty_status_version.version_id = version_id(
        status_doc.document_id,
        &empty_status_version.version_key,
        empty_status_version.content_digest,
    );
    let error = store
        .put_document_version(&status_doc, &empty_status_version)
        .unwrap_err();
    assert!(
        matches!(
            error,
            StoreError::InvalidRecord {
                entity: "document_version",
                ..
            }
        ),
        "{error}"
    );

    let status = store.database_status().unwrap();
    assert_eq!(status.documents, 0);
    assert_eq!(status.versions, 0);
    assert_eq!(status.units, 0);
    assert_eq!(status.chunks, 0);
    assert_eq!(status.fts_rows, 0);

    assert_eq!(
        store.put_parsed_document(&parsed).unwrap(),
        WriteOutcome::Inserted
    );
    let view = store
        .get_document(Corpus::Legi, "VALIDATION")
        .unwrap()
        .unwrap();
    assert_eq!(view.document.document_id, doc.document_id);
    assert_eq!(view.versions.len(), 1);
    assert_eq!(view.units.len(), 1);
    assert_eq!(view.units[0].chunks.len(), 1);
}

fn corrupted_error<T>(
    dir: &tempfile::TempDir,
    name: &str,
    statements: &[&str],
    read: impl FnOnce(&SqliteStore, &SourceArtifact, &ParsedDocument) -> Result<T, StoreError>,
) -> StoreError {
    let path = dir.path().join(format!("{name}.sqlite3"));
    let (store, source, parsed) = seed_parsed_store(&path);
    drop(store);
    {
        let conn = raw_connection(&path);
        for statement in statements {
            conn.execute_batch(statement).unwrap();
        }
    }
    let store = SqliteStore::open(&path).unwrap();
    match read(&store, &source, &parsed) {
        Ok(_) => panic!("{name}: corrupted stored record was accepted"),
        Err(error) => error,
    }
}

#[test]
fn stored_corruption_is_detected_on_reads() {
    let dir = tempfile::tempdir().unwrap();

    let error = corrupted_error(
        &dir,
        "source_digest",
        &["UPDATE source_artifact SET sha256 = 'nothex';"],
        |store, source, _| store.get_source_artifact(&source.artifact_id),
    );
    assert!(
        matches!(
            error,
            StoreError::InvalidDigest {
                column: "source_artifact.sha256",
                ..
            }
        ),
        "{error}"
    );

    let error = corrupted_error(
        &dir,
        "source_corpus",
        &["UPDATE source_artifact SET corpus = 'bogus';"],
        |store, source, _| store.get_source_artifact(&source.artifact_id),
    );
    assert!(
        matches!(&error, StoreError::InvalidCorpus(value) if value == "bogus"),
        "{error}"
    );

    let error = corrupted_error(
        &dir,
        "source_date",
        &["UPDATE source_artifact SET retrieved_at = 'not-a-date';"],
        |store, source, _| store.get_source_artifact(&source.artifact_id),
    );
    assert!(
        matches!(
            error,
            StoreError::InvalidDate {
                column: "datetime",
                ..
            }
        ),
        "{error}"
    );

    let error = corrupted_error(
        &dir,
        "source_length",
        &["UPDATE source_artifact SET byte_length = -1;"],
        |store, source, _| store.get_source_artifact(&source.artifact_id),
    );
    assert!(
        matches!(
            error,
            StoreError::InvalidRecord {
                entity: "source_artifact",
                ..
            }
        ),
        "{error}"
    );

    let error = corrupted_error(
        &dir,
        "document_json",
        &["UPDATE legal_document SET raw_metadata = '{broken';"],
        |store, _, _| store.get_document(Corpus::Legi, "PARSED"),
    );
    assert!(matches!(error, StoreError::Json(_)), "{error}");

    let error = corrupted_error(
        &dir,
        "document_uuid",
        &["UPDATE legal_document SET document_pk = 'not-a-uuid';"],
        |store, _, _| store.get_document(Corpus::Legi, "PARSED"),
    );
    assert!(
        matches!(
            error,
            StoreError::InvalidDigest {
                column: "legal_document.document_pk",
                ..
            }
        ),
        "{error}"
    );

    let error = corrupted_error(
        &dir,
        "version_validity",
        &["UPDATE document_version SET validity_state = 'bogus';"],
        |store, _, parsed| store.get_version(parsed.version.version_id),
    );
    assert!(
        matches!(&error, StoreError::InvalidValidity(value) if value == "bogus"),
        "{error}"
    );

    let error = corrupted_error(
        &dir,
        "version_date",
        &["UPDATE document_version SET valid_from = '2020-99-99';"],
        |store, _, parsed| store.get_version(parsed.version.version_id),
    );
    assert!(
        matches!(
            error,
            StoreError::InvalidDate {
                column: "document_version.valid_from",
                ..
            }
        ),
        "{error}"
    );

    let error = corrupted_error(
        &dir,
        "unit_ordinal",
        &["UPDATE text_unit SET ordinal = 5000000000;"],
        |store, _, _| store.get_document(Corpus::Legi, "PARSED"),
    );
    assert!(
        matches!(
            error,
            StoreError::InvalidRecord {
                entity: "text_unit",
                ..
            }
        ),
        "{error}"
    );

    let error = corrupted_error(
        &dir,
        "unit_offset",
        &["UPDATE text_unit SET raw_start = -1, raw_end = 5;"],
        |store, _, _| store.get_document(Corpus::Legi, "PARSED"),
    );
    assert!(
        matches!(
            error,
            StoreError::InvalidRecord {
                entity: "text_unit",
                ..
            }
        ),
        "{error}"
    );

    let error = corrupted_error(
        &dir,
        "chunk_uuid",
        &["UPDATE chunk SET chunk_pk = 'not-a-uuid';"],
        |store, _, _| store.get_document(Corpus::Legi, "PARSED"),
    );
    assert!(
        matches!(
            error,
            StoreError::InvalidDigest {
                column: "chunk.chunk_pk",
                ..
            }
        ),
        "{error}"
    );

    let error = corrupted_error(
        &dir,
        "chunk_ordinal",
        &["UPDATE chunk SET ordinal = 5000000000;"],
        |store, _, _| store.get_document(Corpus::Legi, "PARSED"),
    );
    assert!(
        matches!(
            error,
            StoreError::InvalidRecord {
                entity: "chunk",
                ..
            }
        ),
        "{error}"
    );

    let error = corrupted_error(
        &dir,
        "chunk_offset",
        &["UPDATE chunk SET byte_start = -1, byte_end = 5;"],
        |store, _, _| store.get_document(Corpus::Legi, "PARSED"),
    );
    assert!(
        matches!(
            error,
            StoreError::InvalidRecord {
                entity: "chunk",
                ..
            }
        ),
        "{error}"
    );

    let error = corrupted_error(
        &dir,
        "chunk_digest_hex",
        &["UPDATE chunk SET chunk_digest = 'zz';"],
        |store, _, _| store.get_document(Corpus::Legi, "PARSED"),
    );
    assert!(
        matches!(
            error,
            StoreError::InvalidDigest {
                column: "chunk.chunk_digest",
                ..
            }
        ),
        "{error}"
    );
}

#[test]
fn backup_rejects_corrupt_and_constraint_violating_databases() {
    let dir = tempfile::tempdir().unwrap();
    assert_backup_rejected(
        &dir,
        "chunk_digest",
        &[
            "UPDATE chunk SET chunk_digest = '0000000000000000000000000000000000000000000000000000000000000000';",
        ],
    );
    assert_backup_rejected(&dir, "chunk_text", &["UPDATE chunk SET text = 'zzzz';"]);
    assert_backup_rejected(&dir, "foreign_key", &["DELETE FROM source_artifact;"]);
    assert_backup_rejected(
        &dir,
        "negative_length",
        &["UPDATE source_artifact SET byte_length = -1;"],
    );
    assert_backup_rejected(
        &dir,
        "bad_json",
        &["UPDATE legal_document SET raw_metadata = '{broken';"],
    );
    assert_backup_rejected(
        &dir,
        "bad_validity",
        &["UPDATE document_version SET validity_state = 'bogus';"],
    );
    assert_backup_rejected(
        &dir,
        "bad_unit_offset",
        &["UPDATE text_unit SET raw_start = -1;"],
    );
}

#[test]
fn backup_validates_auxiliary_tables_and_accepts_orphan_quarantine() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("auxiliary-valid.sqlite3");
    let (store, source, _) = seed_parsed_store(&path);
    let now = Utc::now().to_rfc3339();
    store
        .record_quarantine(&QuarantineRecord {
            member_id: "quarantine-valid".to_owned(),
            artifact_id: source.artifact_id.0.clone(),
            source_path: "bad.xml".to_owned(),
            member_digest: Some(source.sha256.to_hex()),
            error_code: "PARSE_ERROR".to_owned(),
            message: "malformed member".to_owned(),
            created_at: now.clone(),
        })
        .unwrap();
    // Checksum/MD5 mismatches are quarantined from the staged digest before an
    // artifact row is ever registered, so orphan quarantine rows are valid.
    let orphan_digest = Sha256Digest::of_bytes(b"orphan checksum bytes");
    store
        .record_quarantine(&QuarantineRecord {
            member_id: "quarantine-orphan".to_owned(),
            artifact_id: ArtifactId::from_digest(orphan_digest).0,
            source_path: "checksum.xml".to_owned(),
            member_digest: Some(orphan_digest.to_hex()),
            error_code: "CHECKSUM_ERROR".to_owned(),
            message: "checksum mismatch".to_owned(),
            created_at: now.clone(),
        })
        .unwrap();

    store
        .begin_generation("gen-retired", Corpus::Legi, "manifest-retired")
        .unwrap();
    store
        .publish_generation(&GenerationBundle {
            generation_id: "gen-retired",
            corpus: Corpus::Legi,
            manifest_digest: "manifest-retired",
            artifacts: &[],
            edges: &[],
            documents: &[],
            nodes: &[],
            ingest_run: None,
        })
        .unwrap();
    store
        .begin_generation("gen-active", Corpus::Legi, "manifest-active")
        .unwrap();
    store
        .publish_generation(&GenerationBundle {
            generation_id: "gen-active",
            corpus: Corpus::Legi,
            manifest_digest: "manifest-active",
            artifacts: &[],
            edges: &[],
            documents: &[],
            nodes: &[],
            ingest_run: None,
        })
        .unwrap();
    store
        .begin_generation("gen-failed", Corpus::Legi, "manifest-failed")
        .unwrap();
    store.fail_generation("gen-failed").unwrap();

    store
        .record_ingest_run(&IngestRun {
            run_id: "run-valid".to_owned(),
            corpus: Corpus::Legi,
            started_at: now.clone(),
            finished_at: Some(now.clone()),
            state: "succeeded".to_owned(),
            fingerprint: Some("fingerprint-valid".to_owned()),
            documents: 1,
            versions: 1,
            units: 1,
            chunks: 1,
        })
        .unwrap();
    store
        .record_ingest_run(&IngestRun {
            run_id: "run-running".to_owned(),
            corpus: Corpus::Legi,
            started_at: now.clone(),
            finished_at: None,
            state: "running".to_owned(),
            fingerprint: None,
            documents: 0,
            versions: 0,
            units: 0,
            chunks: 0,
        })
        .unwrap();

    let running = pipeline_node(
        "node-running",
        Some((Utc::now() + Duration::seconds(60)).to_rfc3339()),
    );
    store.claim_node(&running, false).unwrap();
    let succeeded = pipeline_node("node-succeeded", None);
    store.claim_node(&succeeded, false).unwrap();
    store
        .succeed_node("node-succeeded", "output-valid")
        .unwrap();
    let failed = pipeline_node("node-failed", None);
    store.claim_node(&failed, false).unwrap();
    store.fail_node("node-failed", "PARSE_ERROR").unwrap();
    drop(store);

    let valid_backup = dir.path().join("auxiliary-valid-backup.sqlite3");
    let valid_store = SqliteStore::open(&path).unwrap();
    let report = valid_store.backup_to(&valid_backup).unwrap();
    assert_eq!(report.integrity, "ok");
    drop(valid_store);

    let cases: Vec<(&str, Vec<&str>)> = vec![
        (
            "quarantine_bad_artifact_id",
            vec![
                "UPDATE quarantine_member SET artifact_id = 'not-a-digest' WHERE member_id = 'quarantine-valid';",
            ],
        ),
        (
            "quarantine_bad_digest",
            vec![
                "UPDATE quarantine_member SET member_digest = 'zz' WHERE member_id = 'quarantine-valid';",
            ],
        ),
        (
            "quarantine_empty_message",
            vec!["UPDATE quarantine_member SET message = '' WHERE member_id = 'quarantine-valid';"],
        ),
        (
            "quarantine_bad_date",
            vec![
                "UPDATE quarantine_member SET created_at = 'not-a-date' WHERE member_id = 'quarantine-valid';",
            ],
        ),
        (
            "generation_bad_state",
            vec![
                "UPDATE source_generation SET state = 'bogus' WHERE generation_id = 'gen-active';",
            ],
        ),
        (
            "generation_bad_created_at",
            vec![
                "UPDATE source_generation SET created_at = 'not-a-date' WHERE generation_id = 'gen-active';",
            ],
        ),
        (
            "generation_bad_activated_at",
            vec![
                "UPDATE source_generation SET activated_at = 'not-a-date' WHERE generation_id = 'gen-active';",
            ],
        ),
        (
            "generation_active_without_activated_at",
            vec![
                "UPDATE source_generation SET activated_at = NULL WHERE generation_id = 'gen-active';",
            ],
        ),
        (
            "generation_retired_without_activated_at",
            vec![
                "UPDATE source_generation SET activated_at = NULL WHERE generation_id = 'gen-retired';",
            ],
        ),
        (
            "generation_failed_with_activated_at",
            vec![
                "UPDATE source_generation SET activated_at = '2026-01-01T00:00:00+00:00' WHERE generation_id = 'gen-failed';",
            ],
        ),
        (
            "generation_empty_manifest",
            vec![
                "UPDATE source_generation SET manifest_digest = '' WHERE generation_id = 'gen-active';",
            ],
        ),
        (
            "generation_multiple_active",
            vec![
                "UPDATE source_generation SET state = 'active' WHERE generation_id = 'gen-retired';",
            ],
        ),
        (
            "ingest_run_bad_state",
            vec!["UPDATE ingest_run SET state = 'bogus' WHERE run_id = 'run-valid';"],
        ),
        (
            "ingest_run_bad_started_at",
            vec!["UPDATE ingest_run SET started_at = 'not-a-date' WHERE run_id = 'run-valid';"],
        ),
        (
            "ingest_run_bad_finished_at",
            vec!["UPDATE ingest_run SET finished_at = 'not-a-date' WHERE run_id = 'run-valid';"],
        ),
        (
            "ingest_run_negative_count",
            vec!["UPDATE ingest_run SET documents = -1 WHERE run_id = 'run-valid';"],
        ),
        (
            "ingest_run_empty_fingerprint",
            vec!["UPDATE ingest_run SET fingerprint = '' WHERE run_id = 'run-valid';"],
        ),
        (
            "ingest_run_terminal_without_finished_at",
            vec!["UPDATE ingest_run SET finished_at = NULL WHERE run_id = 'run-valid';"],
        ),
        (
            "ingest_run_running_with_finished_at",
            vec![
                "UPDATE ingest_run SET finished_at = '2026-01-01T00:00:00+00:00' WHERE run_id = 'run-running';",
            ],
        ),
        (
            "node_bad_state",
            vec!["UPDATE pipeline_node SET state = 'bogus' WHERE node_key = 'node-running';"],
        ),
        (
            "node_negative_attempt",
            vec!["UPDATE pipeline_node SET attempt = -1 WHERE node_key = 'node-running';"],
        ),
        (
            "node_bad_lease",
            vec![
                "UPDATE pipeline_node SET lease_until = 'not-a-date' WHERE node_key = 'node-running';",
            ],
        ),
        (
            "node_bad_started_at",
            vec![
                "UPDATE pipeline_node SET started_at = 'not-a-date' WHERE node_key = 'node-running';",
            ],
        ),
        (
            "node_bad_finished_at",
            vec![
                "UPDATE pipeline_node SET finished_at = 'not-a-date' WHERE node_key = 'node-succeeded';",
            ],
        ),
        (
            "node_empty_input_digest",
            vec!["UPDATE pipeline_node SET input_digest = '' WHERE node_key = 'node-running';"],
        ),
        (
            "node_empty_output_digest",
            vec!["UPDATE pipeline_node SET output_digest = '' WHERE node_key = 'node-succeeded';"],
        ),
        (
            "node_empty_error_code",
            vec!["UPDATE pipeline_node SET error_code = '' WHERE node_key = 'node-failed';"],
        ),
        (
            "node_running_missing_started_at",
            vec!["UPDATE pipeline_node SET started_at = NULL WHERE node_key = 'node-running';"],
        ),
        (
            "node_running_with_output",
            vec![
                "UPDATE pipeline_node SET output_digest = 'output' WHERE node_key = 'node-running';",
            ],
        ),
        (
            "node_running_with_error",
            vec!["UPDATE pipeline_node SET error_code = 'ERR' WHERE node_key = 'node-running';"],
        ),
        (
            "node_running_with_finished_at",
            vec![
                "UPDATE pipeline_node SET finished_at = '2026-01-01T00:00:00+00:00' WHERE node_key = 'node-running';",
            ],
        ),
        (
            "node_succeeded_missing_output",
            vec![
                "UPDATE pipeline_node SET output_digest = NULL WHERE node_key = 'node-succeeded';",
            ],
        ),
        (
            "node_succeeded_missing_finished_at",
            vec!["UPDATE pipeline_node SET finished_at = NULL WHERE node_key = 'node-succeeded';"],
        ),
        (
            "node_succeeded_with_error",
            vec!["UPDATE pipeline_node SET error_code = 'ERR' WHERE node_key = 'node-succeeded';"],
        ),
        (
            "node_succeeded_with_lease",
            vec![
                "UPDATE pipeline_node SET lease_until = '2026-01-01T00:00:00+00:00' WHERE node_key = 'node-succeeded';",
            ],
        ),
        (
            "node_failed_missing_error",
            vec!["UPDATE pipeline_node SET error_code = NULL WHERE node_key = 'node-failed';"],
        ),
        (
            "node_failed_missing_finished_at",
            vec!["UPDATE pipeline_node SET finished_at = NULL WHERE node_key = 'node-failed';"],
        ),
        (
            "node_failed_with_output",
            vec![
                "UPDATE pipeline_node SET output_digest = 'output' WHERE node_key = 'node-failed';",
            ],
        ),
        (
            "node_failed_with_lease",
            vec![
                "UPDATE pipeline_node SET lease_until = '2026-01-01T00:00:00+00:00' WHERE node_key = 'node-failed';",
            ],
        ),
    ];

    for (name, statements) in cases {
        let corrupted = dir.path().join(format!("auxiliary-{name}.sqlite3"));
        fs::copy(&valid_backup, &corrupted).unwrap();
        {
            let conn = raw_connection(&corrupted);
            for statement in statements {
                conn.execute_batch(statement).unwrap();
            }
        }
        let store = SqliteStore::open(&corrupted).unwrap();
        let destination = dir.path().join(format!("auxiliary-{name}-backup.sqlite3"));
        let error = store.backup_to(&destination).unwrap_err();
        assert!(
            matches!(error, StoreError::InvalidBackup { .. }),
            "{name}: {error}"
        );
        assert!(
            !destination.exists(),
            "{name}: rejected backup left a destination file"
        );
    }
}

#[test]
fn backup_rejects_corrupted_artifact_edge_metadata_and_cycles() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("edges.sqlite3");
    let (store, source, _) = seed_parsed_store(&path);
    let child = artifact(b"edge child bytes", "child.xml");
    let third = artifact(b"edge third bytes", "third.xml");
    store.put_source(&child).unwrap();
    store.put_source(&third).unwrap();
    store
        .put_artifact_edge(&source.artifact_id, &child.artifact_id, "contains")
        .unwrap();
    store
        .put_artifact_edge(&child.artifact_id, &third.artifact_id, "contains")
        .unwrap();
    let baseline = store.database_status().unwrap().fingerprint;
    drop(store);

    // The edge creation timestamp is part of the database fingerprint.
    let original: String = {
        let raw = Connection::open(&path).unwrap();
        raw.query_row(
            "SELECT created_at FROM artifact_edge WHERE parent_artifact_id = ?1",
            [&source.artifact_id.0],
            |row| row.get(0),
        )
        .unwrap()
    };
    {
        let raw = Connection::open(&path).unwrap();
        raw.execute_batch(&format!(
            "UPDATE artifact_edge SET created_at = '2020-01-01T00:00:00+00:00'
             WHERE parent_artifact_id = '{}';",
            source.artifact_id.0
        ))
        .unwrap();
    }
    {
        let store = SqliteStore::open(&path).unwrap();
        assert_ne!(
            store.database_status().unwrap().fingerprint,
            baseline,
            "fingerprint omitted artifact_edge.created_at"
        );
    }
    {
        let raw = Connection::open(&path).unwrap();
        raw.execute_batch(&format!(
            "UPDATE artifact_edge SET created_at = '{original}'
             WHERE parent_artifact_id = '{}';",
            source.artifact_id.0
        ))
        .unwrap();
    }
    {
        let store = SqliteStore::open(&path).unwrap();
        assert_eq!(store.database_status().unwrap().fingerprint, baseline);
    }

    let source_id = source.artifact_id.0;
    let child_id = child.artifact_id.0;
    let cases = [
        (
            "edge_bad_created_at",
            vec!["UPDATE artifact_edge SET created_at = 'not-a-date';".to_owned()],
        ),
        (
            "edge_bad_relation",
            vec!["UPDATE artifact_edge SET relation = 'member-of';".to_owned()],
        ),
        (
            "edge_self_reference",
            vec!["UPDATE artifact_edge SET parent_artifact_id = child_artifact_id;".to_owned()],
        ),
        (
            "edge_cycle",
            vec![format!(
                "INSERT INTO artifact_edge (parent_artifact_id, child_artifact_id, relation, created_at) \
                 VALUES ('{child_id}', '{source_id}', 'contains', '2026-01-01T00:00:00+00:00');"
            )],
        ),
    ];

    for (name, statements) in cases {
        let corrupted = dir.path().join(format!("edge-{name}.sqlite3"));
        fs::copy(&path, &corrupted).unwrap();
        {
            let conn = raw_connection(&corrupted);
            for statement in &statements {
                conn.execute_batch(statement).unwrap();
            }
        }
        let store = SqliteStore::open(&corrupted).unwrap();
        let destination = dir.path().join(format!("edge-{name}-backup.sqlite3"));
        let error = store.backup_to(&destination).unwrap_err();
        assert!(
            matches!(error, StoreError::InvalidBackup { .. }),
            "{name}: {error}"
        );
        assert!(
            !destination.exists(),
            "{name}: rejected backup left a destination file"
        );
    }
}

#[test]
fn backup_and_restore_reject_aliases_and_verify_restored_data() {
    let dir = tempfile::tempdir().unwrap();
    let source_path = dir.path().join("source.sqlite3");
    let (store, _, _) = seed_parsed_store(&source_path);
    let before = store.database_status().unwrap();

    assert!(matches!(
        store.backup_to(&source_path),
        Err(StoreError::BackupPathConflict)
    ));
    assert!(matches!(
        store.backup_to(dir.path()),
        Err(StoreError::InvalidBackup { .. })
    ));

    #[cfg(unix)]
    {
        let alias = dir.path().join("source-alias.sqlite3");
        fs::hard_link(&source_path, &alias).unwrap();
        assert!(matches!(
            store.backup_to(&alias),
            Err(StoreError::BackupPathConflict)
        ));
        fs::remove_file(&alias).unwrap();
    }

    let nested = dir.path().join("nested").join("backup.sqlite3");
    let nested_report = store.backup_to(&nested).unwrap();
    assert_eq!(nested_report.schema_version, 6);
    assert_eq!(
        fs::metadata(&nested).unwrap().len(),
        nested_report.byte_length
    );

    let overwrite = dir.path().join("overwrite.sqlite3");
    fs::write(&overwrite, b"not sqlite").unwrap();
    let overwrite_report = store.backup_to(&overwrite).unwrap();
    let overwrite_sha = Sha256Digest::parse_hex(&overwrite_report.sha256).unwrap();
    let backed_up = SqliteStore::open(&overwrite).unwrap();
    backed_up.ensure_migrated().unwrap();
    assert_eq!(
        backed_up.database_status().unwrap().fingerprint,
        before.fingerprint
    );

    let restored_path = dir.path().join("restored.sqlite3");
    fs::write(&restored_path, b"old destination bytes").unwrap();
    let restored_report = restore_database(&overwrite, &restored_path, overwrite_sha).unwrap();
    assert_eq!(restored_report.sha256, overwrite_report.sha256);
    assert_eq!(restored_report.byte_length, overwrite_report.byte_length);
    let restored = SqliteStore::open(&restored_path).unwrap();
    restored.ensure_migrated().unwrap();
    assert_eq!(
        restored.database_status().unwrap().fingerprint,
        before.fingerprint
    );
    assert_eq!(
        Sha256Digest::of_bytes(&fs::read(&overwrite).unwrap()).to_hex(),
        overwrite_report.sha256
    );

    let nested_sha = Sha256Digest::parse_hex(&nested_report.sha256).unwrap();
    assert!(matches!(
        restore_database(&nested, &nested, nested_sha),
        Err(StoreError::BackupPathConflict)
    ));
    #[cfg(unix)]
    {
        let alias = dir.path().join("backup-alias.sqlite3");
        fs::hard_link(&nested, &alias).unwrap();
        assert!(matches!(
            restore_database(&nested, &alias, nested_sha),
            Err(StoreError::BackupPathConflict)
        ));
        fs::remove_file(&alias).unwrap();
    }
    let destination_dir = dir.path().join("restore-dir");
    fs::create_dir_all(&destination_dir).unwrap();
    assert!(matches!(
        restore_database(&nested, &destination_dir, nested_sha),
        Err(StoreError::InvalidBackup { .. })
    ));

    let missing = dir.path().join("missing.sqlite3");
    let missing_destination = dir.path().join("from-missing.sqlite3");
    let error = restore_database(
        &missing,
        &missing_destination,
        Sha256Digest::of_bytes(b"anything"),
    )
    .unwrap_err();
    assert!(matches!(error, StoreError::InvalidBackup { .. }), "{error}");
    assert!(!missing.exists());
    assert!(!missing_destination.exists());

    let tampered = dir.path().join("tampered.sqlite3");
    fs::copy(&nested, &tampered).unwrap();
    {
        let conn = Connection::open(&tampered).unwrap();
        conn.execute("UPDATE chunk SET text = 'tampered'", [])
            .unwrap();
    }
    let tampered_checksum = Sha256Digest::of_bytes(&fs::read(&tampered).unwrap());
    let tampered_destination = dir.path().join("tampered-restored.sqlite3");
    let error = restore_database(&tampered, &tampered_destination, tampered_checksum).unwrap_err();
    assert!(matches!(error, StoreError::InvalidBackup { .. }), "{error}");
    assert!(!tampered_destination.exists());
}

#[test]
fn database_fingerprint_and_backup_cover_every_table() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fingerprint.sqlite3");
    let (store, source, _) = seed_parsed_store(&path);
    let baseline = store.database_status().unwrap().fingerprint;

    let raw = Connection::open(&path).unwrap();
    let mutations = [
        (
            "legal_document",
            "UPDATE legal_document SET title = 'Changed'",
            "UPDATE legal_document SET title = 'Titre'",
        ),
        (
            "document_version",
            "UPDATE document_version SET status = 'ABROGE'",
            "UPDATE document_version SET status = 'VIGUEUR'",
        ),
        (
            "text_unit",
            "UPDATE text_unit SET raw_text = 'changed'",
            "UPDATE text_unit SET raw_text = 'éabc'",
        ),
        (
            "chunk",
            "UPDATE chunk SET text = 'changed'",
            "UPDATE chunk SET text = 'éabc'",
        ),
        (
            "source_artifact",
            "UPDATE source_artifact SET source_url = 'file://changed'",
            "UPDATE source_artifact SET source_url = 'file://parsed.xml'",
        ),
        (
            "source_provenance",
            "UPDATE source_provenance SET source_url = 'file://changed'",
            "UPDATE source_provenance SET source_url = 'file://parsed.xml'",
        ),
    ];
    for (table, change, revert) in mutations {
        raw.execute_batch(change).unwrap();
        let changed = store.database_status().unwrap().fingerprint;
        assert_ne!(changed, baseline, "fingerprint omitted {table}");
        raw.execute_batch(revert).unwrap();
        assert_eq!(
            store.database_status().unwrap().fingerprint,
            baseline,
            "fingerprint did not restore {table}"
        );
    }
    drop(raw);

    let mut previous = baseline;
    let child = artifact(b"fingerprint child", "child.xml");
    store.put_source(&child).unwrap();
    let after_artifact = store.database_status().unwrap().fingerprint;
    assert_ne!(after_artifact, previous);
    previous = after_artifact;

    store
        .put_artifact_edge(&source.artifact_id, &child.artifact_id, "contains")
        .unwrap();
    let after_edge = store.database_status().unwrap().fingerprint;
    assert_ne!(after_edge, previous);
    previous = after_edge.clone();

    // The edge creation timestamp is fingerprinted like every other
    // operational timestamp in the database.
    {
        let raw = Connection::open(&path).unwrap();
        let original: String = raw
            .query_row("SELECT created_at FROM artifact_edge", [], |row| row.get(0))
            .unwrap();
        raw.execute_batch("UPDATE artifact_edge SET created_at = '2020-05-05T00:00:00+00:00'")
            .unwrap();
        assert_ne!(
            store.database_status().unwrap().fingerprint,
            after_edge,
            "fingerprint omitted artifact_edge.created_at"
        );
        raw.execute_batch(&format!(
            "UPDATE artifact_edge SET created_at = '{original}'"
        ))
        .unwrap();
        assert_eq!(store.database_status().unwrap().fingerprint, after_edge);
    }

    store
        .record_quarantine(&QuarantineRecord {
            member_id: "quarantine-fp".to_owned(),
            artifact_id: source.artifact_id.0.clone(),
            source_path: "bad.xml".to_owned(),
            member_digest: Some(Sha256Digest::of_bytes(b"bad").to_hex()),
            error_code: "PARSE_ERROR".to_owned(),
            message: "bad member".to_owned(),
            created_at: Utc::now().to_rfc3339(),
        })
        .unwrap();
    let after_quarantine = store.database_status().unwrap().fingerprint;
    assert_ne!(after_quarantine, previous);
    previous = after_quarantine;

    store
        .begin_generation("gen-fp", Corpus::Legi, "manifest-fp")
        .unwrap();
    let after_generation = store.database_status().unwrap().fingerprint;
    assert_ne!(after_generation, previous);
    previous = after_generation;

    let run = IngestRun {
        run_id: "run-fp".to_owned(),
        corpus: Corpus::Legi,
        started_at: Utc::now().to_rfc3339(),
        finished_at: Some(Utc::now().to_rfc3339()),
        state: "succeeded".to_owned(),
        fingerprint: Some("fp".to_owned()),
        documents: 1,
        versions: 1,
        units: 1,
        chunks: 1,
    };
    store.record_ingest_run(&run).unwrap();
    let after_ingest_run = store.database_status().unwrap().fingerprint;
    assert_ne!(after_ingest_run, previous);
    previous = after_ingest_run;

    let node = pipeline_node("node-fp", None);
    store.claim_node(&node, false).unwrap();
    let after_node = store.database_status().unwrap().fingerprint;
    assert_ne!(after_node, previous);
    assert_eq!(store.database_status().unwrap().fingerprint, after_node);

    let backup_path = dir.path().join("fingerprint-backup.sqlite3");
    let report = store.backup_to(&backup_path).unwrap();
    let restored_path = dir.path().join("fingerprint-restored.sqlite3");
    restore_database(
        &backup_path,
        &restored_path,
        Sha256Digest::parse_hex(&report.sha256).unwrap(),
    )
    .unwrap();
    let restored = SqliteStore::open(&restored_path).unwrap();
    restored.ensure_migrated().unwrap();
    let status = restored.database_status().unwrap();
    assert_eq!(status.fingerprint, after_node);
    assert_eq!(status.documents, 1);
    assert_eq!(status.versions, 1);
    assert_eq!(status.units, 1);
    assert_eq!(status.chunks, 1);
    assert_eq!(status.artifacts, 2);
    assert_eq!(status.artifact_edges, 1);
    assert_eq!(restored.quarantine_count().unwrap(), 1);
    assert_eq!(
        restored
            .latest_ingest_run(Corpus::Legi)
            .unwrap()
            .unwrap()
            .run_id,
        "run-fp"
    );
    assert_eq!(
        restored.get_node("node-fp").unwrap().unwrap().state,
        "running"
    );
    let raw = Connection::open(&restored_path).unwrap();
    let generation: (String, String) = raw
        .query_row(
            "SELECT state, manifest_digest FROM source_generation WHERE generation_id = 'gen-fp'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        generation,
        ("building".to_owned(), "manifest-fp".to_owned())
    );
}

#[test]
fn artifact_edges_reject_cycles() {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::open(dir.path().join("dag-cycles.sqlite3")).unwrap();
    store.migrate().unwrap();

    let parent = artifact(b"cycle parent", "parent.tar.gz");
    let child = artifact(b"cycle child", "child.xml");
    let third = artifact(b"cycle third", "third.xml");
    for item in [&parent, &child, &third] {
        store.put_source(item).unwrap();
    }

    assert!(matches!(
        store.put_artifact_edge(&parent.artifact_id, &parent.artifact_id, "contains"),
        Err(StoreError::ArtifactCycle)
    ));
    store
        .put_artifact_edge(&parent.artifact_id, &child.artifact_id, "contains")
        .unwrap();
    assert!(matches!(
        store.put_artifact_edge(&child.artifact_id, &parent.artifact_id, "contains"),
        Err(StoreError::ArtifactCycle)
    ));
    store
        .put_artifact_edge(&child.artifact_id, &third.artifact_id, "contains")
        .unwrap();
    assert!(matches!(
        store.put_artifact_edge(&third.artifact_id, &parent.artifact_id, "contains"),
        Err(StoreError::ArtifactCycle)
    ));
    assert_eq!(store.artifact_edge_count().unwrap(), 2);
}

#[test]
fn node_claims_are_lease_and_attempt_guarded() {
    let store = SqliteStore::open_in_memory().unwrap();
    store.migrate().unwrap();

    let future = (Utc::now() + Duration::hours(1)).to_rfc3339();
    let node = pipeline_node("node-1", Some(future.clone()));
    let started = match store.claim_node(&node, false).unwrap() {
        NodeClaim::Started(started) => started,
        other => panic!("expected Started, got {other:?}"),
    };
    assert_eq!(started.attempt, 1);
    assert_eq!(started.state, "running");
    assert_eq!(started.lease_until, Some(future.clone()));

    assert!(matches!(
        store.claim_node(&node, false),
        Err(StoreError::NodeLeaseActive { .. })
    ));
    let resumed = match store.claim_node(&node, true).unwrap() {
        NodeClaim::Started(started) => started,
        other => panic!("expected Started, got {other:?}"),
    };
    assert_eq!(resumed.attempt, 2);

    let error = store
        .succeed_node_attempt("node-1", 1, "output")
        .unwrap_err();
    assert!(
        matches!(error, StoreError::NodeStateConflict { .. }),
        "{error}"
    );
    let error = store
        .fail_node_attempt("node-1", 1, "ERR_CODE")
        .unwrap_err();
    assert!(
        matches!(error, StoreError::NodeStateConflict { .. }),
        "{error}"
    );

    store.succeed_node_attempt("node-1", 2, "output").unwrap();
    store.succeed_node_attempt("node-1", 2, "output").unwrap();
    let error = store
        .succeed_node_attempt("node-1", 2, "different")
        .unwrap_err();
    assert!(
        matches!(error, StoreError::NodeStateConflict { .. }),
        "{error}"
    );
    let error = store
        .fail_node_attempt("node-1", 2, "ERR_CODE")
        .unwrap_err();
    assert!(
        matches!(error, StoreError::NodeStateConflict { .. }),
        "{error}"
    );
    let succeeded = store.get_node("node-1").unwrap().unwrap();
    assert_eq!(succeeded.state, "succeeded");
    assert_eq!(succeeded.output_digest.as_deref(), Some("output"));

    match store.claim_node(&node, false).unwrap() {
        NodeClaim::AlreadySucceeded(existing) => {
            assert_eq!(existing.state, "succeeded");
            assert_eq!(existing.output_digest.as_deref(), Some("output"));
        }
        other => panic!("expected AlreadySucceeded, got {other:?}"),
    }
    assert!(matches!(
        store.start_node(&node),
        Err(StoreError::NodeStateConflict { .. })
    ));

    let past = (Utc::now() - Duration::hours(1)).to_rfc3339();
    let late = pipeline_node("node-late", Some(past));
    let first_late = match store.claim_node(&late, false).unwrap() {
        NodeClaim::Started(started) => started,
        other => panic!("expected Started, got {other:?}"),
    };
    assert_eq!(first_late.attempt, 1);
    let second_late = match store.claim_node(&late, false).unwrap() {
        NodeClaim::Started(started) => started,
        other => panic!("expected Started, got {other:?}"),
    };
    assert_eq!(second_late.attempt, 2);

    let failing = pipeline_node("node-fail", Some(future));
    let started = match store.claim_node(&failing, false).unwrap() {
        NodeClaim::Started(started) => started,
        other => panic!("expected Started, got {other:?}"),
    };
    assert_eq!(started.attempt, 1);
    store.fail_node_attempt("node-fail", 1, "ERR_CODE").unwrap();
    let failed = store.get_node("node-fail").unwrap().unwrap();
    assert_eq!(failed.state, "failed");
    assert_eq!(failed.error_code.as_deref(), Some("ERR_CODE"));
    assert_eq!(failed.lease_until, None);
    assert!(matches!(
        store.succeed_node_attempt("node-fail", 1, "output"),
        Err(StoreError::NodeStateConflict { .. })
    ));
    let restarted = match store.claim_node(&failing, false).unwrap() {
        NodeClaim::Started(started) => started,
        other => panic!("expected Started, got {other:?}"),
    };
    assert_eq!(restarted.attempt, 2);
    assert_eq!(restarted.state, "running");
    assert_eq!(restarted.output_digest, None);
    assert_eq!(restarted.error_code, None);
}

#[test]
fn generation_promotion_is_atomic_and_retires_previous_active() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("generations.sqlite3");
    let store = SqliteStore::open(&path).unwrap();
    store.migrate().unwrap();

    let source = artifact(b"generation payload", "generation.xml");
    let doc1 = document(Corpus::Legi, "GEN1");
    let ver1 = version(&doc1, &source.artifact_id, "v1", "2020-01-01", "2022-01-01");
    let parsed1 = parsed_with_text(&doc1, &ver1, source.sha256, "generation one");
    let run1 = IngestRun {
        run_id: "run-gen-1".to_owned(),
        corpus: Corpus::Legi,
        started_at: Utc::now().to_rfc3339(),
        finished_at: Some(Utc::now().to_rfc3339()),
        state: "succeeded".to_owned(),
        fingerprint: Some("fp1".to_owned()),
        documents: 1,
        versions: 1,
        units: 1,
        chunks: 1,
    };

    store
        .begin_generation("gen-1", Corpus::Legi, "manifest-1")
        .unwrap();
    assert!(store.active_generation(Corpus::Legi).unwrap().is_none());
    let bundle = GenerationBundle {
        generation_id: "gen-1",
        corpus: Corpus::Legi,
        manifest_digest: "manifest-1",
        artifacts: std::slice::from_ref(&source),
        edges: &[],
        documents: std::slice::from_ref(&parsed1),
        nodes: &[],
        ingest_run: Some(&run1),
    };
    store.publish_generation(&bundle).unwrap();
    let active = store.active_generation(Corpus::Legi).unwrap().unwrap();
    assert_eq!(active.generation_id, "gen-1");
    assert_eq!(active.state, "active");
    assert_eq!(active.corpus, Corpus::Legi);
    assert_eq!(active.manifest_digest, "manifest-1");
    assert!(active.activated_at.is_some());
    assert!(
        store
            .get_source_artifact(&source.artifact_id)
            .unwrap()
            .is_some()
    );
    let view = store.get_document(Corpus::Legi, "GEN1").unwrap().unwrap();
    assert_eq!(view.versions.len(), 1);
    assert_eq!(view.units.len(), 1);
    assert_eq!(
        store
            .latest_ingest_run(Corpus::Legi)
            .unwrap()
            .unwrap()
            .run_id,
        "run-gen-1"
    );
    assert!(matches!(
        store.begin_generation("gen-1", Corpus::Legi, "manifest-x"),
        Err(StoreError::InvalidMetadata(_))
    ));

    let doc2 = document(Corpus::Legi, "GEN2");
    let ver2 = version(&doc2, &source.artifact_id, "v1", "2021-01-01", "2023-01-01");
    let parsed2 = parsed_with_text(&doc2, &ver2, source.sha256, "generation two");
    store
        .begin_generation("gen-2", Corpus::Legi, "manifest-2")
        .unwrap();
    let bundle2 = GenerationBundle {
        generation_id: "gen-2",
        corpus: Corpus::Legi,
        manifest_digest: "manifest-2",
        artifacts: std::slice::from_ref(&source),
        edges: &[],
        documents: std::slice::from_ref(&parsed2),
        nodes: &[],
        ingest_run: None,
    };
    store.publish_generation(&bundle2).unwrap();
    let active2 = store.active_generation(Corpus::Legi).unwrap().unwrap();
    assert_eq!(active2.generation_id, "gen-2");
    assert_eq!(
        store
            .get_document(Corpus::Legi, "GEN1")
            .unwrap()
            .unwrap()
            .versions
            .len(),
        1
    );
    assert_eq!(
        store
            .get_document(Corpus::Legi, "GEN2")
            .unwrap()
            .unwrap()
            .versions
            .len(),
        1
    );
    {
        let raw = Connection::open(&path).unwrap();
        let state1: (String, Option<String>) = raw
            .query_row(
                "SELECT state, activated_at FROM source_generation WHERE generation_id = 'gen-1'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(state1.0, "retired");
        assert!(state1.1.is_some());
        let state2: String = raw
            .query_row(
                "SELECT state FROM source_generation WHERE generation_id = 'gen-2'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(state2, "active");
    }
    assert!(matches!(
        store.fail_generation("gen-2"),
        Err(StoreError::InvalidMetadata(_))
    ));
    store
        .begin_generation("gen-3", Corpus::Legi, "manifest-3")
        .unwrap();
    store.fail_generation("gen-3").unwrap();
    store.fail_generation("gen-3").unwrap();
    assert_eq!(
        store
            .active_generation(Corpus::Legi)
            .unwrap()
            .unwrap()
            .generation_id,
        "gen-2"
    );
    store
        .begin_generation("gen-3", Corpus::Legi, "manifest-3b")
        .unwrap();
    let raw = Connection::open(&path).unwrap();
    let state3: String = raw
        .query_row(
            "SELECT state FROM source_generation WHERE generation_id = 'gen-3'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(state3, "building");
}

#[test]
fn generation_promotion_rolls_back_invalid_bundles_and_guards_node_completions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("generation-atomic.sqlite3");
    let store = SqliteStore::open(&path).unwrap();
    store.migrate().unwrap();

    let source = artifact(b"atomic payload", "atomic.xml");
    let doc = document(Corpus::Legi, "ATOMIC");
    let ver = version(&doc, &source.artifact_id, "v1", "2020-01-01", "2022-01-01");
    let parsed = parsed_with_text(&doc, &ver, source.sha256, "atomic text");
    store
        .begin_generation("gen-atomic", Corpus::Legi, "manifest-atomic")
        .unwrap();

    let mut invalid_doc = parsed.clone();
    invalid_doc.document.title = Some("Tampered".to_owned());
    let bundle = GenerationBundle {
        generation_id: "gen-atomic",
        corpus: Corpus::Legi,
        manifest_digest: "manifest-atomic",
        artifacts: std::slice::from_ref(&source),
        edges: &[],
        documents: std::slice::from_ref(&invalid_doc),
        nodes: &[],
        ingest_run: None,
    };
    let error = store.publish_generation(&bundle).unwrap_err();
    assert!(
        matches!(error, StoreError::DocumentConflict { .. }),
        "{error}"
    );
    assert!(
        store
            .get_source_artifact(&source.artifact_id)
            .unwrap()
            .is_none()
    );
    assert!(store.active_generation(Corpus::Legi).unwrap().is_none());

    let wrong_manifest = GenerationBundle {
        generation_id: "gen-atomic",
        corpus: Corpus::Legi,
        manifest_digest: "wrong-manifest",
        artifacts: std::slice::from_ref(&source),
        edges: &[],
        documents: std::slice::from_ref(&parsed),
        nodes: &[],
        ingest_run: None,
    };
    let error = store.publish_generation(&wrong_manifest).unwrap_err();
    assert!(matches!(error, StoreError::InvalidMetadata(_)), "{error}");
    assert!(
        store
            .get_source_artifact(&source.artifact_id)
            .unwrap()
            .is_none()
    );
    assert!(store.active_generation(Corpus::Legi).unwrap().is_none());

    let node = pipeline_node("gen-node", None);
    match store.claim_node(&node, false).unwrap() {
        NodeClaim::Started(claimed) => assert_eq!(claimed.attempt, 1),
        other => panic!("expected Started, got {other:?}"),
    }
    let stale = [NodeCompletion {
        node_key: "gen-node".to_owned(),
        attempt: 99,
        output_digest: "output".to_owned(),
    }];
    let run = IngestRun {
        run_id: "run-atomic".to_owned(),
        corpus: Corpus::Legi,
        started_at: Utc::now().to_rfc3339(),
        finished_at: Some(Utc::now().to_rfc3339()),
        state: "succeeded".to_owned(),
        fingerprint: Some("fp".to_owned()),
        documents: 1,
        versions: 1,
        units: 1,
        chunks: 1,
    };
    let stale_bundle = GenerationBundle {
        generation_id: "gen-atomic",
        corpus: Corpus::Legi,
        manifest_digest: "manifest-atomic",
        artifacts: std::slice::from_ref(&source),
        edges: &[],
        documents: std::slice::from_ref(&parsed),
        nodes: &stale,
        ingest_run: Some(&run),
    };
    let error = store.publish_generation(&stale_bundle).unwrap_err();
    assert!(
        matches!(error, StoreError::NodeStateConflict { .. }),
        "{error}"
    );
    assert!(
        store
            .get_source_artifact(&source.artifact_id)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store.get_node("gen-node").unwrap().unwrap().state,
        "running"
    );
    assert!(store.latest_ingest_run(Corpus::Legi).unwrap().is_none());
    assert!(store.active_generation(Corpus::Legi).unwrap().is_none());

    let current = [NodeCompletion {
        node_key: "gen-node".to_owned(),
        attempt: 1,
        output_digest: "output".to_owned(),
    }];
    let bundle = GenerationBundle {
        generation_id: "gen-atomic",
        corpus: Corpus::Legi,
        manifest_digest: "manifest-atomic",
        artifacts: std::slice::from_ref(&source),
        edges: &[],
        documents: std::slice::from_ref(&parsed),
        nodes: &current,
        ingest_run: Some(&run),
    };
    store.publish_generation(&bundle).unwrap();
    let active = store.active_generation(Corpus::Legi).unwrap().unwrap();
    assert_eq!(active.generation_id, "gen-atomic");
    let node_after = store.get_node("gen-node").unwrap().unwrap();
    assert_eq!(node_after.state, "succeeded");
    assert_eq!(node_after.attempt, 1);
    assert_eq!(node_after.output_digest.as_deref(), Some("output"));
    assert!(
        store
            .get_source_artifact(&source.artifact_id)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        store
            .latest_ingest_run(Corpus::Legi)
            .unwrap()
            .unwrap()
            .run_id,
        "run-atomic"
    );
    let status = store.database_status().unwrap();
    assert_eq!(status.documents, 1);
    assert_eq!(status.versions, 1);
}

#[test]
fn search_filters_dates_without_missing_valid_or_hiding_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::open(dir.path().join("search.sqlite3")).unwrap();
    store.migrate().unwrap();
    let source = artifact(b"search payload", "search.xml");
    store.put_source(&source).unwrap();

    let add = |source_id: &str,
               validity_state: ValidityState,
               from: Option<&str>,
               to: Option<&str>,
               text: &str| {
        let doc = document_with(
            Corpus::Legi,
            source_id,
            "Article",
            None,
            Some("Titre"),
            None,
            json!({}),
        );
        let ver = version_with(
            &doc,
            &source.artifact_id,
            "v1",
            validity_state,
            from.map(date),
            to.map(date),
            json!({}),
        );
        let parsed = parsed_with_text(&doc, &ver, source.sha256, text);
        store.put_parsed_document(&parsed).unwrap();
    };

    add(
        "LIVE",
        ValidityState::Bounded,
        Some("2020-01-01"),
        Some("2022-01-01"),
        "sharedtoken live",
    );
    add(
        "EXPIRED",
        ValidityState::Bounded,
        Some("2010-01-01"),
        Some("2012-01-01"),
        "sharedtoken expired",
    );
    add(
        "OPENEND",
        ValidityState::OpenEnd,
        Some("2020-01-01"),
        None,
        "sharedtoken openend",
    );
    add(
        "UNKNOWN",
        ValidityState::Unknown,
        None,
        None,
        "sharedtoken unknown",
    );

    let all = store.search("sharedtoken", 10, None).unwrap();
    assert_eq!(all.len(), 4);
    assert!(
        all.iter()
            .all(|hit| hit.applicability == SearchApplicability::NotFiltered)
    );

    let filtered = store
        .search("sharedtoken", 10, Some(date("2021-06-01")))
        .unwrap();
    assert_eq!(filtered.len(), 3);
    let by_source: std::collections::BTreeMap<_, _> = filtered
        .iter()
        .map(|hit| (hit.document.source_id.clone(), hit.applicability))
        .collect();
    assert_eq!(
        by_source.get("LIVE"),
        Some(&SearchApplicability::Applicable)
    );
    assert_eq!(
        by_source.get("OPENEND"),
        Some(&SearchApplicability::Applicable)
    );
    assert_eq!(
        by_source.get("UNKNOWN"),
        Some(&SearchApplicability::Unknown)
    );
    assert!(!by_source.contains_key("EXPIRED"));

    let boundary = store
        .search("sharedtoken", 10, Some(date("2022-01-01")))
        .unwrap();
    let boundary_ids: std::collections::BTreeSet<_> = boundary
        .iter()
        .map(|hit| hit.document.source_id.as_str())
        .collect();
    assert!(!boundary_ids.contains("LIVE"));
    assert!(boundary_ids.contains("OPENEND"));
    assert!(boundary_ids.contains("UNKNOWN"));

    for index in 0..25 {
        let source_id = format!("OLD{index:02}");
        add(
            &source_id,
            ValidityState::Bounded,
            Some("2000-01-01"),
            Some("2001-01-01"),
            "crowd token old00",
        );
    }
    add(
        "CROWD_LIVE",
        ValidityState::Bounded,
        Some("2020-01-01"),
        Some("2022-01-01"),
        "crowd token lived",
    );
    let crowded = store
        .search("crowd token", 2, Some(date("2021-06-01")))
        .unwrap();
    assert_eq!(crowded.len(), 1);
    assert_eq!(crowded[0].document.source_id, "CROWD_LIVE");
    assert_eq!(crowded[0].applicability, SearchApplicability::Applicable);
}
