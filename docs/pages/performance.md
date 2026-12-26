# Performance benchmarks

The escrow has two read/batch shapes that grow with user input: `get_terms`
for a grant with many terms, and `sweep` for a batch of grants. The
integration test `contracts/tuition-escrow/tests/max-size-benchmark.rs`
measures both with Soroban's host cost estimator and asserts that each call
fits inside Stellar mainnet's per-invocation resource limits.

## Methodology

- Environment: Soroban SDK 27.0.6 test host with
  `EnvTestConfig { capture_snapshot_at_drop: false }` and
  `env.cost_estimate().budget().reset_unlimited()`, so the measured values are
  the full invocation cost rather than the default test budget.
- `get_terms`: a single grant with 100 terms, which is used as the high-end
  grant size because the contract does not currently cap `terms_total`. One
  term is attested before reading the full timeline.
- `sweep`: 20 grants (the contract's `MAX_SWEEP` batch limit), each with two
  terms and the first term attested. The ledger timestamp is advanced past the
  dispute window before calling `sweep`.
- Run with:

```bash
cargo test -p tuition-escrow --test max-size-benchmark -- --nocapture
```

The test prints the CPU instruction and memory byte costs for each call and
fails if either exceeds Stellar mainnet's limits of 400,000,000 CPU
instructions and 41,943,040 memory bytes.

## Observed costs

| Call | CPU instructions | CPU limit used | Memory bytes | Memory limit used |
| --- | ---: | ---: | ---: | ---: |
| `get_terms` (100 terms) | 5,087,324 | 1.27% | 1,168,181 | 2.79% |
| `sweep` (20 grants) | 9,646,247 | 2.41% | 2,384,056 | 5.68% |

Both operations use well under 10% of the mainnet per-invocation budget in
this benchmark, leaving headroom for larger term lists and batch entries when
the issuer or sponsors also pay their own transaction footprint.

## Regression ceilings

The test also asserts generous ceilings around the observed costs so a future
change that unexpectedly increases work per item fails CI:

- `get_terms` (100 terms): CPU <= 10,000,000, memory <= 2,500,000 bytes.
- `sweep` (20 grants): CPU <= 20,000,000, memory <= 5,000,000 bytes.

These ceilings are not protocol limits; they are early-warning guards for
this benchmark shape. Update them alongside the documented numbers when the
contract intentionally changes the cost profile.
