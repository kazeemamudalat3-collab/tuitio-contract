#!/usr/bin/env bash
# Deploys the Tuitio contracts to Stellar testnet in dependency order and
# writes deployments/testnet-addresses.json only after on-chain hash
# verification succeeds.
#
# The registry must exist before the escrow, because the escrow stores the
# registry address at initialization and consults it on every grant.
#
# Local usage:
#   printf '%s\n' "$SECRET" | stellar keys add tuitio-deployer --secret-key
#   SOURCE=tuitio-deployer ./scripts/deploy_testnet.sh
#
# CI usage:
#   STELLAR_SECRET_KEY=... SKIP_BUILD=1 ./scripts/deploy_testnet.sh
set -euo pipefail
umask 077

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
NETWORK="${NETWORK:-testnet}"
RPC_URL="${STELLAR_RPC_URL:-https://soroban-testnet.stellar.org}"
NETWORK_PASSPHRASE="${STELLAR_NETWORK_PASSPHRASE:-Test SDF Network ; September 2015}"
HORIZON_URL="${STELLAR_HORIZON_URL:-https://horizon-testnet.stellar.org}"
SOURCE="${SOURCE:-tuitio-deployer}"
DISPUTE_WINDOW="${DISPUTE_WINDOW:-604800}"
SKIP_BUILD="${SKIP_BUILD:-0}"
WASM_DIR="${WASM_DIR:-$ROOT/target/wasm-optimized}"
MANIFEST="${MANIFEST:-$ROOT/deployments/testnet-addresses.json}"
SOURCE_COMMIT="${SOURCE_COMMIT:-$(git -C "$ROOT" rev-parse HEAD)}"
DEPLOYED_AT="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
CANDIDATE=""
PENDING_DIR=""

if [[ "$NETWORK" != "testnet" ]]; then
  echo "error: refusing to deploy to '$NETWORK'; this script only deploys to testnet" >&2
  exit 2
fi
if [[ ! "$SOURCE_COMMIT" =~ ^[0-9a-f]{40}$ ]]; then
  echo "error: SOURCE_COMMIT must be a full 40-character commit SHA" >&2
  exit 2
fi
if [[ ! "$DISPUTE_WINDOW" =~ ^[1-9][0-9]*$ ]]; then
  echo "error: DISPUTE_WINDOW must be a positive integer" >&2
  exit 2
fi

cleanup() {
  [[ -n "$PENDING_DIR" && -d "$PENDING_DIR" ]] && rm -rf "$PENDING_DIR"
  [[ -n "$CANDIDATE" && -f "$CANDIDATE" ]] && rm -f "$CANDIDATE"
}
trap cleanup EXIT

for tool in curl jq python3 sha256sum; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "error: required tool '$tool' is not installed" >&2
    exit 2
  fi
done

echo "==> Network:  $NETWORK"
echo "==> RPC:      $RPC_URL"
echo "==> Commit:   $SOURCE_COMMIT"
echo "==> Manifest: $MANIFEST"

if [[ "$SKIP_BUILD" == "1" ]]; then
  for contract in institution_registry tuition_escrow; do
    if [[ ! -f "$WASM_DIR/$contract.wasm" ]]; then
      echo "error: SKIP_BUILD=1 but $WASM_DIR/$contract.wasm is missing" >&2
      exit 2
    fi
  done
else
  "$ROOT/scripts/build_contracts.sh"
fi

echo "==> Checking WASM size budgets"
python3 "$ROOT/scripts/check_wasm_size.py" \
  --config "$ROOT/config/wasm-budgets.json" \
  --wasm-dir "$WASM_DIR"

if [[ -n "${STELLAR_SECRET_KEY:-}" ]]; then
  echo "==> Importing deployer key from STELLAR_SECRET_KEY"
  if ! printf '%s\n' "$STELLAR_SECRET_KEY" \
    | stellar keys add "$SOURCE" --overwrite --secret-key >/dev/null 2>&1; then
    echo "error: could not import STELLAR_SECRET_KEY into the Stellar CLI" >&2
    exit 2
  fi
fi

if ! ADMIN="$(stellar keys address "$SOURCE" 2>/dev/null)"; then
  echo "error: identity '$SOURCE' is unavailable; import the deployer key first" >&2
  exit 2
fi
if [[ ! "$ADMIN" =~ ^G[A-Z2-7]{55}$ ]]; then
  echo "error: derived deployer address is not a valid Stellar account" >&2
  exit 2
fi
echo "==> Deployer / admin: $ADMIN"

account_status() {
  curl -s -o /dev/null -w '%{http_code}' "$HORIZON_URL/accounts/$ADMIN"
}

if [[ "$(account_status)" != "200" ]]; then
  echo "==> Deployer account is not funded; requesting testnet friendbot"
  if ! stellar keys fund "$SOURCE" --network testnet >/dev/null; then
    echo "error: could not fund $ADMIN; fund it manually and retry" >&2
    exit 2
  fi
  sleep 3
  if [[ "$(account_status)" != "200" ]]; then
    echo "error: $ADMIN is still not visible on $HORIZON_URL" >&2
    exit 2
  fi
fi

NET_ARGS=(--rpc-url "$RPC_URL" --network-passphrase "$NETWORK_PASSPHRASE")

deploy_contract() {
  local wasm="$1"
  local label="$2"
  local stderr_file output contract_id
  stderr_file="$(mktemp)"
  if ! output="$(stellar contract deploy \
    --wasm "$wasm" \
    --source-account "$SOURCE" \
    --optimize=false \
    "${NET_ARGS[@]}" 2>"$stderr_file")"; then
    echo "error: deploying $label failed" >&2
    cat "$stderr_file" >&2
    rm -f "$stderr_file"
    exit 1
  fi
  rm -f "$stderr_file"
  contract_id="$(printf '%s\n' "$output" | tail -n1 | tr -d '[:space:]')"
  if [[ ! "$contract_id" =~ ^C[A-Z2-7]{55}$ ]]; then
    echo "error: deploying $label returned an invalid contract id: $contract_id" >&2
    exit 1
  fi
  printf '%s\n' "$contract_id"
}

initialize_contract() {
  local contract_id="$1"
  shift
  if ! stellar contract invoke \
    --id "$contract_id" \
    --source-account "$SOURCE" \
    --send=yes \
    "${NET_ARGS[@]}" \
    -- initialize "$@" >/dev/null; then
    echo "error: initializing $contract_id failed" >&2
    exit 1
  fi
}

echo "==> [1/2] Deploying institution-registry"
REGISTRY_ID="$(deploy_contract "$WASM_DIR/institution_registry.wasm" institution-registry)"
echo "    registry: $REGISTRY_ID"
echo "==> Initializing institution-registry"
initialize_contract "$REGISTRY_ID" --admin "$ADMIN"

echo "==> [2/2] Deploying tuition-escrow"
ESCROW_ID="$(deploy_contract "$WASM_DIR/tuition_escrow.wasm" tuition-escrow)"
echo "    escrow:   $ESCROW_ID"
echo "==> Initializing tuition-escrow"
initialize_contract "$ESCROW_ID" \
  --admin "$ADMIN" \
  --registry "$REGISTRY_ID" \
  --dispute_window "$DISPUTE_WINDOW"

REGISTRY_SHA="$(sha256sum "$WASM_DIR/institution_registry.wasm" | awk '{print $1}')"
ESCROW_SHA="$(sha256sum "$WASM_DIR/tuition_escrow.wasm" | awk '{print $1}')"
RUST_VERSION="$(rustc --version | awk '{print $2}')"
STELLAR_VERSION="$(stellar --version | head -n1 | awk '{print $2}')"
SOROBAN_SDK_VERSION="$(
  python3 - "$ROOT/Cargo.lock" <<'PY'
import re
import sys

text = open(sys.argv[1], encoding="utf-8").read()
match = re.search(r'name = "soroban-sdk"\nversion = "([^"]+)"', text)
if match is None:
    raise SystemExit("error: could not read the soroban-sdk version from Cargo.lock")
print(match.group(1))
PY
)"

PENDING_DIR="$(mktemp -d "${TMPDIR:-/tmp}/tuitio-deploy.XXXXXX")"
REGISTRY_ID="$REGISTRY_ID" \
ESCROW_ID="$ESCROW_ID" \
REGISTRY_SHA="$REGISTRY_SHA" \
ESCROW_SHA="$ESCROW_SHA" \
SOURCE_COMMIT="$SOURCE_COMMIT" \
DEPLOYED_AT="$DEPLOYED_AT" \
RUST_VERSION="$RUST_VERSION" \
STELLAR_VERSION="$STELLAR_VERSION" \
SOROBAN_SDK_VERSION="$SOROBAN_SDK_VERSION" \
python3 - "$PENDING_DIR/deployments.json" <<'PY'
import json
import os
import sys

built_with = {
    "rust": os.environ["RUST_VERSION"],
    "stellar_cli": os.environ["STELLAR_VERSION"],
    "soroban_sdk": os.environ["SOROBAN_SDK_VERSION"],
}
records = {
    "institution_registry": {
        "contract_id": os.environ["REGISTRY_ID"],
        "package": "institution-registry",
        "artifact": "institution_registry.wasm",
        "sha256": os.environ["REGISTRY_SHA"],
        "source_commit": os.environ["SOURCE_COMMIT"],
        "deployed_at": os.environ["DEPLOYED_AT"],
        "built_with": built_with,
    },
    "tuition_escrow": {
        "contract_id": os.environ["ESCROW_ID"],
        "package": "tuition-escrow",
        "artifact": "tuition_escrow.wasm",
        "sha256": os.environ["ESCROW_SHA"],
        "source_commit": os.environ["SOURCE_COMMIT"],
        "deployed_at": os.environ["DEPLOYED_AT"],
        "built_with": built_with,
    },
}
with open(sys.argv[1], "w", encoding="utf-8") as handle:
    json.dump(records, handle, indent=2)
    handle.write("\n")
PY

CANDIDATE="$(mktemp "$ROOT/deployments/.testnet-addresses.XXXXXX")"
CURRENT_ARGS=()
if [[ -f "$MANIFEST" ]]; then
  CURRENT_ARGS=(--current "$MANIFEST")
fi

echo "==> Writing candidate manifest"
python3 "$ROOT/scripts/update_deployment_manifest.py" \
  --output "$CANDIDATE" \
  "${CURRENT_ARGS[@]}" \
  --deployments "$PENDING_DIR/deployments.json" \
  --network "$NETWORK" \
  --rpc-url "$RPC_URL" \
  --network-passphrase "$NETWORK_PASSPHRASE" \
  --source-commit "$SOURCE_COMMIT" \
  --deployed-at "$DEPLOYED_AT" \
  --admin "$ADMIN" \
  --dispute-window-seconds "$DISPUTE_WINDOW"

echo "==> Verifying deployed WASM bytecode against the candidate manifest"
python3 "$ROOT/scripts/verify_wasm_hashes.py" \
  --manifest "$CANDIDATE" \
  --wasm-dir "$WASM_DIR" \
  --fetch-onchain \
  --stellar-bin stellar

mv "$CANDIDATE" "$MANIFEST"
CANDIDATE=""

cat <<SUMMARY

================================================================
 Tuitio deployed to $NETWORK
================================================================

Source commit:  $SOURCE_COMMIT
Admin:          $ADMIN
Registry:       $REGISTRY_ID
Escrow:         $ESCROW_ID
Registry WASM:  sha256:$REGISTRY_SHA
Escrow WASM:    sha256:$ESCROW_SHA
Manifest:       $MANIFEST
Legacy record:  deployments/testnet.json (not modified)

Frontend/backend values:
NEXT_PUBLIC_STELLAR_NETWORK=$NETWORK
NEXT_PUBLIC_REGISTRY_CONTRACT_ID=$REGISTRY_ID
NEXT_PUBLIC_ESCROW_CONTRACT_ID=$ESCROW_ID
NEXT_PUBLIC_SOROBAN_RPC_URL=$RPC_URL

Explorer:
  https://stellar.expert/explorer/$NETWORK/contract/$REGISTRY_ID
  https://stellar.expert/explorer/$NETWORK/contract/$ESCROW_ID
================================================================
SUMMARY
