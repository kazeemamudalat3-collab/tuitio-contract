# Tuitio contract workflows. Run `just` (or `just help`) to list recipes.
#
# The Makefile exposes the same targets for contributors without `just`.
# Deploy settings come from the environment, never from this file:
#   SOURCE=my-key just deploy            # Stellar CLI identity (default: tuitio-deployer)
#   NETWORK=testnet just deploy          # network name (default: testnet)
#   DISPUTE_WINDOW=604800 just deploy    # escrow dispute window, seconds

source := env_var_or_default("SOURCE", "tuitio-deployer")
network := env_var_or_default("NETWORK", "testnet")
dispute_window := env_var_or_default("DISPUTE_WINDOW", "604800")

# List available recipes
default:
    @just --list

# List available recipes
help:
    @just --list

# Build both contracts to wasm (target/wasm32v1-none/release/)
build:
    stellar contract build

# Run unit + property tests for both contracts
test:
    cargo test

# Format all Rust code
fmt:
    cargo fmt --all

# Check formatting without modifying files (as CI does)
fmt-check:
    cargo fmt --all -- --check

# Lint with clippy, warnings denied (as CI does)
clippy:
    cargo clippy --all-targets -- -D warnings

# Everything CI checks: format, clippy, tests, wasm build
check: fmt-check clippy test build

# Build with wasm optimization explicitly enabled
optimize:
    stellar contract build --optimize

# Deploy + initialize registry then escrow (SOURCE/NETWORK/DISPUTE_WINDOW env)
deploy:
    SOURCE={{source}} NETWORK={{network}} DISPUTE_WINDOW={{dispute_window}} ./scripts/deploy_testnet.sh

# Remove build artifacts
clean:
    cargo clean
