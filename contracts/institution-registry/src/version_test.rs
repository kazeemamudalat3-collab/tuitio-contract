#![cfg(test)]

use super::*;
use soroban_sdk::{testutils::Address as _, Address, Env, String};

#[test]
fn version_is_unavailable_before_initialize() {
    let env = Env::default();
    let id = env.register(InstitutionRegistry, ());
    let client = InstitutionRegistryClient::new(&env, &id);

    let err = client.try_version().err().unwrap().unwrap();
    assert_eq!(err, RegistryError::NotInitialized);
}

#[test]
fn initialize_stores_contract_version() {
    let env = Env::default();
    let id = env.register(InstitutionRegistry, ());
    let client = InstitutionRegistryClient::new(&env, &id);
    client.initialize(&Address::generate(&env));

    assert_eq!(client.version(), String::from_str(&env, CONTRACT_VERSION));
    assert_eq!(client.version(), String::from_str(&env, "0.1.0"));
}

#[test]
fn second_initialize_does_not_change_version() {
    let env = Env::default();
    let id = env.register(InstitutionRegistry, ());
    let client = InstitutionRegistryClient::new(&env, &id);
    client.initialize(&Address::generate(&env));

    let err = client
        .try_initialize(&Address::generate(&env))
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, RegistryError::AlreadyInitialized);
    assert_eq!(client.version(), String::from_str(&env, CONTRACT_VERSION));
}

#[test]
fn version_survives_registry_mutations() {
    let env = Env::default();
    env.mock_all_auths();
    let id = env.register(InstitutionRegistry, ());
    let client = InstitutionRegistryClient::new(&env, &id);
    let admin = Address::generate(&env);
    client.initialize(&admin);

    let school = Address::generate(&env);
    let payout = Address::generate(&env);
    client.register(
        &school,
        &payout,
        &String::from_str(&env, "Version Test College"),
        &String::from_str(&env, "RW"),
    );
    client.verify(&school);
    client.suspend(&school);

    assert_eq!(client.version(), String::from_str(&env, CONTRACT_VERSION));
}
