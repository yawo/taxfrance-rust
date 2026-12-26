//! Google Cloud Identity-Aware Proxy (IAP) JWT verification for Cloud Run.
//!
//! Verifies the `x-goog-iap-jwt-assertion` header cryptographically:
//! - Requires header `alg == "ES256"` and a non-empty `kid`.
//! - Fetches Google's JWK set from `https://www.gstatic.com/iap/verify/public_key-jwk`
//!   via `curl` (HTTPS only, bounded size/timeout), cached in memory with a
//!   rate-limited refresh on unknown `kid` to prevent DoS against Google's JWKS.
//! - Verifies the ECDSA P-256 SHA-256 (IEEE P1363 64-byte `r || s`) signature.
//! - Strictly checks `iss == "https://cloud.google.com/iap"`, exact `aud`
//!   (for Cloud Run direct IAP: `/projects/<PROJECT_NUMBER>/locations/<REGION>/services/<SERVICE>`),
//!   `exp`, `iat`, optional `nbf` (with 30s clock skew), and `email_verified != false`.
//! - Maps the lowercased verified `email` against explicit role allowlists
//!   (`FRENCHADMIN_IAP_ADMINS`, `FRENCHADMIN_IAP_REVIEWERS`, `FRENCHADMIN_IAP_READERS`);
//!   unlisted emails are denied with `403 Forbidden`.

use std::collections::{BTreeSet, HashMap};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Utc;
use p256::ecdsa::signature::Verifier;
use p256::ecdsa::{Signature, VerifyingKey};
use serde::Deserialize;
use serde_json::Value;
use thiserror::Error;

use crate::Role;

pub const IAP_HEADER: &str = "x-goog-iap-jwt-assertion";
pub const IAP_ISSUER: &str = "https://cloud.google.com/iap";
pub const IAP_JWKS_URL: &str = "https://www.gstatic.com/iap/verify/public_key-jwk";

const CLOCK_SKEW_SECS: i64 = 30;
const JWKS_TTL: Duration = Duration::from_secs(3600);
const JWKS_MIN_REFRESH_INTERVAL: Duration = Duration::from_secs(60);
const MAX_JWT_BYTES: usize = 8192;
const MAX_JWKS_BYTES: usize = 65_536;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum IapError {
    #[error("invalid IAP assertion: {0}")]
    InvalidToken(&'static str),
    #[error("email {0:?} is not authorized by the IAP role allowlist")]
    EmailNotAllowed(String),
    #[error("IAP JWKS fetch failed: {0}")]
    JwksUnavailable(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedIapIdentity {
    pub email: String,
    pub role: Role,
}

#[derive(Clone, Debug)]
pub struct IapConfig {
    pub audience: String,
    pub admins: BTreeSet<String>,
    pub reviewers: BTreeSet<String>,
    pub readers: BTreeSet<String>,
}

impl IapConfig {
    pub fn from_env() -> Option<Self> {
        let audience = std::env::var("FRENCHADMIN_IAP_AUDIENCE")
            .ok()
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())?;
        let parse_list = |name: &str| -> BTreeSet<String> {
            std::env::var(name)
                .ok()
                .map(|raw| {
                    raw.split(',')
                        .map(|s| s.trim().to_ascii_lowercase())
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default()
        };
        Some(Self {
            audience,
            admins: parse_list("FRENCHADMIN_IAP_ADMINS"),
            reviewers: parse_list("FRENCHADMIN_IAP_REVIEWERS"),
            readers: parse_list("FRENCHADMIN_IAP_READERS"),
        })
    }

    pub fn role_for_email(&self, email: &str) -> Option<Role> {
        let norm = email.trim().to_ascii_lowercase();
        if self.admins.contains(&norm) {
            Some(Role::Admin)
        } else if self.reviewers.contains(&norm) {
            Some(Role::Reviewer)
        } else if self.readers.contains(&norm) {
            Some(Role::Reader)
        } else {
            None
        }
    }

    pub fn has_any_allowlist(&self) -> bool {
        !self.admins.is_empty() || !self.reviewers.is_empty() || !self.readers.is_empty()
    }
}

struct JwksCache {
    keys: HashMap<String, VerifyingKey>,
    fetched_at: Option<Instant>,
    last_refresh_attempt: Option<Instant>,
    static_only: bool,
}

#[derive(Clone)]
pub struct IapVerifier {
    config: Arc<IapConfig>,
    cache: Arc<Mutex<JwksCache>>,
}

impl IapVerifier {
    pub fn new(config: IapConfig) -> Self {
        Self {
            config: Arc::new(config),
            cache: Arc::new(Mutex::new(JwksCache {
                keys: HashMap::new(),
                fetched_at: None,
                last_refresh_attempt: None,
                static_only: false,
            })),
        }
    }

    pub fn from_env() -> Option<Self> {
        let config = IapConfig::from_env()?;
        if !config.has_any_allowlist() {
            tracing::warn!(
                audience = %config.audience,
                "FRENCHADMIN_IAP_AUDIENCE is set but no FRENCHADMIN_IAP_{{ADMINS,REVIEWERS,READERS}} emails are configured; all IAP requests will be denied with 403"
            );
        }
        Some(Self::new(config))
    }

    /// Construct a verifier pinned to static keys (for offline tests).
    #[doc(hidden)]
    pub fn with_static_keys(config: IapConfig, keys: HashMap<String, VerifyingKey>) -> Self {
        Self {
            config: Arc::new(config),
            cache: Arc::new(Mutex::new(JwksCache {
                keys,
                fetched_at: Some(Instant::now()),
                last_refresh_attempt: Some(Instant::now()),
                static_only: true,
            })),
        }
    }

    pub fn audience(&self) -> &str {
        &self.config.audience
    }

    pub async fn verify_jwt(&self, token: &str) -> Result<VerifiedIapIdentity, IapError> {
        self.verify_jwt_at(token, Utc::now().timestamp()).await
    }

    pub async fn verify_jwt_at(
        &self,
        token: &str,
        now_unix: i64,
    ) -> Result<VerifiedIapIdentity, IapError> {
        if token.is_empty() || token.len() > MAX_JWT_BYTES {
            return Err(IapError::InvalidToken("missing or oversized JWT"));
        }
        let mut parts = token.split('.');
        let (Some(header_b64), Some(payload_b64), Some(sig_b64), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(IapError::InvalidToken("JWT must have 3 segments"));
        };

        let header_bytes = base64url_decode(header_b64)
            .ok_or(IapError::InvalidToken("invalid JWT header encoding"))?;
        let header: JwtHeader = serde_json::from_slice(&header_bytes)
            .map_err(|_| IapError::InvalidToken("invalid JWT header JSON"))?;
        if header.alg != "ES256" {
            return Err(IapError::InvalidToken("unsupported JWT algorithm"));
        }
        let Some(kid) = header.kid.as_deref().filter(|s| !s.is_empty()) else {
            return Err(IapError::InvalidToken("missing JWT kid header"));
        };

        let key = self.resolve_key(kid).await?;
        let sig_bytes = base64url_decode(sig_b64)
            .ok_or(IapError::InvalidToken("invalid JWT signature encoding"))?;
        if sig_bytes.len() != 64 {
            return Err(IapError::InvalidToken("invalid ES256 signature length"));
        }
        let signature = Signature::from_slice(&sig_bytes)
            .map_err(|_| IapError::InvalidToken("invalid ES256 signature bytes"))?;
        let signing_input = format!("{header_b64}.{payload_b64}");
        key.verify(signing_input.as_bytes(), &signature)
            .map_err(|_| IapError::InvalidToken("ES256 signature verification failed"))?;

        let payload_bytes = base64url_decode(payload_b64)
            .ok_or(IapError::InvalidToken("invalid JWT payload encoding"))?;
        let claims: IapClaims = serde_json::from_slice(&payload_bytes)
            .map_err(|_| IapError::InvalidToken("invalid JWT payload JSON"))?;
        if claims.iss.as_deref() != Some(IAP_ISSUER) {
            return Err(IapError::InvalidToken("invalid JWT issuer"));
        }
        if claims.aud.as_deref() != Some(self.config.audience.as_str()) {
            return Err(IapError::InvalidToken("invalid JWT audience"));
        }
        let exp = claims
            .exp
            .ok_or(IapError::InvalidToken("missing exp claim"))?;
        if now_unix > exp.saturating_add(CLOCK_SKEW_SECS) {
            return Err(IapError::InvalidToken("JWT expired"));
        }
        let iat = claims
            .iat
            .ok_or(IapError::InvalidToken("missing iat claim"))?;
        if iat > now_unix.saturating_add(CLOCK_SKEW_SECS) {
            return Err(IapError::InvalidToken("JWT issued in the future"));
        }
        if let Some(nbf) = claims.nbf
            && nbf > now_unix.saturating_add(CLOCK_SKEW_SECS)
        {
            return Err(IapError::InvalidToken("JWT not yet valid"));
        }
        if claims.email_verified == Some(false) {
            return Err(IapError::InvalidToken("email is not verified"));
        }
        // Note: Google Cloud Run IAP omits `email_verified` on some valid
        // Google-asserted tokens (`iss == "https://cloud.google.com/iap"`), so
        // missing claims are accepted while explicit `false` is rejected.
        let email = claims
            .email
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .ok_or(IapError::InvalidToken("missing email claim"))?;

        let role = self
            .config
            .role_for_email(&email)
            .ok_or_else(|| IapError::EmailNotAllowed(email.clone()))?;

        Ok(VerifiedIapIdentity { email, role })
    }

    async fn resolve_key(&self, kid: &str) -> Result<VerifyingKey, IapError> {
        let should_refresh = {
            let mut guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            let fresh = guard.fetched_at.is_some_and(|t| t.elapsed() < JWKS_TTL);
            if fresh && let Some(key) = guard.keys.get(kid) {
                return Ok(*key);
            }
            if guard.static_only {
                return Err(IapError::InvalidToken("unknown IAP key id"));
            }
            let rate_ok = guard
                .last_refresh_attempt
                .is_none_or(|t| t.elapsed() >= JWKS_MIN_REFRESH_INTERVAL);
            if !rate_ok {
                return guard
                    .keys
                    .get(kid)
                    .copied()
                    .ok_or(IapError::InvalidToken("unknown IAP key id"));
            }
            guard.last_refresh_attempt = Some(Instant::now());
            true
        };

        if should_refresh {
            let body = tokio::task::spawn_blocking(fetch_jwks_https)
                .await
                .map_err(|e| IapError::JwksUnavailable(e.to_string()))??;
            let parsed = parse_jwk_set(&body)?;
            let mut guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            guard.keys = parsed;
            guard.fetched_at = Some(Instant::now());
            return guard
                .keys
                .get(kid)
                .copied()
                .ok_or(IapError::InvalidToken("unknown IAP key id"));
        }

        Err(IapError::InvalidToken("unknown IAP key id"))
    }
}

#[derive(Debug, Deserialize)]
struct JwtHeader {
    alg: String,
    #[serde(default)]
    kid: Option<String>,
}

#[derive(Debug, Deserialize)]
struct IapClaims {
    #[serde(default)]
    iss: Option<String>,
    #[serde(default)]
    aud: Option<String>,
    #[serde(default)]
    exp: Option<i64>,
    #[serde(default)]
    iat: Option<i64>,
    #[serde(default)]
    nbf: Option<i64>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    email_verified: Option<bool>,
}

fn fetch_jwks_https() -> Result<Vec<u8>, IapError> {
    let mut child = Command::new("curl")
        .args([
            "--proto",
            "=https",
            "--tlsv1.2",
            "--fail",
            "--silent",
            "--show-error",
            "--connect-timeout",
            "3",
            "--max-time",
            "5",
            "--max-redirs",
            "0",
            "--max-filesize",
            &MAX_JWKS_BYTES.to_string(),
            IAP_JWKS_URL,
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| IapError::JwksUnavailable(format!("spawn curl: {e}")))?;
    let (stdout, stderr, status) =
        crate::vertex_embed::read_child_stdout_bounded(&mut child, MAX_JWKS_BYTES)
            .map_err(|e| IapError::JwksUnavailable(e.to_string()))?;
    if !status.success() {
        let stderr = String::from_utf8_lossy(&stderr);
        return Err(IapError::JwksUnavailable(format!(
            "curl exited {}: {}",
            status,
            stderr.trim()
        )));
    }
    Ok(stdout)
}

pub fn parse_jwk_set(json_bytes: &[u8]) -> Result<HashMap<String, VerifyingKey>, IapError> {
    let root: Value = serde_json::from_slice(json_bytes)
        .map_err(|_| IapError::JwksUnavailable("invalid JWKS JSON".to_owned()))?;
    let Some(keys_arr) = root.get("keys").and_then(Value::as_array) else {
        return Err(IapError::JwksUnavailable(
            "JWKS missing keys array".to_owned(),
        ));
    };
    let mut out = HashMap::new();
    for entry in keys_arr {
        if entry.get("kty").and_then(Value::as_str) != Some("EC") {
            continue;
        }
        if entry.get("crv").and_then(Value::as_str) != Some("P-256") {
            continue;
        }
        if let Some(alg) = entry.get("alg").and_then(Value::as_str)
            && alg != "ES256"
        {
            continue;
        }
        let Some(kid) = entry
            .get("kid")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let (Some(x_b64), Some(y_b64)) = (
            entry.get("x").and_then(Value::as_str),
            entry.get("y").and_then(Value::as_str),
        ) else {
            continue;
        };
        let (Some(x), Some(y)) = (base64url_decode(x_b64), base64url_decode(y_b64)) else {
            continue;
        };
        if x.len() != 32 || y.len() != 32 {
            continue;
        }
        let mut sec1 = [0u8; 65];
        sec1[0] = 0x04;
        sec1[1..33].copy_from_slice(&x);
        sec1[33..65].copy_from_slice(&y);
        if let Ok(vk) = VerifyingKey::from_sec1_bytes(&sec1) {
            out.insert(kid.to_owned(), vk);
        }
    }
    if out.is_empty() {
        return Err(IapError::JwksUnavailable(
            "no valid P-256 ES256 keys found".to_owned(),
        ));
    }
    Ok(out)
}

/// Strict unpadded base64url (RFC 4648 §5) decoder.
pub(crate) fn base64url_decode(input: &str) -> Option<Vec<u8>> {
    let bytes = input.as_bytes();
    if bytes.is_empty() || bytes.len() % 4 == 1 {
        return None;
    }
    let val = |b: u8| -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'-' => Some(62),
            b'_' => Some(63),
            _ => None,
        }
    };
    let mut out = Vec::with_capacity((bytes.len() * 3) / 4);
    let mut chunks = bytes.chunks_exact(4);
    for chunk in &mut chunks {
        let (a, b, c, d) = (
            val(chunk[0])?,
            val(chunk[1])?,
            val(chunk[2])?,
            val(chunk[3])?,
        );
        out.push((a << 2) | (b >> 4));
        out.push((b << 4) | (c >> 2));
        out.push((c << 6) | d);
    }
    let rem = chunks.remainder();
    match rem.len() {
        0 => {}
        2 => {
            let (a, b) = (val(rem[0])?, val(rem[1])?);
            if (b & 0x0f) != 0 {
                return None;
            }
            out.push((a << 2) | (b >> 4));
        }
        3 => {
            let (a, b, c) = (val(rem[0])?, val(rem[1])?, val(rem[2])?);
            if (c & 0x03) != 0 {
                return None;
            }
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
        }
        _ => return None,
    }
    Some(out)
}

#[cfg(test)]
pub(crate) fn base64url_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity((bytes.len() * 4).div_ceil(3));
    let mut chunks = bytes.chunks_exact(3);
    for c in &mut chunks {
        out.push(TABLE[(c[0] >> 2) as usize] as char);
        out.push(TABLE[(((c[0] & 0x03) << 4) | (c[1] >> 4)) as usize] as char);
        out.push(TABLE[(((c[1] & 0x0f) << 2) | (c[2] >> 6)) as usize] as char);
        out.push(TABLE[(c[2] & 0x3f) as usize] as char);
    }
    let rem = chunks.remainder();
    if rem.len() == 1 {
        out.push(TABLE[(rem[0] >> 2) as usize] as char);
        out.push(TABLE[((rem[0] & 0x03) << 4) as usize] as char);
    } else if rem.len() == 2 {
        out.push(TABLE[(rem[0] >> 2) as usize] as char);
        out.push(TABLE[(((rem[0] & 0x03) << 4) | (rem[1] >> 4)) as usize] as char);
        out.push(TABLE[((rem[1] & 0x0f) << 2) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::ecdsa::SigningKey;
    use p256::ecdsa::signature::Signer;
    use serde_json::json;

    const AUD: &str = "/projects/349772428000/locations/us-west1/services/frenchadmin-api";

    fn test_keypair() -> (SigningKey, VerifyingKey) {
        let sk = SigningKey::from_slice(&[0x11u8; 32]).unwrap();
        let vk = *sk.verifying_key();
        (sk, vk)
    }

    fn sign_jwt(sk: &SigningKey, header: &Value, payload: &Value) -> String {
        let h = base64url_encode(serde_json::to_string(header).unwrap().as_bytes());
        let p = base64url_encode(serde_json::to_string(payload).unwrap().as_bytes());
        let input = format!("{h}.{p}");
        let sig: Signature = sk.sign(input.as_bytes());
        let s = base64url_encode(&sig.to_bytes());
        format!("{input}.{s}")
    }

    fn verifier_with(vk: VerifyingKey) -> IapVerifier {
        let mut keys = HashMap::new();
        keys.insert("k1".to_owned(), vk);
        let cfg = IapConfig {
            audience: AUD.to_owned(),
            admins: ["admin@example.com".to_owned()].into_iter().collect(),
            reviewers: ["rev@example.com".to_owned()].into_iter().collect(),
            readers: ["read@example.com".to_owned()].into_iter().collect(),
        };
        IapVerifier::with_static_keys(cfg, keys)
    }

    #[tokio::test]
    async fn verifies_valid_es256_and_maps_roles() {
        let (sk, vk) = test_keypair();
        let v = verifier_with(vk);
        let now = 1_800_000_000i64;
        let hdr = json!({ "alg": "ES256", "kid": "k1" });

        for (email, expected_role) in [
            ("Admin@Example.com", Role::Admin),
            ("rev@example.com", Role::Reviewer),
            ("read@example.com", Role::Reader),
        ] {
            let tok = sign_jwt(
                &sk,
                &hdr,
                &json!({
                    "iss": IAP_ISSUER,
                    "aud": AUD,
                    "iat": now - 10,
                    "exp": now + 600,
                    "email": email,
                }),
            );
            let id = v.verify_jwt_at(&tok, now).await.unwrap();
            assert_eq!(id.role, expected_role);
            assert_eq!(id.email, email.to_ascii_lowercase());
        }
    }

    #[tokio::test]
    async fn rejects_bad_alg_aud_iss_exp_sig_kid_and_unlisted_email() {
        let (sk, vk) = test_keypair();
        let v = verifier_with(vk);
        let now = 1_800_000_000i64;
        let good_hdr = json!({ "alg": "ES256", "kid": "k1" });
        let good_payload = json!({
            "iss": IAP_ISSUER,
            "aud": AUD,
            "iat": now - 10,
            "exp": now + 600,
            "email": "admin@example.com",
        });

        // Wrong algorithm
        let bad_alg = sign_jwt(&sk, &json!({ "alg": "RS256", "kid": "k1" }), &good_payload);
        assert!(matches!(
            v.verify_jwt_at(&bad_alg, now).await,
            Err(IapError::InvalidToken(_))
        ));

        // Unknown kid
        let bad_kid = sign_jwt(
            &sk,
            &json!({ "alg": "ES256", "kid": "unknown" }),
            &good_payload,
        );
        assert!(matches!(
            v.verify_jwt_at(&bad_kid, now).await,
            Err(IapError::InvalidToken(_))
        ));

        // Wrong audience
        let mut p = good_payload.clone();
        p["aud"] = json!("/projects/999/locations/us-west1/services/other");
        let bad_aud = sign_jwt(&sk, &good_hdr, &p);
        assert!(matches!(
            v.verify_jwt_at(&bad_aud, now).await,
            Err(IapError::InvalidToken(_))
        ));

        // Wrong issuer
        let mut p = good_payload.clone();
        p["iss"] = json!("https://accounts.google.com");
        let bad_iss = sign_jwt(&sk, &good_hdr, &p);
        assert!(matches!(
            v.verify_jwt_at(&bad_iss, now).await,
            Err(IapError::InvalidToken(_))
        ));

        // Expired token
        let mut p = good_payload.clone();
        p["exp"] = json!(now - 31);
        let expired = sign_jwt(&sk, &good_hdr, &p);
        assert!(matches!(
            v.verify_jwt_at(&expired, now).await,
            Err(IapError::InvalidToken(_))
        ));

        // Unverified email
        let mut p = good_payload.clone();
        p["email_verified"] = json!(false);
        let unverified = sign_jwt(&sk, &good_hdr, &p);
        assert!(matches!(
            v.verify_jwt_at(&unverified, now).await,
            Err(IapError::InvalidToken(_))
        ));

        // Tampered payload
        let good = sign_jwt(&sk, &good_hdr, &good_payload);
        let mut segs: Vec<&str> = good.split('.').collect();
        let fake_p = base64url_encode(
            serde_json::to_string(&json!({
                "iss": IAP_ISSUER,
                "aud": AUD,
                "iat": now - 10,
                "exp": now + 600,
                "email": "rev@example.com",
            }))
            .unwrap()
            .as_bytes(),
        );
        segs[1] = &fake_p;
        assert!(matches!(
            v.verify_jwt_at(&segs.join("."), now).await,
            Err(IapError::InvalidToken(_))
        ));

        // Valid signature, email not in allowlist -> EmailNotAllowed (403)
        let mut p = good_payload;
        p["email"] = json!("stranger@example.com");
        let unlisted = sign_jwt(&sk, &good_hdr, &p);
        assert!(matches!(
            v.verify_jwt_at(&unlisted, now).await,
            Err(IapError::EmailNotAllowed(_))
        ));
    }

    #[test]
    fn parses_p256_jwk_set_round_trip() {
        let (_, vk) = test_keypair();
        let pt = vk.to_encoded_point(false);
        let x = base64url_encode(pt.x().unwrap());
        let y = base64url_encode(pt.y().unwrap());
        let jwks = json!({
            "keys": [
                { "kty": "EC", "crv": "P-256", "alg": "ES256", "use": "sig", "kid": "abc", "x": x, "y": y },
                { "kty": "RSA", "kid": "ignored" }
            ]
        });
        let map = parse_jwk_set(jwks.to_string().as_bytes()).unwrap();
        assert_eq!(map.len(), 1);
        assert_eq!(map.get("abc").unwrap(), &vk);
    }

    #[test]
    fn base64url_rejects_noncanonical_tail() {
        assert!(base64url_decode("AA").is_some());
        assert!(base64url_decode("AB").is_none());
        assert!(base64url_decode("A").is_none());
        assert!(base64url_decode("AA==").is_none());
    }
}
