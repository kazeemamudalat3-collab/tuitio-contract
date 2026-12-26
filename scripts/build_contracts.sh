#!/usr/bin/env bash
# Canonical optimized WASM build used by size checks, hash verification,
# API documentation, and testnet deployment.
#
# Usage:
#   ./scripts/build_contracts.sh
#   ./scripts/build_contracts.sh --source-dir /path/to/checkout --out-dir /tmp/out --no-spec
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SOURCE_DIR=""
OUT_DIR=""
SPEC_DIR=""
TARGET_DIR=""
BUILD_SPECS=1

usage() {
  cat <<'USAGE'
Build every deployable Soroban contract with the pinned toolchain.

Options:
  --source-dir DIR   Repository checkout to build (default: this checkout)
  --out-dir DIR      Where to copy optimized .wasm files
                     (default: <source>/target/wasm-optimized)
  --spec-dir DIR     Where to write <contract>.json spec files
                     (default: <source>/target/spec)
  --target-dir DIR   Cargo target directory (default: <source>/target)
  --no-spec          Do not generate contract spec JSON
  -h, --help         Show this help
USAGE
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --source-dir)
      SOURCE_DIR="${2:?--source-dir needs a value}"
      shift 2
      ;;
    --out-dir)
      OUT_DIR="${2:?--out-dir needs a value}"
      shift 2
      ;;
    --spec-dir)
      SPEC_DIR="${2:?--spec-dir needs a value}"
      shift 2
      ;;
    --target-dir)
      TARGET_DIR="${2:?--target-dir needs a value}"
      shift 2
      ;;
    --no-spec)
      BUILD_SPECS=0
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "error: unknown argument $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

SOURCE_DIR="${SOURCE_DIR:-$ROOT}"
SOURCE_DIR="$(cd "$SOURCE_DIR" && pwd)"
OUT_DIR="${OUT_DIR:-$SOURCE_DIR/target/wasm-optimized}"
SPEC_DIR="${SPEC_DIR:-$SOURCE_DIR/target/spec}"
TARGET_DIR="${TARGET_DIR:-$SOURCE_DIR/target}"

for tool in cargo stellar jq sha256sum; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "error: required tool '$tool' is not installed" >&2
    exit 2
  fi
done

EXPECTED_RUST="$(sed -n 's/^channel = "\(.*\)"/\1/p' "$SOURCE_DIR/rust-toolchain.toml" | head -n1)"
if [[ -z "$EXPECTED_RUST" ]]; then
  echo "error: $SOURCE_DIR/rust-toolchain.toml does not pin a channel" >&2
  exit 2
fi
ACTUAL_RUST="$(rustc --version | awk '{print $2}')"
if [[ "$ACTUAL_RUST" != "$EXPECTED_RUST" ]]; then
  echo "error: Rust $ACTUAL_RUST is active, but this checkout pins $EXPECTED_RUST" >&2
  exit 2
fi
if ! rustup target list --installed | grep -qx wasm32v1-none; then
  echo "error: wasm32v1-none target is not installed; run: rustup target add wasm32v1-none" >&2
  exit 2
fi

EXPECTED_STELLAR="${STELLAR_CLI_VERSION:-27.0.0}"
ACTUAL_STELLAR="$(stellar --version | head -n1 | awk '{print $2}')"
if [[ "$ACTUAL_STELLAR" != "$EXPECTED_STELLAR" ]]; then
  echo "error: Stellar CLI $ACTUAL_STELLAR is active, but this repository pins $EXPECTED_STELLAR" >&2
  exit 2
fi

cd "$SOURCE_DIR"
export CARGO_TARGET_DIR="$TARGET_DIR"

mapfile -t CONTRACTS < <(
  cargo metadata --no-deps --format-version 1 \
    | jq -r '.packages[] | .targets[] | select(.kind | index("cdylib")) | .name' \
    | sort -u
)
if [[ ${#CONTRACTS[@]} -eq 0 ]]; then
  echo "error: no cdylib contract targets found in $SOURCE_DIR" >&2
  exit 2
fi

mkdir -p "$OUT_DIR" "$TARGET_DIR"
rm -f "$OUT_DIR"/*.wasm

echo "==> Building ${#CONTRACTS[@]} contract(s) with Rust $ACTUAL_RUST and Stellar CLI $ACTUAL_STELLAR"
stellar contract build --locked --manifest-path "$SOURCE_DIR/Cargo.toml" --out-dir "$OUT_DIR"

for contract in "${CONTRACTS[@]}"; do
  if [[ ! -f "$OUT_DIR/$contract.wasm" ]]; then
    echo "error: build did not produce $OUT_DIR/$contract.wasm" >&2
    exit 1
  fi
done

if [[ "$BUILD_SPECS" -eq 1 ]]; then
  mkdir -p "$SPEC_DIR"
  rm -f "$SPEC_DIR"/*.json
  for contract in "${CONTRACTS[@]}"; do
    stellar contract info interface \
      --wasm "$OUT_DIR/$contract.wasm" \
      --output json-formatted \
      > "$SPEC_DIR/$contract.json" 2>/dev/null
    if [[ ! -s "$SPEC_DIR/$contract.json" ]]; then
      echo "error: spec generation produced no output for $contract" >&2
      exit 1
    fi
  done
fi

echo
printf '%-28s %12s  %s\n' "Contract" "Bytes" "SHA-256"
printf '%-28s %12s  %s\n' "----------------------------" "------------" "----------------------------------------------------------------"
for contract in "${CONTRACTS[@]}"; do
  artifact="$OUT_DIR/$contract.wasm"
  printf '%-28s %12s  %s\n' "$contract" "$(stat -c %s "$artifact")" "$(sha256sum "$artifact" | awk '{print $1}')"
done
echo
echo "Optimized artifacts: $OUT_DIR"
if [[ "$BUILD_SPECS" -eq 1 ]]; then
  echo "Contract specs:      $SPEC_DIR"
fi
