#![cfg(test)]

use super::*;
use institution_registry::{InstitutionRegistry, InstitutionRegistryClient};
use soroban_sdk::{
    testutils::{Address as _, Ledger as _},
    token, Address, Env, String,
};

const WINDOW: u64 = 7 * 24 * 60 * 60;

fn deployed_escrow(env: &Env) -> (TuitionEscrowClient<'static>, Address) {
    let registry_id = env.register(InstitutionRegistry, ());
    let registry = InstitutionRegistryClient::new(env, &registry_id);
    registry.initialize(&Address::generate(env));

    let escrow_id = env.register(TuitionEscrow, ());
    let escrow = TuitionEscrowClient::new(env, &escrow_id);
    escrow.initialize(&Address::generate(env), &registry_id, &WINDOW);
    (escrow, registry_id)
}

#[test]
fn version_is_unavailable_before_initialize() {
    let env = Env::default();
    let escrow_id = env.register(TuitionEscrow, ());
    let escrow = TuitionEscrowClient::new(&env, &escrow_id);

    let err = escrow.try_version().err().unwrap().unwrap();
    assert_eq!(err, EscrowError::NotInitialized);
}

#[test]
fn initialize_stores_contract_version() {
    let env = Env::default();
    let (escrow, _) = deployed_escrow(&env);

    assert_eq!(escrow.version(), String::from_str(&env, CONTRACT_VERSION));
    assert_eq!(escrow.version(), String::from_str(&env, "0.1.0"));
}

#[test]
fn second_initialize_does_not_change_version() {
    let env = Env::default();
    let (escrow, registry_id) = deployed_escrow(&env);

    let err = escrow
        .try_initialize(&Address::generate(&env), &registry_id, &WINDOW)
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::AlreadyInitialized);
    assert_eq!(escrow.version(), String::from_str(&env, CONTRACT_VERSION));
}

#[test]
fn version_survives_grant_lifecycle() {
    let env = Env::default();
    env.mock_all_auths();
    let (escrow, registry_id) = deployed_escrow(&env);
    let registry = InstitutionRegistryClient::new(&env, &registry_id);

    let sponsor = Address::generate(&env);
    let beneficiary = Address::generate(&env);
    let institution = Address::generate(&env);
    let payout = Address::generate(&env);
    let token_admin = Address::generate(&env);
    registry.register(
        &institution,
        &payout,
        &String::from_str(&env, "Version Test College"),
        &String::from_str(&env, "RW"),
    );
    registry.verify(&institution);

    let sac = env.register_stellar_asset_contract_v2(token_admin);
    let token_id = sac.address();
    let term_amount = 10_0000000i128;
    token::StellarAssetClient::new(&env, &token_id).mint(&sponsor, &term_amount);

    let grant_id = escrow.create_grant(
        &sponsor,
        &beneficiary,
        &institution,
        &token_id,
        &term_amount,
        &1,
        &None,
    );
    escrow.attest_term(&grant_id, &0, &None);
    let now = env.ledger().timestamp();
    env.ledger().with_mut(|l| l.timestamp = now + WINDOW);
    escrow.release_term(&grant_id, &0);

    assert_eq!(escrow.get_grant(&grant_id).status, GrantStatus::Completed);
    assert_eq!(escrow.version(), String::from_str(&env, CONTRACT_VERSION));
}
