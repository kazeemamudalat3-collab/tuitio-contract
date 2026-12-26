//! Boundary tests for the escrow dispute window (#55).
//!
//! `release_term` is allowed once the ledger timestamp reaches
//! `release_after`, while `dispute_term` is only allowed before it. These
//! tests pin both sides of that exact-second boundary.

#![allow(clippy::inconsistent_digit_grouping)]

use institution_registry::{InstitutionRegistry, InstitutionRegistryClient};
use soroban_sdk::{
    testutils::{Address as _, Ledger as _},
    token, Address, Env, String,
};
use tuition_escrow::{EscrowError, TermStatus, TuitionEscrow, TuitionEscrowClient};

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
    school_payout: Address,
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
        &String::from_str(&env, "Boundary Test College"),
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
        school_payout,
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

    fn set_timestamp(&self, timestamp: u64) {
        self.env.ledger().with_mut(|l| l.timestamp = timestamp);
    }
}

#[test]
fn release_term_is_rejected_one_second_before_release_after() {
    let f = setup();
    let grant_id = f.create();
    f.escrow.attest_term(&grant_id, &0, &None);
    let term = f.escrow.get_term(&grant_id, &0);
    assert_eq!(term.release_after, term.attested_at + WINDOW);

    f.set_timestamp(term.release_after - 1);

    let err = f
        .escrow
        .try_release_term(&grant_id, &0)
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::DisputeWindowOpen);
    assert_eq!(
        f.escrow.get_term(&grant_id, &0).status,
        TermStatus::Attested
    );
}

#[test]
fn release_term_is_allowed_at_exact_release_after_second() {
    let f = setup();
    let grant_id = f.create();
    f.escrow.attest_term(&grant_id, &0, &None);
    let release_after = f.escrow.get_term(&grant_id, &0).release_after;

    f.set_timestamp(release_after);

    f.escrow.release_term(&grant_id, &0);
    assert_eq!(
        f.escrow.get_term(&grant_id, &0).status,
        TermStatus::Released
    );
    assert_eq!(f.token.balance(&f.school_payout), TERM_AMOUNT);
}

#[test]
fn dispute_term_is_allowed_one_second_before_release_after() {
    let f = setup();
    let grant_id = f.create();
    f.escrow.attest_term(&grant_id, &0, &None);
    let release_after = f.escrow.get_term(&grant_id, &0).release_after;

    f.set_timestamp(release_after - 1);

    f.escrow.dispute_term(&grant_id, &0);
    assert_eq!(
        f.escrow.get_term(&grant_id, &0).status,
        TermStatus::Disputed
    );
}

#[test]
fn dispute_term_is_rejected_at_exact_release_after_second() {
    let f = setup();
    let grant_id = f.create();
    f.escrow.attest_term(&grant_id, &0, &None);
    let release_after = f.escrow.get_term(&grant_id, &0).release_after;

    f.set_timestamp(release_after);

    let err = f
        .escrow
        .try_dispute_term(&grant_id, &0)
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::DisputeWindowClosed);
    assert_eq!(
        f.escrow.get_term(&grant_id, &0).status,
        TermStatus::Attested
    );
}

#[test]
fn exact_release_after_second_allows_release_and_rejects_dispute() {
    let f = setup();
    let release_grant = f.create();
    let dispute_grant = f.create();
    f.escrow.attest_term(&release_grant, &0, &None);
    f.escrow.attest_term(&dispute_grant, &0, &None);

    let release_after = f.escrow.get_term(&release_grant, &0).release_after;
    assert_eq!(
        f.escrow.get_term(&dispute_grant, &0).release_after,
        release_after
    );

    f.set_timestamp(release_after);

    f.escrow.release_term(&release_grant, &0);
    let err = f
        .escrow
        .try_dispute_term(&dispute_grant, &0)
        .err()
        .unwrap()
        .unwrap();

    assert_eq!(
        f.escrow.get_term(&release_grant, &0).status,
        TermStatus::Released
    );
    assert_eq!(err, EscrowError::DisputeWindowClosed);
    assert_eq!(
        f.escrow.get_term(&dispute_grant, &0).status,
        TermStatus::Attested
    );
}
