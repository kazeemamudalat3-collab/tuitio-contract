#!/usr/bin/env bash
# Build the contracts twice in isolated target directories and compare hashes.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TMP="$(mktemp -d "${TMPDIR:-/tmp}/tuitio-repro.XXXXXX")"
cleanup() {
  rm -rf "$TMP"
}
trap cleanup EXIT

for index in 1 2; do
  echo "==> Independent build $index"
  if ! "$ROOT/scripts/build_contracts.sh" \
    --out-dir "$TMP/out$index" \
    --target-dir "$TMP/target$index" \
    --no-spec \
    > "$TMP/build$index.log" 2>&1; then
    echo "error: independent build $index failed" >&2
    cat "$TMP/build$index.log" >&2
    exit 1
  fi
done

shopt -s nullglob
artifacts=("$TMP/out1"/*.wasm)
if [[ ${#artifacts[@]} -eq 0 ]]; then
  echo "error: no WASM artifacts were produced" >&2
  exit 1
fi

echo
printf '%-28s %-64s  %s\n' "Contract" "SHA-256" "Result"
printf '%-28s %-64s  %s\n' "----------------------------" "----------------------------------------------------------------" "------"
failed=0
for artifact in "${artifacts[@]}"; do
  name="$(basename "$artifact")"
  first="$(sha256sum "$artifact" | awk '{print $1}')"
  second_artifact="$TMP/out2/$name"
  if [[ ! -f "$second_artifact" ]]; then
    printf '%-28s %-64s  %s\n' "${name%.wasm}" "$first" "MISSING"
    failed=1
    continue
  fi
  second="$(sha256sum "$second_artifact" | awk '{print $1}')"
  if [[ "$first" == "$second" ]]; then
    printf '%-28s %-64s  %s\n' "${name%.wasm}" "$first" "ok"
  else
    printf '%-28s %-64s  %s\n' "${name%.wasm}" "$first" "DIFFERS"
    echo "::error::$name differs between two independent builds" >&2
    failed=1
  fi
done

if [[ $failed -ne 0 ]]; then
  echo "Reproducible build check failed." >&2
  exit 1
fi

echo
echo "Two independent builds produced identical WASM hashes."
