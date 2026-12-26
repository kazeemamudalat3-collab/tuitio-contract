# Testnet-to-mainnet promotion runbook

This page is the controlled procedure for promoting the Tuitio contracts from
Stellar testnet to Stellar mainnet. Both contracts are **non-upgradeable**, so
promotion is a fresh deployment of the exact source commit that was built,
verified, and exercised on testnet — not an in-place migration. Mainnet
deployments are manual and require two people: an operator executing the steps
and a reviewer checking each result before the next step.

Automation deliberately stops at testnet. `scripts/deploy_testnet.sh` refuses
any network other than `testnet`, the `Deploy Stellar testnet` workflow only
targets testnet, and `scripts/verify_wasm_hashes.py` only accepts a testnet
manifest. Do not bypass those guards, rename the network in a testnet manifest,
or reuse testnet keys or addresses. Use the manual procedure below.

## Deployment model and wiring

The contracts deploy in a fixed dependency order:

1. `institution-registry` is deployed and initialized with the registry admin.
   `initialize` stores the admin and starts the institution count at zero.
2. `tuition-escrow` is deployed and initialized with its own admin, the
   **registry contract ID**, and the dispute window. The escrow stores those
   values in its instance `Config`; it calls the registry's `is_verified` and
   `payout_of` functions on grant creation and settlement.

Wiring is one-way: the escrow knows the registry, but the registry has no escrow
address, setter, or reverse call. The escrow's registry address and admin cannot
be changed after initialization, and the registry admin can only be changed
through the registry's two-step handover (`propose_admin` / `accept_admin`).

Both `initialize` functions are callable **once and require no authorization**.
That is intentional for deployment but creates a front-running window between
deploying and initializing. Prepare the commands first and run the deploy and
initialize pair promptly in a private terminal, then verify the stored values
immediately. If a contract is initialized with unexpected values, do not use it;
deploy fresh contracts and follow [Failure handling and rollback](#failure-handling-and-rollback).

## 1. Freeze and verify the promotion candidate

Promote a commit recorded as deployed and verified on testnet, never an
unverified branch tip. If a newer commit is being promoted, let the automated
testnet deployment workflow record and verify it first. Freeze the candidate
from the authoritative testnet manifest on `origin/main` in a clean checkout:

```bash
set -euo pipefail
umask 077

git fetch origin --tags
test -z "$(git status --porcelain)"
TESTNET_MANIFEST_COMMIT="$(git rev-parse origin/main)"
CANDIDATE_COMMIT="$(
  git show "$TESTNET_MANIFEST_COMMIT:deployments/testnet-addresses.json" \
    | jq -r '.source_commit'
)"
[[ "$CANDIDATE_COMMIT" =~ ^[0-9a-f]{40}$ ]]
git checkout --detach "$CANDIDATE_COMMIT"
test "$(git rev-parse HEAD)" = "$CANDIDATE_COMMIT"
test -z "$(git status --porcelain)"
```

Confirm the pinned toolchain and target are active:

```bash
rustc --version            # must report 1.96.0 for this repository pin
rustup target list --installed | grep -qx wasm32v1-none
stellar --version | head -n1   # must report stellar 27.0.0
```

Run the release gates from the clean checkout. In addition to the quick build
commands, run every gate in [.github/workflows/ci.yml](../../.github/workflows/ci.yml)
and [CONTRIBUTING.md](../../CONTRIBUTING.md); the artifact-critical commands are:

```bash
cargo fmt --all -- --check
python3 scripts/check_dependency_pins.py
cargo clippy --all-targets --all-features -- -D warnings
cargo test --locked
python3 -m unittest discover -s scripts/tests -v
./scripts/build_contracts.sh
python3 scripts/validate_manifests.py
python3 scripts/check_wasm_size.py
python3 scripts/generate_api_reference.py --check
./scripts/check_reproducible_build.sh
python3 scripts/verify_wasm_hashes.py \
  --manifest deployments/testnet-addresses.json \
  --build-source \
  --fetch-onchain
```

Also run the production-dependency testutils check from `ci.yml`: `cargo tree
--workspace --target wasm32v1-none --edges normal,build,features` must not
contain `soroban-sdk feature "testutils"`. Stop immediately if the tree is
dirty, the toolchain differs, a gate fails, or the recorded source commit cannot
be rebuilt. Do not promote a commit with failing testnet verification.

The mainnet deployment must use the exact optimized artifacts whose hashes are
already recorded on testnet. Confirm the local artifacts match the testnet
manifest:

```bash
for contract in institution_registry tuition_escrow; do
  expected="$(jq -r ".wasm[\"$contract\"].sha256" deployments/testnet-addresses.json)"
  actual="$(sha256sum "target/wasm-optimized/$contract.wasm" | awk '{print $1}')"
  printf '%s expected=%s actual=%s\n' "$contract" "$expected" "$actual"
  test "$expected" = "$actual"
done
```

Record this evidence in the promotion PR: candidate commit, testnet manifest
commit (`$TESTNET_MANIFEST_COMMIT`), green CI run URL, local artifact hashes,
and reviewer sign-off. The same WASM bytes will be used on mainnet.

## 2. Prepare and verify mainnet parameters and keys

Use dedicated mainnet credentials, never testnet keys. Keep secrets in a
password manager or secret manager; never put them in the repository, a
manifest, shell history, or CI logs. Prefer distinct mainnet accounts for the
registry admin and the escrow admin (they are intentionally separate roles).
The escrow admin is immutable for the life of the escrow contract; the registry
admin can be handed over, but both roles must be under approved custody and
recoverable before deployment.

Decide and record all values before deploying:

```bash
export NETWORK_PASSPHRASE="Public Global Stellar Network ; September 2015"
export RPC_URL="<approved mainnet Soroban RPC URL>"
export HORIZON_URL="https://horizon.stellar.org"
export DEPLOYER="tuitio-mainnet-deployer"
export EXPECTED_DEPLOYER_ADDRESS="<G... approved mainnet deployer address>"
export REGISTRY_ADMIN="<G... approved mainnet registry admin address>"
export ESCROW_ADMIN="<G... approved mainnet escrow admin address>"
export DISPUTE_WINDOW="<approved positive dispute window in seconds>"
```

Validate the parameters and confirm both endpoints are actually mainnet. The
passphrase check catches a testnet URL or a misconfigured custom network before
any transaction is signed:

```bash
test "$NETWORK_PASSPHRASE" = "Public Global Stellar Network ; September 2015"
[[ "$EXPECTED_DEPLOYER_ADDRESS" =~ ^G[A-Z2-7]{55}$ ]]
[[ "$REGISTRY_ADMIN" =~ ^G[A-Z2-7]{55}$ ]]
[[ "$ESCROW_ADMIN" =~ ^G[A-Z2-7]{55}$ ]]
[[ "$DISPUTE_WINDOW" =~ ^[1-9][0-9]*$ ]]

rpc_passphrase="$(
  curl -fsS -X POST "$RPC_URL" \
    -H 'Content-Type: application/json' \
    -d '{"jsonrpc":"2.0","id":1,"method":"getNetwork"}' \
    | jq -r '.result.passphrase'
)"
test "$rpc_passphrase" = "$NETWORK_PASSPHRASE"
test "$(curl -fsS "$HORIZON_URL" | jq -r '.network_passphrase')" = "$NETWORK_PASSPHRASE"
```

- `DISPUTE_WINDOW` is in seconds and must be positive. The testnet default is
  `604800` (7 days); do not assume that value is approved for mainnet.
- Record the approved mainnet registry admin, escrow admin, and dispute window
  in the promotion PR. If custody policy uses the same account for both roles,
  set both variables to that address and record both fields explicitly.
- Confirm the approved signing process can authorise transactions for both admin
  addresses. The deployer pays fees and submits transactions and does not have
  to be either admin; admin secrets do not need to be imported into the
  deployer's shell.

Import the deployer key without echoing it, then confirm the derived address
matches the approved account and is funded:

```bash
# Load MAINNET_DEPLOYER_SECRET from the approved secret manager; do not put it
# in shell history, a file in the repository, or a log.
! stellar keys address "$DEPLOYER" >/dev/null 2>&1
printf '%s\n' "$MAINNET_DEPLOYER_SECRET" \
  | stellar keys add "$DEPLOYER" --secret-key
DEPLOYER_ADDRESS="$(stellar keys address "$DEPLOYER")"
printf '%s\n' "$DEPLOYER_ADDRESS"
test "$DEPLOYER_ADDRESS" = "$EXPECTED_DEPLOYER_ADDRESS"
test "$(curl -sS -o /dev/null -w '%{http_code}' \
  "$HORIZON_URL/accounts/$DEPLOYER_ADDRESS")" = 200
```

Use a fresh local identity name rather than overwriting an existing one. There
is no mainnet friendbot. Before starting, fund the deployer account with enough
XLM for both contract deployments, both initializations, contract data/rent
reserves, and transaction fees; if the account is not funded, stop and arrange
funding.

## 3. Deploy and initialize in dependency order

Set the network arguments used by every command:

```bash
NET_ARGS=(--rpc-url "$RPC_URL" --network-passphrase "$NETWORK_PASSPHRASE")
```

Do not use `scripts/deploy_testnet.sh` for this step: it refuses non-testnet
networks and writes only the testnet manifest. Use the following manual sequence
from the clean, verified checkout. Pass `--optimize=false` because the artifacts
must be the already-verified `target/wasm-optimized/` files, not a new build.

### 3.1 Deploy and initialize `institution-registry`

```bash
REGISTRY_ID="$(
  stellar contract deploy \
    --wasm target/wasm-optimized/institution_registry.wasm \
    --source-account "$DEPLOYER" \
    --optimize=false \
    "${NET_ARGS[@]}" \
  | tail -n1 | tr -d '[:space:]'
)"
printf '%s\n' "$REGISTRY_ID"
[[ "$REGISTRY_ID" =~ ^C[A-Z2-7]{55}$ ]]

stellar contract invoke \
  --id "$REGISTRY_ID" \
  --source-account "$DEPLOYER" \
  --send=yes \
  "${NET_ARGS[@]}" \
  -- initialize --admin "$REGISTRY_ADMIN"
```

Immediately verify the registry before deploying the escrow:

```bash
stellar contract invoke \
  --id "$REGISTRY_ID" \
  --source-account "$DEPLOYER" \
  --send=no \
  "${NET_ARGS[@]}" \
  -- admin          # must equal $REGISTRY_ADMIN

stellar contract invoke \
  --id "$REGISTRY_ID" \
  --source-account "$DEPLOYER" \
  --send=no \
  "${NET_ARGS[@]}" \
  -- count          # must be 0
```

### 3.2 Deploy and initialize `tuition-escrow`

```bash
ESCROW_ID="$(
  stellar contract deploy \
    --wasm target/wasm-optimized/tuition_escrow.wasm \
    --source-account "$DEPLOYER" \
    --optimize=false \
    "${NET_ARGS[@]}" \
  | tail -n1 | tr -d '[:space:]'
)"
printf '%s\n' "$ESCROW_ID"
[[ "$ESCROW_ID" =~ ^C[A-Z2-7]{55}$ ]]
test "$ESCROW_ID" != "$REGISTRY_ID"

stellar contract invoke \
  --id "$ESCROW_ID" \
  --source-account "$DEPLOYER" \
  --send=yes \
  "${NET_ARGS[@]}" \
  -- initialize \
    --admin "$ESCROW_ADMIN" \
    --registry "$REGISTRY_ID" \
    --dispute_window "$DISPUTE_WINDOW"
```

Immediately verify the wiring and initial state:

```bash
stellar contract invoke \
  --id "$ESCROW_ID" \
  --source-account "$DEPLOYER" \
  --send=no \
  "${NET_ARGS[@]}" \
  -- get_config

stellar contract invoke \
  --id "$ESCROW_ID" \
  --source-account "$DEPLOYER" \
  --send=no \
  "${NET_ARGS[@]}" \
  -- next_grant_id    # must be 0
```

`get_config` must report `admin == $ESCROW_ADMIN`, `registry == $REGISTRY_ID`,
and `dispute_window == $DISPUTE_WINDOW`. Confirm the registry admin and count
again if any step was delayed or a transaction result was ambiguous. If a value
is wrong, or a contract was initialized by someone else, do not record the
addresses or publish a manifest; treat the deployment as failed and follow
[Failure handling and rollback](#failure-handling-and-rollback).

## 4. Verify the deployed bytecode

Fetch each deployed WASM from the mainnet RPC and compare its SHA-256 with both
the locally built artifact and the testnet-verified hash:

```bash
VERIFY_DIR="$(mktemp -d)"
trap 'rm -rf "$VERIFY_DIR"' EXIT

for contract in institution_registry tuition_escrow; do
  if [ "$contract" = institution_registry ]; then
    contract_id="$REGISTRY_ID"
  else
    contract_id="$ESCROW_ID"
  fi

  stellar contract fetch \
    --id "$contract_id" \
    --rpc-url "$RPC_URL" \
    --network-passphrase "$NETWORK_PASSPHRASE" \
    --out-file "$VERIFY_DIR/$contract.wasm"

  expected_hash="$(jq -r ".wasm[\"$contract\"].sha256" deployments/testnet-addresses.json)"
  local_hash="$(sha256sum "target/wasm-optimized/$contract.wasm" | awk '{print $1}')"
  onchain_hash="$(sha256sum "$VERIFY_DIR/$contract.wasm" | awk '{print $1}')"
  printf '%s expected=%s local=%s on-chain=%s\n' \
    "$contract" "$expected_hash" "$local_hash" "$onchain_hash"
  test "$local_hash" = "$expected_hash"
  test "$onchain_hash" = "$expected_hash"
done
```

Stop if either fetch fails or any hash differs. Never publish an address record
that cannot be matched to the source build and the testnet-verified artifact.

## 5. Record mainnet addresses

Address bookkeeping is separate for each network. Do not overwrite
`deployments/testnet-addresses.json` or the legacy `deployments/testnet.json`:
testnet remains the staging and verification record. Never copy a testnet
contract ID into a mainnet record.

| Record | Location | Rule |
| --- | --- | --- |
| Authoritative testnet manifest | `deployments/testnet-addresses.json` | Written only by the testnet deploy script/workflow and validated by CI. Leave unchanged during mainnet promotion. |
| Legacy testnet record | `deployments/testnet.json` | Historical v0.2.0 record for old consumers. Do not edit it. |
| Address register templates | `deployments/testnet-addresses.template.json`, `deployments/mainnet-addresses.template.json` | Reference/copy templates only; deployment scripts and CI never read them. Never edit a template to record a real deployment. |
| Authoritative mainnet manifest | `deployments/mainnet-addresses.json` | Create only after the deployment and bytecode checks above pass, in a reviewed promotion PR. It does not exist until the first verified mainnet deployment; do not commit a placeholder as an active manifest. |
| Promotion evidence | Promotion PR and release notes | Link the testnet manifest commit and green CI run; list the candidate commit, deployer/transaction references, both admins, dispute window, approved token contract(s), and any superseded IDs. |

The mainnet manifest uses the testnet manifest's v1 fields plus an explicit
`escrow_admin` field, because mainnet can use distinct registry and escrow
admins. (`admin` is the registry admin.) The complete copyable templates are
[`deployments/mainnet-addresses.template.json`](../../deployments/mainnet-addresses.template.json)
and
[`deployments/testnet-addresses.template.json`](../../deployments/testnet-addresses.template.json);
they are reference files, not deployment records read by CI. Copy the mainnet
template to `deployments/mainnet-addresses.json` only after steps 1-4 pass,
then replace every `<REPLACE: ...>` placeholder. No current script validates a
mainnet manifest, so review it manually; do not edit the testnet-only scripts
just to point them at this file.

Address rules:

- Use the full 40-character commit SHA for every `source_commit` field. Use the
  UTC timestamp from the successful mainnet deployment for `deployed_at` and
  the actual pinned tool versions in every `built_with` object. The current
  repository pins Rust 1.96.0, Stellar CLI 27.0.0, and `soroban-sdk` 27.0.6.
- The contract IDs must be fresh mainnet IDs matching
  `^C[A-Z2-7]{55}$`, distinct from each other, and never testnet IDs. Both
  admins must match `^G[A-Z2-7]{55}$`, and `dispute_window_seconds` must be a
  positive integer.
- The `wasm[*].sha256` values must equal both the locally built and fetched
  on-chain hashes; they should also equal the testnet-verified hashes from the
  candidate commit. Do not commit a manifest if a placeholder, testnet URL,
  testnet contract ID, duplicate ID, or secret remains.
- The contracts are token-agnostic: `create_grant` accepts any SEP-41 token.
  Record the approved mainnet token contract address(es), symbol, and decimals
  in the promotion PR/release notes and configure consumers consistently.
- When replacing a mainnet deployment, deploy fresh contracts (they cannot be
  upgraded), replace the active IDs and `wasm` records in
  `deployments/mainnet-addresses.json`, and record the superseded IDs and
  promotion PR in `notes` and the PR so the history remains traceable.
- After writing the file, run a local structural check before merging. Replace
  the placeholders first; `jq -e` here only checks field presence and formats:

```bash
jq -e '
  .schema_version == 1
  and .network == "mainnet"
  and .network_passphrase == "Public Global Stellar Network ; September 2015"
  and (.rpc_url | type == "string" and length > 0)
  and (.source_commit | test("^[0-9a-f]{40}$"))
  and (.deployed_at | test("^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z$"))
  and (.admin | test("^G[A-Z2-7]{55}$"))
  and (.escrow_admin | test("^G[A-Z2-7]{55}$"))
  and (.dispute_window_seconds | type == "number" and . > 0 and . == floor)
  and (.contracts.institution_registry | test("^C[A-Z2-7]{55}$"))
  and (.contracts.tuition_escrow | test("^C[A-Z2-7]{55}$"))
  and (.contracts.institution_registry != .contracts.tuition_escrow)
  and (.wasm.institution_registry.sha256 | test("^[0-9a-f]{64}$"))
  and (.wasm.tuition_escrow.sha256 | test("^[0-9a-f]{64}$"))
  and (.wasm.institution_registry.source_commit == .source_commit)
  and (.wasm.tuition_escrow.source_commit == .source_commit)
' deployments/mainnet-addresses.json
```

Additional checks before committing: `scripts/validate_manifests.py` and
`scripts/verify_wasm_hashes.py` intentionally reject `network: mainnet`; do not
change those scripts or the manifest to circumvent them. Review the manifest in
the promotion PR with a second maintainer and verify the fetch-and-hash output
from step 4 is attached.

## 6. Cut over consumers

After the verified manifest is merged, update downstream configuration in the
same approved release window. Consumers must point at mainnet values, not
testnet values.

- **tuitio-backend**: set `SOROBAN_RPC_URL` to `$RPC_URL`,
  `REGISTRY_CONTRACT` to `$REGISTRY_ID`, and `ESCROW_CONTRACT` to `$ESCROW_ID`.
  Set `START_LEDGER` to the deployment ledger when backfilling from the new
  deployment, or `0` to start at the chain tip. Restart the indexer/API and
  check `/healthz`.
- **tuitio-frontend**: set `NEXT_PUBLIC_RPC_URL`, the mainnet
  `NEXT_PUBLIC_NETWORK_PASSPHRASE`, `NEXT_PUBLIC_REGISTRY_CONTRACT`,
  `NEXT_PUBLIC_ESCROW_CONTRACT`, `NEXT_PUBLIC_TOKEN_CONTRACT`,
  `NEXT_PUBLIC_TOKEN_SYMBOL`, and `NEXT_PUBLIC_TOKEN_DECIMALS`; rebuild and
  deploy the web app.
- Never point production consumers at the testnet RPC, passphrase, or contract
  IDs. Keep the testnet manifest for staging and incident comparison only.

Run read-only smoke checks against the newly configured addresses (`admin`,
`count`, `get_config`, `next_grant_id`; use `--send=no` as in step 3) and
confirm the frontend and backend display the same contract IDs, network, and
approved token configuration before announcing availability. Record the
consumer deployment/cutover references and smoke-check results in the promotion
PR or release notes.

## Failure handling and rollback

There is no upgrade, global pause, arbitrary-recovery, or reverse registry
pointer in these contracts. Recovery means fixing configuration, suspending or
resolving at the contract level where possible, or deploying fresh contracts and
cutting consumers over. Do not record or announce a contract that failed any
check above.

- **Failure before initialization or before bytecode verification passes.** Do
  not write or commit a manifest. If a contract was deployed but not initialized,
  verify its state and either initialize it only if it is still uninitialized
  and its parameters are approved, or abandon it and deploy fresh. If
  initialization succeeded with wrong values or was front-run, `initialize`
  cannot be called again; deploy fresh contracts and repeat from step 3.
- **Wrong escrow admin or registry wiring after initialization.** The escrow
  stores `Config.admin` and `Config.registry` at initialization and has no
  setter. Deploy a fresh escrow against the correct registry with the approved
  admin. If the registry itself is wrong or untrusted, deploy both contracts
  fresh. Any funds already sent to a misconfigured escrow remain governed by
  its fixed configuration and must be handled as an incident; a replacement
  manifest does not migrate them.
- **Hash or bytecode mismatch.** Stop and do not publish addresses. Rebuild the
  exact candidate commit with the pinned toolchain, confirm
  `scripts/check_reproducible_build.sh` passes, and check the RPC endpoint and
  network passphrase. A genuine mismatch means the deployed bytes do not match
  the source; treat that deployment as untrusted and deploy fresh from the
  verified artifact.
- **Registry admin key concern.** The registry supports a two-step handover:
  the current admin calls `propose_admin(new_admin)`, and `new_admin` must sign
  `accept_admin` before the role moves. The current admin can withdraw with
  `cancel_admin_proposal` before acceptance, and proposing again overwrites the
  outstanding invitation. If the current admin key is compromised or its
  authorised signer cannot act, the registry cannot be safely handed over;
  deploy a fresh registry and fresh escrow and cut over new activity. Existing
  grants depending on the old registry remain under the old registry's admin
  risk and cannot be migrated by a new contract.
- **Escrow admin key concern.** The escrow admin has no rotation entrypoint. If
  it is lost or compromised, deploy a fresh escrow with a new approved admin
  and point consumers at it. Funds already escrowed in the old contract remain
  there under the old admin; they cannot be moved to the new escrow. Coordinate
  any refunds/cancellations with sponsors and disclose the incident per the
  approved process.
- **Emergency controls.** There is no global pause in either contract. The
  registry admin can `suspend` a verified institution: `payout_of` fails
  immediately, so `release_term` and release-side dispute resolution fail and
  `sweep`/`settleable` skip that grant. `is_verified` intentionally remains
  true for `SUSPENSION_TIMELOCK` (86,400 seconds), so `create_grant` can still
  accept the institution during that appeal window; after the timelock
  `is_verified` returns false. Calling `verify` restores the institution.
  Sponsors can dispute an attested term inside its window and cancel a grant
  while its next term is pending (refunding unsettled terms); the escrow admin
  can only resolve disputed terms, not seize funds arbitrarily.
- **Consumer rollback.** If consumers were pointed at a bad deployment, revert
  their configuration to the last known-good mainnet manifest (if one exists)
  or disable the affected service. For a first mainnet deployment there is no
  prior on-chain deployment to roll back to; stop traffic, contain at the
  contract level where possible, and promote a fresh verified deployment.
- **Credentials or secret leak.** Stop the promotion, do not commit or paste the
  secret into logs/PRs, rotate/abandon the affected key, and follow
  [SECURITY.md](../../SECURITY.md) for reporting. Never reuse a compromised or
  testnet key during recovery.

## Final sign-off checklist

- [ ] Candidate is the clean `source_commit` from
      `deployments/testnet-addresses.json`; CI and testnet hash verification
      passed for that commit.
- [ ] Local optimized artifacts match the testnet manifest hashes.
- [ ] Network passphrase was verified against both RPC and Horizon; all endpoint
      URLs are approved mainnet endpoints.
- [ ] Registry admin, escrow admin (immutable after init), dispute window, and
      approved token configuration were recorded and reviewed by a second
      maintainer; admin custody/signing was confirmed.
- [ ] Deployer uses a dedicated funded mainnet key; no testnet keys or secrets
      were used or recorded.
- [ ] Registry was deployed and initialized first; escrow was deployed and
      initialized with the registry ID; `admin`, `count`, `get_config`, and
      `next_grant_id` checks matched the approved values.
- [ ] Both on-chain WASM hashes match the local and testnet-verified hashes.
- [ ] `deployments/mainnet-addresses.json` was created only after verification,
      contains no placeholders/testnet IDs/secrets, and is in a reviewed PR;
      testnet manifests are untouched.
- [ ] Consumers were cut over to mainnet values, `/healthz` and read-only
      contract smoke checks passed, and any rollback/incident owner is known.
