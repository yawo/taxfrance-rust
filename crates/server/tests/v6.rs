//! Integration tests for v6 practitioner, entrepreneur, and power-user features (Steps 1–12).

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use chrono::Utc;
use frenchadmin_domain::{Corpus, Sha256Digest, SourceArtifact};
use frenchadmin_parser::{ChunkSpec, ExtCorpus, ParseLimits, parse_ext_json, parse_member};
use frenchadmin_server::mcp::handle_method;
use frenchadmin_server::{AppState, RbacTokens, router};
use frenchadmin_store_sqlite::SqliteStore;
use serde_json::{Value, json};
use tower::ServiceExt;

fn seed_v6_store() -> (tempfile::TempDir, SqliteStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::open(dir.path().join("v6.sqlite3")).unwrap();
    store.migrate().unwrap();

    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<ARTICLE>
  <META>
    <META_COMMUN>
      <ID>LEGIARTI000000000219</ID>
      <NATURE>Article</NATURE>
      <ORIGINE>LEGI</ORIGINE>
      <URL>texte/article/LEGI/ARTI/00/00/00/00/02/19/LEGIARTI000000000219.xml</URL>
    </META_COMMUN>
    <META_SPEC>
      <META_ARTICLE>
        <NUM>219</NUM>
        <ETAT>VIGUEUR</ETAT>
        <DATE_DEBUT>2023-01-01</DATE_DEBUT>
        <DATE_FIN>2999-01-01</DATE_FIN>
      </META_ARTICLE>
    </META_SPEC>
  </META>
  <BLOC_TEXTUEL><CONTENU><p>Référence à BOI-IS-BASE-10-10 et prélèvement forfaitaire unique (PFU) de l'impôt sur les sociétés (taux normal 25 %).</p></CONTENU></BLOC_TEXTUEL>
</ARTICLE>"#.as_bytes();
    let dig = Sha256Digest::of_bytes(xml);
    let art = SourceArtifact {
        artifact_id: frenchadmin_domain::ArtifactId::from_digest(dig),
        corpus: Corpus::Legi,
        source_key: "legi-219.xml".to_owned(),
        source_url: "https://example.invalid/legi-219.xml".to_owned(),
        source_digest: None,
        sha256: dig,
        byte_length: xml.len() as u64,
        retrieved_at: Utc::now(),
        source_published_at: None,
        license_id: "etalab-2.0".to_owned(),
        local_path: "fixtures/legi-219.xml".to_owned(),
    };
    let report = parse_member(
        Corpus::Legi,
        xml,
        "legi-219.xml",
        &art,
        Utc::now(),
        &ChunkSpec::default(),
        &ParseLimits::default(),
    )
    .unwrap();
    store.put_source(&art).unwrap();
    for doc in report.documents {
        store.put_parsed_document(&doc).unwrap();
    }

    // Add a rep_min WITHOUT date_jo (must never be marked opposable L. 80 A)
    let rm_json = r#"[{"question_id":"AN-16-42","title":"QE sans date JO","answer_text":"Impôt sur les sociétés et PFU","publication_date":"2025-03-01"}]"#.as_bytes();
    let rm_docs = parse_ext_json(ExtCorpus::RepMin, rm_json).unwrap();
    store.put_ext_documents(&rm_docs).unwrap();

    (dir, store)
}

async fn json_req(app: axum::Router, req: Request<Body>) -> (StatusCode, Value) {
    let resp = app.oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 2 * 1024 * 1024).await.unwrap();
    let v = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, v)
}

#[tokio::test]
async fn v6_audit_opposability_templates_ics_and_calculators() {
    let (_dir, store) = seed_v6_store();
    let app = router(AppState::new(store));

    // 1. Citation auditor
    let (st, aud) = json_req(
        app.clone(),
        Request::builder()
            .method("POST")
            .uri("/api/v1/audit-citations")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({
                    "text": "Voir l'article 219 du CGI et le BOI-IS-BASE-10-10.",
                    "facts_date": "2026-01-15"
                })
                .to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(aud["total_citations"].as_u64().unwrap() >= 1);
    assert_eq!(aud["summary"]["external_only"], 1);

    // Payload size cap -> 413
    let big = "a".repeat(300 * 1024);
    let (st_big, _) = json_req(
        app.clone(),
        Request::builder()
            .method("POST")
            .uri("/api/v1/audit-citations")
            .header("content-type", "application/json")
            .body(Body::from(json!({ "text": big }).to_string()))
            .unwrap(),
    )
    .await;
    assert_eq!(st_big, StatusCode::PAYLOAD_TOO_LARGE);

    // 2. Opposability check: rep_min without date_jo is strictly non-opposable
    let (st, opp) = json_req(
        app.clone(),
        Request::builder()
            .method("POST")
            .uri("/api/v1/audit-opposability")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({
                    "facts_date": "2026-01-15",
                    "refs": [
                        { "corpus": "legi", "source_id": "LEGIARTI000000000219" },
                        { "corpus": "rep_min", "source_id": "AN-16-42" }
                    ]
                })
                .to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(opp["total_items"], 2);
    assert_eq!(opp["items"][1]["opposable_l80a"], false);
    assert_eq!(opp["items"][1]["status"], "not_opposable_unconfirmed");

    // 4. .ics calendar export
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/calendar.ics?year=2026")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let ics = String::from_utf8(
        to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(ics.starts_with("BEGIN:VCALENDAR\r\n"));
    assert!(ics.contains("BEGIN:VEVENT"));

    // 5. Procedural template rendering with XSS escaping
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/templates/rescrit_l80b/render")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "client_name": "SAS <Evil>",
                        "dossier_ref": "DOS-42",
                        "facts_date": "2026-01-15",
                        "refs": [{ "corpus": "legi", "source_id": "LEGIARTI000000000219" }],
                        "format": "html"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let html = String::from_utf8(
        to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(html.contains("&lt;Evil&gt;"));
    assert!(!html.contains("<Evil>"));
    assert!(html.contains("[À COMPLÉTER"));

    // 7. New calculators (ir_complete, tva_acomptes, structure, reprise, reclamation, rectification, penalties)
    for (kind, payload) in [
        (
            "ir_complete",
            json!({ "net_taxable_income_eur": 25000, "parts": 1.0, "couple": false, "tax_year": 2026 }),
        ),
        ("tva_acomptes", json!({ "tva_due_n_minus_1_eur": 10000 })),
        (
            "structure",
            json!({
                "turnover_ht_eur": 100000, "deductible_expenses_eur": 10000, "activity": "liberale_bnc",
                "taux_micro_social": 0.246, "taux_cotisations_tns": 0.45,
                "taux_charges_patronales_sasu": 0.42, "taux_charges_salariales_sasu": 0.22
            }),
        ),
        ("reprise", json!({ "tax_type": "is", "tax_year": 2024 })),
        (
            "reclamation",
            json!({ "event_date": "2025-04-10", "request_sursis": true }),
        ),
        (
            "rectification",
            json!({ "received_date": "2026-03-01", "request_prorogation": true }),
        ),
        (
            "penalties",
            json!({ "principal_eur": 10000, "months_late": 12, "majoration_kind": "manquement_delibere_40" }),
        ),
    ] {
        let (cst, body) = json_req(
            app.clone(),
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/calculators/{kind}"))
                .header("content-type", "application/json")
                .body(Body::from(payload.to_string()))
                .unwrap(),
        )
        .await;
        assert_eq!(cst, StatusCode::OK, "calculator {kind} failed: {body}");
    }
}

#[tokio::test]
async fn v6_dossiers_rbac_privacy_and_drift() {
    let (_dir, store) = seed_v6_store();
    let rbac = RbacTokens {
        reader: Some("r-tok".into()),
        reviewer: Some("rev-tok".into()),
        admin: Some("adm-tok".into()),
    };
    let app = router(AppState::new(store.clone()).with_rbac(rbac));

    // Reader denied on ALL methods for /api/v1/dossiers*
    let (st_r_get, _) = json_req(
        app.clone(),
        Request::builder()
            .uri("/api/v1/dossiers")
            .header("authorization", "Bearer r-tok")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st_r_get, StatusCode::FORBIDDEN);

    let (st_r_post, _) = json_req(
        app.clone(),
        Request::builder()
            .method("POST")
            .uri("/api/v1/dossiers")
            .header("authorization", "Bearer r-tok")
            .header("content-type", "application/json")
            .body(Body::from(json!({ "title": "blocked" }).to_string()))
            .unwrap(),
    )
    .await;
    assert_eq!(st_r_post, StatusCode::FORBIDDEN);

    // Reviewer creates dossier with unique secret phrase & pins LEGI article
    let (st_c, dos) = json_req(
        app.clone(),
        Request::builder()
            .method("POST")
            .uri("/api/v1/dossiers")
            .header("authorization", "Bearer rev-tok")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({
                    "title": "Dossier Secret Omega99",
                    "client_ref": "OMEGA-99",
                    "facts_date": "2026-01-15",
                    "summary": "Confidentiel XYZZY_PRIVATE_TOKEN"
                })
                .to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(st_c, StatusCode::CREATED);
    let dos_id = dos["dossier_id"].as_str().unwrap().to_owned();

    let (st_item, _) = json_req(
        app.clone(),
        Request::builder()
            .method("POST")
            .uri(format!("/api/v1/dossiers/{dos_id}/items"))
            .header("authorization", "Bearer rev-tok")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({ "item_kind": "document", "corpus": "legi", "source_id": "LEGIARTI000000000219" }).to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(st_item, StatusCode::CREATED);

    // Privacy check: dossier content never appears in /api/v1/search
    let (_, srch) = json_req(
        app.clone(),
        Request::builder()
            .method("POST")
            .uri("/api/v1/search")
            .header("authorization", "Bearer r-tok")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({ "query": "XYZZY_PRIVATE_TOKEN" }).to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(srch["hits"].as_array().unwrap().len(), 0);

    // Bundle check: Reader never receives cabinet notes
    let (st_b, bun) = json_req(
        app.clone(),
        Request::builder()
            .uri("/api/v1/documents/legi/LEGIARTI000000000219/bundle?facts_date=2026-01-15")
            .header("authorization", "Bearer r-tok")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st_b, StatusCode::OK);
    assert_eq!(bun["cabinet_notes_included"], false);

    // Watch Atom feed never leaks private dossier title
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/watchlists/feed.xml")
                .header("authorization", "Bearer r-tok")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let atom = String::from_utf8(
        to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(atom.contains("<feed xmlns=\"http://www.w3.org/2005/Atom\">"));
    assert!(!atom.contains("Omega99"));

    // Export dossier MD succeeds for Reviewer
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/dossiers/{dos_id}/export"))
                .header("authorization", "Bearer rev-tok")
                .header("content-type", "application/json")
                .body(Body::from(json!({ "format": "markdown" }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let md = String::from_utf8(
        to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(md.contains("LEGIARTI000000000219"));
    assert!(md.contains("Contrôle d'opposabilité"));

    // Ingest a second abrogated LEGI article and simulate a stale pinned digest on article 219
    let v2_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<ARTICLE>
  <META>
    <META_COMMUN>
      <ID>LEGIARTI000000000220</ID>
      <NATURE>Article</NATURE>
      <ORIGINE>LEGI</ORIGINE>
      <URL>texte/article/LEGI/ARTI/00/00/00/00/02/20/LEGIARTI000000000220.xml</URL>
    </META_COMMUN>
    <META_SPEC>
      <META_ARTICLE>
        <NUM>220</NUM>
        <ETAT>ABROGE</ETAT>
        <DATE_DEBUT>2020-01-01</DATE_DEBUT>
        <DATE_FIN>2026-01-01</DATE_FIN>
      </META_ARTICLE>
    </META_SPEC>
  </META>
  <BLOC_TEXTUEL><CONTENU><p>Article abrogé.</p></CONTENU></BLOC_TEXTUEL>
</ARTICLE>"#
        .as_bytes();
    let dig2 = Sha256Digest::of_bytes(v2_xml);
    let art2 = SourceArtifact {
        artifact_id: frenchadmin_domain::ArtifactId::from_digest(dig2),
        corpus: Corpus::Legi,
        source_key: "legi-220-abroge.xml".to_owned(),
        source_url: "https://example.invalid/legi-220-abroge.xml".to_owned(),
        source_digest: None,
        sha256: dig2,
        byte_length: v2_xml.len() as u64,
        retrieved_at: Utc::now(),
        source_published_at: None,
        license_id: "etalab-2.0".to_owned(),
        local_path: "fixtures/legi-220-abroge.xml".to_owned(),
    };
    let r2 = parse_member(
        Corpus::Legi,
        v2_xml,
        "legi-220-abroge.xml",
        &art2,
        Utc::now(),
        &ChunkSpec::default(),
        &ParseLimits::default(),
    )
    .unwrap();
    store.put_source(&art2).unwrap();
    for doc in r2.documents {
        store.put_parsed_document(&doc).unwrap();
    }
    store
        .add_dossier_item(
            &dos_id,
            &frenchadmin_store_sqlite::dossiers::NewDossierItem {
                item_kind: "document".to_owned(),
                corpus: Some("legi".to_owned()),
                source_id: Some("LEGIARTI000000000220".to_owned()),
                pinned_version_id: Some("old-ver".to_owned()),
                pinned_content_digest: Some("old-dig".to_owned()),
                payload_json: json!({}),
            },
        )
        .unwrap();

    let (st_dr, dr) = json_req(
        app.clone(),
        Request::builder()
            .uri(format!("/api/v1/dossiers/{dos_id}/drift"))
            .header("authorization", "Bearer rev-tok")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st_dr, StatusCode::OK);
    assert_eq!(dr["count"], 1);
    assert_eq!(dr["drifts"][0]["drift_kind"], "abrogated");
}

#[tokio::test]
async fn v6_search_synonyms_facets_spans_health_and_mcp_tools() {
    let (_dir, store) = seed_v6_store();
    let app = router(AppState::new(store.clone()));

    // Synonym expansion + facet counts + highlight_html
    let (st, sr) = json_req(
        app.clone(),
        Request::builder()
            .method("POST")
            .uri("/api/v1/search")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({ "query": "flat tax", "expand_synonyms": true }).to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        sr["expanded_query"]["matched_concepts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "pfu_flat_tax")
    );
    assert!(sr["facet_counts"]["corpora"].is_object());

    // Inline citation spans preserve UTF-8 byte boundaries
    let (st_sp, sp) = json_req(
        app.clone(),
        Request::builder()
            .uri("/api/v1/documents/legi/LEGIARTI000000000219/citations?spans=true")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st_sp, StatusCode::OK);
    assert!(sp["span_count"].as_u64().unwrap() >= 1);

    // Corpus health endpoint
    let (st_h, hl) = json_req(
        app,
        Request::builder()
            .uri("/api/v1/health/corpus")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st_h, StatusCode::OK);
    assert_eq!(hl["retrieval_mode"], "fts_only");
    assert_eq!(hl["supplementary_counts"]["rep_min"], 1);

    // New MCP tools registered & callable
    let tools = handle_method(&store, "tools/list", &json!({})).unwrap();
    let names: Vec<&str> = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"audit_citations"));
    assert!(names.contains(&"check_opposability"));
    assert!(names.contains(&"get_article_bundle"));

    let mcp_b = handle_method(
        &store,
        "tools/call",
        &json!({
            "name": "get_article_bundle",
            "arguments": { "corpus": "legi", "source_id": "LEGIARTI000000000219" }
        }),
    )
    .unwrap();
    assert_eq!(mcp_b["isError"], false);
    assert!(
        mcp_b["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("\"cabinet_notes_included\":false")
    );
}
