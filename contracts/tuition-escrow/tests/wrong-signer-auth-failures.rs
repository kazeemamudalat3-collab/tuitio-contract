//! Wrong-signer authentication tests for the escrow's guarded entry points (#54).
//!
//! Each guarded call is invoked with a matching authorization entry for a
//! different party. The host must reject the call because `require_auth` is
//! bound to the institution, sponsor, or admin address, not just any signer.

#![allow(clippy::inconsistent_digit_grouping)]

use institution_registry::{InstitutionRegistry, InstitutionRegistryClient};
use soroban_sdk::{
    testutils::{Address as _, MockAuth, MockAuthInvoke},
    token, vec, Address, Env, IntoVal, String, Val,
};
use tuition_escrow::{GrantStatus, TermStatus, TuitionEscrow, TuitionEscrowClient};

const TERM_AMOUNT: i128 = 50_0000000;
const TERMS: u32 = 2;
const WINDOW: u64 = 7 * 24 * 60 * 60;
const SPONSOR_FUNDING: i128 = 1_000_0000000;

struct Fixture<'a> {
    env: Env,
    escrow: TuitionEscrowClient<'a>,
    token: token::TokenClient<'a>,
    sponsor: Address,
    beneficiary: Address,
    institution: Address,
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
        &String::from_str(&env, "Auth Test College"),
        &String::from_str(&env, "RW"),
    );
    registry.verify(&institution);

    Fixture {
        env: env.clone(),
        escrow,
        token: token::TokenClient::new(&env, &token_id),
        sponsor,
        beneficiary,
        institution,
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
}

/// Install a single authorization entry for `wrong` that matches the call
/// shape. It intentionally does not authorize the address required by the
/// contract.
fn mock_wrong_auth(
    env: &Env,
    wrong: &Address,
    contract: &Address,
    fn_name: &str,
    args: soroban_sdk::Vec<Val>,
) {
    env.mock_auths(&[MockAuth {
        address: wrong,
        invoke: &MockAuthInvoke {
            contract,
            fn_name,
            args,
            sub_invokes: &[],
        },
    }]);
}

#[test]
fn attest_term_rejects_a_wrong_signer() {
    let f = setup();
    let grant_id = f.create();

    let args = (&grant_id, &0u32).into_val(&f.env);
    mock_wrong_auth(
        &f.env,
        &f.beneficiary,
        &f.escrow.address,
        "attest_term",
        args,
    );

    let result = f.escrow.try_attest_term(&grant_id, &0, &None);
    assert!(result.is_err());
    assert_eq!(f.escrow.get_term(&grant_id, &0).status, TermStatus::Pending);
}

#[test]
fn dispute_term_rejects_a_wrong_signer() {
    let f = setup();
    let grant_id = f.create();
    f.escrow.attest_term(&grant_id, &0, &None);

    let args = (&grant_id, &0u32).into_val(&f.env);
    mock_wrong_auth(
        &f.env,
        &f.institution,
        &f.escrow.address,
        "dispute_term",
        args,
    );

    let result = f.escrow.try_dispute_term(&grant_id, &0);
    assert!(result.is_err());
    assert_eq!(
        f.escrow.get_term(&grant_id, &0).status,
        TermStatus::Attested
    );
}

#[test]
fn resolve_dispute_rejects_a_wrong_signer() {
    let f = setup();
    let grant_id = f.create();
    f.escrow.attest_term(&grant_id, &0, &None);
    f.escrow.dispute_term(&grant_id, &0);

    let args = (&grant_id, &0u32, &true).into_val(&f.env);
    mock_wrong_auth(
        &f.env,
        &f.sponsor,
        &f.escrow.address,
        "resolve_dispute",
        args,
    );

    let result = f.escrow.try_resolve_dispute(&grant_id, &0, &true);
    assert!(result.is_err());
    assert_eq!(
        f.escrow.get_term(&grant_id, &0).status,
        TermStatus::Disputed
    );
    assert_eq!(f.escrow.get_grant(&grant_id).status, GrantStatus::Active);
}

#[test]
fn cancel_grant_rejects_a_wrong_signer() {
    let f = setup();
    let grant_id = f.create();

    let args: soroban_sdk::Vec<Val> = vec![&f.env, grant_id.into_val(&f.env)];
    mock_wrong_auth(
        &f.env,
        &f.institution,
        &f.escrow.address,
        "cancel_grant",
        args,
    );

    let result = f.escrow.try_cancel_grant(&grant_id);
    assert!(result.is_err());
    assert_eq!(f.escrow.get_grant(&grant_id).status, GrantStatus::Active);
}
