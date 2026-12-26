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
