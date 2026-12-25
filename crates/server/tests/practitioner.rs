//! Integration tests covering all 14 practitioner & entrepreneur features
//! across HTTP API, MCP tools, SQLite store, and privacy/RBAC boundaries.

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use chrono::Utc;
use frenchadmin_crossref::{RelationEdge, RelationKind};
use frenchadmin_domain::{Corpus, Sha256Digest, SourceArtifact};
use frenchadmin_parser::{ChunkSpec, ExtCorpus, ParseLimits, parse_ext_json, parse_member};
use frenchadmin_server::mcp::handle_method;
use frenchadmin_server::{AppState, RbacTokens, router};
use frenchadmin_store_sqlite::SqliteStore;
use serde_json::{Value, json};
use tower::ServiceExt;

fn seed_store() -> (tempfile::TempDir, SqliteStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::open(dir.path().join("test.sqlite3")).unwrap();
    store.migrate().unwrap();

    let xml = br#"<?xml version="1.0" encoding="UTF-8"?>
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
  <BLOC_TEXTUEL><CONTENU><p>Le taux normal de l'impot sur les societes est fixe a 25 %.</p></CONTENU></BLOC_TEXTUEL>
</ARTICLE>"#;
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
    for doc in &report.documents {
        store.put_parsed_document(doc).unwrap();
    }

    // Add a reverse citation edge pointing at legi:LEGIARTI000000000219
    store
        .put_relation_edge(&RelationEdge {
            edge_id: "edge-backlink-1".to_owned(),
            source_entity_id: "bofip:BOI-IS-LIQ-10".to_owned(),
            target_entity_id: "legi:LEGIARTI000000000219".to_owned(),
            relation_kind: RelationKind::Comments,
            mention_id: None,
            evidence_kind: "bofip_metadata".to_owned(),
            source_artifact_digest: dig,
            resolver_version: "test-1".to_owned(),
            reviewed_by: None,
            reviewed_at: None,
            valid_from: Some(chrono::NaiveDate::from_ymd_opt(2023, 1, 1).unwrap()),
            valid_to: None,
        })
        .unwrap();

    // Seed supplementary corpora
    let ext = parse_ext_json(
        ExtCorpus::RepMin,
        br#"[{
            "question_id": "AN-16-99999",
            "title": "RM - Holding animatrice et Dutreil",
            "question_text": "Conditions du pacte Dutreil ?",
            "answer_text": "Activite principale operationnelle requise.",
            "jo_publication_date": "2025-05-06"
        }]"#,
    )
    .unwrap();
    store.put_ext_documents(&ext).unwrap();

    (dir, store)
}

async fn send_json(app: axum::Router, req: Request<Body>) -> (StatusCode, Value) {
    let resp = app.oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
    let val: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, val)
}

#[tokio::test]
async fn practitioner_endpoints_work_end_to_end() {
    let (_dir, store) = seed_store();
    let app = router(AppState::new(store.clone()));

    // #1 Diff endpoint
    let (st, diff) = send_json(
        app.clone(),
        Request::builder()
            .uri("/api/v1/documents/legi/LEGIARTI000000000219/diff")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(diff["diff"]["stats"]["unchanged"], true);

    // #2 Reverse citations
    let (st, bl) = send_json(
        app.clone(),
        Request::builder()
            .uri("/api/v1/documents/legi/LEGIARTI000000000219/backlinks?facts_date=2025-01-01")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(bl["count"], 1);

    // #3 Lookup
    let (st, lu) = send_json(
        app.clone(),
        Request::builder()
            .uri("/api/v1/lookup?q=LEGIARTI000000000219")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(lu["count"], 1);

    // #4 Export (markdown & HTML)
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/export")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({ "query": "taux normal", "facts_date": "2025-01-01", "format": "markdown" })
                        .to_string(),
                ))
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
    assert!(md.contains("Etalab 2.0"));

    // #5 Watchlists CRUD + diff
    let (st, w) = send_json(
        app.clone(),
        Request::builder()
            .method("POST")
            .uri("/api/v1/watchlists")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({ "kind": "keyword", "pattern": "219", "label": "IS" }).to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let wid = w["watch_id"].as_str().unwrap().to_owned();
    let (st, wd) = send_json(
        app.clone(),
        Request::builder()
            .uri("/api/v1/watchlists/diff")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(wd["count"].as_u64().unwrap() >= 1);
    let (st, _) = send_json(
        app.clone(),
        Request::builder()
            .method("DELETE")
            .uri(format!("/api/v1/watchlists/{wid}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // #9 Calculators + calendar
    let (st, pfu) = send_json(
        app.clone(),
        Request::builder()
            .method("POST")
            .uri("/api/v1/calculators/pfu")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({ "gross_dividend_eur": 10000, "marginal_ir_rate": 0.30, "tax_year": 2026 })
                    .to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(pfu["pfu_tax_eur"], 3140.0);

    let (st, cal) = send_json(
        app.clone(),
        Request::builder()
            .uri("/api/v1/calendar?regime=IS")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(cal["count"].as_u64().unwrap() >= 1);

    // #11 Supplementary corpora search
    let (st, ext) = send_json(
        app.clone(),
        Request::builder()
            .uri("/api/v1/ext-corpora/search?q=Dutreil")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ext["count"], 1);
    assert_eq!(ext["hits"][0]["opposable_l80a"], true);

    // Unified search surfaces supplementary_hits when matching facts_date
    let (st, uni) = send_json(
        app.clone(),
        Request::builder()
            .method("POST")
            .uri("/api/v1/search")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({ "query": "Dutreil", "facts_date": "2025-06-01" }).to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(uni["supplementary_hits"].as_array().unwrap().len(), 1);
    assert_eq!(uni["supplementary_hits"][0]["source_id"], "AN-16-99999");

    // Unified export includes supplementary_document with L. 80 A label
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/export")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({ "query": "Dutreil", "facts_date": "2025-06-01", "format": "markdown" })
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let ext_md = String::from_utf8(
        to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(ext_md.contains("AN-16-99999"));
    assert!(ext_md.contains("L. 80 A"));

    // #14 Private cabinet notes strictly excluded from public search
    let (st, note) = send_json(
        app.clone(),
        Request::builder()
            .method("POST")
            .uri("/api/v1/notes")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({
                    "entity_id": "legi:LEGIARTI000000000219",
                    "author": "avocat",
                    "body": "CONFIDENTIEL_CLIENT_ZZZ_ALPHA"
                })
                .to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert!(note["note_id"].as_str().is_some());

    let (st, pub_search) = send_json(
        app.clone(),
        Request::builder()
            .method("POST")
            .uri("/api/v1/search")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({ "query": "CONFIDENTIEL_CLIENT_ZZZ_ALPHA" }).to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(pub_search["hits"].as_array().unwrap().len(), 0);

    // #6 + v6: MCP exposes 14 tools with inputSchema on all practitioner & v6 tools
    let tools = handle_method(&store, "tools/list", &json!({})).unwrap();
    let arr = tools["tools"].as_array().unwrap();
    let names: Vec<&str> = arr.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names.len(), 14);
    for tname in [
        "diff_document_versions",
        "get_reverse_citations",
        "lookup_citation",
        "build_evidence_pack",
        "audit_citations",
        "check_opposability",
        "get_article_bundle",
    ] {
        let entry = arr.iter().find(|t| t["name"] == tname).unwrap();
        assert!(
            entry["inputSchema"].is_object(),
            "missing inputSchema for {tname}"
        );
    }

    // MCP build_evidence_pack returns authority-labeled pack + markdown
    let mcp_pack = handle_method(
        &store,
        "tools/call",
        &json!({
            "name": "build_evidence_pack",
            "arguments": { "query": "taux normal", "facts_date": "2025-01-01" }
        }),
    )
    .unwrap();
    let pack_text = mcp_pack["content"][0]["text"].as_str().unwrap();
    let pack_json: Value = serde_json::from_str(pack_text).unwrap();
    assert!(pack_json["pack"]["items"][0]["authority_label"].is_string());
    assert!(
        pack_json["markdown"]
            .as_str()
            .unwrap()
            .contains("Etalab 2.0")
    );

    // Unknown since_run_id returns 404 instead of silently dumping arbitrary docs
    let (st, _) = send_json(
        app.clone(),
        Request::builder()
            .uri("/api/v1/watchlists/diff?since_run_id=nonexistent-run")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    // Note: empty watchlist short-circuits; add one rule first.
    assert_eq!(st, StatusCode::OK);
    let _ = send_json(
        app.clone(),
        Request::builder()
            .method("POST")
            .uri("/api/v1/watchlists")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({ "kind": "keyword", "pattern": "219", "label": "IS" }).to_string(),
            ))
            .unwrap(),
    )
    .await;
    let (st, _) = send_json(
        app.clone(),
        Request::builder()
            .uri("/api/v1/watchlists/diff?since_run_id=nonexistent-run")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Invalid watchlist kind returns 400 (not 500)
    let (st, _) = send_json(
        app.clone(),
        Request::builder()
            .method("POST")
            .uri("/api/v1/watchlists")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({ "kind": "bogus", "pattern": "x" }).to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // Oversized private note body returns 400
    let (st, _) = send_json(
        app.clone(),
        Request::builder()
            .method("POST")
            .uri("/api/v1/notes")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({ "entity_id": "legi:X", "body": "a".repeat(20_000) }).to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // RBAC protects private note READ and WRITE for Reader tokens
    let rbac_app = router(AppState::new(store).with_rbac(RbacTokens {
        reader: Some("read-tok".into()),
        reviewer: Some("rev-tok".into()),
        admin: Some("adm-tok".into()),
    }));
    let (st, _) = send_json(
        rbac_app.clone(),
        Request::builder()
            .method("GET")
            .uri("/api/v1/notes")
            .header("authorization", "Bearer read-tok")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = send_json(
        rbac_app.clone(),
        Request::builder()
            .method("GET")
            .uri("/api/v1/notes/legi:LEGIARTI000000000219")
            .header("authorization", "Bearer read-tok")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = send_json(
        rbac_app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/notes")
            .header("authorization", "Bearer read-tok")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({ "entity_id": "legi:X", "body": "denied" }).to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn search_facets_prefilter_in_sql_without_rank50_truncation() {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::open(dir.path().join("facets.sqlite3")).unwrap();
    store.migrate().unwrap();

    // Seed 60 matching LEGI articles (exceeds old rank-50 post-filter window).
    for i in 0..60 {
        let id = format!("LEGIARTI00000001{i:04}");
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<ARTICLE><META><META_COMMUN><ID>{id}</ID><NATURE>Article</NATURE><ORIGINE>LEGI</ORIGINE><URL>x/{id}.xml</URL></META_COMMUN>
<META_SPEC><META_ARTICLE><NUM>{i}</NUM><ETAT>VIGUEUR</ETAT><DATE_DEBUT>2020-01-01</DATE_DEBUT><DATE_FIN>2999-01-01</DATE_FIN></META_ARTICLE></META_SPEC></META>
<BLOC_TEXTUEL><CONTENU><p>abus de droit fiscal impot societes {id}</p></CONTENU></BLOC_TEXTUEL></ARTICLE>"#
        );
        let bytes = xml.as_bytes();
        let dig = Sha256Digest::of_bytes(bytes);
        let art = SourceArtifact {
            artifact_id: frenchadmin_domain::ArtifactId::from_digest(dig),
            corpus: Corpus::Legi,
            source_key: format!("{id}.xml"),
            source_url: format!("https://example.invalid/{id}.xml"),
            source_digest: None,
            sha256: dig,
            byte_length: bytes.len() as u64,
            retrieved_at: Utc::now(),
            source_published_at: None,
            license_id: "etalab-2.0".to_owned(),
            local_path: format!("fixtures/{id}.xml"),
        };
        let rep = parse_member(
            Corpus::Legi,
            bytes,
            &format!("{id}.xml"),
            &art,
            Utc::now(),
            &ChunkSpec::default(),
            &ParseLimits::default(),
        )
        .unwrap();
        store.put_source(&art).unwrap();
        for doc in &rep.documents {
            store.put_parsed_document(doc).unwrap();
        }
    }

    // Seed 1 JADE decision matching the query and specific jurisprudence facets.
    let jade_xml = br#"<?xml version="1.0" encoding="UTF-8"?>
<TEXTE_JURI_ADMIN>
  <META>
    <META_COMMUN><ID>CETATEXT000099990001</ID><NATURE>ARRET</NATURE><ORIGINE>CETAT</ORIGINE><URL>x/jade.xml</URL></META_COMMUN>
    <META_SPEC>
      <META_JURI>
        <JURIDICTION>Conseil d'Etat</JURIDICTION>
        <DATE_DEC>2024-05-10</DATE_DEC>
        <SOLUTION>Annulation</SOLUTION>
      </META_JURI>
      <META_JURI_ADMIN>
        <FORMATION>Pleniere fiscale</FORMATION>
        <PUBLI_RECUEIL>A</PUBLI_RECUEIL>
      </META_JURI_ADMIN>
    </META_SPEC>
  </META>
  <BLOC_TEXTUEL><CONTENU><p>abus de droit fiscal</p></CONTENU></BLOC_TEXTUEL>
</TEXTE_JURI_ADMIN>"#;
    let dig = Sha256Digest::of_bytes(jade_xml);
    let art = SourceArtifact {
        artifact_id: frenchadmin_domain::ArtifactId::from_digest(dig),
        corpus: Corpus::Jade,
        source_key: "jade.xml".to_owned(),
        source_url: "https://example.invalid/jade.xml".to_owned(),
        source_digest: None,
        sha256: dig,
        byte_length: jade_xml.len() as u64,
        retrieved_at: Utc::now(),
        source_published_at: None,
        license_id: "etalab-2.0".to_owned(),
        local_path: "fixtures/jade.xml".to_owned(),
    };
    let rep = parse_member(
        Corpus::Jade,
        jade_xml,
        "jade.xml",
        &art,
        Utc::now(),
        &ChunkSpec::default(),
        &ParseLimits::default(),
    )
    .unwrap();
    store.put_source(&art).unwrap();
    for doc in &rep.documents {
        store.put_parsed_document(doc).unwrap();
    }

    let app = router(AppState::new(store));
    let (st, res) = send_json(
        app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/search")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({
                    "query": "abus de droit fiscal",
                    "limit": 5,
                    "facets": {
                        "corpora": ["jade"],
                        "jurisdiction": "conseil",
                        "publication_selection": "A"
                    }
                })
                .to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let hits = res["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["document"]["source_id"], "CETATEXT000099990001");
}

#[tokio::test]
async fn document_citations_endpoint_returns_official_urls() {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::open(dir.path().join("cits.sqlite3")).unwrap();
    store.migrate().unwrap();

    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<ARTICLE><META><META_COMMUN><ID>LEGIARTI000000000777</ID><NATURE>Article</NATURE><ORIGINE>LEGI</ORIGINE><URL>x/777.xml</URL></META_COMMUN>
<META_SPEC><META_ARTICLE><NUM>777</NUM><ETAT>VIGUEUR</ETAT><DATE_DEBUT>2024-01-01</DATE_DEBUT><DATE_FIN>2999-01-01</DATE_FIN></META_ARTICLE></META_SPEC></META>
<BLOC_TEXTUEL><CONTENU><p>Voir BOI-IS-BASE-10-10, la directive 2006/112/CE et la loi n° 2024-1234.</p></CONTENU></BLOC_TEXTUEL></ARTICLE>"#.as_bytes();
    let dig = Sha256Digest::of_bytes(xml);
    let art = SourceArtifact {
        artifact_id: frenchadmin_domain::ArtifactId::from_digest(dig),
        corpus: Corpus::Legi,
        source_key: "777.xml".to_owned(),
        source_url: "https://example.invalid/777.xml".to_owned(),
        source_digest: None,
        sha256: dig,
        byte_length: xml.len() as u64,
        retrieved_at: Utc::now(),
        source_published_at: None,
        license_id: "etalab-2.0".to_owned(),
        local_path: "fixtures/777.xml".to_owned(),
    };
    let rep = parse_member(
        Corpus::Legi,
        xml,
        "777.xml",
        &art,
        Utc::now(),
        &ChunkSpec::default(),
        &ParseLimits::default(),
    )
    .unwrap();
    store.put_source(&art).unwrap();
    for doc in &rep.documents {
        store.put_parsed_document(doc).unwrap();
    }

    let app = router(AppState::new(store));
    let (st, res) = send_json(
        app,
        Request::builder()
            .uri("/api/v1/documents/legi/LEGIARTI000000000777/citations")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let cits = res["citations"].as_array().unwrap();
    assert!(cits.len() >= 3, "citations={cits:?}");
    assert!(cits.iter().any(|c| {
        c["official_url"]
            .as_str()
            .is_some_and(|u| u.contains("bofip.impots.gouv.fr"))
    }));
    assert!(cits.iter().any(|c| {
        c["official_url"]
            .as_str()
            .is_some_and(|u| u.contains("eur-lex.europa.eu"))
    }));
    assert!(cits.iter().any(|c| {
        c["official_url"]
            .as_str()
            .is_some_and(|u| u.contains("legifrance.gouv.fr"))
    }));
}
