//! End-to-end integration tests for a grant whose institution is suspended
//! part-way through the grant lifecycle.
//!
//! A suspended institution fails the registry's `payout_of` check, so
//! `release_term` traps and `sweep` / `settleable` skip the grant. These tests
//! drive the registry and escrow together to show that an attested term can
//! still be disputed and refunded while the dispute window is open, and that
//! any remaining terms are either settled after re-verification or returned to
//! the sponsor instead of being stranded in escrow.

use institution_registry::{InstitutionRegistry, InstitutionRegistryClient, InstitutionStatus};
use soroban_sdk::{
    testutils::{Address as _, EnvTestConfig, Ledger as _},
    token, Address, Env, String, Vec,
};
use tuition_escrow::{GrantStatus, TermStatus, TuitionEscrow, TuitionEscrowClient};

const TERM_AMOUNT: i128 = 50_0000000;
const TERMS: u32 = 2;
const WINDOW: u64 = 7 * 24 * 60 * 60;
const FUNDING: i128 = 100_000_000_000;

struct Fixture {
    env: Env,
    registry: InstitutionRegistryClient<'static>,
    escrow: TuitionEscrowClient<'static>,
    token: token::TokenClient<'static>,
    sponsor: Address,
    institution: Address,
    school_payout: Address,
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
    let token = token::TokenClient::new(&env, &token_id);

    registry.register(
        &institution,
        &school_payout,
        &String::from_str(&env, "Suspended School"),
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

    Fixture {
        env,
        registry,
        escrow,
        token,
        sponsor,
        institution,
        school_payout,
        grant_id,
    }
}

fn advance(env: &Env, seconds: u64) {
    let now = env.ledger().timestamp();
    env.ledger().with_mut(|l| l.timestamp = now + seconds);
}

#[test]
fn mid_grant_suspension_unwinds_attested_term_to_a_sponsor_refund() {
    let f = setup();
    let total = TERM_AMOUNT * i128::from(TERMS);

    // register -> verify -> create -> attest
    assert_eq!(
        f.registry.get_institution(&f.institution).status,
        InstitutionStatus::Verified
    );
    assert_eq!(f.token.balance(&f.sponsor), FUNDING - total);
    assert_eq!(f.token.balance(&f.escrow.address), total);
    assert_eq!(f.escrow.locked_amount(&f.grant_id), total);

    f.escrow.attest_term(&f.grant_id, &0, &None);
    let attested = f.escrow.get_term(&f.grant_id, &0);
    assert_eq!(attested.status, TermStatus::Attested);
    assert_eq!(attested.release_after, attested.attested_at + WINDOW);

    // Fraud is discovered before the dispute window closes.
    f.registry.suspend(&f.institution);
    assert_eq!(
        f.registry.get_institution(&f.institution).status,
        InstitutionStatus::Suspended
    );
    // Stays true until the appeal window closes; payouts are blocked at once.
    assert!(f.registry.is_verified(&f.institution));
    assert!(f.registry.try_payout_of(&f.institution).is_err());

    // The sponsor can still freeze the attested term inside the window.
    f.escrow.dispute_term(&f.grant_id, &0);
    assert_eq!(
        f.escrow.get_term(&f.grant_id, &0).status,
        TermStatus::Disputed
    );
    assert_eq!(f.token.balance(&f.escrow.address), total);
    assert_eq!(f.token.balance(&f.school_payout), 0);

    // Resolving against the institution refunds the disputed term.
    f.escrow.resolve_dispute(&f.grant_id, &0, &false);
    assert_eq!(
        f.escrow.get_term(&f.grant_id, &0).status,
        TermStatus::Refunded
    );
    let grant = f.escrow.get_grant(&f.grant_id);
    assert_eq!(grant.status, GrantStatus::Active);
    assert_eq!(grant.next_term, 1);
    assert_eq!(f.token.balance(&f.sponsor), FUNDING - TERM_AMOUNT);
    assert_eq!(f.token.balance(&f.escrow.address), TERM_AMOUNT);
    assert_eq!(f.token.balance(&f.school_payout), 0);
    assert_eq!(f.escrow.locked_amount(&f.grant_id), TERM_AMOUNT);

    // The unattested remainder can be withdrawn, so nothing is left stranded.
    f.escrow.cancel_grant(&f.grant_id);
    let grant = f.escrow.get_grant(&f.grant_id);
    assert_eq!(grant.status, GrantStatus::Cancelled);
    assert_eq!(grant.next_term, 1);
    assert_eq!(f.token.balance(&f.sponsor), FUNDING);
    assert_eq!(f.token.balance(&f.escrow.address), 0);
    assert_eq!(f.token.balance(&f.school_payout), 0);
    assert_eq!(f.escrow.locked_amount(&f.grant_id), 0);
    assert_eq!(
        f.escrow.get_term(&f.grant_id, &1).status,
        TermStatus::Pending
    );
}

#[test]
fn suspended_institution_settlement_stalls_until_it_is_verified_again() {
    let f = setup();
    let total = TERM_AMOUNT * i128::from(TERMS);

    f.escrow.attest_term(&f.grant_id, &0, &None);
    f.registry.suspend(&f.institution);
    advance(&f.env, WINDOW + 1);

    // Once the window has elapsed the term cannot be disputed, and the
    // suspended institution cannot resolve a payout, so release traps.
    assert!(f.escrow.try_release_term(&f.grant_id, &0).is_err());
    assert_eq!(
        f.escrow.get_term(&f.grant_id, &0).status,
        TermStatus::Attested
    );
    assert_eq!(f.escrow.get_grant(&f.grant_id).next_term, 0);
    assert_eq!(f.token.balance(&f.escrow.address), total);
    assert_eq!(f.token.balance(&f.school_payout), 0);

    let ids = Vec::from_array(&f.env, [f.grant_id]);
    assert_eq!(f.escrow.settleable(&ids).len(), 0);
    assert_eq!(f.escrow.sweep(&ids), 0);
    assert_eq!(
        f.escrow.get_term(&f.grant_id, &0).status,
        TermStatus::Attested
    );
    assert_eq!(f.token.balance(&f.escrow.address), total);
    assert_eq!(f.token.balance(&f.school_payout), 0);

    // Re-verification puts the grant back in the settlement queue.
    f.registry.verify(&f.institution);
    assert_eq!(
        f.registry.get_institution(&f.institution).status,
        InstitutionStatus::Verified
    );
    assert_eq!(f.escrow.settleable(&ids).get(0), Some(f.grant_id));
    assert_eq!(f.escrow.sweep(&ids), 1);
    assert_eq!(
        f.escrow.get_term(&f.grant_id, &0).status,
        TermStatus::Released
    );
    assert_eq!(f.escrow.get_grant(&f.grant_id).next_term, 1);
    assert_eq!(f.token.balance(&f.school_payout), TERM_AMOUNT);
    assert_eq!(f.token.balance(&f.escrow.address), TERM_AMOUNT);

    // The second term settles normally and the grant completes.
    f.escrow.attest_term(&f.grant_id, &1, &None);
    advance(&f.env, WINDOW + 1);
    f.escrow.release_term(&f.grant_id, &1);
    let grant = f.escrow.get_grant(&f.grant_id);
    assert_eq!(grant.status, GrantStatus::Completed);
    assert_eq!(grant.next_term, 2);
    assert_eq!(f.token.balance(&f.school_payout), total);
    assert_eq!(f.token.balance(&f.escrow.address), 0);
    assert_eq!(f.escrow.locked_amount(&f.grant_id), 0);
    assert_eq!(
        f.escrow.get_term(&f.grant_id, &1).status,
        TermStatus::Released
    );
}
