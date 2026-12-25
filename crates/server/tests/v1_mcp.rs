use axum::body::Body;
use axum::http::{Request, StatusCode};
use frenchadmin_server::mcp::handle_method;
use frenchadmin_server::{AppState, router};
use frenchadmin_store_sqlite::SqliteStore;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

fn test_store() -> SqliteStore {
    let store = SqliteStore::open_in_memory().unwrap();
    store.migrate().unwrap();
    store
}

#[tokio::test]
async fn legacy_remote_synthesize_is_permanently_disabled() {
    let app = router(AppState::new(test_store()));
    for uri in ["/api/synthesize", "/api/v1/synthesize"] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(uri)
                    .header("content-type", "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::GONE, "route {uri}");
        let body = resp.into_body().collect().await.unwrap().to_bytes();
        let json: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["code"], "REMOTE_SYNTHESIS_DISABLED");
    }
}

#[tokio::test]
async fn chat_returns_evidence_pack_with_no_remote_synthesis() {
    let app = router(AppState::new(test_store()));
    let resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/chat")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"query":"TVA immobilière"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    let json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["answer"]["mode"], "evidence_pack_no_generator");
    assert_eq!(json["answer"]["remote_synthesis_allowed"], false);
    assert_eq!(json["sufficiency"]["sufficient"], false);
    assert_eq!(json["sufficiency"]["refusal_code"], "MISSING_FACTS_DATE");
}

#[tokio::test]
async fn search_debug_metrics_and_graph_endpoints_work() {
    let app = router(AppState::new(test_store()));

    let dbg = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/search/debug")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"query":"TFPB art. 1380"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(dbg.status(), StatusCode::OK);
    let dbg_json: Value =
        serde_json::from_slice(&dbg.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(dbg_json["query_retained"], false);
    assert!(
        dbg_json["normalized_query"]["expanded"]
            .as_str()
            .unwrap()
            .contains("taxe foncière")
    );

    let metrics = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/metrics")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(metrics.status(), StatusCode::OK);
    let metrics_text = String::from_utf8(
        metrics
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(metrics_text.contains("frenchadmin_relation_edges 0"));

    let graph = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/graph/neighborhood?entity_ids=LEGI_1&max_depth=2")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(graph.status(), StatusCode::OK);
}

#[test]
fn mcp_initialize_list_and_status_tools() {
    let store = test_store();
    let init = handle_method(&store, "initialize", &json!({})).unwrap();
    assert_eq!(init["serverInfo"]["name"], "frenchadmin-mcp");

    let list = handle_method(&store, "tools/list", &json!({})).unwrap();
    let names: Vec<&str> = list["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"search_legal_sources"));
    assert!(names.contains(&"get_graph_neighborhood"));
    assert!(names.contains(&"submit_review"));

    let status = handle_method(
        &store,
        "tools/call",
        &json!({ "name": "get_corpus_status", "arguments": {} }),
    )
    .unwrap();
    assert_eq!(status["isError"], false);
}

struct MockEmbedder {
    space: frenchadmin_retrieval::EmbeddingSpace,
    vec: Vec<f32>,
    sparse: Vec<(u32, f32)>,
}

impl frenchadmin_retrieval::Embedder for MockEmbedder {
    fn space(&self) -> &frenchadmin_retrieval::EmbeddingSpace {
        &self.space
    }

    fn embed(
        &self,
        inputs: &[frenchadmin_retrieval::EmbeddingInput],
    ) -> Result<Vec<frenchadmin_retrieval::EmbeddingOutput>, frenchadmin_retrieval::VectorError>
    {
        Ok(inputs
            .iter()
            .map(|inp| frenchadmin_retrieval::EmbeddingOutput {
                chunk_id: inp.chunk_id,
                dense: self.vec.clone(),
                sparse: self.sparse.clone(),
            })
            .collect())
    }
}

#[tokio::test]
async fn hybrid_rrf_search_and_cross_space_refusal() {
    use frenchadmin_domain::Corpus;
    use frenchadmin_pipeline::{IngestRequest, IngestService, IngestSettings};
    use frenchadmin_retrieval::{EmbeddingSpace, EmbeddingSpaceState};
    use std::sync::Arc;

    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("hybrid.sqlite3");
    let store = SqliteStore::open(&db_path).unwrap();
    store.migrate().unwrap();

    let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/legi/LEGIARTI000006304057.xml");
    IngestService::new(store.clone())
        .ingest_file(&IngestRequest {
            corpus: Corpus::Legi,
            path: fixture,
            source_url: None,
            license_id: "Licence Ouverte 2.0".to_owned(),
            source_key: Some("legi-1".to_owned()),
            expected_sha256: None,
            expected_md5: None,
            source_published_at: None,
            artifact_dir: tmp.path().join("artifacts"),
            resume: false,
            chunk_spec: Default::default(),
            settings: IngestSettings::default(),
        })
        .unwrap();

    let space = EmbeddingSpace {
        space_id: "mock-4d".to_owned(),
        model_name: "mock".to_owned(),
        model_revision: "v1".to_owned(),
        model_sha256: "0".repeat(64),
        tokenizer_sha256: "1".repeat(64),
        runtime: "mock".to_owned(),
        runtime_version: "1.0".to_owned(),
        dimensions: 4,
        normalized: true,
        metric: "cosine".to_owned(),
        chunker_version: "m0-chars-v1".to_owned(),
        input_template_version: "raw-v1".to_owned(),
        state: EmbeddingSpaceState::Building,
    };
    store.put_embedding_space(&space).unwrap();

    let unembedded = store.list_unembedded_chunks("mock-4d", 100).unwrap();
    assert!(!unembedded.is_empty());
    let bundle: Vec<frenchadmin_store_sqlite::extensions::EmbeddingBundleItem> = unembedded
        .iter()
        .map(|c| {
            (
                c.chunk_id.clone(),
                vec![1.0, 0.0, 0.0, 0.0],
                vec![(42, 0.8)],
            )
        })
        .collect();
    store.put_embedding_batch("mock-4d", &bundle).unwrap();
    assert_eq!(
        store.list_unembedded_chunks("mock-4d", 100).unwrap().len(),
        0
    );
    store
        .set_embedding_space_state("mock-4d", EmbeddingSpaceState::Active)
        .unwrap();
    assert_eq!(
        store.chunk_vector_count("mock-4d").unwrap(),
        bundle.len() as i64
    );
    assert_eq!(
        store.chunk_sparse_term_count("mock-4d").unwrap(),
        bundle.len() as i64
    );

    // Query with a term absent from lexical FTS should still retrieve via dense + sparse RRF.
    let embedder = Arc::new(MockEmbedder {
        space: space.clone(),
        vec: vec![1.0, 0.0, 0.0, 0.0],
        sparse: vec![(42, 0.9)],
    });
    let app = router(AppState::new(store.clone()).with_embedder(Some(embedder)));
    let resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/search/debug")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"query":"zzznolexicalmatch"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let json: Value =
        serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(json["retrieval_mode"], "hybrid_rrf");
    assert_eq!(json["embedding_space_id"], "mock-4d");
    assert!(json["hit_count"].as_u64().unwrap() >= 1);
    assert_eq!(json["hits"][0]["dense_rank"], 1);
    assert_eq!(json["hits"][0]["sparse_rank"], 1);
    assert!(json["hits"][0]["lexical_rank"].is_null());

    // Mismatched embedder space must refuse cross-space mixing and fall back to lexical_fts.
    let mut wrong_space = space;
    wrong_space.space_id = "other-space".to_owned();
    let wrong_embedder = Arc::new(MockEmbedder {
        space: wrong_space,
        vec: vec![1.0, 0.0, 0.0, 0.0],
        sparse: vec![(42, 0.9)],
    });
    let app2 = router(AppState::new(store).with_embedder(Some(wrong_embedder)));
    let resp2 = app2
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/search/debug")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"query":"zzznolexicalmatch"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    let json2: Value =
        serde_json::from_slice(&resp2.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(json2["retrieval_mode"], "lexical_fts");
    assert_eq!(json2["hit_count"], 0);
    assert!(!json2["warnings"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn rbac_enforces_reader_reviewer_and_admin_roles() {
    use frenchadmin_server::RbacTokens;
    use std::sync::Arc;

    let rbac = RbacTokens {
        reader: Some(Arc::from("tok-reader")),
        reviewer: Some(Arc::from("tok-reviewer")),
        admin: Some(Arc::from("tok-admin")),
    };
    let app = router(AppState::new(test_store()).with_rbac(rbac));

    // Missing token -> 401.
    let unauth = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/healthz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // Reader can access /api/v1/corpora, cannot POST review or GET /metrics.
    let r_ok = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/corpora")
                .header("authorization", "Bearer tok-reader")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_ok.status(), StatusCode::OK);

    let r_review = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/reviews/item-1")
                .header("authorization", "Bearer tok-reader")
                .header("content-type", "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_review.status(), StatusCode::FORBIDDEN);

    let r_metrics = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/metrics")
                .header("authorization", "Bearer tok-reader")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_metrics.status(), StatusCode::FORBIDDEN);

    // Reviewer can reach POST review (fails validation, not auth), cannot GET /metrics.
    let rev_review = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/reviews/item-1")
                .header("authorization", "Bearer tok-reviewer")
                .header("content-type", "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_ne!(rev_review.status(), StatusCode::UNAUTHORIZED);
    assert_ne!(rev_review.status(), StatusCode::FORBIDDEN);

    let rev_metrics = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/metrics")
                .header("authorization", "Bearer tok-reviewer")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rev_metrics.status(), StatusCode::FORBIDDEN);

    // Admin can GET /metrics.
    let adm_metrics = app
        .oneshot(
            Request::builder()
                .uri("/metrics")
                .header("authorization", "Bearer tok-admin")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(adm_metrics.status(), StatusCode::OK);
}
