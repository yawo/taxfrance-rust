use chrono::{NaiveDate, Utc};
use frenchadmin_crossref::{
    Mention, MentionId, ParseStatus, ParsedExpression, ReferenceSpan, RelationEdge, RelationKind,
    ResolutionStatus, ReviewAction, ReviewItem, ReviewItemKind, ReviewItemState,
};
use frenchadmin_decider::{CacheScope, DecisionRecord, DecisionTask};
use frenchadmin_domain::{ArtifactId, Corpus, Sha256Digest, SourceArtifact};
use frenchadmin_parser::{ChunkSpec, ParseLimits, parse_legi_member};
use frenchadmin_retrieval::{EmbeddingSpace, EmbeddingSpaceState};
use frenchadmin_store_sqlite::SqliteStore;
use frenchadmin_store_sqlite::extensions::SubmitReviewRequest;
use uuid::Uuid;

fn seeded_store() -> (SqliteStore, frenchadmin_domain::UnitId, String) {
    let store = SqliteStore::open_in_memory().unwrap();
    store.migrate().unwrap();
    let xml = br#"<ARTICLE>
      <META>
        <META_COMMUN><ID>LEGIARTI_M3_1</ID><NATURE>Article</NATURE></META_COMMUN>
        <META_SPEC><META_ARTICLE>
          <NUM>200</NUM><ETAT>VIGUEUR</ETAT>
          <DATE_DEBUT>2020-01-01</DATE_DEBUT><DATE_FIN>2999-01-01</DATE_FIN>
        </META_ARTICLE></META_SPEC>
      </META>
      <BLOC_TEXTUEL><CONTENU><p>Voir l'article L. 80 A du LPF.</p></CONTENU></BLOC_TEXTUEL>
    </ARTICLE>"#;
    let sha = Sha256Digest::of_bytes(xml);
    let artifact = SourceArtifact {
        artifact_id: ArtifactId::from_digest(sha),
        corpus: Corpus::Legi,
        source_key: "m3.xml".to_owned(),
        source_url: "file:///m3.xml".to_owned(),
        source_digest: None,
        sha256: sha,
        byte_length: xml.len() as u64,
        retrieved_at: Utc::now(),
        source_published_at: None,
        license_id: "etalab-2.0".to_owned(),
        local_path: "m3.xml".to_owned(),
    };
    let report = parse_legi_member(
        xml,
        "m3.xml",
        &artifact,
        Utc::now(),
        &ChunkSpec::default(),
        &ParseLimits::default(),
    )
    .unwrap();
    let doc = &report.documents[0];
    let unit_id = doc.units[0].unit_id;
    let chunk_id = doc.chunks[0].chunk_id.to_string();
    store.put_source(&artifact).unwrap();
    store.put_parsed_document(doc).unwrap();
    (store, unit_id, chunk_id)
}

#[test]
fn graph_neighborhood_cte_respects_depth_relation_and_date() {
    let (store, _unit_id, _chunk_id) = seeded_store();
    let digest = Sha256Digest::of_bytes(b"seed");

    store
        .put_relation_edge(&RelationEdge {
            edge_id: "e1".into(),
            source_entity_id: "A".into(),
            target_entity_id: "B".into(),
            relation_kind: RelationKind::Cites,
            mention_id: None,
            evidence_kind: "extracted_mention".into(),
            source_artifact_digest: digest,
            resolver_version: "m3-v1".into(),
            reviewed_by: None,
            reviewed_at: None,
            valid_from: NaiveDate::from_ymd_opt(2020, 1, 1),
            valid_to: NaiveDate::from_ymd_opt(2025, 1, 1),
        })
        .unwrap();
    store
        .put_relation_edge(&RelationEdge {
            edge_id: "e2".into(),
            source_entity_id: "B".into(),
            target_entity_id: "C".into(),
            relation_kind: RelationKind::Comments,
            mention_id: None,
            evidence_kind: "source_metadata".into(),
            source_artifact_digest: digest,
            resolver_version: "m3-v1".into(),
            reviewed_by: None,
            reviewed_at: None,
            valid_from: NaiveDate::from_ymd_opt(2024, 1, 1),
            valid_to: None,
        })
        .unwrap();

    let one_hop = store
        .graph_neighborhood(&["A".into()], 1, 50, None, None, None)
        .unwrap();
    assert_eq!(one_hop.edges.len(), 1);
    assert_eq!(one_hop.edges[0].edge_id, "e1");

    let two_hop = store
        .graph_neighborhood(&["A".into()], 2, 50, None, None, None)
        .unwrap();
    assert_eq!(two_hop.edges.len(), 2);

    let filtered_rel = store
        .graph_neighborhood(&["A".into()], 2, 50, Some(&["COMMENTS".into()]), None, None)
        .unwrap();
    assert_eq!(filtered_rel.edges.len(), 1);
    assert_eq!(filtered_rel.edges[0].edge_id, "e2");

    let filtered_date = store
        .graph_neighborhood(
            &["A".into()],
            2,
            50,
            None,
            None,
            NaiveDate::from_ymd_opt(2026, 1, 1),
        )
        .unwrap();
    assert_eq!(filtered_date.edges.len(), 1);
    assert_eq!(filtered_date.edges[0].edge_id, "e2");
}

#[test]
fn review_events_are_append_only_and_idempotent() {
    let (store, unit_id, _chunk_id) = seeded_store();
    let mid = MentionId(Uuid::new_v4());
    store
        .put_mention(
            &Mention {
                mention_id: mid,
                source_unit_id: Some(unit_id),
                span: ReferenceSpan { start: 0, end: 4 },
                raw_surface: "Voir".into(),
                normalized_surface: "L. 80 A".into(),
                expression: ParsedExpression::External {
                    external_kind: frenchadmin_crossref::ExternalRefKind::Treaty,
                    identifier: "TFUE".into(),
                },
                parse_status: ParseStatus::Ok,
                context_window: "ctx".into(),
                source_date: None,
                parent_text_ids: Vec::new(),
                in_vu_section: false,
                resolver_version: "m3-lexer-v1".into(),
            },
            ResolutionStatus::Ambiguous,
            None,
            None,
            Some(0.5),
            Some("uncalibrated_score"),
            None,
        )
        .unwrap();
    store
        .put_review_item(&ReviewItem {
            item_id: "rev-1".into(),
            item_kind: ReviewItemKind::TargetResolution,
            mention_id: mid,
            state: ReviewItemState::Pending,
            priority: 1.0,
            input_digest: "sha256:abc".into(),
            created_at: Utc::now().to_rfc3339(),
            claimed_by: None,
            claimed_at: None,
        })
        .unwrap();

    let ev1 = store
        .submit_review_event(&SubmitReviewRequest {
            item_id: "rev-1",
            reviewer_id: "alice",
            action: ReviewAction::Correct,
            corrected_target_id: Some("LEGI_LPF_L80A"),
            corrected_relation_kind: Some(RelationKind::Cites),
            reason: "verified in LPF",
            input_digest: "sha256:abc",
            idempotency_key: Some("idem-1"),
        })
        .unwrap();
    let ev2 = store
        .submit_review_event(&SubmitReviewRequest {
            item_id: "rev-1",
            reviewer_id: "alice",
            action: ReviewAction::Correct,
            corrected_target_id: Some("LEGI_LPF_L80A"),
            corrected_relation_kind: Some(RelationKind::Cites),
            reason: "verified in LPF",
            input_digest: "sha256:abc",
            idempotency_key: Some("idem-1"),
        })
        .unwrap();
    assert_eq!(ev1.event_id, ev2.event_id);

    let pending = store
        .list_review_items(Some(ReviewItemState::Pending), 10)
        .unwrap();
    assert!(pending.is_empty());
    let resolved = store
        .list_review_items(Some(ReviewItemState::Resolved), 10)
        .unwrap();
    assert_eq!(resolved.len(), 1);
}

#[test]
fn embedding_space_isolation_and_privacy_scoped_decisions() {
    let (store, _unit_id, chunk_id) = seeded_store();
    store
        .put_embedding_space(&EmbeddingSpace {
            space_id: "test-3d".into(),
            model_name: "toy".into(),
            model_revision: "v1".into(),
            model_sha256: "00".into(),
            tokenizer_sha256: "00".into(),
            runtime: "test".into(),
            runtime_version: "1".into(),
            dimensions: 3,
            normalized: true,
            metric: "cosine".into(),
            chunker_version: "m0-chars-v1".into(),
            input_template_version: "v1".into(),
            state: EmbeddingSpaceState::Active,
        })
        .unwrap();

    // Dimension mismatch must fail.
    assert!(
        store
            .put_chunk_vector(&chunk_id, "test-3d", &[1.0, 0.0])
            .is_err()
    );
    store
        .put_chunk_vector(&chunk_id, "test-3d", &[1.0, 0.0, 0.0])
        .unwrap();
    let hits = store
        .search_vectors_filtered("test-3d", &[1.0, 0.0, 0.0], 5)
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert!((hits[0].cosine - 1.0).abs() < 1e-5);

    // Non-public decision records must be rejected!
    let mut rec = DecisionRecord {
        decision_id: "dec-1".into(),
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
    assert!(store.put_decision_record(&rec).is_err());

    rec.cache_scope = CacheScope::PublicIngest;
    rec.task = DecisionTask::TargetResolution;
    store.put_decision_record(&rec).unwrap();
    assert_eq!(
        store
            .get_decision_record("dec-1")
            .unwrap()
            .unwrap()
            .decision_id,
        "dec-1"
    );
}
