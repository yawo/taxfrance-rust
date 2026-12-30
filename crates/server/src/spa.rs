//! Static asset & SPA fallback serving for the compiled LégiTaxe web UI (`web/dist`).
//!
//! Resolves assets safely (path-canonicalized inside the configured dist root),
//! attaches strict CSP / security headers, applies immutable caching to hashed
//! `/assets/*` files, and falls back to the embedded legacy UI (`INDEX_HTML`)
//! when `web/dist` is absent (e.g. bare `cargo test`).

use std::path::{Path, PathBuf};

use axum::body::Body;
use axum::http::header::{
    CACHE_CONTROL, CONTENT_TYPE, REFERRER_POLICY, X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
};
use axum::http::{HeaderValue, StatusCode, Uri};
use axum::response::{Html, IntoResponse, Response};

const CSP_HEADER: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; font-src 'self'; img-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; base-uri 'self'";

pub fn resolve_web_dist() -> Option<PathBuf> {
    let candidates = [
        std::env::var("FRENCHADMIN_WEB_DIST")
            .ok()
            .map(PathBuf::from),
        Some(PathBuf::from("web/dist")),
        Some(PathBuf::from("/app/web/dist")),
    ];
    for path in candidates.into_iter().flatten() {
        if path.join("index.html").is_file()
            && let Ok(canon) = std::fs::canonicalize(&path)
        {
            return Some(canon);
        }
    }
    None
}

pub(crate) fn apply_security_headers(res: &mut Response, cache: &'static str) {
    let headers = res.headers_mut();
    headers.insert(
        "content-security-policy",
        HeaderValue::from_static(CSP_HEADER),
    );
    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    headers.insert(X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static(cache));
}

fn mime_for(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("ico") => "image/x-icon",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

pub async fn serve_spa(dist_root: Option<&Path>, uri: Uri, legacy_html: &'static str) -> Response {
    let Some(root) = dist_root else {
        let mut res = Html(legacy_html).into_response();
        apply_security_headers(&mut res, "no-cache");
        return res;
    };

    let req_path = uri.path().trim_start_matches('/');
    // Never mask missing API / metrics / probe endpoints with index.html.
    if req_path.starts_with("api/")
        || req_path == "metrics"
        || req_path == "readyz"
        || req_path == "healthz"
    {
        return StatusCode::NOT_FOUND.into_response();
    }

    if !req_path.is_empty() && !req_path.contains("..") {
        let root_owned = root.to_path_buf();
        let req_owned = req_path.to_owned();
        let loaded = tokio::task::spawn_blocking(move || {
            let candidate = root_owned.join(&req_owned);
            let canon = std::fs::canonicalize(&candidate).ok()?;
            if !canon.starts_with(&root_owned) || !canon.is_file() {
                return None;
            }
            let bytes = std::fs::read(&canon).ok()?;
            Some((canon, bytes))
        })
        .await
        .ok()
        .flatten();
        if let Some((canon, bytes)) = loaded {
            let cache = if req_path.starts_with("assets/") {
                "public, max-age=31536000, immutable"
            } else {
                "no-cache"
            };
            let mut res = Response::builder()
                .status(StatusCode::OK)
                .header(CONTENT_TYPE, mime_for(&canon))
                .body(Body::from(bytes))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
            apply_security_headers(&mut res, cache);
            return res;
        }
    }

    // SPA client-side route fallback -> index.html
    let index_path = root.join("index.html");
    let index_bytes = tokio::task::spawn_blocking(move || std::fs::read(&index_path))
        .await
        .ok()
        .and_then(Result::ok);
    match index_bytes {
        Some(bytes) => {
            let mut res = Response::builder()
                .status(StatusCode::OK)
                .header(CONTENT_TYPE, "text/html; charset=utf-8")
                .body(Body::from(bytes))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
            apply_security_headers(&mut res, "no-cache");
            res
        }
        None => {
            let mut res = Html(legacy_html).into_response();
            apply_security_headers(&mut res, "no-cache");
            res
        }
    }
}
