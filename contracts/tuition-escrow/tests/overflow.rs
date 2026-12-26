//! Overflow edge tests for grant funding, settlement, and refund math.
//!
//! These tests pin checked multiplication at `i128` boundaries so malicious or
//! mistyped grant terms return `EscrowError::Overflow` instead of panicking or
//! wrapping the funded total.

use institution_registry::{InstitutionRegistry, InstitutionRegistryClient};
use soroban_sdk::{
    testutils::{Address as _, EnvTestConfig, Ledger as _},
    token, Address, Env, String,
};
use tuition_escrow::{EscrowError, TuitionEscrow, TuitionEscrowClient};

const WINDOW: u64 = 7 * 24 * 60 * 60;

struct Fixture<'a> {
    env: Env,
    escrow: TuitionEscrowClient<'a>,
    token: token::TokenClient<'a>,
    token_id: Address,
    escrow_id: Address,
    sponsor: Address,
    beneficiary: Address,
    institution: Address,
    school_payout: Address,
}

fn setup() -> Fixture<'static> {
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

    registry.register(
        &institution,
        &school_payout,
        &String::from_str(&env, "Overflow College"),
        &String::from_str(&env, "RW"),
    );
    registry.verify(&institution);

    Fixture {
        env: env.clone(),
        escrow,
        token: token::TokenClient::new(&env, &token_id),
        token_id,
        escrow_id,
        sponsor,
        beneficiary,
        institution,
        school_payout,
    }
}

impl Fixture<'_> {
    fn mint_sponsor(&self, amount: i128) {
        token::StellarAssetClient::new(&self.env, &self.token_id).mint(&self.sponsor, &amount);
    }

    fn advance(&self, seconds: u64) {
        self.env
            .ledger()
            .set_timestamp(self.env.ledger().timestamp() + seconds);
    }

    fn create(&self, term_amount: i128, terms_total: u32) -> u64 {
        self.escrow.create_grant(
            &self.sponsor,
            &self.beneficiary,
            &self.institution,
            &self.token_id,
            &term_amount,
            &terms_total,
            &None,
        )
    }
}

#[test]
fn overflowing_grant_totals_return_overflow_without_moving_funds() {
    let f = setup();
    let sponsor_before = f.token.balance(&f.sponsor);

    let cases = [
        (i128::MAX, 2u32),
        (i128::MAX, u32::MAX),
        (i128::MAX / 2 + 1, 2),
        (i128::MAX / 3 + 1, 3),
        (i128::MAX / 7 + 1, 7),
        (i128::MAX / i128::from(u32::MAX) + 1, u32::MAX),
    ];

    for (term_amount, terms_total) in cases {
        let result = f.escrow.try_create_grant(
            &f.sponsor,
            &f.beneficiary,
            &f.institution,
            &f.token_id,
            &term_amount,
            &terms_total,
            &None,
        );

        assert_eq!(
            result.err().unwrap().unwrap(),
            EscrowError::Overflow,
            "term_amount={term_amount} terms_total={terms_total} should overflow"
        );
        assert_eq!(f.escrow.next_grant_id(), 0);
        assert_eq!(f.token.balance(&f.sponsor), sponsor_before);
        assert_eq!(f.token.balance(&f.escrow_id), 0);
    }
}

#[test]
fn maximum_single_term_grant_funds_and_releases_without_overflow() {
    let f = setup();
    f.mint_sponsor(i128::MAX);

    let grant_id = f.create(i128::MAX, 1);
    assert_eq!(grant_id, 0);
    assert_eq!(f.token.balance(&f.escrow_id), i128::MAX);
    assert_eq!(f.escrow.locked_amount(&grant_id), i128::MAX);

    f.advance(100);
    f.escrow.attest_term(&grant_id, &0, &None);
    f.advance(WINDOW + 1);
    f.escrow.release_term(&grant_id, &0);

    assert_eq!(f.token.balance(&f.school_payout), i128::MAX);
    assert_eq!(f.token.balance(&f.escrow_id), 0);
    assert_eq!(f.escrow.locked_amount(&grant_id), 0);
    assert_eq!(f.token.balance(&f.sponsor), 0);
}

#[test]
fn maximum_single_term_grant_cancels_without_refund_overflow() {
    let f = setup();
    f.mint_sponsor(i128::MAX);

    let grant_id = f.create(i128::MAX, 1);
    assert_eq!(f.token.balance(&f.sponsor), 0);
    assert_eq!(f.token.balance(&f.escrow_id), i128::MAX);

    f.escrow.cancel_grant(&grant_id);

    assert_eq!(f.token.balance(&f.sponsor), i128::MAX);
    assert_eq!(f.token.balance(&f.escrow_id), 0);
    assert_eq!(f.escrow.locked_amount(&grant_id), 0);
}

#[test]
fn largest_non_overflowing_total_is_accepted() {
    let f = setup();
    f.mint_sponsor(i128::MAX);

    let term_amount = i128::MAX / 2;
    let total = term_amount * 2;
    assert_eq!(total, i128::MAX - 1);

    let grant_id = f.create(term_amount, 2);
    assert_eq!(grant_id, 0);
    assert_eq!(f.token.balance(&f.escrow_id), total);
    assert_eq!(f.token.balance(&f.sponsor), 1);
    assert_eq!(f.escrow.locked_amount(&grant_id), total);

    f.escrow.cancel_grant(&grant_id);
    assert_eq!(f.token.balance(&f.sponsor), i128::MAX);
    assert_eq!(f.token.balance(&f.escrow_id), 0);
}
