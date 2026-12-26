# Tuitio contract workflows. Run `make` (or `make help`) to list targets.
#
# The justfile exposes the same recipes for contributors who prefer `just`.
# Deploy settings come from the environment, never from this file:
#   SOURCE=my-key make deploy            # Stellar CLI identity (default: tuitio-deployer)
#   NETWORK=testnet make deploy          # network name (default: testnet)
#   DISPUTE_WINDOW=604800 make deploy    # escrow dispute window, seconds

SOURCE ?= tuitio-deployer
NETWORK ?= testnet
DISPUTE_WINDOW ?= 604800

.DEFAULT_GOAL := help

.PHONY: help build test fmt fmt-check clippy check optimize deploy clean

help: ## List available targets
	@grep -E '^[a-zA-Z_-]+:.*##' $(MAKEFILE_LIST) | awk 'BEGIN {FS = ":.*## "}; {printf "  %-12s %s\n", $$1, $$2}'

build: ## Build both contracts to wasm (target/wasm32v1-none/release/)
	stellar contract build

test: ## Run unit + property tests for both contracts
	cargo test

fmt: ## Format all Rust code
	cargo fmt --all

fmt-check: ## Check formatting without modifying files (as CI does)
	cargo fmt --all -- --check

clippy: ## Lint with clippy, warnings denied (as CI does)
	cargo clippy --all-targets -- -D warnings

check: fmt-check clippy test build ## Everything CI checks: format, clippy, tests, wasm build

optimize: ## Build with wasm optimization explicitly enabled
	stellar contract build --optimize

deploy: ## Deploy + initialize registry then escrow (SOURCE/NETWORK/DISPUTE_WINDOW env)
	SOURCE=$(SOURCE) NETWORK=$(NETWORK) DISPUTE_WINDOW=$(DISPUTE_WINDOW) ./scripts/deploy_testnet.sh

clean: ## Remove build artifacts
	cargo clean
