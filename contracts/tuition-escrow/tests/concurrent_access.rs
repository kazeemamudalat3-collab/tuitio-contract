//! Integration tests for racing calls against the same grant.
//!
//! Soroban has no threads: "concurrent" calls are transactions that observe the
//! same ledger state and land in sequence. These tests submit conflicting calls
//! at the same ledger timestamp and prove that only the first one wins while
//! the rest are rejected or skipped without moving funds twice.

use institution_registry::{InstitutionRegistry, InstitutionRegistryClient};
use soroban_sdk::{
    testutils::{Address as _, EnvTestConfig, Ledger as _},
    token, Address, Env, String, Vec,
};
use tuition_escrow::{EscrowError, GrantStatus, TermStatus, TuitionEscrow, TuitionEscrowClient};

const TERM_AMOUNT: i128 = 50_0000000;
const TERMS: u32 = 2;
const WINDOW: u64 = 7 * 24 * 60 * 60;
const FUNDING: i128 = 100_000_000_000;

struct Fixture {
    env: Env,
    escrow: TuitionEscrowClient<'static>,
    token: token::TokenClient<'static>,
    sponsor: Address,
    school_payout: Address,
    escrow_address: Address,
    grant_id: u64,
}

fn setup() -> Fixture {
    let env = Env::new_with_config(EnvTestConfig {
        capture_snapshot_at_drop: false,
    });
    env.mock_all_auths();

    let registry_admin = Address::generate(&env);
    let escrow_admin = Address::generate(&env);
    let sponsor = Address::generate(&env);
    let beneficiary = Address::generate(&env);
    let institution = Address::generate(&env);
    let school_payout = Address::generate(&env);
    let token_admin = Address::generate(&env);

    let registry_id = env.register(InstitutionRegistry, ());
    let registry = InstitutionRegistryClient::new(&env, &registry_id);
    registry.initialize(&registry_admin);

    let escrow_id = env.register(TuitionEscrow, ());
    let escrow = TuitionEscrowClient::new(&env, &escrow_id);
    escrow.initialize(&escrow_admin, &registry_id, &WINDOW);

    let sac = env.register_stellar_asset_contract_v2(token_admin);
    let token_id = sac.address();
    token::StellarAssetClient::new(&env, &token_id).mint(&sponsor, &FUNDING);

    registry.register(
        &institution,
        &school_payout,
        &String::from_str(&env, "Concurrent School"),
        &String::from_str(&env, "RW"),
    );
    registry.verify(&institution);

    let grant_id = escrow.create_grant(
        &sponsor,
        &beneficiary,
        &institution,
        &token_id,
        &TERM_AMOUNT,
        &TERMS,
        &None,
    );
    let token = token::TokenClient::new(&env, &token_id);
    let escrow_address = escrow.address.clone();

    Fixture {
        env,
        escrow,
        token,
        sponsor,
        school_payout,
        escrow_address,
        grant_id,
    }
}

fn advance(env: &Env, seconds: u64) {
    let now = env.ledger().timestamp();
    env.ledger().with_mut(|l| l.timestamp = now + seconds);
}

fn grant_ids(env: &Env, id: u64) -> Vec<u64> {
    Vec::from_array(env, [id])
}

#[test]
fn only_one_of_two_racing_attestations_succeeds() {
    let f = setup();

    f.escrow.attest_term(&f.grant_id, &0, &None);
    let first = f.escrow.get_term(&f.grant_id, &0);

    let err = f
        .escrow
        .try_attest_term(&f.grant_id, &0, &None)
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::TermNotPending);

    let second = f.escrow.get_term(&f.grant_id, &0);
    assert_eq!(second.status, TermStatus::Attested);
    assert_eq!(second.attested_at, first.attested_at);
    assert_eq!(second.release_after, first.release_after);

    let grant = f.escrow.get_grant(&f.grant_id);
    assert_eq!(grant.next_term, 0);
    assert_eq!(grant.status, GrantStatus::Active);
    assert_eq!(
        f.token.balance(&f.escrow_address),
        TERM_AMOUNT * i128::from(TERMS)
    );
    assert_eq!(f.token.balance(&f.school_payout), 0);
}

#[test]
fn sweep_racing_with_attestation_cannot_skip_the_window() {
    let f = setup();
    let ids = grant_ids(&f.env, f.grant_id);

    f.escrow.attest_term(&f.grant_id, &0, &None);
    assert_eq!(f.escrow.sweep(&ids), 0);

    let term = f.escrow.get_term(&f.grant_id, &0);
    assert_eq!(term.status, TermStatus::Attested);
    assert_eq!(f.escrow.get_grant(&f.grant_id).next_term, 0);
    assert_eq!(f.token.balance(&f.school_payout), 0);
    assert_eq!(
        f.token.balance(&f.escrow_address),
        TERM_AMOUNT * i128::from(TERMS)
    );

    advance(&f.env, WINDOW + 1);
    assert_eq!(f.escrow.sweep(&ids), 1);

    let term = f.escrow.get_term(&f.grant_id, &0);
    assert_eq!(term.status, TermStatus::Released);
    assert_eq!(f.escrow.get_grant(&f.grant_id).next_term, 1);
    assert_eq!(f.token.balance(&f.school_payout), TERM_AMOUNT);
    assert_eq!(
        f.token.balance(&f.escrow_address),
        TERM_AMOUNT * i128::from(TERMS - 1)
    );
}

#[test]
fn sweep_and_release_same_ledger_pay_once_and_advance_once() {
    let f = setup();
    let ids = grant_ids(&f.env, f.grant_id);

    f.escrow.attest_term(&f.grant_id, &0, &None);
    advance(&f.env, WINDOW + 1);

    assert_eq!(f.escrow.sweep(&ids), 1);

    let err = f
        .escrow
        .try_release_term(&f.grant_id, &0)
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::TermNotAttested);
    assert_eq!(f.escrow.sweep(&ids), 0);

    let grant = f.escrow.get_grant(&f.grant_id);
    assert_eq!(grant.next_term, 1);
    assert_eq!(grant.status, GrantStatus::Active);
    assert_eq!(f.token.balance(&f.school_payout), TERM_AMOUNT);
    assert_eq!(
        f.token.balance(&f.escrow_address),
        TERM_AMOUNT * i128::from(TERMS - 1)
    );
}

#[test]
fn release_then_attest_race_keeps_the_cursor_monotonic() {
    let f = setup();
    let ids = grant_ids(&f.env, f.grant_id);

    f.escrow.attest_term(&f.grant_id, &0, &None);
    advance(&f.env, WINDOW + 1);
    f.escrow.release_term(&f.grant_id, &0);

    assert_eq!(f.escrow.sweep(&ids), 0);

    let err = f
        .escrow
        .try_attest_term(&f.grant_id, &0, &None)
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::OutOfOrderTerm);

    f.escrow.attest_term(&f.grant_id, &1, &None);
    let grant = f.escrow.get_grant(&f.grant_id);
    assert_eq!(grant.next_term, 1);
    assert_eq!(grant.status, GrantStatus::Active);
    assert_eq!(f.token.balance(&f.school_payout), TERM_AMOUNT);
    assert_eq!(
        f.token.balance(&f.sponsor),
        FUNDING - TERM_AMOUNT * i128::from(TERMS)
    );
}
