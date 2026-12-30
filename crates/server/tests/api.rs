use std::path::PathBuf;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use frenchadmin_domain::Corpus;
use frenchadmin_pipeline::{ChunkSpec, IngestRequest, IngestService, IngestSettings};
use frenchadmin_server::{AppState, router};
use frenchadmin_store_sqlite::SqliteStore;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/legi")
        .join(name)
}

fn seeded_store() -> (tempfile::TempDir, SqliteStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::open(dir.path().join("test.sqlite3")).unwrap();
    store.migrate().unwrap();
    let service = IngestService::new(store.clone());
    let report = service
        .ingest_file(&IngestRequest {
            corpus: Corpus::Legi,
            path: fixture("LEGIARTI000020194702.xml"),
            source_url: None,
            license_id: "Open Licence 2.0".to_owned(),
            source_key: None,
            expected_sha256: None,
            expected_md5: None,
            source_published_at: None,
            artifact_dir: dir.path().join("artifacts"),
            resume: false,
            chunk_spec: ChunkSpec::default(),
            settings: IngestSettings::default(),
        })
        .unwrap();
    assert_eq!(report.documents, 1);
    (dir, store)
}

async fn send(app: &Router, request: Request<Body>) -> (StatusCode, Value) {
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, value)
}

fn json_request(method: &str, uri: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

#[tokio::test]
async fn search_returns_exact_utf8_span_and_dates() {
    let (_dir, store) = seeded_store();
    let app = router(AppState::new(store));

    let (status, body) = send(
        &app,
        json_request(
            "POST",
            "/api/v1/search",
            json!({
                "query": "patrimoine fiduciaire",
                "limit": 5,
                "facts_date": "2010-01-01"
            }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["temporal_policy"], "strict");
    let hits = body["hits"].as_array().unwrap();
    assert!(!hits.is_empty());
    let hit = &hits[0];

    assert_eq!(hit["applicability"], "applicable");
    assert_eq!(hit["document"]["corpus"], "legi");
    assert_eq!(hit["document"]["source_id"], "LEGIARTI000020194702");
    assert_eq!(hit["document"]["parent_source_id"], "LEGITEXT000006069577");
    assert_eq!(hit["version"]["validity_state"], "open_end");
    assert_eq!(hit["version"]["valid_from"], "2009-02-01");
    assert!(hit["version"]["valid_to"].is_null());
    assert_eq!(hit["version"]["status"], "VIGUEUR");
    assert!(
        hit["version"]["source_artifact_id"]
            .as_str()
            .unwrap()
            .starts_with("sha256:")
    );

    let display_text = hit["unit"]["display_text"].as_str().unwrap();
    let start = hit["citation"]["start_byte"].as_u64().unwrap() as usize;
    let end = hit["citation"]["end_byte"].as_u64().unwrap() as usize;
    assert!(start < end);
    assert!(end <= display_text.len());
    assert!(display_text.is_char_boundary(start));
    assert!(display_text.is_char_boundary(end));
    assert_eq!(
        &display_text[start..end],
        hit["citation"]["quote"].as_str().unwrap()
    );
    assert!(!hit["citation"]["quote"].as_str().unwrap().is_empty());
    assert!(hit["citation"]["before"].as_str().unwrap().len() <= 600);
    assert!(hit["citation"]["after"].as_str().unwrap().len() <= 604);
}

#[tokio::test]
async fn facts_date_filters_out_versions_not_yet_valid() {
    let (_dir, store) = seeded_store();
    let app = router(AppState::new(store));

    let (status, body) = send(
        &app,
        json_request(
            "POST",
            "/api/v1/search",
            json!({
                "query": "patrimoine fiduciaire"
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["temporal_policy"], "none");
    assert_eq!(body["hits"][0]["applicability"], "not_filtered");

    let (status, body) = send(
        &app,
        json_request(
            "POST",
            "/api/v1/search",
            json!({
                "query": "patrimoine fiduciaire",
                "facts_date": "2008-01-01"
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["hits"].as_array().unwrap().len(), 0);

    let (status, body) = send(
        &app,
        json_request(
            "POST",
            "/api/v1/search",
            json!({
                "query": "patrimoine fiduciaire",
                "facts_date": "2009-02-01"
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(!body["hits"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn document_endpoint_shows_source_provenance_and_temporal_selection() {
    let (_dir, store) = seeded_store();
    let app = router(AppState::new(store));

    let (status, body) = send(
        &app,
        Request::builder()
            .uri("/api/v1/documents/legi/LEGIARTI000020194702?facts_date=2010-01-01")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["temporal"]["kind"], "one");
    assert_eq!(
        body["temporal"]["valid_from"]
            .as_str()
            .or_else(|| body["temporal"]["One"]["valid_from"].as_str()),
        Some("2009-02-01")
    );
    assert_eq!(body["source"]["license_id"], "Open Licence 2.0");
    assert_eq!(body["source"]["source_key"], "LEGIARTI000020194702.xml");
    assert!(body["source"]["sha256"].as_str().unwrap().len() == 64);

    let units = body["units"].as_array().unwrap();
    assert_eq!(units.len(), 1);
    assert_eq!(units[0]["unit_kind"], "article_body");
    assert_eq!(
        units[0]["source_element_path"],
        "ARTICLE/BLOC_TEXTUEL/CONTENU"
    );
    assert!(!units[0]["chunks"].as_array().unwrap().is_empty());

    let (status, body) = send(
        &app,
        Request::builder()
            .uri("/api/v1/documents/legi/LEGIARTI000020194702?facts_date=2000-01-01")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["temporal"]["kind"], "none");

    let (status, body) = send(
        &app,
        Request::builder()
            .uri("/api/v1/documents/legi/LEGIARTI000020194702/versions")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["versions"].as_array().unwrap().len(), 1);
    assert_eq!(body["versions"][0]["status"], "VIGUEUR");
}

#[tokio::test]
async fn health_ready_corpora_and_error_shapes() {
    let (_dir, store) = seeded_store();
    let app = router(AppState::new(store));

    let (status, body) = send(
        &app,
        Request::builder()
            .uri("/healthz")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "ok");

    let (status, body) = send(
        &app,
        Request::builder()
            .uri("/readyz")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "ready");
    assert_eq!(body["integrity"], "ok");

    let (status, body) = send(
        &app,
        Request::builder()
            .uri("/api/v1/corpora")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let corpora = body.as_array().unwrap();
    assert_eq!(corpora.len(), 3);
    assert_eq!(corpora[0]["corpus"], "legi");
    assert_eq!(corpora[0]["documents"], 1);
    assert_eq!(corpora[0]["latest_ingest"]["corpus"], "legi");
    assert_eq!(corpora[1]["documents"], 0);
    assert!(corpora[1]["latest_ingest"].is_null());

    let (status, body) = send(
        &app,
        json_request("POST", "/api/v1/search", json!({ "query": "   " })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "EMPTY_QUERY");
    assert!(body["request_id"].is_string());
    assert_eq!(body["retryable"], false);

    let (status, body) = send(&app, json_request("POST", "/api/v1/search", json!({}))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["code"], "INVALID_REQUEST");
    assert!(body["request_id"].is_string());

    let (status, body) = send(
        &app,
        json_request(
            "POST",
            "/api/v1/search",
            json!({ "query": "test", "facts_date": "bad" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["code"], "INVALID_DATE");

    let (status, body) = send(
        &app,
        Request::builder()
            .uri("/api/v1/documents/jade/NOPE")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["code"], "DOCUMENT_NOT_FOUND");

    let (status, body) = send(
        &app,
        Request::builder()
            .uri("/api/v1/documents/unknown/X")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "UNKNOWN_CORPUS");
}

#[tokio::test]
async fn index_serves_source_inspector_page() {
    let (_dir, store) = seeded_store();
    let app = router(AppState::new(store));
    let response = app
        .clone()
        .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let csp = response
        .headers()
        .get("content-security-policy")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(csp.contains("default-src 'self'"));
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let html = String::from_utf8(bytes.to_vec()).unwrap();
    assert!(html.contains("LégiTaxe") || html.contains("Frenchadmin"));

    // Legacy single-file inspector remains available at /legacy.
    let legacy = app
        .oneshot(
            Request::builder()
                .uri("/legacy")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(legacy.status(), StatusCode::OK);
    let lbytes = legacy.into_body().collect().await.unwrap().to_bytes();
    let lhtml = String::from_utf8(lbytes.to_vec()).unwrap();
    assert!(lhtml.contains("Frenchadmin"));
    assert!(lhtml.contains("/api/v1/search"));
    assert!(lhtml.contains("citation.start_byte"));
    assert!(lhtml.contains("valid_from"));
}

#[tokio::test]
async fn unknown_validity_is_surfaced_in_search_results() {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::open(dir.path().join("unknown.sqlite3")).unwrap();
    store.migrate().unwrap();
    let original = std::fs::read_to_string(fixture("LEGIARTI000020194702.xml")).unwrap();
    let unknown_xml = original
        .replace("LEGIARTI000020194702", "LEGIARTI999999999999")
        .replace("<DATE_DEBUT>2009-02-01</DATE_DEBUT>", "<DATE_DEBUT/>")
        .replace("<DATE_FIN>2999-01-01</DATE_FIN>", "<DATE_FIN/>")
        .replace(
            "<LIEN_ART debut=\"2009-02-01\" etat=\"VIGUEUR\" fin=\"2999-01-01\"",
            "<LIEN_ART etat=\"VIGUEUR\"",
        );
    let path = dir.path().join("LEGIARTI999999999999.xml");
    std::fs::write(&path, unknown_xml).unwrap();
    let service = IngestService::new(store.clone());
    let report = service
        .ingest_file(&IngestRequest {
            corpus: Corpus::Legi,
            path,
            source_url: None,
            license_id: "Open Licence 2.0".to_owned(),
            source_key: None,
            expected_sha256: None,
            expected_md5: None,
            source_published_at: None,
            artifact_dir: dir.path().join("artifacts"),
            resume: false,
            chunk_spec: ChunkSpec::default(),
            settings: IngestSettings::default(),
        })
        .unwrap();
    assert_eq!(report.documents, 1);

    let app = router(AppState::new(store));
    let (status, body) = send(
        &app,
        json_request(
            "POST",
            "/api/v1/search",
            json!({
                "query": "patrimoine fiduciaire",
                "facts_date": "2010-01-01"
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let hits = body["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["applicability"], "unknown");
}

#[tokio::test]
async fn remote_auth_token_is_enforced_when_configured() {
    let (_dir, store) = seeded_store();
    let app = router(AppState::with_auth_token(
        store,
        Some("test-secret".to_owned()),
    ));

    let (status, body) = send(
        &app,
        Request::builder()
            .uri("/api/v1/corpora")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["code"], "UNAUTHORIZED");

    let (status, _) = send(
        &app,
        Request::builder()
            .uri("/api/v1/corpora")
            .header("authorization", "Bearer wrong")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, body) = send(
        &app,
        Request::builder()
            .uri("/api/v1/corpora")
            .header("authorization", "Bearer test-secret")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn legacy_route_includes_security_and_csp_headers() {
    let (_dir, store) = seeded_store();
    let app = router(AppState::new(store));

    let res = app
        .oneshot(
            Request::builder()
                .uri("/legacy")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let headers = res.headers();
    assert!(headers.contains_key("content-security-policy"));
    assert_eq!(
        headers
            .get("x-content-type-options")
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    assert_eq!(
        headers.get("referrer-policy").and_then(|v| v.to_str().ok()),
        Some("no-referrer")
    );
    assert_eq!(
        headers.get("x-frame-options").and_then(|v| v.to_str().ok()),
        Some("DENY")
    );
}
