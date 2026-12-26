<p align="center">
  <img src="docs/banner.svg" alt="Tuitio" width="480">
</p>

# Tuitio · Smart Contracts

[![CI](https://github.com/tetedu/tuitio-contract/actions/workflows/ci.yml/badge.svg)](https://github.com/tetedu/tuitio-contract/actions/workflows/ci.yml)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache--2.0-blue.svg)](LICENSE)
[![Network](https://img.shields.io/badge/network-Stellar%20testnet-7d00ff)](https://stellar.expert/explorer/testnet/contract/CCTZVSPMIYEA4X2Z6UP5IPIO2HBIZWHLV37OUDBV32YUCP64JNIPBCPO)

**Live demo:** <https://tuitio-frontend.vercel.app> (Stellar testnet, Freighter wallet)

**Soroban contracts that hold a student's tuition in escrow and release it to a verified institution, one academic term at a time.**

The problem: education money sent across borders leaks. A sponsor pays for a
term of school; the money arrives as general household cash and gets spent on
something more urgent. Tuitio binds the funds to the institution itself — the
student is recorded for attribution but can never touch the principal, and the
only address that can ever be paid is the school's registered payout address.

## How it works

Two contracts, one dependency:

1. **`institution-registry`** — answers one question: *is this address a
   legitimate tuition payee?* Registration is permissionless (records start
   `Pending`); only the registry admin promotes to `Verified`. Suspension
   blocks new grants and makes `payout_of` trap, so a suspended school cannot
   be paid. Administration itself hands over in two steps — `propose_admin`
   then `accept_admin` from the incoming address — so a mistyped address
   cannot strand the power to verify and suspend.
2. **`tuition-escrow`** — holds funds and settles terms. Creating a grant
   transfers the **full commitment** (`term_amount × terms_total`) into the
   contract. The lifecycle per term:

```
Pending ──attest──▶ Attested ──(dispute window closes)──▶ Released
                        │                                    ▲
                     dispute                              resolve
                        ▼                                    │
                     Disputed ──────────── admin ─────────────┘
```

- **Attesting moves no money.** It starts a dispute window (7 days by default
  on testnet, or an optional per-grant override between 1 hour and 90 days).
  This is deliberate: the institution both attests and gets paid, which is a
  real conflict of interest — the window plus sponsor dispute plus registry
  suspension are what constrain it.
- **Release is permissionless** once the window closes, so nobody can stall an
  owed payment by withholding a signature. `sweep` settles a batch of due
  grants in one transaction; entries that are not due — or whose institution
  has since been suspended — are skipped rather than failing the batch. The
  read-only `settleable` view applies the identical eligibility test, so a
  keeper can pre-filter a batch down to the grants that will actually settle
  before paying for a `sweep`.
- **Cancellation** refunds every unsettled term, and is refused while a term
  is attested or disputed — the sponsor cannot pull funds out from under an
  open claim.

## Term lifecycle sequence

The diagram below walks through one term and highlights which party must
authorise each transition.

```mermaid
sequenceDiagram
    participant S as Sponsor
    participant I as Institution
    participant E as Tuition escrow
    participant A as Escrow admin
    participant R as Institution registry

    S->>E: create_grant (sponsor auth) funds term_amount * terms_total
    E->>R: payout_of(institution) rejects when suspended
    E-->>S: grant Active, term 0 Pending
    I->>E: attest_term (institution auth, no funds move)
    E-->>I: term Attested, dispute window opens until release_after

    alt Sponsor disputes before release_after
        S->>E: dispute_term (sponsor auth)
        E-->>S: term Disputed
        A->>E: resolve_dispute (escrow admin auth)
        alt Institution payout
            E->>I: transfer term_amount
            E-->>A: term Released, grant advances
        else Sponsor refund
            E->>S: refund term_amount
            E-->>A: term Refunded, grant advances
        end
    else Release after the dispute window
        S->>E: release_term (permissionless once now >= release_after)
        E->>I: transfer term_amount via registered payout
        E-->>S: term Released, grant advances
    end

    Note over S,E: sweep settles a batch of eligible grants; settleable previews eligibility and registry suspension skips payout
    alt Sponsor cancels while current term is Pending
        S->>E: cancel_grant (sponsor auth)
        E->>S: refund term_amount * remaining_terms
        E-->>S: grant Cancelled
    end
    Note over S,E: The grant becomes Completed when its final term settles
```

## Verify in 3 minutes

No toolchain required — confirm the contracts are real and live on testnet:

1. **The escrow is deployed and holding state.** Open its on-chain record as
   JSON, no JavaScript needed —
   [api.stellar.expert/escrow](https://api.stellar.expert/explorer/testnet/contract/CDPGTHO2O7LTURTJF7L7ZZZTZCXPNABAPGVRDMBYIJ737R6O3DOPWJ34).
   The `CDPG…` address resolves to a real contract with creation and
   invocation history.
2. **The registry it depends on is live too** —
   [api.stellar.expert/registry](https://api.stellar.expert/explorer/testnet/contract/CCTZVSPMIYEA4X2Z6UP5IPIO2HBIZWHLV37OUDBV32YUCP64JNIPBCPO).
   The escrow stores this `CCTZ…` address at initialization and cross-calls it
   on every grant creation.
3. **Query it live** (Stellar CLI 27+, no key needed to read):

   ```bash
   stellar contract invoke --id CCTZVSPMIYEA4X2Z6UP5IPIO2HBIZWHLV37OUDBV32YUCP64JNIPBCPO \
     --source-account <your-key> --network testnet -- count
   ```

   returns the number of registered institutions straight from the contract.

The full build-and-test path is under [Quick start](#quick-start).

## Deployed on testnet

| Contract | Address |
|---|---|
| institution-registry | `CCTZVSPMIYEA4X2Z6UP5IPIO2HBIZWHLV37OUDBV32YUCP64JNIPBCPO` |
| tuition-escrow | `CDPGTHO2O7LTURTJF7L7ZZZTZCXPNABAPGVRDMBYIJ737R6O3DOPWJ34` |

Verify them on-chain:

- Raw indexer data (JSON, no JavaScript required) —
  [registry](https://api.stellar.expert/explorer/testnet/contract/CCTZVSPMIYEA4X2Z6UP5IPIO2HBIZWHLV37OUDBV32YUCP64JNIPBCPO)
  ·
  [escrow](https://api.stellar.expert/explorer/testnet/contract/CDPGTHO2O7LTURTJF7L7ZZZTZCXPNABAPGVRDMBYIJ737R6O3DOPWJ34)
- Block explorers —
  [StellarChain registry](https://testnet.stellarchain.io/contracts/CCTZVSPMIYEA4X2Z6UP5IPIO2HBIZWHLV37OUDBV32YUCP64JNIPBCPO)
  ·
  [StellarChain escrow](https://testnet.stellarchain.io/contracts/CDPGTHO2O7LTURTJF7L7ZZZTZCXPNABAPGVRDMBYIJ737R6O3DOPWJ34)
  ·
  [StellarExpert registry](https://stellar.expert/explorer/testnet/contract/CCTZVSPMIYEA4X2Z6UP5IPIO2HBIZWHLV37OUDBV32YUCP64JNIPBCPO)
- Or query them directly:

```bash
stellar contract invoke --id CCTZVSPMIYEA4X2Z6UP5IPIO2HBIZWHLV37OUDBV32YUCP64JNIPBCPO \
  --source-account <your-key> --network testnet -- count
```

Deployments are recorded in [`deployments/`](deployments/). The authoritative
machine-readable testnet manifest is
[`deployments/testnet-addresses.json`](deployments/testnet-addresses.json);
[`deployments/testnet.json`](deployments/testnet.json) is the older v0.2.0
record kept for existing consumers.

## Quick start

Requires Rust 1.96 with the `wasm32v1-none` target and Stellar CLI 27.0.0.

```bash
cargo test                              # unit + property tests, both contracts
./scripts/build_contracts.sh            # optimized wasm + spec JSON
python3 scripts/check_wasm_size.py      # enforce config/wasm-budgets.json
python3 scripts/generate_api_reference.py --check
python3 scripts/verify_wasm_hashes.py --build-source --fetch-onchain
SOURCE=my-key ./scripts/deploy_testnet.sh   # deploy + initialize, in order
```

Or use the one-command targets in the `justfile` / `Makefile` (identical
recipes either way; run `just` or `make` to list them):

```bash
just build        # stellar contract build
just test         # cargo test
just fmt          # cargo fmt --all
just clippy       # cargo clippy --all-targets -- -D warnings
just check        # fmt-check + clippy + test + build, as CI runs them
just optimize     # stellar contract build --optimize
SOURCE=my-key just deploy   # deploy + initialize, in order
just clean        # cargo clean
```

`make build`, `make test`, … work the same. Deploy settings come from the
environment: `SOURCE` (Stellar CLI identity, default `tuitio-deployer`),
`NETWORK` (default `testnet`), and `DISPUTE_WINDOW` (seconds, default
`604800`).

The registry deploys **before** the escrow: the escrow stores the registry
address at initialization and cross-calls it on every grant creation.

## CI and deployments

Every pull request runs formatting, clippy, the Rust test suite, the CI tooling
tests, a canonical optimized build, WASM size-budget checks, API-reference
drift checks, and reproducible-build plus deployed-hash verification. Merging a
pull request into `main` deploys the same artifacts to Stellar testnet and
records the verified addresses in `deployments/testnet-addresses.json`. The
workflow never targets mainnet.

See [CI and testnet deployments](docs/pages/ci-and-deployments.md) for the
checks, required GitHub secrets, local commands, and recovery steps. Promoting a
tested commit to mainnet is a manual procedure with its own address
bookkeeping: see the
[testnet-to-mainnet promotion runbook](docs/pages/mainnet-promotion.md).

## Repository layout

```
contracts/institution-registry/   verification of tuition payees
contracts/tuition-escrow/         grant lifecycle and fund custody
justfile / Makefile               one-command build/test/deploy targets
config/wasm-budgets.json          committed size budget per contract
scripts/build_contracts.sh        canonical optimized build + spec JSON
scripts/check_wasm_size.py        size-budget enforcement
scripts/verify_wasm_hashes.py     reproducible build + on-chain hash checks
scripts/generate_api_reference.py generated API reference
scripts/deploy_testnet.sh         ordered deploy, verify, record
deployments/testnet-addresses.json authoritative testnet manifest
deployments/testnet.json          legacy v0.2.0 deployment record
docs/pages/api-reference.md       generated API reference
```

## Related repositories

- [`tuitio-backend`](https://github.com/tetedu/tuitio-backend) — Go indexer and REST API serving the indexed read model
- [`tuitio-frontend`](https://github.com/tetedu/tuitio-frontend) — Next.js web app with Freighter wallet actions

## Maintainers

| Name | Role | Contact |
|---|---|---|
| [temieehade-coder](https://github.com/temieehade-coder) | Maintainer | temieehade@gmail.com |

## Contributing

Issues labeled `Stellar Wave` are part of the [Drips Wave](https://www.drips.network/wave/stellar)
program and carry point values. See [CONTRIBUTING.md](CONTRIBUTING.md). The
contracts are **unaudited** — see [SECURITY.md](SECURITY.md).

## License

Apache-2.0. See [LICENSE](LICENSE).

## Threat model

See the [threat model](docs/pages/threat-model.md) for every privileged action and its limits.
