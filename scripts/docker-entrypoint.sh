#!/usr/bin/env bash
set -euo pipefail
umask 077

: "${FRENCHADMIN_POSTGRES_URL:?FRENCHADMIN_POSTGRES_URL is required (inject via Secret Manager)}"

PORT="${PORT:-8080}"
ARTIFACT_DIR="${FRENCHADMIN_ARTIFACT_DIR:-/var/lib/frenchadmin/artifacts}"
ALLOW_PARTIAL="${FRENCHADMIN_ALLOW_PARTIAL:-false}"
EMBED_PROVIDER="${FRENCHADMIN_EMBED_PROVIDER:-onnx}"
if [[ -n "${FRENCHADMIN_SPACE_ID:-}" ]]; then
  SPACE_ID="$FRENCHADMIN_SPACE_ID"
elif [[ "$EMBED_PROVIDER" == "vertex" ]]; then
  SPACE_ID="vertex-gemini-embedding-001-1024"
else
  SPACE_ID="bge-m3-onnx-int8-ort2"
fi
MODEL_DIR="${FRENCHADMIN_MODEL_DIR:-}"
MODE="${1:-serve}"

# Escape backslashes and double quotes for TOML basic strings.
toml_escape() {
  local s="$1"
  if [[ "$s" == *$'\n'* || "$s" == *$'\r'* ]]; then
    echo "error: config value must not contain newlines" >&2
    exit 1
  fi
  s="${s//\\/\\\\}"
  s="${s//\"/\\\"}"
  printf '%s' "$s"
}

ESC_PG_URL="$(toml_escape "$FRENCHADMIN_POSTGRES_URL")"
ESC_ART_DIR="$(toml_escape "$ARTIFACT_DIR")"

CFG="$(mktemp /tmp/frenchadmin-prod.XXXXXX.toml)"
chmod 0600 "$CFG"

# Clean up transient config for oneshot commands; `serve` uses `exec`.
trap 'rm -f "$CFG"' EXIT

if [[ "$MODE" == "serve" ]]; then
  cat >"$CFG" <<EOF
[storage]
profile = "prod"
postgres_url = "${ESC_PG_URL}"
artifact_dir = "${ESC_ART_DIR}"

[ingest]
require_checksum = true
allow_partial_generation = ${ALLOW_PARTIAL}
worker_count = 4
batch_size = 32
retention_days = 90

[network]
allowed_hosts = ["echanges.dila.gouv.fr", "bofip.impots.gouv.fr", "data.economie.gouv.fr", "api.piste.gouv.fr"]
allow_http = false
timeout_seconds = 60
bytes_per_second = 5242880
max_download_bytes = 2147483648
retries = 3
retry_backoff_ms = 500

[privacy]
bind = "0.0.0.0:${PORT}"
allow_remote = true
require_auth_for_remote = true
hosted_generation_enabled = false
retain_user_queries = false
auth_token_env = "FRENCHADMIN_TOKEN_ADMIN"
tls_terminated_by_proxy = true

[retrieval]
default_max_hops = 1
require_facts_date_for_applicability = true
EOF

  shift || true
  ARGS=(--config "$CFG" serve --addr "0.0.0.0:${PORT}" --allow-remote --embed-provider "$EMBED_PROVIDER" --space-id "$SPACE_ID")
  if [[ "$EMBED_PROVIDER" != "vertex" && -n "$MODEL_DIR" && -d "$MODEL_DIR" ]]; then
    ARGS+=(--model-dir "$MODEL_DIR")
  fi
  exec /usr/local/bin/frenchadmin "${ARGS[@]}" "$@"
else
  cat >"$CFG" <<EOF
[storage]
profile = "prod"
postgres_url = "${ESC_PG_URL}"
artifact_dir = "${ESC_ART_DIR}"

[ingest]
require_checksum = true
allow_partial_generation = ${ALLOW_PARTIAL}
worker_count = 4
batch_size = 32
retention_days = 90

[network]
allowed_hosts = ["echanges.dila.gouv.fr", "bofip.impots.gouv.fr", "data.economie.gouv.fr", "api.piste.gouv.fr"]
allow_http = false
timeout_seconds = 60
bytes_per_second = 5242880
max_download_bytes = 2147483648
retries = 3
retry_backoff_ms = 500

[privacy]
bind = "127.0.0.1:${PORT}"
allow_remote = false
require_auth_for_remote = true
hosted_generation_enabled = false
retain_user_queries = false
tls_terminated_by_proxy = true

[retrieval]
default_max_hops = 1
require_facts_date_for_applicability = true
EOF

  # Run without `exec` so the EXIT trap removes the temp config file.
  /usr/local/bin/frenchadmin --config "$CFG" "$@"
fi
