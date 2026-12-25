#!/usr/bin/env bash
# Incremental delta sync pipeline for FrenchAdmin (official Open Licence 2.0 feeds).
# Runs ingest -> crossref-index -> optional embed -> watch diff via `frenchadmin sync`.
set -euo pipefail

BIN="${FRENCHADMIN_BIN:-./target/release/frenchadmin}"
CORPUS="${1:?usage: sync_deltas.sh <legi|bofip|jade> <archive-path> [sha256]}"
ARCHIVE="${2:?usage: sync_deltas.sh <legi|bofip|jade> <archive-path> [sha256]}"
SHA256="${3:-}"

ARGS=(sync --corpus "$CORPUS" --archive "$ARCHIVE" --run-watch)
if [[ "${ALLOW_PARTIAL:-0}" == "1" ]]; then
  ARGS+=(--allow-partial)
fi
if [[ -n "$SHA256" ]]; then
  ARGS+=(--sha256 "$SHA256")
fi
if [[ -n "${FRENCHADMIN_MODEL_DIR:-}" ]]; then
  ARGS+=(--model-dir "$FRENCHADMIN_MODEL_DIR")
fi
if [[ -n "${FRENCHADMIN_CONFIG:-}" ]]; then
  ARGS=(--config "$FRENCHADMIN_CONFIG" "${ARGS[@]}")
elif [[ -n "${FRENCHADMIN_DB:-}" ]]; then
  ARGS=(--db "$FRENCHADMIN_DB" "${ARGS[@]}")
fi

exec "$BIN" "${ARGS[@]}"
