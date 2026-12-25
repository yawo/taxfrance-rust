#!/usr/bin/env bash
# PostgreSQL backup / restore verification drill for FrenchAdmin prod profile.
# Usage:
#   scripts/pg_backup_drill.sh <container_name> <db_user> <db_name>
# or (external PostgreSQL via PGURL / psql / pg_dump / pg_restore):
#   PG_URL="postgres://..." scripts/pg_backup_drill.sh

set -euo pipefail

TMP_DIR="$(mktemp -d)"
cleanup() {
  rm -rf "$TMP_DIR"
}
trap cleanup EXIT

if [[ $# -ge 3 ]]; then
  CONTAINER="$1"
  DB_USER="$2"
  DB_NAME="$3"
  RESTORE_DB="${DB_NAME}_restore_drill"
  DUMP_FILE="$TMP_DIR/backup.dump"

  echo "[1/5] Dumping ${DB_NAME} from container ${CONTAINER}..."
  docker exec "$CONTAINER" pg_dump -U "$DB_USER" -d "$DB_NAME" -Fc > "$DUMP_FILE"
  SHA256="$(sha256sum "$DUMP_FILE" | awk '{print $1}')"
  BYTES="$(stat -c%s "$DUMP_FILE")"
  echo "      dump ok: ${BYTES} bytes · sha256:${SHA256}"

  echo "[2/5] Recording source row counts..."
  SRC_COUNTS="$(docker exec "$CONTAINER" psql -U "$DB_USER" -d "$DB_NAME" -Atc "
    SELECT 'schema=' || coalesce((SELECT value FROM schema_meta WHERE key='schema_version'), '0')
      || ',docs=' || (SELECT count(*) FROM legal_document)
      || ',vers=' || (SELECT count(*) FROM document_version)
      || ',units=' || (SELECT count(*) FROM text_unit)
      || ',chunks=' || (SELECT count(*) FROM chunk)
      || ',vecs=' || (SELECT count(*) FROM chunk_vector_bge_m3)
      || ',edges=' || (SELECT count(*) FROM relation_edge)
      || ',mentions=' || (SELECT count(*) FROM reference_mention)
      || ',watches=' || (SELECT count(*) FROM watchlist_entry)
      || ',ext=' || (SELECT count(*) FROM supplementary_document)
      || ',notes=' || (SELECT count(*) FROM cabinet_note)
      || ',dossiers=' || (SELECT count(*) FROM dossier)
      || ',dossier_items=' || (SELECT count(*) FROM dossier_item);")"
  echo "      source:  ${SRC_COUNTS}"

  echo "[3/5] Creating clean restore database ${RESTORE_DB}..."
  docker exec "$CONTAINER" psql -U "$DB_USER" -d postgres -v ON_ERROR_STOP=1 \
    -c "DROP DATABASE IF EXISTS ${RESTORE_DB};" \
    -c "CREATE DATABASE ${RESTORE_DB};" >/dev/null

  echo "[4/5] Restoring dump into ${RESTORE_DB}..."
  docker exec -i "$CONTAINER" pg_restore -U "$DB_USER" -d "$RESTORE_DB" --no-owner --no-acl < "$DUMP_FILE"

  echo "[5/5] Verifying restored row counts and dropping temp database..."
  DST_COUNTS="$(docker exec "$CONTAINER" psql -U "$DB_USER" -d "$RESTORE_DB" -Atc "
    SELECT 'schema=' || coalesce((SELECT value FROM schema_meta WHERE key='schema_version'), '0')
      || ',docs=' || (SELECT count(*) FROM legal_document)
      || ',vers=' || (SELECT count(*) FROM document_version)
      || ',units=' || (SELECT count(*) FROM text_unit)
      || ',chunks=' || (SELECT count(*) FROM chunk)
      || ',vecs=' || (SELECT count(*) FROM chunk_vector_bge_m3)
      || ',edges=' || (SELECT count(*) FROM relation_edge)
      || ',mentions=' || (SELECT count(*) FROM reference_mention)
      || ',watches=' || (SELECT count(*) FROM watchlist_entry)
      || ',ext=' || (SELECT count(*) FROM supplementary_document)
      || ',notes=' || (SELECT count(*) FROM cabinet_note)
      || ',dossiers=' || (SELECT count(*) FROM dossier)
      || ',dossier_items=' || (SELECT count(*) FROM dossier_item);")"
  echo "      restore: ${DST_COUNTS}"
  docker exec "$CONTAINER" psql -U "$DB_USER" -d postgres -v ON_ERROR_STOP=1 \
    -c "DROP DATABASE IF EXISTS ${RESTORE_DB};" >/dev/null

  if [[ "$SRC_COUNTS" != "$DST_COUNTS" ]]; then
    echo "ERROR: row count mismatch after restore!" >&2
    exit 1
  fi
  echo "DRILL PASSED: backup/restore verified identical (${SRC_COUNTS}, sha256:${SHA256})"
else
  : "${PG_URL:?Set PG_URL or pass <container_name> <db_user> <db_name>}"
  DUMP_FILE="$TMP_DIR/backup.dump"
  echo "[1/2] Dumping ${PG_URL}..."
  pg_dump "$PG_URL" -Fc -f "$DUMP_FILE"
  SHA256="$(sha256sum "$DUMP_FILE" | awk '{print $1}')"
  BYTES="$(stat -c%s "$DUMP_FILE")"
  echo "      dump ok: ${BYTES} bytes · sha256:${SHA256}"
  echo "[2/2] Inspecting archive TOC with pg_restore --list..."
  pg_restore --list "$DUMP_FILE" | head -n 20
  echo "DRILL PASSED (TOC check; pass <container_name> <db_user> <db_name> for full restore drill)"
fi
