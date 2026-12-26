# Developer guide

Three repositories make up Tuitio:

| Repo | Stack | Role |
|---|---|---|
| [tuitio-contract](https://github.com/tetedu/tuitio-contract) | Rust / Soroban SDK 27 | the two contracts |
| [tuitio-backend](https://github.com/tetedu/tuitio-backend) | Go 1.25 / Postgres | event indexer + REST API |
| [tuitio-frontend](https://github.com/tetedu/tuitio-frontend) | Next.js 16 / TypeScript | web app + wallet actions |

## Local setup

Contracts (Rust 1.96, `wasm32v1-none`, Stellar CLI 27.0.0):

```bash
git clone https://github.com/tetedu/tuitio-contract
cd tuitio-contract
cargo test                       # contract tests
./scripts/build_contracts.sh     # optimized wasm + spec JSON
python3 scripts/check_wasm_size.py
python3 scripts/generate_api_reference.py --check
```

CI tooling tests run with `python3 -m unittest discover -s scripts/tests -v`.

Backend + frontend, zero provisioning (embedded Postgres, testnet indexer,
API, web app):

```bash
git clone https://github.com/tetedu/tuitio-backend
cd tuitio-backend && go run ./cmd/devstack   # API on :8080

git clone https://github.com/tetedu/tuitio-frontend
cd tuitio-frontend
pnpm install
cp .env.example .env.local                   # NEXT_PUBLIC_API_URL=http://localhost:8080
pnpm dev                                     # web app on :3000
```

## Environment variables

**tuitio-backend**

| Variable | Meaning |
|---|---|
| `DATABASE_URL` | Postgres connection string |
| `SOROBAN_RPC_URL` | RPC endpoint (default: public testnet) |
| `REGISTRY_CONTRACT` | institution-registry contract ID |
| `ESCROW_CONTRACT` | tuition-escrow contract ID |
| `START_LEDGER` | 0 = start at chain tip; lower = backfill history |
| `POLL_SECONDS` | indexer poll interval (default 10) |
| `PORT` | HTTP port (default 8080) |

**tuitio-frontend** — `NEXT_PUBLIC_API_URL`, `NEXT_PUBLIC_RPC_URL`,
`NEXT_PUBLIC_NETWORK_PASSPHRASE`, `NEXT_PUBLIC_REGISTRY_CONTRACT`,
`NEXT_PUBLIC_ESCROW_CONTRACT`, `NEXT_PUBLIC_TOKEN_CONTRACT`,
`NEXT_PUBLIC_TOKEN_SYMBOL`, `NEXT_PUBLIC_TOKEN_DECIMALS` (see
[.env.example](https://github.com/tetedu/tuitio-frontend/blob/main/.env.example)).

## REST API

Base: `NEXT_PUBLIC_API_URL` (e.g. `http://localhost:8080`).

```
GET /healthz
GET /api/institutions
GET /api/institutions/{address}
GET /api/grants?sponsor=&institution=&status=
GET /api/grants/{id}
GET /api/grants/{id}/terms
GET /api/activity?limit=
GET /api/stats
```

Example grant response:

```json
{
  "grant_id": 1,
  "sponsor": "GBDC3OQELLUAAZURNZ5ROOP34LQRBRTV3ZQZK7EUZTM2DYVALBS6P3JI",
  "beneficiary": "GASR6NC63LZVXH6UND2HAUVGIJPXYC7ZTTG453ACJDXD3CXU37GYTMA4",
  "institution": "GBSHG7BPNWLUQFM26QXI3ZDCOFPG5SSG4THHQRCAXQSPLTDBT7DEQ7XO",
  "token": "CDLZFC3SYJYDZT7K67VZ75HPJVIEUVNIXF47ZG2FB2RMQQVU2HHGCYSC",
  "term_amount": 500000000,
  "terms_total": 2,
  "next_term": 1,
  "status": "active",
  "locked_amount": 500000000
}
```

`term_amount` and `locked_amount` are integers in the token's smallest unit
(XLM: 7 decimals, so 500000000 = 50 XLM).

## Interacting with the contracts directly

With the Stellar CLI (all commands need `--source-account` and
`--network testnet` in CLI 27):

```bash
# Read a grant
stellar contract invoke --id CDPGTHO2O7LTURTJF7L7ZZZTZCXPNABAPGVRDMBYIJ737R6O3DOPWJ34 \
  --source-account my-key --network testnet -- get_grant --grant_id 0

# Attest a term (institution wallet)
stellar contract invoke --id CDPGTHO2O7LTURTJF7L7ZZZTZCXPNABAPGVRDMBYIJ737R6O3DOPWJ34 \
  --source-account school-key --network testnet --send=yes \
  -- attest_term --grant_id 0 --term_index 0
```

From TypeScript, the frontend uses the stellar-sdk contract `Client` with
Freighter signing — see
[lib/contracts.ts](https://github.com/tetedu/tuitio-frontend/blob/main/lib/contracts.ts).

## Contract specs for client codegen

Every CI run builds the Wasm and uploads the contract specs as the
`contract-specs` artifact (30-day retention). Each JSON file holds the
interface of one contract (`institution_registry.json`,
`tuition_escrow.json`). Download it from the workflow run and use it to
generate typed clients, or export it locally:

```bash
stellar contract build
mkdir -p specs
for contract in institution_registry tuition_escrow; do
  stellar contract info interface \
    --wasm "target/wasm32v1-none/release/${contract}.wasm" \
    --output json-formatted > "specs/${contract}.json"
done
```

## Deploying the contracts

```bash
SOURCE=my-key ./scripts/deploy_testnet.sh
```

Deploys the registry first (the escrow stores its address at initialization),
then the escrow, then initializes both. Before writing
`deployments/testnet-addresses.json`, it fetches the deployed WASM from Stellar
RPC and verifies that its SHA-256 hash matches the locally built artifact. If
verification fails, the existing manifest is left untouched.

The workflow that runs after a merge into `main` uses the same script. Required
GitHub secrets and recovery steps are documented in
[CI and testnet deployments](ci-and-deployments.md). Promotion from testnet to
mainnet is a separate manual process covered by the
[Testnet-to-mainnet promotion runbook](mainnet-promotion.md).

### Checking sizes, hashes, and docs

```bash
python3 scripts/check_wasm_size.py
python3 scripts/verify_wasm_hashes.py --build-source --fetch-onchain
python3 scripts/generate_api_reference.py --check
```

The hash verifier rebuilds every recorded source commit, then fetches the
on-chain WASM and compares all three values: manifest, source build, and
deployed bytecode. It only handles testnet.

## Tests

- Contract: `cargo test` — 52 unit tests.
- Backend: `go test ./...` — unit + embedded-Postgres integration; plus
  `TestLiveIngestion` (env-guarded) which runs the entire pipeline against
  testnet.
- Frontend: `pnpm lint && pnpm build`.
