#!/usr/bin/env bash
# Exercises the Helm chart release steps (CRD injection, version substitution,
# packaging, lint/render for every mode) in a temporary copy.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
REPO="$ROOT"
VERSION="${SLV_VERSION:-777.77.77}"
VERSION="${VERSION#v}"
. "$ROOT/scripts/repo.sh"
REPOSITORY="$(slv_resolve_repository "$REPO")"
REPOSITORY_LOWER="$(printf '%s' "$REPOSITORY" | tr '[:upper:]' '[:lower:]')"
IMAGE_REPOSITORY="${SLV_IMAGE_REPOSITORY:-ghcr.io/${REPOSITORY_LOWER}}"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
CHART="$("$ROOT/scripts/package-chart.sh" "$VERSION" "$IMAGE_REPOSITORY" "$TMP")"
[ -f "$CHART" ]

# `! grep` would not do, because `set -e` ignores its result.
absent() {
  if grep "$@"; then
    echo "helm dry run: this must not be there" >&2
    exit 1
  fi
}

helm template slv "$CHART" > "$TMP/operator.yaml"
helm template slv-job "$CHART" --set mode=job > "$TMP/job.yaml"
helm template slv-cron "$CHART" \
  --set mode=cronjob --set 'cronjob.schedule=0 * * * *' > "$TMP/cronjob.yaml"

# Operator mode: probes, status RBAC, webhook resources, no job resources.
grep -q "kind: Deployment" "$TMP/operator.yaml"
grep -q "kind: ValidatingWebhookConfiguration" "$TMP/operator.yaml"
grep -q "path: /readyz" "$TMP/operator.yaml"
grep -q "path: /healthz" "$TMP/operator.yaml"
grep -q "slvs/status" "$TMP/operator.yaml"
absent "^kind: Job$" "$TMP/operator.yaml"
absent "^kind: CronJob$" "$TMP/operator.yaml"

# Job mode: one-shot Job with configured service account, no operator resources.
grep -q "^kind: Job$" "$TMP/job.yaml"
grep -q "serviceAccountName: slv-serviceaccount" "$TMP/job.yaml"
grep -q 'name: SLV_MODE' "$TMP/job.yaml"
grep -q 'value: "k8s_job"' "$TMP/job.yaml"
absent "^kind: Deployment$" "$TMP/job.yaml"
absent "^kind: ValidatingWebhookConfiguration$" "$TMP/job.yaml"
absent "^kind: Secret$" "$TMP/job.yaml"

# CronJob mode: quoted schedule and no one-shot Job/operator resources.
grep -q "^kind: CronJob$" "$TMP/cronjob.yaml"
grep -Eq 'schedule: "0 \* \* \* \*"' "$TMP/cronjob.yaml"
absent "^kind: Job$" "$TMP/cronjob.yaml"
absent "^kind: Deployment$" "$TMP/cronjob.yaml"

# Replicas always elect a leader, and are allowed to, whatever else is turned off.
helm template slv "$CHART" --namespace vaults \
  --set operator.webhook.disableAutomaticCertManagement=true > "$TMP/operator-leader.yaml"
grep -q -- "--leader-elect=true" "$TMP/operator-leader.yaml"
grep -q 'resourceNames: \["736c7673.slv.sh"\]' "$TMP/operator-leader.yaml"
grep -A3 "^kind: Role$" "$TMP/operator-leader.yaml" | grep "namespace: vaults" >/dev/null
grep -A3 "^kind: RoleBinding$" "$TMP/operator-leader.yaml" | grep "namespace: vaults" >/dev/null
absent "slv-webhook-clusterrole" "$TMP/operator-leader.yaml"
absent "slv-leader-election" "$TMP/job.yaml"
grep -q 'name: SLV_MODE' "$TMP/operator-leader.yaml"
grep -q 'value: "k8s_operator"' "$TMP/operator-leader.yaml"
grep -q "SLV_DISABLE_CERT_ROTATION" "$TMP/operator-leader.yaml"
grep -q 'value: "true"' "$TMP/operator-leader.yaml"

# Invalid mode must fail fast.
if helm template slv "$CHART" --set mode=invalid >"$TMP/invalid.out" 2>"$TMP/invalid.err"; then
  echo "invalid mode unexpectedly rendered" >&2
  exit 1
fi
grep -q "unsupported mode" "$TMP/invalid.err"

# Without the check on apply, nothing of it may be left. The image and the resource definition are there.
helm template slv "$CHART" --set operator.webhook.enabled=false > "$TMP/unchecked.yaml"
absent -Ei "kind: (ValidatingWebhookConfiguration|Service|Secret)$|validatingwebhook|secretName" "$TMP/unchecked.yaml"
grep -q "SLV_DISABLE_WEBHOOKS" "$TMP/unchecked.yaml"
grep -q "image: $IMAGE_REPOSITORY:$VERSION" "$TMP/unchecked.yaml"
grep -q "name: slvs.slv.sh" "$TMP/unchecked.yaml"
echo "helm dry run ok: $VERSION"
