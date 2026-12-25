#!/usr/bin/env bash
# Parameterized EU data-residency migration script for FrenchAdmin (e.g. us-west1 -> europe-west9).
#
# Does NOT delete source-region resources. Defaults to --dry-run unless --apply is passed.
#
# Usage:
#   ./deploy/migrate_region.sh --target-region europe-west9 [--sql-tier db-custom-2-7680] [--dry-run|--apply]
set -euo pipefail

PROJECT_ID="${PROJECT_ID:-crmhotep-482020}"
PROJECT_NUMBER="${PROJECT_NUMBER:-349772428000}"
SRC_REGION="${SRC_REGION:-us-west1}"
TARGET_REGION=""
SQL_TIER="${SQL_TIER:-db-g1-small}"
APPLY=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --target-region) TARGET_REGION="${2:-}"; shift 2 ;;
    --sql-tier) SQL_TIER="${2:-}"; shift 2 ;;
    --apply) APPLY=1; shift ;;
    --dry-run) APPLY=0; shift ;;
    *) echo "unknown arg: $1" >&2; exit 2 ;;
  esac
done

case "$TARGET_REGION" in
  europe-west9|europe-west1|europe-west3|europe-west4) ;;
  *) echo "error: --target-region must be an EU region (europe-west9, europe-west1, europe-west3, europe-west4)" >&2; exit 2 ;;
esac

SQL_SRC="frenchadmin-pg"
SQL_DST="frenchadmin-pg-${TARGET_REGION}"
BUCKET_SRC="${PROJECT_ID}-frenchadmin-data"
BUCKET_DST="${PROJECT_ID}-frenchadmin-data-${TARGET_REGION}"
REPO="frenchadmin"
RUN_SA="frenchadmin-run@${PROJECT_ID}.iam.gserviceaccount.com"
TAG="${IMAGE_TAG:-$(git rev-parse --short HEAD)}"
DST_IMAGE="${TARGET_REGION}-docker.pkg.dev/${PROJECT_ID}/${REPO}/frenchadmin:${TAG}"

run() {
  if [[ "$APPLY" == "1" ]]; then
    echo "+ $*"
    "$@"
  else
    echo "[dry-run] $*"
  fi
}

echo "=== FrenchAdmin EU Migration Plan: ${SRC_REGION} -> ${TARGET_REGION} (apply=${APPLY}) ==="
run gcloud artifacts repositories create "$REPO" \
  --project="$PROJECT_ID" --repository-format=docker --location="$TARGET_REGION" \
  --description="FrenchAdmin Rust runtime images (EU)"

run gcloud storage buckets create "gs://${BUCKET_DST}" \
  --project="$PROJECT_ID" --location="$TARGET_REGION" \
  --uniform-bucket-level-access --public-access-prevention
run gcloud storage buckets update "gs://${BUCKET_DST}" --versioning
run gcloud storage buckets add-iam-policy-binding "gs://${BUCKET_DST}" \
  --member="serviceAccount:${RUN_SA}" --role="roles/storage.objectAdmin"
run gcloud storage rsync -r "gs://${BUCKET_SRC}/models" "gs://${BUCKET_DST}/models"

run gcloud builds submit . \
  --project="$PROJECT_ID" --config=cloudbuild.yaml \
  --substitutions="_REGION=${TARGET_REGION},_REPO=${REPO},_TAG=${TAG}"

run gcloud sql instances create "$SQL_DST" \
  --project="$PROJECT_ID" --database-version=POSTGRES_17 \
  --region="$TARGET_REGION" --tier="$SQL_TIER" \
  --storage-type=SSD --storage-size=20GB --storage-auto-increase \
  --backup-start-time=03:00 --enable-point-in-time-recovery \
  --retained-backups-count=7 \
  --database-flags=cloudsql.iam_authentication=on

echo "[manual step] 1. Export ${SQL_SRC} via pg_dump -Fc (scripts/pg_backup_drill.sh / Cloud SQL proxy) and pg_restore into ${SQL_DST}."
echo "[manual step] 2. Create a regional secret frenchadmin-pg-url-${TARGET_REGION} pointing to ${SQL_DST} (127.0.0.1:5432 via sidecar)."
echo "[manual step] 3. Deploy frenchadmin-api, frenchadmin-ingest, and frenchadmin-embed in ${TARGET_REGION} using ${DST_IMAGE} and FRENCHADMIN_VERTEX_LOCATION=${TARGET_REGION}."
echo "[manual step] 4. Run ./deploy/enable_iap.sh with REGION=${TARGET_REGION} and verify browser SSO + /api/v1/search."
echo "[manual step] 5. Switch DNS / users, verify backups, then delete ${SRC_REGION} resources only after sign-off."
