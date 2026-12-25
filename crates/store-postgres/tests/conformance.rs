use chrono::{NaiveDate, Utc};
use frenchadmin_crossref::RelationKind;
use frenchadmin_decider::{CacheScope, DecisionRecord, DecisionTask};
use frenchadmin_domain::{ArtifactId, Corpus, Sha256Digest, SourceArtifact};
use frenchadmin_parser::{ChunkSpec, ParseLimits, parse_legi_member};
use frenchadmin_retrieval::{EmbeddingSpace, EmbeddingSpaceState, l2_normalize};
use frenchadmin_store_postgres::PostgresStore;

#[tokio::test]
async fn postgres_conformance_fts_pgvector_cte_and_privacy() {
    let Ok(url) = std::env::var("FRENCHADMIN_TEST_PG_URL") else {
        eprintln!("skipping postgres conformance test (FRENCHADMIN_TEST_PG_URL not set)");
        return;
    };
    let store = PostgresStore::connect(&url, 4).await.unwrap();
    assert_eq!(store.migrate().await.unwrap(), 6);
    assert_eq!(store.schema_version().await.unwrap(), Some(6));

    let xml = r#"<ARTICLE>
      <META>
        <META_COMMUN><ID>LEGIARTI_PG_CONFORM_1</ID><NATURE>Article</NATURE></META_COMMUN>
        <META_SPEC><META_ARTICLE>
          <NUM>1380</NUM><ETAT>VIGUEUR</ETAT>
          <DATE_DEBUT>2020-01-01</DATE_DEBUT><DATE_FIN>2999-01-01</DATE_FIN>
        </META_ARTICLE></META_SPEC>
      </META>
      <BLOC_TEXTUEL><CONTENU><p>La taxe foncière sur les propriétés bâties est établie annuellement.</p></CONTENU></BLOC_TEXTUEL>
    </ARTICLE>"#.as_bytes();
    let sha = Sha256Digest::of_bytes(xml);
    let artifact = SourceArtifact {
        artifact_id: ArtifactId::from_digest(sha),
        corpus: Corpus::Legi,
        source_key: "pg-conform.xml".into(),
        source_url: "file:///pg-conform.xml".into(),
        source_digest: None,
        sha256: sha,
        byte_length: xml.len() as u64,
        retrieved_at: Utc::now(),
        source_published_at: None,
        license_id: "etalab-2.0".into(),
        local_path: "pg-conform.xml".into(),
    };
    let report = parse_legi_member(
        xml,
        "pg-conform.xml",
        &artifact,
        Utc::now(),
        &ChunkSpec::default(),
        &ParseLimits::default(),
    )
    .unwrap();
    let doc = &report.documents[0];
    let chunk_uuid = doc.chunks[0].chunk_id.0;

    store.put_source(&artifact).await.unwrap();
    store.put_parsed_document(doc).await.unwrap();

    // French stemming: "foncières" / "propriétés" matches "foncière" / "propriétés".
    let hits = store
        .search_fts(
            "taxe foncière bâtie annuellement",
            10,
            NaiveDate::from_ymd_opt(2025, 6, 1),
        )
        .await
        .unwrap();
    assert!(!hits.is_empty(), "expected French FTS hit");
    assert!(
        hits.iter().any(|h| h.source_id == "LEGIARTI_PG_CONFORM_1"),
        "expected LEGIARTI_PG_CONFORM_1 in FTS hits"
    );

    // Temporal filter excludes dates before valid_from.
    let before = store
        .search_fts(
            "taxe foncière bâtie annuellement",
            10,
            NaiveDate::from_ymd_opt(2019, 1, 1),
        )
        .await
        .unwrap();
    assert!(
        !before
            .iter()
            .any(|h| h.source_id == "LEGIARTI_PG_CONFORM_1"),
        "expected LEGIARTI_PG_CONFORM_1 excluded before valid_from"
    );

    // pgvector 1024-dim HNSW cosine search inside isolated embedding_space.
    store
        .put_embedding_space(&EmbeddingSpace {
            space_id: "bge-m3-pg-test".into(),
            model_name: "gpahal/bge-m3-onnx-int8".into(),
            model_revision: "2b34e84d".into(),
            model_sha256: "16de7ea1".into(),
            tokenizer_sha256: "249df077".into(),
            runtime: "ort".into(),
            runtime_version: "2.0.0-rc.15".into(),
            dimensions: 1024,
            normalized: true,
            metric: "cosine".into(),
            chunker_version: "m0-chars-v1".into(),
            input_template_version: "v1".into(),
            state: EmbeddingSpaceState::Active,
        })
        .await
        .unwrap();

    let mut vec = vec![0.0_f32; 1024];
    vec[0] = 1.0;
    vec[1] = 0.5;
    l2_normalize(&mut vec);
    store
        .put_chunk_vector_1024(chunk_uuid, "bge-m3-pg-test", &vec)
        .await
        .unwrap();
    let vhits = store
        .search_vectors_1024(
            "bge-m3-pg-test",
            &vec,
            5,
            NaiveDate::from_ymd_opt(2025, 6, 1),
        )
        .await
        .unwrap();
    assert_eq!(vhits.len(), 1);
    assert!((vhits[0].cosine_similarity - 1.0).abs() < 1e-4);

    // Recursive CTE graph traversal with temporal filter.
    let digest = Sha256Digest::of_bytes(b"pg-edge");
    store
        .put_relation_edge(&frenchadmin_crossref::RelationEdge {
            edge_id: "pg-e1".into(),
            source_entity_id: "PG_A".into(),
            target_entity_id: "PG_B".into(),
            relation_kind: RelationKind::Cites,
            mention_id: None,
            evidence_kind: "source_metadata".into(),
            source_artifact_digest: digest,
            resolver_version: "m3-v1".into(),
            reviewed_by: None,
            reviewed_at: None,
            valid_from: NaiveDate::from_ymd_opt(2020, 1, 1),
            valid_to: None,
        })
        .await
        .unwrap();
    let graph = store
        .graph_neighborhood(&["PG_A".into()], 2, 50, NaiveDate::from_ymd_opt(2025, 1, 1))
        .await
        .unwrap();
    assert_eq!(graph.len(), 1);
    assert_eq!(graph[0].edge_id, "pg-e1");

    // Privacy boundary: reject non-public decision record.
    let mut rec = DecisionRecord {
        decision_id: "pg-dec-1".into(),
        task: DecisionTask::AnswerSufficiency,
        backend_id: "local".into(),
        backend_version: "1".into(),
        protocol_version: "jev-text-subset-v1".into(),
        input_digest: "aa".into(),
        candidate_digest: "bb".into(),
        result_json: serde_json::json!({}),
        outcome: "abstain".into(),
        abstain_reason: Some("no_approved_backend".into()),
        threshold: Some(0.99),
        calibration_id: None,
        policy_version: "p1".into(),
        created_at: Utc::now().to_rfc3339(),
        duration_ms: 1,
        cache_scope: CacheScope::LocalEphemeral,
    };
    assert!(store.put_decision_record(&rec).await.is_err());
    rec.cache_scope = CacheScope::PublicIngest;
    store.put_decision_record(&rec).await.unwrap();

    // Schema v6: private dossier CRUD, drift, referencing lookup & corpus health report.
    let dos = store
        .create_dossier(
            "PG Conformance Dossier",
            "PG-REF-1",
            NaiveDate::from_ymd_opt(2025, 6, 1),
            "Confidential PG test",
            "tester",
        )
        .await
        .unwrap();
    let item = store
        .add_dossier_item(
            &dos.dossier_id,
            "document",
            Some("legi"),
            Some("LEGIARTI_PG_CONFORM_1"),
            Some("stale-version-id"),
            Some("stale-digest"),
            &serde_json::json!({ "note": "check" }),
        )
        .await
        .unwrap();
    assert_eq!(item.dossier_id, dos.dossier_id);
    let refs = store
        .dossiers_referencing_document("legi", "LEGIARTI_PG_CONFORM_1")
        .await
        .unwrap();
    assert!(refs.iter().any(|(id, _)| id == &dos.dossier_id));
    let drifts = store.dossier_drift(&dos.dossier_id).await.unwrap();
    assert_eq!(drifts.len(), 1);
    assert_eq!(drifts[0].drift_kind, "modified");
    let health = store.corpus_health_report().await.unwrap();
    assert_eq!(health.retrieval_mode, "hybrid_rrf");
    assert_eq!(health.embedded_chunks, 1);
    assert!(store.delete_dossier(&dos.dossier_id).await.unwrap());

    // Batched put_embedding_batch with duplicate chunk_id + sparse terms.
    store
        .put_embedding_batch(
            "bge-m3-pg-test",
            &[
                (chunk_uuid.to_string(), vec.clone(), vec![(10, 0.5)]),
                (
                    chunk_uuid.to_string(),
                    vec.clone(),
                    vec![(10, 0.9), (25, 0.3)],
                ),
            ],
        )
        .await
        .unwrap();
    assert_eq!(store.chunk_vector_count("bge-m3-pg-test").await.unwrap(), 1);
    assert_eq!(
        store
            .chunk_sparse_term_count("bge-m3-pg-test")
            .await
            .unwrap(),
        2
    );

    // Batched index_cross_references (UNNEST path).
    let xref_report = store
        .index_cross_references(&frenchadmin_crossref::ResolutionPolicy::default())
        .await
        .unwrap();
    assert!(xref_report.documents_scanned >= 1);

    // Auto-reconnect: terminate store's backend session from a second connection,
    // then verify the next query transparently reconnects.
    let killer = PostgresStore::connect(&url, 1).await.unwrap();
    // Run a query via killer's own check first, then terminate all other sessions.
    let (k_client, k_conn) = tokio_postgres::connect(&url, tokio_postgres::NoTls)
        .await
        .unwrap();
    tokio::spawn(async move {
        let _ = k_conn.await;
    });
    k_client
        .execute(
            "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = current_database() AND pid <> pg_backend_pid() AND backend_type = 'client backend'",
            &[],
        )
        .await
        .unwrap();
    drop(killer);
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert_eq!(store.schema_version().await.unwrap(), Some(6));
}
