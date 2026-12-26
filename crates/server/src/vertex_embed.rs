//! Opt-in Google Cloud Vertex AI embedding backend (`gemini-embedding-001`).
//!
//! Disabled by default (local `BgeM3OnnxEmbedder` stays the default). Enable
//! explicitly with `--embed-provider vertex` or `FRENCHADMIN_EMBED_PROVIDER=vertex`.
//!
//! Privacy note:
//! - Public corpus chunks (LEGI/JADE/BOFiP) are Etalab Open Licence 2.0 open data.
//! - When enabled on `frenchadmin serve`, user search query text is sent over
//!   HTTPS to your configured GCP project's Vertex AI endpoint
//!   (`https://<location>-aiplatform.googleapis.com/...`) using IAM auth from
//!   the Cloud Run metadata server (no API keys stored).

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use frenchadmin_domain::ChunkId;
use frenchadmin_retrieval::{
    Embedder, EmbeddingInput, EmbeddingOutput, EmbeddingSpace, EmbeddingSpaceState, VectorError,
    l2_normalize, validate_dense_vector,
};
use serde_json::{Value, json};
use uuid::Uuid;

pub const DEFAULT_VERTEX_LOCATION: &str = "us-west1";
pub const DEFAULT_VERTEX_MODEL: &str = "gemini-embedding-001";
pub const DEFAULT_VERTEX_SPACE_ID: &str = "vertex-gemini-embedding-001-1024";
pub const VERTEX_DIMS: usize = 1024;

const METADATA_TOKEN_URL: &str =
    "http://metadata.google.internal/computeMetadata/v1/instance/service-accounts/default/token";
const TOKEN_REFRESH_MARGIN: Duration = Duration::from_secs(300);
const DEFAULT_TOKEN_TTL: Duration = Duration::from_secs(3000);
const MAX_RETRIES: u32 = 5;
const MAX_INSTANCE_CHARS: usize = 7500;

#[derive(Clone, Debug)]
pub struct VertexEmbedConfig {
    pub project: String,
    pub location: String,
    pub model: String,
    pub space_id: String,
    pub dimensions: usize,
    pub chunker_version: String,
}

impl VertexEmbedConfig {
    pub fn new(
        project: impl Into<String>,
        location: impl Into<String>,
        model: impl Into<String>,
        space_id: impl Into<String>,
        chunker_version: impl Into<String>,
    ) -> Result<Self, VectorError> {
        let project = project.into().trim().to_owned();
        let location = location.into().trim().to_owned();
        let model = model.into().trim().to_owned();
        let space_id = space_id.into().trim().to_owned();
        if !is_safe_segment(&project, true) {
            return Err(VectorError::RuntimeUnavailable(format!(
                "invalid Vertex project id: {project:?}"
            )));
        }
        if !is_safe_segment(&location, false) {
            return Err(VectorError::RuntimeUnavailable(format!(
                "invalid Vertex location: {location:?}"
            )));
        }
        if !is_safe_segment(&model, false) {
            return Err(VectorError::RuntimeUnavailable(format!(
                "invalid Vertex model name: {model:?}"
            )));
        }
        if space_id.is_empty() {
            return Err(VectorError::RuntimeUnavailable(
                "Vertex space_id must not be empty".to_owned(),
            ));
        }
        Ok(Self {
            project,
            location,
            model,
            space_id,
            dimensions: VERTEX_DIMS,
            chunker_version: chunker_version.into(),
        })
    }

    pub fn from_env(chunker_version: impl Into<String>) -> Result<Self, VectorError> {
        let project = std::env::var("FRENCHADMIN_VERTEX_PROJECT")
            .or_else(|_| std::env::var("GOOGLE_CLOUD_PROJECT"))
            .map_err(|_| {
                VectorError::RuntimeUnavailable(
                    "FRENCHADMIN_VERTEX_PROJECT (or GOOGLE_CLOUD_PROJECT) is required for vertex embed provider"
                        .to_owned(),
                )
            })?;
        let location = std::env::var("FRENCHADMIN_VERTEX_LOCATION")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_VERTEX_LOCATION.to_owned());
        let model = std::env::var("FRENCHADMIN_VERTEX_MODEL")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_VERTEX_MODEL.to_owned());
        let space_id = std::env::var("FRENCHADMIN_SPACE_ID")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_VERTEX_SPACE_ID.to_owned());
        Self::new(project, location, model, space_id, chunker_version)
    }

    pub fn predict_url(&self) -> String {
        format!(
            "https://{loc}-aiplatform.googleapis.com/v1/projects/{proj}/locations/{loc}/publishers/google/models/{model}:predict",
            loc = self.location,
            proj = self.project,
            model = self.model,
        )
    }
}

struct CachedToken {
    token: String,
    expires_at: Instant,
}

pub struct VertexEmbedder {
    config: VertexEmbedConfig,
    space: EmbeddingSpace,
    token_cache: Mutex<Option<CachedToken>>,
}

impl VertexEmbedder {
    pub fn new(config: VertexEmbedConfig) -> Self {
        let space = EmbeddingSpace {
            space_id: config.space_id.clone(),
            model_name: format!("vertex/{}", config.model),
            model_revision: "v1".to_owned(),
            model_sha256: "vertex-managed".to_owned(),
            tokenizer_sha256: "vertex-managed".to_owned(),
            runtime: "vertex-ai".to_owned(),
            runtime_version: "v1".to_owned(),
            dimensions: config.dimensions,
            normalized: true,
            metric: "cosine".to_owned(),
            chunker_version: config.chunker_version.clone(),
            input_template_version: "vertex-retrieval-v1".to_owned(),
            state: EmbeddingSpaceState::Validated,
        };
        Self {
            config,
            space,
            token_cache: Mutex::new(None),
        }
    }

    fn access_token(&self, force_refresh: bool) -> Result<String, VectorError> {
        if let Ok(explicit) = std::env::var("FRENCHADMIN_VERTEX_TOKEN") {
            let trimmed = explicit.trim();
            if !trimmed.is_empty() {
                return Ok(trimmed.to_owned());
            }
        }
        {
            let guard = self.token_cache.lock().unwrap_or_else(|e| e.into_inner());
            if !force_refresh
                && let Some(cached) = guard.as_ref()
                && Instant::now() < cached.expires_at
            {
                return Ok(cached.token.clone());
            }
        }
        let (token, ttl) = fetch_metadata_token()?;
        let expires_at = Instant::now() + ttl.saturating_sub(TOKEN_REFRESH_MARGIN);
        let mut guard = self.token_cache.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(CachedToken {
            token: token.clone(),
            expires_at,
        });
        Ok(token)
    }

    fn predict_recursive(
        &self,
        inputs: &[EmbeddingInput],
        task_type: &str,
    ) -> Result<Vec<EmbeddingOutput>, VectorError> {
        if inputs.is_empty() {
            return Ok(Vec::new());
        }
        let url = self.config.predict_url();
        let instances: Vec<Value> = inputs
            .iter()
            .map(|inp| {
                json!({
                    "content": truncate_chars(&inp.text, MAX_INSTANCE_CHARS),
                    "task_type": task_type,
                })
            })
            .collect();
        let payload = json!({
            "instances": instances,
            "parameters": {
                "outputDimensionality": self.config.dimensions,
                "autoTruncate": true,
            }
        });
        let body_bytes = serde_json::to_vec(&payload)
            .map_err(|e| VectorError::RuntimeUnavailable(format!("serialize payload: {e}")))?;

        let mut force_refresh = false;
        let mut backoff_ms = 500u64;
        for attempt in 0..=MAX_RETRIES {
            let token = self.access_token(force_refresh)?;
            force_refresh = false;
            let (status, resp_body) = post_json_https(&url, &token, &body_bytes)?;
            match status {
                200..=299 => {
                    return parse_predict_response(&resp_body, inputs, self.config.dimensions);
                }
                401 if attempt == 0 => {
                    force_refresh = true;
                    continue;
                }
                400 if inputs.len() > 1 => {
                    let mid = inputs.len() / 2;
                    let mut left = self.predict_recursive(&inputs[..mid], task_type)?;
                    let right = self.predict_recursive(&inputs[mid..], task_type)?;
                    left.extend(right);
                    return Ok(left);
                }
                429 | 500..=599 if attempt < MAX_RETRIES => {
                    tracing::warn!(
                        status,
                        attempt,
                        batch_len = inputs.len(),
                        backoff_ms,
                        "retrying transient Vertex AI embedding error"
                    );
                    thread::sleep(Duration::from_millis(backoff_ms));
                    backoff_ms = (backoff_ms * 2).min(15_000);
                }
                _ => {
                    let snippet: String = String::from_utf8_lossy(&resp_body)
                        .chars()
                        .take(300)
                        .collect();
                    return Err(VectorError::RuntimeUnavailable(format!(
                        "Vertex AI predict HTTP {status}: {snippet}"
                    )));
                }
            }
        }
        Err(VectorError::RuntimeUnavailable(
            "Vertex AI predict exhausted retries".to_owned(),
        ))
    }
}

impl Embedder for VertexEmbedder {
    fn space(&self) -> &EmbeddingSpace {
        &self.space
    }

    fn embed(&self, inputs: &[EmbeddingInput]) -> Result<Vec<EmbeddingOutput>, VectorError> {
        self.predict_recursive(inputs, "RETRIEVAL_DOCUMENT")
    }

    fn embed_query(&self, query: &str) -> Result<EmbeddingOutput, VectorError> {
        let mut outs = self.predict_recursive(
            &[EmbeddingInput {
                chunk_id: ChunkId(Uuid::nil()),
                text: query.to_owned(),
            }],
            "RETRIEVAL_QUERY",
        )?;
        outs.pop().ok_or(VectorError::EmptyVector)
    }
}

pub(crate) fn is_safe_segment(s: &str, allow_colon: bool) -> bool {
    !s.is_empty()
        && s != "."
        && !s.contains("..")
        && !s.starts_with('.')
        && !s.ends_with('.')
        && s.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || b == b'-'
                || b == b'_'
                || b == b'.'
                || (allow_colon && b == b':')
        })
}

pub(crate) fn truncate_chars(text: &str, max_chars: usize) -> &str {
    match text.char_indices().nth(max_chars) {
        Some((idx, _)) => &text[..idx],
        None => text,
    }
}

fn parse_predict_response(
    body: &[u8],
    inputs: &[EmbeddingInput],
    expected_dim: usize,
) -> Result<Vec<EmbeddingOutput>, VectorError> {
    let root: Value = serde_json::from_slice(body)
        .map_err(|e| VectorError::RuntimeUnavailable(format!("invalid Vertex JSON: {e}")))?;
    let preds = root
        .get("predictions")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            VectorError::RuntimeUnavailable("Vertex response missing predictions array".to_owned())
        })?;
    if preds.len() != inputs.len() {
        return Err(VectorError::RuntimeUnavailable(format!(
            "Vertex prediction count mismatch: expected {}, got {}",
            inputs.len(),
            preds.len()
        )));
    }
    let mut out = Vec::with_capacity(preds.len());
    for (pred, inp) in preds.iter().zip(inputs.iter()) {
        let vals = pred
            .pointer("/embeddings/values")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                VectorError::RuntimeUnavailable(
                    "Vertex prediction missing embeddings.values".to_owned(),
                )
            })?;
        let mut dense = Vec::with_capacity(vals.len());
        for v in vals {
            let f = v.as_f64().ok_or_else(|| {
                VectorError::RuntimeUnavailable("Vertex embedding value is not a number".to_owned())
            })? as f32;
            dense.push(f);
        }
        validate_dense_vector(&dense, expected_dim)?;
        // Truncated MRL outputs (outputDimensionality < 3072) must be L2-normalized.
        l2_normalize(&mut dense);
        out.push(EmbeddingOutput {
            chunk_id: inp.chunk_id,
            dense,
            sparse: Vec::new(),
        });
    }
    Ok(out)
}

const MAX_METADATA_BYTES: usize = 64 * 1024;
const MAX_HTTPS_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

pub(crate) fn read_child_stdout_bounded(
    child: &mut std::process::Child,
    max_bytes: usize,
) -> Result<(Vec<u8>, Vec<u8>, std::process::ExitStatus), VectorError> {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut out_handle = child.stdout.take();
    let mut err_handle = child.stderr.take();
    let err_thread = std::thread::spawn(move || {
        if let Some(mut s) = err_handle.take() {
            let _ = s.by_ref().take(64 * 1024).read_to_end(&mut stderr);
        }
        stderr
    });
    let mut exceeded = false;
    if let Some(mut s) = out_handle.take() {
        let limit = (max_bytes as u64).saturating_add(1);
        s.by_ref()
            .take(limit)
            .read_to_end(&mut stdout)
            .map_err(|e| VectorError::RuntimeUnavailable(format!("read curl stdout: {e}")))?;
        if stdout.len() > max_bytes {
            exceeded = true;
            let _ = child.kill();
        }
    }
    let status = child
        .wait()
        .map_err(|e| VectorError::RuntimeUnavailable(format!("wait curl: {e}")))?;
    let stderr = err_thread.join().unwrap_or_default();
    if exceeded {
        return Err(VectorError::RuntimeUnavailable(format!(
            "HTTP response exceeded size cap of {max_bytes} bytes"
        )));
    }
    Ok((stdout, stderr, status))
}

pub(crate) fn fetch_metadata_token() -> Result<(String, Duration), VectorError> {
    // Uses curl with strict connect/total/size caps to avoid pulling a second HTTP/TLS
    // stack into the workspace while bounding memory even for chunked responses.
    let mut child = Command::new("curl")
        .args([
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
            &MAX_METADATA_BYTES.to_string(),
            "-H",
            "Metadata-Flavor: Google",
            METADATA_TOKEN_URL,
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| VectorError::RuntimeUnavailable(format!("spawn curl (metadata): {e}")))?;
    let (stdout, stderr, status) = read_child_stdout_bounded(&mut child, MAX_METADATA_BYTES)?;
    if !status.success() {
        let stderr = String::from_utf8_lossy(&stderr);
        return Err(VectorError::RuntimeUnavailable(format!(
            "metadata token fetch failed ({}): {}",
            status,
            stderr.trim()
        )));
    }
    let v: Value = serde_json::from_slice(&stdout)
        .map_err(|e| VectorError::RuntimeUnavailable(format!("metadata token JSON: {e}")))?;
    let token = v
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            VectorError::RuntimeUnavailable("metadata response missing access_token".to_owned())
        })?
        .to_owned();
    let ttl = v
        .get("expires_in")
        .and_then(Value::as_u64)
        .map(Duration::from_secs)
        .unwrap_or(DEFAULT_TOKEN_TTL);
    Ok((token, ttl))
}

struct TempHeaderFile(std::path::PathBuf);

impl TempHeaderFile {
    fn create(header_name: &str, header_value: &str) -> Result<Self, VectorError> {
        let path = std::env::temp_dir().join(format!("fa-hdr-{}.tmp", Uuid::new_v4()));
        #[cfg(unix)]
        let mut file = {
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
                .map_err(|e| VectorError::RuntimeUnavailable(format!("create header file: {e}")))?
        };
        #[cfg(not(unix))]
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|e| VectorError::RuntimeUnavailable(format!("create header file: {e}")))?;
        writeln!(file, "{header_name}: {header_value}")
            .and_then(|()| writeln!(file, "Content-Type: application/json"))
            .map_err(|e| {
                let _ = std::fs::remove_file(&path);
                VectorError::RuntimeUnavailable(format!("write header file: {e}"))
            })?;
        Ok(Self(path))
    }
}

impl Drop for TempHeaderFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub(crate) fn post_json_https(
    url: &str,
    bearer_token: &str,
    body: &[u8],
) -> Result<(u16, Vec<u8>), VectorError> {
    post_json_https_with_header_timeout(
        url,
        "Authorization",
        &format!("Bearer {bearer_token}"),
        body,
        60,
    )
}

pub(crate) fn post_json_https_with_header_timeout(
    url: &str,
    header_name: &str,
    header_value: &str,
    body: &[u8],
    timeout_secs: u64,
) -> Result<(u16, Vec<u8>), VectorError> {
    let hdr = TempHeaderFile::create(header_name, header_value)?;
    let hdr_arg = format!("@{}", hdr.0.display());
    let timeout_arg = timeout_secs.clamp(1, 120).to_string();
    let max_size_arg = MAX_HTTPS_RESPONSE_BYTES.to_string();
    let mut child = Command::new("curl")
        .args([
            "--proto",
            "=https",
            "--tlsv1.2",
            "--silent",
            "--show-error",
            "--connect-timeout",
            "10",
            "--max-time",
            &timeout_arg,
            "--max-redirs",
            "0",
            "--max-filesize",
            &max_size_arg,
            "--header",
            &hdr_arg,
            "--data-binary",
            "@-",
            "-w",
            "\n%{http_code}",
            url,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| VectorError::RuntimeUnavailable(format!("spawn curl (vertex): {e}")))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(body)
            .map_err(|e| VectorError::RuntimeUnavailable(format!("write curl stdin: {e}")))?;
    }
    let (stdout, stderr, status_exit) =
        read_child_stdout_bounded(&mut child, MAX_HTTPS_RESPONSE_BYTES)?;
    if !status_exit.success() {
        let stderr = String::from_utf8_lossy(&stderr);
        return Err(VectorError::RuntimeUnavailable(format!(
            "curl exited {}: {}",
            status_exit,
            stderr.trim()
        )));
    }
    let Some(split) = stdout.iter().rposition(|&b| b == b'\n') else {
        return Err(VectorError::RuntimeUnavailable(
            "unexpected curl output without HTTP status".to_owned(),
        ));
    };
    let status_str = std::str::from_utf8(&stdout[split + 1..])
        .map_err(|_| VectorError::RuntimeUnavailable("invalid HTTP status utf8".to_owned()))?
        .trim();
    let status = status_str.parse::<u16>().map_err(|_| {
        VectorError::RuntimeUnavailable(format!("invalid HTTP status {status_str:?}"))
    })?;
    Ok((status, stdout[..split].to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_config_and_builds_url() {
        let cfg = VertexEmbedConfig::new(
            "crmhotep-482020",
            "us-west1",
            "gemini-embedding-001",
            DEFAULT_VERTEX_SPACE_ID,
            "m0-chars-v1",
        )
        .unwrap();
        assert_eq!(
            cfg.predict_url(),
            "https://us-west1-aiplatform.googleapis.com/v1/projects/crmhotep-482020/locations/us-west1/publishers/google/models/gemini-embedding-001:predict"
        );
        assert!(VertexEmbedConfig::new("bad/proj", "us-west1", "m", "s", "c").is_err());
        assert!(VertexEmbedConfig::new("..", "us-west1", "m", "s", "c").is_err());
        assert!(VertexEmbedConfig::new(".", "us-west1", "m", "s", "c").is_err());
        assert!(VertexEmbedConfig::new("a..b", "us-west1", "m", "s", "c").is_err());
        assert!(VertexEmbedConfig::new(".hidden", "us-west1", "m", "s", "c").is_err());
        assert!(VertexEmbedConfig::new("proj.", "us-west1", "m", "s", "c").is_err());
        assert!(VertexEmbedConfig::new("ok", "us-west1?x=1", "m", "s", "c").is_err());
    }

    #[test]
    fn parses_and_normalizes_predict_response() {
        let mut raw = vec![0.0_f64; VERTEX_DIMS];
        raw[0] = 3.0;
        raw[1] = 4.0;
        let body = serde_json::to_vec(&json!({
            "predictions": [{
                "embeddings": { "values": raw }
            }]
        }))
        .unwrap();
        let inputs = vec![EmbeddingInput {
            chunk_id: ChunkId(Uuid::nil()),
            text: "CGI".to_owned(),
        }];
        let outs = parse_predict_response(&body, &inputs, VERTEX_DIMS).unwrap();
        assert_eq!(outs.len(), 1);
        assert_eq!(outs[0].dense.len(), VERTEX_DIMS);
        assert!((outs[0].dense[0] - 0.6).abs() < 1e-5);
        assert!((outs[0].dense[1] - 0.8).abs() < 1e-5);
        assert!(outs[0].sparse.is_empty());
    }

    #[test]
    fn truncate_chars_is_utf8_safe() {
        assert_eq!(truncate_chars("éàùç", 2), "éà");
        assert_eq!(truncate_chars("abc", 10), "abc");
    }
}
