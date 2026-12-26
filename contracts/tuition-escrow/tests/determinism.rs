//! Deterministic state-transition tests for the tuition escrow and registry.
//!
//! The same scene is replayed in two fresh, isolated environments using fixed
//! addresses and ledger timestamps. Every contract storage entry is then
//! serialized to XDR and compared byte-for-byte, so hidden randomness or
//! timestamp-dependent state transitions show up as a storage diff.

use institution_registry::{InstitutionRegistry, InstitutionRegistryClient};
use soroban_sdk::xdr::ToXdr;
use soroban_sdk::{
    testutils::{
        storage::{Instance, Persistent, Temporary},
        EnvTestConfig, Ledger as _,
    },
    token, vec, Address, Bytes, Env, String,
};
use tuition_escrow::{TuitionEscrow, TuitionEscrowClient};

const TERM_AMOUNT: i128 = 50_0000000;
const SECOND_TERM_AMOUNT: i128 = 20_0000000;
const WINDOW: u64 = 7 * 24 * 60 * 60;
const FUNDING: i128 = 100_000_000_000;

const REGISTRY_ADMIN: &str = "CAAQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABDQF";
const ESCROW_ADMIN: &str = "CABAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAARHO";
const SPONSOR: &str = "CABQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAVX";
const BENEFICIARY: &str = "CACAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAB4JJ";
const INSTITUTION: &str = "CACQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABN3Q";
const SCHOOL_PAYOUT: &str = "CADAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA7M3";
const TOKEN_ADMIN: &str = "CADQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAO6C";
const REGISTRY_ID: &str = "CAEAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABOVW";
const ESCROW_ID: &str = "CAEQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAB7HP";

#[derive(Clone, Debug, PartialEq, Eq)]
struct StorageSnapshot {
    instance: Bytes,
    persistent: Bytes,
    temporary: Bytes,
}

fn fixed(env: &Env, address: &str) -> Address {
    Address::from_str(env, address)
}

fn snapshot_contract(env: &Env, contract: &Address) -> StorageSnapshot {
    env.as_contract(contract, || StorageSnapshot {
        instance: env.storage().instance().all().to_xdr(env),
        persistent: env.storage().persistent().all().to_xdr(env),
        temporary: env.storage().temporary().all().to_xdr(env),
    })
}

fn snapshot(
    env: &Env,
    registry: &Address,
    escrow: &Address,
    token: &Address,
) -> [StorageSnapshot; 3] {
    [
        snapshot_contract(env, registry),
        snapshot_contract(env, escrow),
        snapshot_contract(env, token),
    ]
}

fn set_time(env: &Env, timestamp: u64) {
    env.ledger().set_timestamp(timestamp);
}

fn run_lifecycle(amount_shift: i128) -> ([StorageSnapshot; 3], i128) {
    let env = Env::new_with_config(EnvTestConfig {
        capture_snapshot_at_drop: false,
    });
    env.mock_all_auths();

    let registry_admin = fixed(&env, REGISTRY_ADMIN);
    let escrow_admin = fixed(&env, ESCROW_ADMIN);
    let sponsor = fixed(&env, SPONSOR);
    let beneficiary = fixed(&env, BENEFICIARY);
    let institution = fixed(&env, INSTITUTION);
    let school_payout = fixed(&env, SCHOOL_PAYOUT);
    let token_admin = fixed(&env, TOKEN_ADMIN);
    let registry_id = fixed(&env, REGISTRY_ID);
    let escrow_id = fixed(&env, ESCROW_ID);

    let registry = InstitutionRegistryClient::new(
        &env,
        &env.register_at(&registry_id, InstitutionRegistry, ()),
    );
    let escrow = TuitionEscrowClient::new(&env, &env.register_at(&escrow_id, TuitionEscrow, ()));

    let sac = env.register_stellar_asset_contract_v2(token_admin);
    let token_id = sac.address();
    token::StellarAssetClient::new(&env, &token_id).mint(&sponsor, &FUNDING);

    set_time(&env, 1_700_000_000);
    registry.initialize(&registry_admin);
    escrow.initialize(&escrow_admin, &registry_id, &WINDOW);

    set_time(&env, 1_700_000_100);
    registry.register(
        &institution,
        &school_payout,
        &String::from_str(&env, "Tuitio University"),
        &String::from_str(&env, "ID"),
    );
    registry.verify(&institution);

    set_time(&env, 1_700_000_200);
    let first = escrow.create_grant(
        &sponsor,
        &beneficiary,
        &institution,
        &token_id,
        &(TERM_AMOUNT + amount_shift),
        &2,
        &None,
    );
    let second = escrow.create_grant(
        &sponsor,
        &beneficiary,
        &institution,
        &token_id,
        &SECOND_TERM_AMOUNT,
        &3,
        &None,
    );
    let third = escrow.create_grant(
        &sponsor,
        &beneficiary,
        &institution,
        &token_id,
        &SECOND_TERM_AMOUNT,
        &1,
        &None,
    );

    set_time(&env, 1_700_000_300);
    escrow.attest_term(&first, &0, &None);
    escrow.attest_term(&second, &0, &None);

    set_time(&env, 1_700_000_400);
    escrow.dispute_term(&second, &0);
    escrow.resolve_dispute(&second, &0, &false);

    set_time(&env, 1_700_000_300 + WINDOW + 1);
    escrow.release_term(&first, &0);
    escrow.attest_term(&third, &0, &None);
    escrow.attest_term(&first, &1, &None);

    set_time(&env, 1_700_000_300 + 2 * WINDOW + 2);
    let settled = escrow.sweep(&vec![&env, first, second, third]);
    assert_eq!(settled, 2);
    escrow.cancel_grant(&second);

    set_time(&env, 1_700_000_300 + 2 * WINDOW + 100);
    registry.suspend(&institution);
    registry.verify(&institution);

    let snapshots = snapshot(&env, &registry_id, &escrow_id, &token_id);
    let balance = token::TokenClient::new(&env, &token_id).balance(&sponsor);
    (snapshots, balance)
}

#[test]
fn replaying_the_same_lifecycle_yields_byte_identical_contract_storage() {
    let (first_run, first_balance) = run_lifecycle(0);
    let (second_run, second_balance) = run_lifecycle(0);

    assert_eq!(first_balance, second_balance);
    assert_eq!(first_run, second_run);

    for entry in &first_run {
        assert!(!entry.instance.is_empty());
        assert!(!entry.persistent.is_empty());
    }
}

#[test]
fn changing_an_input_breaks_storage_equality() {
    let (baseline, _) = run_lifecycle(0);
    let (shifted, _) = run_lifecycle(1);

    assert_ne!(baseline, shifted);
}
