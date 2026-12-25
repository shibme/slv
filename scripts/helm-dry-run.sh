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
command -v helm >/dev/null 2>&1 || { echo "helm not installed" >&2; exit 1; }
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
cp -R "$ROOT/charts" "$TMP/charts"
python3 - "$TMP/charts/slv/values.yaml" "$IMAGE_REPOSITORY" <<'PYRENDER'
import sys
from pathlib import Path
path, repository = Path(sys.argv[1]), sys.argv[2]
text = path.read_text()
if 'imageRepository: ""' not in text:
    raise SystemExit(f"imageRepository placeholder missing in {path}")
path.write_text(text.replace('imageRepository: ""', f'imageRepository: "{repository}"'))
PYRENDER
CRD="$ROOT/k8s/crd/slv.sh_slvs.yaml"
[ -f "$CRD" ] || { echo "missing CRD source: $CRD" >&2; exit 1; }
{
  echo '{{- define "slv.crd" -}}'
  cat "$CRD"
  echo '{{- end -}}'
} > "$TMP/charts/slv/templates/_crd.tpl"
sed -i.bak "s/0\\.0\\.0/${VERSION}/g" "$TMP/charts/slv/Chart.yaml"
rm -f "$TMP/charts/slv/Chart.yaml.bak"
helm lint "$TMP/charts/slv" >/dev/null
mkdir -p "$TMP/dist"
helm package "$TMP/charts/slv" --version "$VERSION" --destination "$TMP/dist" >/dev/null
[ -f "$TMP/dist/slv-$VERSION.tgz" ]

helm template slv "$TMP/dist/slv-$VERSION.tgz" > "$TMP/operator.yaml"
helm template slv-job "$TMP/dist/slv-$VERSION.tgz" --set mode=job > "$TMP/job.yaml"
helm template slv-cron "$TMP/dist/slv-$VERSION.tgz" \
  --set mode=cronjob --set 'cronjob.schedule=0 * * * *' > "$TMP/cronjob.yaml"

# Operator mode: probes, status RBAC, webhook resources, no job resources.
grep -q "kind: Deployment" "$TMP/operator.yaml"
grep -q "kind: ValidatingWebhookConfiguration" "$TMP/operator.yaml"
grep -q "path: /readyz" "$TMP/operator.yaml"
grep -q "path: /healthz" "$TMP/operator.yaml"
grep -q "slvs/status" "$TMP/operator.yaml"
! grep -q "^kind: Job$" "$TMP/operator.yaml"
! grep -q "^kind: CronJob$" "$TMP/operator.yaml"

# Job mode: one-shot Job with configured service account, no operator resources.
grep -q "^kind: Job$" "$TMP/job.yaml"
grep -q "serviceAccountName: slv-serviceaccount" "$TMP/job.yaml"
grep -q 'name: SLV_MODE' "$TMP/job.yaml"
grep -q 'value: "k8s_job"' "$TMP/job.yaml"
! grep -q "^kind: Deployment$" "$TMP/job.yaml"
! grep -q "^kind: ValidatingWebhookConfiguration$" "$TMP/job.yaml"
! grep -q "^kind: Secret$" "$TMP/job.yaml"

# CronJob mode: quoted schedule and no one-shot Job/operator resources.
grep -q "^kind: CronJob$" "$TMP/cronjob.yaml"
grep -Eq 'schedule: "0 \* \* \* \*"' "$TMP/cronjob.yaml"
! grep -q "^kind: Job$" "$TMP/cronjob.yaml"
! grep -q "^kind: Deployment$" "$TMP/cronjob.yaml"

# With leader election enabled the lease rules must exist even when automatic
# certificate management is disabled, and include the patch verb.
helm template slv "$TMP/dist/slv-$VERSION.tgz" \
  --set operator.replicas=2 \
  --set operator.webhook.disableAutomaticCertManagement=true > "$TMP/operator-leader.yaml"
grep -q "coordination.k8s.io" "$TMP/operator-leader.yaml"
grep -q "patch" "$TMP/operator-leader.yaml"
grep -q 'name: SLV_MODE' "$TMP/operator-leader.yaml"
grep -q 'value: "k8s_operator"' "$TMP/operator-leader.yaml"
grep -q "SLV_DISABLE_CERT_ROTATION" "$TMP/operator-leader.yaml"
grep -q 'value: "true"' "$TMP/operator-leader.yaml"

# Invalid mode must fail fast.
if helm template slv "$TMP/dist/slv-$VERSION.tgz" --set mode=invalid >"$TMP/invalid.out" 2>"$TMP/invalid.err"; then
  echo "invalid mode unexpectedly rendered" >&2
  exit 1
fi
grep -q "unsupported mode" "$TMP/invalid.err"

# Verify generated CRD template contains the SLV CRD and injected chart version.
grep -q "slvs.slv.sh" "$TMP/charts/slv/templates/_crd.tpl"
grep -q "version: $VERSION" "$TMP/charts/slv/Chart.yaml"
echo "helm dry run ok: $VERSION"
