#!/usr/bin/env bash
# Packages the Helm chart for a version. Releases, the dry run and the tests in a cluster all use it.
#
# Usage: scripts/package-chart.sh <version> <image repository> <output directory>
#
# The chart in the repository has no resource definition, version or image repository. They are added
# to a copy, and the result is <output directory>/slv-<version>.tgz.
set -euo pipefail
[ "$#" -eq 3 ] || { sed -n '2,7p' "$0" >&2; exit 2; }
VERSION="${1#v}"
IMAGE_REPOSITORY="$2"
OUTPUT="$3"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
command -v helm >/dev/null 2>&1 || { echo "helm not installed" >&2; exit 1; }
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
cp -R "$ROOT/charts/slv" "$TMP/slv"
{
  echo '{{- define "slv.crd" -}}'
  cat "$ROOT/k8s/crd/slv.sh_slvs.yaml"
  echo '{{- end -}}'
} > "$TMP/slv/templates/_crd.tpl"
python3 - "$TMP/slv" "$VERSION" "$IMAGE_REPOSITORY" <<'PY'
import sys
from pathlib import Path

chart, version, repository = Path(sys.argv[1]), sys.argv[2], sys.argv[3]
for name, placeholder, value in [
    ("Chart.yaml", "0.0.0", version),
    ("values.yaml", 'imageRepository: ""', f'imageRepository: "{repository}"'),
]:
    text = (chart / name).read_text()
    if placeholder not in text:
        raise SystemExit(f"placeholder {placeholder!r} missing in {name}")
    (chart / name).write_text(text.replace(placeholder, value))
PY
helm lint "$TMP/slv" >/dev/null
mkdir -p "$OUTPUT"
helm package "$TMP/slv" --version "$VERSION" --destination "$OUTPUT" >/dev/null
echo "$OUTPUT/slv-$VERSION.tgz"
