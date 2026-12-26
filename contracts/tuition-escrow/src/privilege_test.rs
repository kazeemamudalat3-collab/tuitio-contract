#![cfg(test)]
#![allow(clippy::inconsistent_digit_grouping)]

extern crate std;

use super::*;
use institution_registry::{InstitutionRegistry, InstitutionRegistryClient};
use soroban_sdk::{
    testutils::{Address as _, Ledger as _, MockAuth, MockAuthInvoke},
    token, vec, Address, Env, IntoVal, String, Val, Vec,
};

const TERM_AMOUNT: i128 = 50_0000000;
const TERMS: u32 = 3;
const WINDOW: u64 = 7 * 24 * 60 * 60;
const SPONSOR_FUNDING: i128 = 10_000_0000000;

struct Fixture<'a> {
    env: Env,
    escrow: TuitionEscrowClient<'a>,
    registry_id: Address,
    registry: InstitutionRegistryClient<'a>,
    token: token::TokenClient<'a>,
    sponsor: Address,
    beneficiary: Address,
    institution: Address,
    school_payout: Address,
    registry_admin: Address,
}

fn setup() -> Fixture<'static> {
    let env = Env::default();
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
    token::StellarAssetClient::new(&env, &token_id).mint(&sponsor, &SPONSOR_FUNDING);

    registry.register(
        &institution,
        &school_payout,
        &String::from_str(&env, "Kigali Technical College"),
        &String::from_str(&env, "RW"),
    );
    registry.verify(&institution);

    Fixture {
        env: env.clone(),
        escrow,
        registry_id,
        registry,
        token: token::TokenClient::new(&env, &token_id),
        sponsor,
        beneficiary,
        institution,
        school_payout,
        registry_admin,
    }
}

impl Fixture<'_> {
    fn create(&self) -> u64 {
        self.escrow.create_grant(
            &self.sponsor,
            &self.beneficiary,
            &self.institution,
            &self.token.address,
            &TERM_AMOUNT,
            &TERMS,
            &None,
        )
    }

    fn advance(&self, seconds: u64) {
        let now = self.env.ledger().timestamp();
        self.env.ledger().with_mut(|l| l.timestamp = now + seconds);
    }

    fn authorize(&self, address: &Address, contract: &Address, fn_name: &str, args: Vec<Val>) {
        self.env.mock_auths(&[MockAuth {
            address,
            invoke: &MockAuthInvoke {
                contract,
                fn_name,
                args,
                sub_invokes: &[],
            },
        }]);
    }

    fn authorize_escrow(&self, address: &Address, fn_name: &str, args: Vec<Val>) {
        self.authorize(address, &self.escrow.address, fn_name, args);
    }

    fn authorize_registry(&self, address: &Address, fn_name: &str, args: Vec<Val>) {
        self.authorize(address, &self.registry_id, fn_name, args);
    }
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> std::string::String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        return (*message).into();
    }
    if let Some(message) = payload.downcast_ref::<std::string::String>() {
        return message.clone();
    }
    "non-string panic".into()
}

macro_rules! assert_unauthorized {
    ($call:expr) => {{
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| $call));
        let payload = result.expect_err("call should fail without the required auth");
        let message = panic_message(payload.as_ref());
        assert!(
            message.contains("Error(Auth, InvalidAction)"),
            "expected an auth error, got: {message}"
        );
    }};
}

#[test]
fn unprivileged_caller_cannot_attest_a_term() {
    let f = setup();
    let grant_id = f.create();
    let attacker = Address::generate(&f.env);

    f.authorize_escrow(&attacker, "attest_term", (grant_id, 0u32).into_val(&f.env));
    assert_unauthorized!(f.escrow.attest_term(&grant_id, &0, &None));

    assert_eq!(
        f.escrow.get_term(&grant_id, &0).status,
        TermStatus::Pending,
        "a failed attestation must not move the term"
    );
}

#[test]
fn unprivileged_caller_cannot_dispute_for_the_sponsor() {
    let f = setup();
    let grant_id = f.create();
    f.escrow.attest_term(&grant_id, &0, &None);
    let attacker = Address::generate(&f.env);

    f.authorize_escrow(&attacker, "dispute_term", (grant_id, 0u32).into_val(&f.env));
    assert_unauthorized!(f.escrow.dispute_term(&grant_id, &0));

    assert_eq!(
        f.escrow.get_term(&grant_id, &0).status,
        TermStatus::Attested,
        "a failed dispute must leave the window running"
    );
}

#[test]
fn unprivileged_caller_cannot_resolve_a_dispute_as_admin() {
    let f = setup();
    let grant_id = f.create();
    f.escrow.attest_term(&grant_id, &0, &None);
    f.escrow.dispute_term(&grant_id, &0);
    let attacker = Address::generate(&f.env);
    let payout_before = f.token.balance(&f.school_payout);
    let sponsor_before = f.token.balance(&f.sponsor);

    f.authorize_escrow(
        &attacker,
        "resolve_dispute",
        (grant_id, 0u32, true).into_val(&f.env),
    );
    assert_unauthorized!(f.escrow.resolve_dispute(&grant_id, &0, &true));

    assert_eq!(
        f.escrow.get_term(&grant_id, &0).status,
        TermStatus::Disputed,
        "a failed resolution must leave the dispute open"
    );
    assert_eq!(f.token.balance(&f.school_payout), payout_before);
    assert_eq!(f.token.balance(&f.sponsor), sponsor_before);
}

#[test]
fn unprivileged_caller_cannot_cancel_for_the_sponsor() {
    let f = setup();
    let grant_id = f.create();
    let attacker = Address::generate(&f.env);
    let sponsor_before = f.token.balance(&f.sponsor);

    f.authorize_escrow(&attacker, "cancel_grant", (grant_id,).into_val(&f.env));
    assert_unauthorized!(f.escrow.cancel_grant(&grant_id));

    assert_eq!(f.escrow.get_grant(&grant_id).status, GrantStatus::Active);
    assert_eq!(f.token.balance(&f.sponsor), sponsor_before);
}

#[test]
fn unprivileged_caller_cannot_create_a_grant_from_another_sponsor() {
    let f = setup();
    let attacker = Address::generate(&f.env);
    let sponsor_before = f.token.balance(&f.sponsor);
    let escrow_before = f.token.balance(&f.escrow.address);
    let next_id_before = f.escrow.next_grant_id();

    f.authorize_escrow(
        &attacker,
        "create_grant",
        (
            f.sponsor.clone(),
            f.beneficiary.clone(),
            f.institution.clone(),
            f.token.address.clone(),
            TERM_AMOUNT,
            TERMS,
        )
            .into_val(&f.env),
    );
    assert_unauthorized!(f.escrow.create_grant(
        &f.sponsor,
        &f.beneficiary,
        &f.institution,
        &f.token.address,
        &TERM_AMOUNT,
        &TERMS,
        &None,
    ));

    assert_eq!(f.token.balance(&f.sponsor), sponsor_before);
    assert_eq!(f.token.balance(&f.escrow.address), escrow_before);
    assert_eq!(f.escrow.next_grant_id(), next_id_before);
}

#[test]
fn unprivileged_caller_cannot_reinitialize_to_become_admin() {
    let f = setup();
    let attacker = Address::generate(&f.env);
    let config_before = f.escrow.get_config();

    f.authorize_escrow(
        &attacker,
        "initialize",
        (attacker.clone(), attacker.clone(), WINDOW).into_val(&f.env),
    );
    let err = f
        .escrow
        .try_initialize(&attacker, &attacker, &WINDOW)
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::AlreadyInitialized);

    let config = f.escrow.get_config();
    assert_eq!(config.admin, config_before.admin);
    assert_eq!(config.registry, config_before.registry);
    assert_eq!(config.dispute_window, config_before.dispute_window);
}

#[test]
fn permissionless_settlement_pays_only_the_registered_payout() {
    let f = setup();
    let attacker = Address::generate(&f.env);
    let attacker_before = f.token.balance(&attacker);
    let payout_before = f.token.balance(&f.school_payout);

    let first = f.create();
    f.escrow.attest_term(&first, &0, &None);
    f.advance(WINDOW + 1);
    f.authorize_escrow(&attacker, "release_term", (first, 0u32).into_val(&f.env));
    f.escrow.release_term(&first, &0);

    assert_eq!(f.token.balance(&attacker), attacker_before);
    assert_eq!(
        f.token.balance(&f.school_payout),
        payout_before + TERM_AMOUNT
    );

    f.env.mock_all_auths();
    let second = f.create();
    f.escrow.attest_term(&second, &0, &None);
    f.advance(WINDOW + 1);
    f.authorize_escrow(&attacker, "sweep", (vec![&f.env, second],).into_val(&f.env));
    let released = f.escrow.sweep(&vec![&f.env, second]);

    assert_eq!(released, 1);
    assert_eq!(f.token.balance(&attacker), attacker_before);
    assert_eq!(
        f.token.balance(&f.school_payout),
        payout_before + TERM_AMOUNT * 2
    );
}

#[test]
fn unprivileged_caller_cannot_use_registry_admin_operations() {
    let f = setup();
    let attacker = Address::generate(&f.env);

    f.authorize_registry(&attacker, "verify", (attacker.clone(),).into_val(&f.env));
    assert_unauthorized!(f.registry.verify(&attacker));

    f.authorize_registry(
        &attacker,
        "suspend",
        (f.institution.clone(),).into_val(&f.env),
    );
    assert_unauthorized!(f.registry.suspend(&f.institution));

    f.authorize_registry(
        &attacker,
        "propose_admin",
        (attacker.clone(),).into_val(&f.env),
    );
    assert_unauthorized!(f.registry.propose_admin(&attacker));

    f.authorize_registry(&attacker, "cancel_admin_proposal", Vec::new(&f.env));
    assert_unauthorized!(f.registry.cancel_admin_proposal());

    f.authorize_registry(
        &attacker,
        "update_payout",
        (f.institution.clone(), attacker.clone()).into_val(&f.env),
    );
    assert_unauthorized!(f.registry.update_payout(&f.institution, &attacker));

    assert_eq!(f.registry.admin(), f.registry_admin);
    assert_eq!(f.registry.pending_admin(), None);
    assert_eq!(f.registry.payout_of(&f.institution), f.school_payout);
    assert!(f.registry.is_verified(&f.institution));
    assert!(!f.registry.is_verified(&attacker));
}

#[test]
fn escalation_sequence_leaves_roles_and_balances_unchanged() {
    let f = setup();
    let attacker = Address::generate(&f.env);

    // Prepare the states each privileged call needs to reach its auth check.
    let active = f.create();
    let attested = f.create();
    f.escrow.attest_term(&attested, &0, &None);
    let disputed = f.create();
    f.escrow.attest_term(&disputed, &0, &None);
    f.escrow.dispute_term(&disputed, &0);

    let config_before = f.escrow.get_config();
    let sponsor_before = f.token.balance(&f.sponsor);
    let escrow_before = f.token.balance(&f.escrow.address);
    let payout_before = f.token.balance(&f.school_payout);
    let attacker_before = f.token.balance(&attacker);
    let next_id_before = f.escrow.next_grant_id();

    f.authorize_escrow(
        &attacker,
        "initialize",
        (attacker.clone(), attacker.clone(), WINDOW).into_val(&f.env),
    );
    let err = f
        .escrow
        .try_initialize(&attacker, &attacker, &WINDOW)
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::AlreadyInitialized);

    f.authorize_escrow(
        &attacker,
        "create_grant",
        (
            f.sponsor.clone(),
            f.beneficiary.clone(),
            f.institution.clone(),
            f.token.address.clone(),
            TERM_AMOUNT,
            TERMS,
        )
            .into_val(&f.env),
    );
    assert_unauthorized!(f.escrow.create_grant(
        &f.sponsor,
        &f.beneficiary,
        &f.institution,
        &f.token.address,
        &TERM_AMOUNT,
        &TERMS,
        &None,
    ));

    f.authorize_escrow(&attacker, "attest_term", (active, 0u32).into_val(&f.env));
    assert_unauthorized!(f.escrow.attest_term(&active, &0, &None));

    f.authorize_escrow(&attacker, "dispute_term", (attested, 0u32).into_val(&f.env));
    assert_unauthorized!(f.escrow.dispute_term(&attested, &0));

    f.authorize_escrow(
        &attacker,
        "resolve_dispute",
        (disputed, 0u32, true).into_val(&f.env),
    );
    assert_unauthorized!(f.escrow.resolve_dispute(&disputed, &0, &true));

    f.authorize_escrow(&attacker, "cancel_grant", (active,).into_val(&f.env));
    assert_unauthorized!(f.escrow.cancel_grant(&active));

    f.authorize_registry(&attacker, "verify", (attacker.clone(),).into_val(&f.env));
    assert_unauthorized!(f.registry.verify(&attacker));

    f.authorize_registry(
        &attacker,
        "suspend",
        (f.institution.clone(),).into_val(&f.env),
    );
    assert_unauthorized!(f.registry.suspend(&f.institution));

    f.authorize_registry(
        &attacker,
        "propose_admin",
        (attacker.clone(),).into_val(&f.env),
    );
    assert_unauthorized!(f.registry.propose_admin(&attacker));

    f.authorize_registry(
        &attacker,
        "update_payout",
        (f.institution.clone(), attacker.clone()).into_val(&f.env),
    );
    assert_unauthorized!(f.registry.update_payout(&f.institution, &attacker));

    let config_after = f.escrow.get_config();
    assert_eq!(config_after.admin, config_before.admin);
    assert_eq!(config_after.registry, config_before.registry);
    assert_eq!(config_after.dispute_window, config_before.dispute_window);
    assert_eq!(f.registry.admin(), f.registry_admin);
    assert_eq!(f.registry.pending_admin(), None);
    assert_eq!(f.registry.payout_of(&f.institution), f.school_payout);
    assert!(f.registry.is_verified(&f.institution));
    assert!(!f.registry.is_verified(&attacker));
    assert_eq!(f.escrow.get_grant(&active).status, GrantStatus::Active);
    assert_eq!(f.escrow.get_grant(&active).next_term, 0);
    assert_eq!(f.escrow.get_term(&active, &0).status, TermStatus::Pending);
    assert_eq!(
        f.escrow.get_term(&attested, &0).status,
        TermStatus::Attested
    );
    assert_eq!(
        f.escrow.get_term(&disputed, &0).status,
        TermStatus::Disputed
    );
    assert_eq!(f.escrow.next_grant_id(), next_id_before);
    assert_eq!(f.token.balance(&f.sponsor), sponsor_before);
    assert_eq!(f.token.balance(&f.escrow.address), escrow_before);
    assert_eq!(f.token.balance(&f.school_payout), payout_before);
    assert_eq!(f.token.balance(&attacker), attacker_before);
}
