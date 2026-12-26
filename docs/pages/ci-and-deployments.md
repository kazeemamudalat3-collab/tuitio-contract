# CI and testnet deployments

This page describes the checks that run on every pull request and the workflow
that deploys a merged commit to Stellar testnet.

## Canonical build

Every check consumes the same build:

```bash
./scripts/build_contracts.sh
```

The script:

- requires the Rust channel pinned in `rust-toolchain.toml` (1.96.0) and the
  `wasm32v1-none` target;
- requires Stellar CLI 27.0.0;
- builds with `--locked`, so `Cargo.lock` cannot change during a release build;
- writes optimized artifacts to `target/wasm-optimized/`;
- writes contract spec JSON to `target/spec/`.

Do not add a second build path to a workflow. Change the script instead.

## WASM size budgets

`config/wasm-budgets.json` caps the optimized size of each deployable contract:

| Contract | Budget | Baseline |
|---|---:|---:|
| `institution_registry` | 15,360 B (15 KiB) | 13,917 B |
| `tuition_escrow` | 26,624 B (26 KiB) | 23,987 B |

Check locally after building:

```bash
python3 scripts/check_wasm_size.py
```

CI fails when an artifact is over budget, when a configured artifact is
missing, or when a new `.wasm` artifact has no budget entry. The check prints
the actual size, the budget, and the remaining headroom.

Budgets are changed by editing `config/wasm-budgets.json` in the same pull
request that needs the extra space. Update `baseline_bytes` to the measured size
at the same time and explain the increase in the pull request. There is no
automatic budget bump.

## Reproducible builds and deployed hash verification

`deployments/testnet-addresses.json` is the authoritative testnet manifest. Each
contract record stores:

- the deployed contract ID;
- the SHA-256 of the optimized WASM artifact;
- the full source commit that produced it;
- the deployment timestamp;
- the pinned Rust, Stellar CLI, and `soroban-sdk` versions.

CI runs two independent builds of the current checkout and compares their
hashes (`scripts/check_reproducible_build.sh`). It then checks out each recorded
`source_commit`, rebuilds it, and compares the result with the manifest. Finally
it fetches the deployed WASM from Stellar RPC and compares that hash too:

```bash
python3 scripts/verify_wasm_hashes.py \
  --manifest deployments/testnet-addresses.json \
  --build-source \
  --fetch-onchain
```

This proves two separate things:

1. **Build reproducibility.** The same source, lockfile, toolchain, and
   optimization settings produce the same bytes.
2. **Deployed bytecode verification.** The recorded hash matches the WASM the
   network currently stores for each contract ID.

Limitations:

- Verification and automated deployment cover Stellar testnet only. There is no
  automated mainnet workflow or mainnet manifest yet; promotion to mainnet is a
  separate manual procedure documented in
  [Testnet-to-mainnet promotion](mainnet-promotion.md).
- On-chain verification needs access to a Soroban RPC endpoint. If RPC is
  unavailable, the check fails rather than reporting a false success.
- The recorded source commit must be available in git history. CI checks out
  with full history; a shallow clone may need `git fetch --unshallow`.

`deployments/testnet.json` is the older v0.2.0 record kept for consumers that
already read it. New tooling reads `deployments/testnet-addresses.json`.

## Generated API reference

`docs/pages/api-reference.md` is generated from the spec JSON that the build
embeds in each optimized WASM artifact. It documents every entrypoint, parameter
and return type, error code, custom type, and event that the contracts expose.

Regenerate and check locally:

```bash
./scripts/build_contracts.sh
python3 scripts/generate_api_reference.py
python3 scripts/generate_api_reference.py --check
```

CI runs `--check` after building the contracts and fails when the committed
Markdown differs from the generated output. Do not edit the generated file by
hand; change the contract or the generator instead. The generator only renders
information present in the spec. Missing or unsupported required fields fail
generation rather than producing invented API details.

## Automated testnet deployment

The `Deploy Stellar testnet` workflow runs only when a pull request that
changes contract source, `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, or
the canonical build script is merged into the repository's default branch. It
does not run for pushes, so the manifest commit it creates cannot trigger
another deployment. It uses
`pull_request_target` so fork pull requests can reach repository secrets after
merge, and it always checks out the default branch rather than the pull request
head.

Pipeline:

1. Check out the default branch and confirm it is the current tip.
2. Build the contracts with `scripts/build_contracts.sh`.
3. Run `cargo test --locked`.
4. Enforce the WASM size budgets.
5. Build twice and compare hashes.
6. Import the deployer key, verify the account is funded, and deploy
   `institution-registry` before `tuition-escrow`.
7. Initialize both contracts.
8. Fetch both deployed WASM blobs, verify their hashes, and only then write a
   candidate manifest.
9. Atomically replace `deployments/testnet-addresses.json`.
10. Commit and push the manifest with `[skip ci]`.

A single `concurrency` group serializes deployments, so two merges cannot write
the manifest at the same time. If a deployment fails partway through, the
existing manifest is left untouched; the workflow never publishes an
incomplete or unverified address record.

The workflow never deploys to mainnet. `scripts/deploy_testnet.sh` refuses any
network other than `testnet`, and the hash verifier also requires a testnet
manifest. Follow the
[Testnet-to-mainnet promotion runbook](mainnet-promotion.md) for the manual
mainnet procedure and address bookkeeping.

### Required GitHub configuration

Create these repository secrets:

| Secret | Required | Purpose |
|---|---|---|
| `STELLAR_TESTNET_SECRET_KEY` | yes | Secret key of a funded Stellar testnet account. The workflow imports it into an ephemeral Stellar CLI config; it is never written to the repository. |
| `STELLAR_TESTNET_RPC_URL` | no | Custom Soroban RPC endpoint. Defaults to `https://soroban-testnet.stellar.org`. |
| `STELLAR_TESTNET_HORIZON_URL` | no | Custom Horizon endpoint used for the account funding check. Defaults to `https://horizon-testnet.stellar.org`. |
| `STELLAR_DEPLOY_TOKEN` | no | Token used to push the manifest commit when branch protection blocks `GITHUB_TOKEN`. Must have `contents: write`. |

If the deployer account is not funded, the script requests testnet friendbot
funding once, then fails if the account is still not visible on Horizon. Use a
dedicated testnet key, not a key that controls anything on mainnet.

### Local deployment

```bash
# Import a funded testnet identity once.
printf '%s\n' "$TESTNET_SECRET" | stellar keys add tuitio-deployer --secret-key

# Build, deploy, initialize, verify, and write the manifest.
SOURCE=tuitio-deployer ./scripts/deploy_testnet.sh
```

The script prints the contract IDs and WASM hashes. It writes the manifest only
after the on-chain fetch matches the locally built artifact.

### Recovery

- **Deploy step failed before the manifest commit.** Re-run the workflow for the
  same merged pull request. Contracts from the failed attempt are not recorded,
  so the re-run creates a fresh deployment and records only that result.
- **Manifest push failed.** The deployment succeeded and the manifest was
  verified locally, but the commit did not reach the default branch. Re-run the
  workflow; do not hand-edit addresses without fetching and verifying the
  on-chain WASM.
- **Hash verification failed.** Do not publish the manifest. Rebuild, compare
  the artifact, and check the RPC endpoint. A genuine mismatch means the
  deployed bytes do not match the source, so the manifest must not claim they
  do.
