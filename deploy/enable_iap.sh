#!/usr/bin/env bash
# Enable direct Cloud Run Identity-Aware Proxy (Google Auth) on frenchadmin-api.
#
# Usage:
#   ./deploy/enable_iap.sh --admins "a@example.com,b@example.com" \
#     [--reviewers "c@example.com"] [--readers "d@example.com"]
#
# Prerequisites:
#   1. Rebuild and deploy the container containing crates/server/src/iap.rs
#      (after running `cargo test -p frenchadmin-server` to update Cargo.lock).
#   2. OAuth consent screen configured in Google Cloud Console (APIs & Services ->
#      OAuth consent screen) if your project has not already created one.
set -euo pipefail

PROJECT_ID="${PROJECT_ID:-crmhotep-482020}"
PROJECT_NUMBER="${PROJECT_NUMBER:-349772428000}"
REGION="${REGION:-us-west1}"
SERVICE="${SERVICE:-frenchadmin-api}"

ADMINS=""
REVIEWERS=""
READERS=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --admins) ADMINS="${2:-}"; shift 2 ;;
    --reviewers) REVIEWERS="${2:-}"; shift 2 ;;
    --readers) READERS="${2:-}"; shift 2 ;;
    *) echo "unknown arg: $1" >&2; exit 2 ;;
  esac
done

if [[ -z "$ADMINS" && -z "$REVIEWERS" && -z "$READERS" ]]; then
  echo "error: supply at least one email via --admins, --reviewers, or --readers" >&2
  exit 2
fi

AUDIENCE="/projects/${PROJECT_NUMBER}/locations/${REGION}/services/${SERVICE}"

echo "[1/5] Enabling iap.googleapis.com..."
gcloud services enable iap.googleapis.com --project="$PROJECT_ID"

echo "[2/5] Setting IAP audience & email role allowlists on ${SERVICE}..."
ENV_UPDATES="^;^FRENCHADMIN_IAP_AUDIENCE=${AUDIENCE}"
[[ -n "$ADMINS" ]] && ENV_UPDATES="${ENV_UPDATES};FRENCHADMIN_IAP_ADMINS=${ADMINS}"
[[ -n "$REVIEWERS" ]] && ENV_UPDATES="${ENV_UPDATES};FRENCHADMIN_IAP_REVIEWERS=${REVIEWERS}"
[[ -n "$READERS" ]] && ENV_UPDATES="${ENV_UPDATES};FRENCHADMIN_IAP_READERS=${READERS}"

gcloud run services update "$SERVICE" \
  --project="$PROJECT_ID" \
  --region="$REGION" \
  --iap \
  --update-env-vars="$ENV_UPDATES"

echo "[3/5] Removing allUsers invoker (IAP handles Google Auth edge ingress)..."
gcloud run services remove-iam-policy-binding "$SERVICE" \
  --project="$PROJECT_ID" \
  --region="$REGION" \
  --member=allUsers \
  --role=roles/run.invoker \
  --quiet || true

echo "[4/5] Granting roles/iap.httpsResourceAccessor to configured email(s)..."
IFS=',' read -r -a ALL_EMAILS <<< "${ADMINS},${REVIEWERS},${READERS}"
for raw in "${ALL_EMAILS[@]}"; do
  email="$(printf '%s' "$raw" | xargs)"
  [[ -z "$email" ]] && continue
  echo "      + user:${email}"
  gcloud beta iap web add-iam-policy-binding \
    --project="$PROJECT_ID" \
    --resource-type=cloud-run \
    --region="$REGION" \
    --service="$SERVICE" \
    --member="user:${email}" \
    --role=roles/iap.httpsResourceAccessor \
    --quiet
done

echo "[5/5] Done. Open:"
gcloud run services describe "$SERVICE" --project="$PROJECT_ID" --region="$REGION" --format='value(status.url)'
