# Contributing to tuitio-contract

Thanks for considering a contribution. Issues labeled **Stellar Wave** are
part of the [Drips Wave](https://www.drips.network/wave/stellar) program and
carry point values (Trivial 100 / Medium 150 / High 200) — solving them earns
a share of the wave's reward pool.

## Setup

Stack: Rust / Soroban (soroban-sdk 27, wasm32v1-none), plus Python 3 for the CI
tooling.

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --locked
python3 -m unittest discover -s scripts/tests -v
./scripts/build_contracts.sh
python3 scripts/check_wasm_size.py
python3 scripts/generate_api_reference.py --check
python3 scripts/verify_wasm_hashes.py --build-source --fetch-onchain
```

The `justfile` and `Makefile` wrap the common workflows (`just check` /
`make check` runs the three checks above plus the wasm build; `just` or
`make` alone lists every target).

All checks must pass before a PR is reviewable. The last command needs network
access to Stellar testnet RPC; CI runs it on every pull request.

### WASM size budgets

`config/wasm-budgets.json` caps each optimized artifact. If a legitimate change
needs more room, edit the budget in the same PR, update `baseline_bytes` to the
measured size, and explain the increase in the PR description. Do not bump a
budget just to make CI green.

### Generated API reference

`docs/pages/api-reference.md` is generated from the contract spec JSON. After a
contract change run:

```bash
./scripts/build_contracts.sh
python3 scripts/generate_api_reference.py
```

Commit the regenerated file. CI fails when it drifts from the built contracts.
Do not hand-edit the generated page.

### Testnet deployments

Deployment happens automatically after a pull request merges into `main`. Do not
commit addresses by hand. See
[docs/pages/ci-and-deployments.md](docs/pages/ci-and-deployments.md) for the
required secrets, local deployment steps, and recovery procedures. Promoting a
tested release to mainnet is a separate, manual process documented in
[docs/pages/mainnet-promotion.md](docs/pages/mainnet-promotion.md).

## Adding a contract entrypoint

Use this guide when adding a public function to either contract. The exported
ABI comes from the `#[contractimpl]` block in each contract's `src/lib.rs`
(`contracts/tuition-escrow/src/interface.rs` is not included in the crate
build, so do not rely on it). Keep the change scoped to the contract that needs
it unless the registry/escrow interface itself changes.

The checklist is: implement the entrypoint, define its error, emit its event,
test every path, update the hand-written and generated docs, and run the CI
gates.

### 1. Implement the entrypoint

Add a `pub fn` inside the `#[contractimpl]` block in
`contracts/<contract>/src/lib.rs`. Use `Env` as the first parameter, Soroban
SDK values for parameters and returns, and
`Result<T, RegistryError>` or `Result<T, EscrowError>` so user-facing failures
are typed rather than panics.

```rust
pub fn do_thing(
    env: Env,
    caller: Address,
    amount: i128,
) -> Result<u64, EscrowError> {
    caller.require_auth();
    Self::config(&env)?;

    if amount <= 0 {
        return Err(EscrowError::InvalidAmount);
    }

    // validate, update storage, extend TTLs, then publish the event
    Ok(0)
}
```

Keep these conventions from the surrounding code:

- **Initialization guard.** The registry uses `Self::require_init(&env)?`; the
  escrow calls `Self::config(&env)?` when an entrypoint needs configuration.
  Preserve any view whose documented behaviour is to return a default, `false`,
  or an empty collection instead of `NotInitialized` (for example
  `next_grant_id`, `is_verified`, and `count`).
- **Authorization.** Call `require_auth()` on the address that must sign, before
  mutating state. Registry admin-only entrypoints use
  `Self::require_admin(&env)?`; escrow admin entrypoints read `config.admin` and
  call `config.admin.require_auth()`. When an entrypoint authenticates a
  caller, document the rule in rustdoc with an `Authorises:` line; permissionless
  entrypoints should say that no authorization is required.
- **Checks before writes.** Validate lengths, ranges, statuses, and arithmetic
  before writing storage. Use `checked_*` arithmetic and return the matching
  error instead of relying on overflow or panics.
- **Storage and TTLs.** Add keys to the contract's `DataKey` enum, use
  `env.storage().persistent()` or `.instance()` consistently with existing
  data, and extend TTLs with the contracts' existing threshold/extend helpers.
  Append-only indexes are part of the contract's state contract: do not reuse
  positions or renumber existing ids.
- **Rustdoc example.** Public entrypoints include the
  `#[cfg_attr(not(target_family = "wasm"), doc = r#"..."#)]` example pattern
  used by neighbouring functions (plus an `Authorises:` note when they
  authenticate a caller). The example is compiled as a test during
  `cargo test` without shipping in the WASM.
- **`no_std` and dependencies.** Production crates are `#![no_std]` and use
  Soroban SDK types rather than general-purpose allocations. Add an external
  dependency only when necessary, pin it to one exact version with `=`
  (`scripts/check_dependency_pins.py` enforces this), and commit `Cargo.lock`.
  Test-only crates belong in `[dev-dependencies]`.

### 2. Add the error

A new failure mode needs a new variant in the contract's `src/errors.rs`:

- Give it the next unused numeric code in the `#[repr(u32)]` enum. Never
  renumber, reuse, or remove an existing code; clients decode `contracterror`
  values by number. Registry codes start at 1 and escrow codes start at 1 too,
  so a code is only unambiguous together with the contract id.
- Add a doc comment explaining the cause.
- Document the variant and client handling in
  [docs/pages/errors.md](docs/pages/errors.md), and update the error list or
  entrypoint notes in
  [docs/pages/contract-reference.md](docs/pages/contract-reference.md).
- Add a test that asserts the exact variant is returned:

  ```rust
  let err = client
      .try_do_thing(&caller, &amount)
      .err()
      .expect("call should fail")
      .expect("call should return a typed error");
  assert_eq!(err, EscrowError::InvalidAmount);
  ```

Authorization failures are a host-layer `Error(Auth, InvalidAction)`, not a
`contracterror` variant. Test those separately as described below. The generated
`docs/pages/api-reference.md` also includes errors from the contract spec; rebuild
before checking it.

### 3. Emit the event

Every state transition should publish a typed event. Define it in the
contract's `src/events.rs`:

```rust
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ThingChanged {
    #[topic]
    pub subject: Address,
    pub value: u64,
}
```

Publish it after the state change succeeds:

```rust
events::ThingChanged {
    subject,
    value,
}
.publish(&env);
```

Rules for event compatibility:

- Use `#[topic]` for fields consumers filter on. The derived wire event name is
  the struct name in `snake_case`; topic order, field names, field types, and
  field order are a public interface for the backend indexer. Never rename,
  reorder, or remove an existing event field or topic.
- Do not emit an event for a failed call or for a validated no-op. Follow the
  existing `update_payout` pattern: returning the same payout is `Ok(())` with
  no event.
- Keep secrets and plaintext personal data out of events and storage. Contact
  fields are supplied already hashed or encrypted; evidence is an optional hash,
  not a document.
- Add the event to the Events section of
  [docs/pages/contract-reference.md](docs/pages/contract-reference.md). The
  generated API reference includes events from the spec.
- Add a test that asserts the emitted topics and data fields. Event tests in
  `contracts/tuition-escrow/tests/events.rs` and the payout tests in
  `contracts/institution-registry/src/test.rs` decode the raw XDR event schema,
  not just the typed struct; follow that pattern for new events so indexer
  wire-format drift fails locally.

### 4. Add the tests

Tests live next to the contracts:

- `institution-registry`: unit and event tests in
  `contracts/institution-registry/src/test.rs`.
- `tuition-escrow`: happy-path, edge, and event tests in
  `contracts/tuition-escrow/src/test.rs`; exhaustive negative cases in
  `negative_test.rs`; privilege/auth tests in `privilege_test.rs`; randomized
  state-machine properties in `property_test.rs`; and integration suites in
  `contracts/tuition-escrow/tests/` (`balance_invariant.rs`,
  `concurrent_access.rs`, `determinism.rs`, `dispute-window-boundary.rs`,
  `events.rs`, `institution_suspension.rs`, `max-size-benchmark.rs`,
  `mixed_sweep.rs`, `overflow.rs`, `stress_sweep.rs`,
  `wrong-signer-auth-failures.rs`, and others added over time).

Use the existing test setup style: `Env::default()`,
`env.register(Contract, ())`, the generated `ContractClient::new(&env, &id)`,
`Address::generate(&env)`, `String::from_str(&env, ...)`, and a test token from
`env.register_stellar_asset_contract_v2`. `env.mock_all_auths()` is fine for
setup and happy-path tests, but it **bypasses authorization checks**. Do not use
it to prove an auth guard works.

Cover every path the new entrypoint can take:

- the happy path, including the return value, stored state, and emitted event;
- every error branch with an exact error assertion, using `try_<entrypoint>`
  and `.err().expect(...).expect(...)` as shown above;
- calls before `initialize` (`NotInitialized`, including updating the
  exhaustive uninitialized-entrypoint tests in `negative_test.rs` or the
  registry equivalent), second `initialize`, duplicates, missing records, and
  invalid statuses;
- boundary values: zero/negative amounts, zero terms, maximum lengths, `u32`
  and `i128` overflow, batch limits (`MAX_SWEEP`/`MAX_PRUNE` are 20), and exact
  timestamp edges (for example the dispute-window second and the 86,400-second
  registry suspension timelock);
- authorization: use `env.mock_auths(&[MockAuth { ... }])` with
  `MockAuthInvoke` or the helper patterns in `privilege_test.rs` and
  `wrong-signer-auth-failures.rs`, then assert the call fails and that state,
  token balances, and events are unchanged. Use `try_*` for the call so the
  test can inspect the failure;
- event schema: assert the raw XDR topics and data map keys/values, and assert
  failed calls or no-ops publish no event;
- cross-contract behaviour: escrow tests should use a real
  `InstitutionRegistry` instance and cover unverified, suspended, re-verified,
  and wrong-payout paths whenever the escrow calls `is_verified` or
  `payout_of`. When a batch call must tolerate one cross-contract failure, test
  the per-entry `try_` handling and that other entries still settle;
- invariants and resources: if the change touches settlement, funding, or
  storage, update/extend the property, balance-invariant, determinism, overflow,
  concurrency, or max-size/stress suites as appropriate. Determinism tests
  replay a scene in two environments and compare XDR storage byte-for-byte;
  balance tests assert tokens are conserved and escrow balance equals
  outstanding liabilities.

A small focused test is better than a broad test that hides which branch
failed. Run the full suite with `cargo test --locked`; a targeted run while
iterating is fine, for example
`cargo test --locked -p tuition-escrow negative_test`.

### 5. Update docs and run the gates

After changing a contract, rebuild the canonical artifacts, spec JSON, and
generated reference:

```bash
./scripts/build_contracts.sh
python3 scripts/generate_api_reference.py
python3 scripts/check_wasm_size.py
```

Commit the regenerated `docs/pages/api-reference.md`; do not hand-edit it. Update
the hand-written error and event tables as described above as well. If a
legitimate change needs more WASM space, update `config/wasm-budgets.json` and
`baseline_bytes` in the same pull request and explain the increase in the PR
description. Do not bump a budget just to make CI green.

Before opening the PR, run the same gates as `.github/workflows/ci.yml`:

```bash
cargo fmt --all -- --check
python3 scripts/check_dependency_pins.py
tree="$(cargo tree --workspace --target wasm32v1-none --edges normal,build,features)"
if printf '%s\n' "$tree" | grep -Fq 'soroban-sdk feature "testutils"'; then
  echo 'soroban-sdk testutils must remain a dev-dependency' >&2
  exit 1
fi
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

The last command rebuilds the source commit(s) recorded in the testnet manifest,
fetches the deployed WASM, and compares both with the manifest hashes; it needs
network access to Stellar testnet RPC and full git history. The build commands
require the pinned Rust toolchain (`rust-toolchain.toml`) with `wasm32v1-none`
and Stellar CLI 27.0.0; `scripts/build_contracts.sh` rejects mismatched
versions.

What failures usually mean:

- **`cargo fmt --all -- --check`**: run `cargo fmt --all` and commit the result.
- **Clippy**: fix the warning; do not add blanket allows or weaken the lint
  settings.
- **Dependency pins / testutils check**: use exact `=x.y.z` pins for external
  crates, commit `Cargo.lock`, and keep `soroban-sdk`'s `testutils` feature in
  `[dev-dependencies]` only.
- **WASM size budget**: reduce the artifact or make a justified budget update in
  the same PR. A missing artifact or an unlisted `.wasm` also fails this check.
- **API reference drift**: rerun `scripts/generate_api_reference.py` after
  `scripts/build_contracts.sh` and commit the generated file; never hand-edit it.
- **Reproducible build / hash verification mismatch**: confirm the pinned
  toolchain, clean commit, and RPC endpoint. Do not rewrite the manifest or
  weaken the verifier to match a local build; a genuine mismatch means the
  deployed bytes do not match the source.
- **Manifest validation**: fix the JSON/record (normally by rerunning the
  deployment script) rather than editing an unverified address into a manifest.

`just check` / `make check` run only a convenience subset: they check formatting,
clippy, tests, and a `stellar contract build`, but do not run the Python
dependency/manifest/size/API/reproducibility/hash checks, and the Make/just
clippy and test recipes omit CI's `--all-features` and `--locked` flags. Use
them while iterating, then run the full list above before opening the PR.

### PR checklist for a new entrypoint

- [ ] Entrypoint, types, rustdoc example, and any needed `pub use` updates are
      in place, with inputs validated and auth documented.
- [ ] New error code is appended (never renumbered/reused) and documented in
      `docs/pages/errors.md` and `docs/pages/contract-reference.md`.
- [ ] New event follows the typed event schema, is documented, and has raw XDR
      schema assertions.
- [ ] Tests cover success, exact errors, uninitialized/duplicate states,
      boundaries/overflow, auth failures with unchanged state/funds, no-event
      failures/no-ops, and affected cross-contract/invariant paths.
- [ ] `docs/pages/api-reference.md` was regenerated by the script and committed.
- [ ] All CI gates above pass; any size-budget change is justified; no secrets,
      generated WASM, or unrelated files are committed.

## Dependency and artifact size policy

Pin every registry or Git dependency in `Cargo.toml` to one exact version with
the `=` prefix, and commit `Cargo.lock` so transitive versions and checksums
remain reproducible. CI checks direct dependency requirements. Keep
`soroban-sdk` default features disabled in production dependencies; enable
`testutils` only in dev-dependencies. Contracts should remain `no_std` and use
Soroban SDK values for contract data rather than introducing general-purpose
heap allocations. The release profile already enables size optimization,
stripping, LTO, and a single codegen unit.
Measure deployable artifacts with `stellar contract build`, as CI does; it
reports the post-optimization WASM size rather than the larger raw Cargo
artifact.

## Workflow

1. Comment on the issue you want to take, so work isn't duplicated.
2. Branch from `main`: `feat/short-description` or `fix/short-description`.
3. Keep PRs scoped to one issue. Conventional commit style
   (`feat(scope): …`, `fix(scope): …`, `test: …`, `docs: …`).
4. PRs require a passing CI run and one approval before merging.

`CHANGELOG.md` is regenerated from `feat`, `fix`, `test`, and `docs` commits
on each push to `main`. Pushing a `v*` tag creates a GitHub release with
generated notes for that version.

## Code expectations

- Match the existing style of the file you are touching.
- New contract functions need tests covering the failure paths, not just the
  happy path. New API endpoints need handler tests. New UI needs to typecheck
  and lint clean.
- No secrets in code or config — everything network-specific goes through
  environment variables.

## Reporting security issues

Do **not** open a public issue for security problems. See [SECURITY.md](SECURITY.md).
