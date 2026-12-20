#!/usr/bin/env bash
# Exercises the Helm chart release steps (CRD injection, version substitution,
# dependency update, packaging, lint/render) in a temporary copy.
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
python3 - "$TMP/charts" "$IMAGE_REPOSITORY" <<'PYRENDER'
import sys
from pathlib import Path
charts, repository = Path(sys.argv[1]), sys.argv[2]
for chart in ("slv-operator", "slv-job"):
    path = charts / chart / "values.yaml"
    text = path.read_text()
    if 'imageRepository: ""' not in text:
        raise SystemExit(f"imageRepository placeholder missing in {path}")
    path.write_text(text.replace('imageRepository: ""', f'imageRepository: "{repository}"'))
PYRENDER
CRD="$ROOT/k8s/crd/slv.sh_slvs.yaml"
[ -f "$CRD" ] || { echo "missing CRD source: $CRD" >&2; exit 1; }
{
  echo '{{- define "slvlib.crd" -}}'
  cat "$CRD"
  echo '{{- end -}}'
} > "$TMP/charts/slv-lib/templates/_crd.tpl"
for chart in slv-lib slv-operator slv-job; do
  sed -i.bak "s/0\\.0\\.0/${VERSION}/g" "$TMP/charts/$chart/Chart.yaml"
  rm -f "$TMP/charts/$chart/Chart.yaml.bak"
done
helm dependency update "$TMP/charts/slv-operator" >/dev/null
helm dependency update "$TMP/charts/slv-job" >/dev/null
mkdir -p "$TMP/dist"
helm package "$TMP/charts/slv-operator" --version "$VERSION" --destination "$TMP/dist" >/dev/null
helm package "$TMP/charts/slv-job" --version "$VERSION" --destination "$TMP/dist" >/dev/null
[ -f "$TMP/dist/slv-operator-$VERSION.tgz" ]
[ -f "$TMP/dist/slv-job-$VERSION.tgz" ]
helm lint "$TMP/charts/slv-operator" >/dev/null
helm lint "$TMP/charts/slv-job" >/dev/null
helm template slv-operator "$TMP/dist/slv-operator-$VERSION.tgz" > "$TMP/operator.yaml"
helm template slv-job "$TMP/dist/slv-job-$VERSION.tgz" > "$TMP/job.yaml"
# Verify readiness/liveness probes and status RBAC on the operator.
grep -q "path: /readyz" "$TMP/operator.yaml"
grep -q "path: /healthz" "$TMP/operator.yaml"
grep -q "slvs/status" "$TMP/operator.yaml"
# With leader election enabled the lease rules must exist even when automatic
# certificate management is disabled, and include the patch verb.
helm template slv-operator "$TMP/dist/slv-operator-$VERSION.tgz" \
  --set replicas=2 --set webhook.disableAutomaticCertManagement=true > "$TMP/operator-leader.yaml"
grep -q "coordination.k8s.io" "$TMP/operator-leader.yaml"
grep -q "patch" "$TMP/operator-leader.yaml"
# Cron expressions must be quoted in rendered CronJob manifests.
helm template slv-job "$TMP/dist/slv-job-$VERSION.tgz" --set 'schedule=0 * * * *' > "$TMP/cronjob.yaml"
grep -Eq 'schedule: "0 \* \* \* \*"' "$TMP/cronjob.yaml"
# Verify generated CRD template contains the SLV CRD and injected chart versions.
grep -q "slvs.slv.sh" "$TMP/charts/slv-lib/templates/_crd.tpl"
grep -q "version: $VERSION" "$TMP/charts/slv-operator/Chart.yaml"
echo "helm dry run ok: $VERSION"
