use std::collections::HashMap;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use chrono::Utc;
use frenchadmin_server::iap::{IAP_HEADER, IAP_ISSUER, IapConfig, IapVerifier};
use frenchadmin_server::{AppState, RbacTokens, router};
use frenchadmin_store_sqlite::SqliteStore;
use http_body_util::BodyExt;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use serde_json::{Value, json};
use tempfile::tempdir;
use tower::ServiceExt;

const AUD: &str = "/projects/349772428000/locations/us-west1/services/frenchadmin-api";

fn b64url(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    let mut chunks = bytes.chunks_exact(3);
    for c in &mut chunks {
        out.push(T[(c[0] >> 2) as usize] as char);
        out.push(T[(((c[0] & 0x03) << 4) | (c[1] >> 4)) as usize] as char);
        out.push(T[(((c[1] & 0x0f) << 2) | (c[2] >> 6)) as usize] as char);
        out.push(T[(c[2] & 0x3f) as usize] as char);
    }
    let rem = chunks.remainder();
    if rem.len() == 1 {
        out.push(T[(rem[0] >> 2) as usize] as char);
        out.push(T[((rem[0] & 0x03) << 4) as usize] as char);
    } else if rem.len() == 2 {
        out.push(T[(rem[0] >> 2) as usize] as char);
        out.push(T[(((rem[0] & 0x03) << 4) | (rem[1] >> 4)) as usize] as char);
        out.push(T[((rem[1] & 0x0f) << 2) as usize] as char);
    }
    out
}

fn make_iap_jwt(sk: &SigningKey, kid: &str, email: &str) -> String {
    let now = Utc::now().timestamp();
    let h = b64url(json!({ "alg": "ES256", "kid": kid }).to_string().as_bytes());
    let p = b64url(
        json!({
            "iss": IAP_ISSUER,
            "aud": AUD,
            "iat": now - 5,
            "exp": now + 600,
            "email": email,
        })
        .to_string()
        .as_bytes(),
    );
    let input = format!("{h}.{p}");
    let sig: Signature = sk.sign(input.as_bytes());
    format!("{input}.{}", b64url(&sig.to_bytes()))
}

fn test_store() -> SqliteStore {
    let dir = tempdir().unwrap();
    let path = dir.keep().join("iap-test.sqlite3");
    let store = SqliteStore::open(&path).unwrap();
    store.migrate().unwrap();
    store
}

#[tokio::test]
async fn iap_jwt_enforces_email_allowlist_roles_and_coexists_with_bearer() {
    let sk = SigningKey::from_slice(&[0x22u8; 32]).unwrap();
    let vk = *sk.verifying_key();
    let mut keys = HashMap::new();
    keys.insert("kid-1".to_owned(), vk);
    let iap = IapVerifier::with_static_keys(
        IapConfig {
            audience: AUD.to_owned(),
            admins: ["boss@cabinet.fr".to_owned()].into_iter().collect(),
            reviewers: ["avocat@cabinet.fr".to_owned()].into_iter().collect(),
            readers: ["stagiaire@cabinet.fr".to_owned()].into_iter().collect(),
        },
        keys,
    );
    let rbac = RbacTokens {
        reader: None,
        reviewer: None,
        admin: Some(Arc::from("cli-admin-token")),
    };
    let app = router(
        AppState::new(test_store())
            .with_rbac(rbac)
            .with_iap(Some(iap)),
    );

    // 1. Missing both Bearer and IAP -> 401
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/auth/me")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // 2. Unlisted Google account -> 403 without echoing email in response body
    let stranger = make_iap_jwt(&sk, "kid-1", "intruder@gmail.com");
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/auth/me")
                .header(IAP_HEADER, stranger)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let err_body =
        String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert!(!err_body.contains("intruder@gmail.com"));

    // 3. Reader can access /api/v1/auth/me, blocked from /api/v1/dossiers and /metrics
    let reader_jwt = make_iap_jwt(&sk, "kid-1", "stagiaire@cabinet.fr");
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/auth/me")
                .header(IAP_HEADER, &reader_jwt)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body: Value =
        serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["method"], "iap");
    assert_eq!(body["role"], "reader");
    assert_eq!(body["email"], "stagiaire@cabinet.fr");

    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/dossiers")
                .header(IAP_HEADER, &reader_jwt)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    // 4. Reviewer can read dossiers, blocked from /metrics
    let rev_jwt = make_iap_jwt(&sk, "kid-1", "avocat@cabinet.fr");
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/dossiers")
                .header(IAP_HEADER, &rev_jwt)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/metrics")
                .header(IAP_HEADER, &rev_jwt)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    // 4b. Reviewer is blocked from POST /api/v1/decisions/public-ingest (Admin required)
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/decisions/public-ingest")
                .header(IAP_HEADER, &rev_jwt)
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"corpus":"legi","source_id":"LEGIARTI000006304057"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    // 5. Admin can access /metrics and /
    let adm_jwt = make_iap_jwt(&sk, "kid-1", "boss@cabinet.fr");
    // 5b. Admin cannot smuggle caller-supplied free text into public-ingest (deny_unknown_fields)
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/decisions/public-ingest")
                .header(IAP_HEADER, &adm_jwt)
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"task":"triage","state_text":"private client facts","public_corpus_only":true,"allow_hosted_public_ingest":true,"kind":"noul","prompt":"test"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/metrics")
                .header(IAP_HEADER, &adm_jwt)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/")
                .header(IAP_HEADER, &adm_jwt)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    // 6. Bearer token continues to work when IAP header is absent
    let res = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/auth/me")
                .header("authorization", "Bearer cli-admin-token")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body: Value =
        serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["method"], "bearer");
    assert_eq!(body["role"], "admin");
}

struct StubHostedDecider;

impl frenchadmin_decider::HostedJevAdapter for StubHostedDecider {
    fn backend_id(&self) -> &str {
        "stub-hosted-decider"
    }

    fn protocol_revision(&self) -> &str {
        "v1"
    }

    fn invoke_public_ingest(
        &self,
        _request: &frenchadmin_decider::PublicIngestDecisionRequest,
    ) -> Result<frenchadmin_decider::JevWireResponse, frenchadmin_decider::DecisionError> {
        Ok(frenchadmin_decider::JevWireResponse::Noul { p_yes: 0.95 })
    }
}

#[tokio::test]
async fn public_ingest_cache_key_isolates_prompt_and_policy_and_hides_raw_on_abstain() {
    let dir = tempdir().unwrap();
    let store = SqliteStore::open(dir.path().join("decider-policy.sqlite3")).unwrap();
    store.migrate().unwrap();
    let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/legi/LEGIARTI000020194702.xml");
    let service = frenchadmin_pipeline::IngestService::new(store.clone());
    service
        .ingest_file(&frenchadmin_pipeline::IngestRequest {
            corpus: frenchadmin_domain::Corpus::Legi,
            path: fixture,
            source_url: None,
            license_id: "Open Licence 2.0".to_owned(),
            source_key: None,
            expected_sha256: None,
            expected_md5: None,
            source_published_at: None,
            artifact_dir: dir.path().join("artifacts"),
            resume: false,
            chunk_spec: frenchadmin_pipeline::ChunkSpec::default(),
            settings: frenchadmin_pipeline::IngestSettings::default(),
        })
        .unwrap();

    let rbac = RbacTokens {
        reader: None,
        reviewer: None,
        admin: Some(Arc::from("adm-tok")),
    };
    let stub: Arc<dyn frenchadmin_decider::HostedJevAdapter> = Arc::new(StubHostedDecider);
    let app_unapproved = router(
        AppState::new(store.clone())
            .with_rbac(rbac.clone())
            .with_decider(Some(stub.clone())),
    );
    let call = |app: axum::Router, prompt: &str| {
        let body = json!({
            "corpus": "legi",
            "source_id": "LEGIARTI000020194702",
            "task": "domain_route",
            "kind": "noul",
            "prompt": prompt,
            "allow_hosted_public_ingest": true,
        });
        async move {
            let res = app
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/api/v1/decisions/public-ingest")
                        .header("authorization", "Bearer adm-tok")
                        .header("content-type", "application/json")
                        .body(Body::from(body.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = res.status();
            let bytes = res.into_body().collect().await.unwrap().to_bytes();
            let val: Value = serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                panic!(
                    "expected JSON response (status {status}), got {:?}: {e}",
                    String::from_utf8_lossy(&bytes)
                )
            });
            (status, val)
        }
    };

    // Default policy (unapproved): abstains and hides raw p_yes in result payload.
    let (s1, b1) = call(app_unapproved.clone(), "Is this a tax rule?").await;
    assert_eq!(s1, StatusCode::OK);
    assert_eq!(b1["cached"], false);
    assert_eq!(b1["outcome"], "abstain");
    assert_eq!(b1["abstain_reason"], "no_approved_backend");
    assert_eq!(b1["result"]["kind"], "abstain");
    assert!(b1["result"].get("p_yes").is_none());
    let id1 = b1["decision_id"].as_str().unwrap().to_owned();
    assert_eq!(id1.len(), 68); // "dec-" + full 64-hex SHA-256

    // Identical request hits cache (same decision_id).
    let (s2, b2) = call(app_unapproved.clone(), "Is this a tax rule?").await;
    assert_eq!(s2, StatusCode::OK);
    assert_eq!(b2["cached"], true);
    assert_eq!(b2["decision_id"], id1);

    // Different prompt on the same unit does NOT collide in cache.
    let (s3, b3) = call(app_unapproved, "Does this cite the LPF?").await;
    assert_eq!(s3, StatusCode::OK);
    assert_eq!(b3["cached"], false);
    assert_ne!(b3["decision_id"], id1);

    // Flipping calibration approval + threshold invalidates cache and accepts 0.95 >= 0.80.
    let app_approved = router(
        AppState::new(store)
            .with_rbac(rbac)
            .with_decider(Some(stub))
            .with_decider_policy(
                frenchadmin_decider::PolicyThresholds {
                    min_probability: 0.80,
                    min_margin: 0.10,
                    calibration_approved: true,
                },
                Some("cal-test-1".to_owned()),
            ),
    );
    let (s4, b4) = call(app_approved, "Is this a tax rule?").await;
    assert_eq!(s4, StatusCode::OK);
    assert_eq!(b4["cached"], false);
    assert_ne!(b4["decision_id"], id1);
    assert_eq!(b4["outcome"], "accepted");
    assert_eq!(b4["calibration_id"], "cal-test-1");
    assert_eq!(b4["result"]["kind"], "noul");
}
