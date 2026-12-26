#![cfg(test)]
// Constants group digits to mirror USDC's 7-decimal precision (50_0000000 = 50 USDC).
#![allow(clippy::inconsistent_digit_grouping)]

//! Exhaustive negative state-transition suite.
//!
//! Every test drives the escrow into a state where an operation must be
//! rejected and asserts the exact [`EscrowError`] returned.

use super::*;
use institution_registry::{InstitutionRegistry, InstitutionRegistryClient};
use soroban_sdk::{
    testutils::{Address as _, Ledger as _},
    token, Address, Env, String, Vec,
};

const TERM_AMOUNT: i128 = 50_0000000;
const TERMS: u32 = 4;
const WINDOW: u64 = 7 * 24 * 60 * 60;
const SPONSOR_FUNDING: i128 = 10_000_0000000;

macro_rules! assert_escrow_error {
    ($call:expr, $expected:expr) => {{
        let err = $call
            .err()
            .expect("call should fail")
            .expect("call should return a typed EscrowError");
        assert_eq!(err, $expected);
    }};
}

struct Fixture<'a> {
    env: Env,
    escrow: TuitionEscrowClient<'a>,
    registry: InstitutionRegistryClient<'a>,
    token: token::TokenClient<'a>,
    sponsor: Address,
    beneficiary: Address,
    institution: Address,
    escrow_admin: Address,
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
        registry,
        token: token::TokenClient::new(&env, &token_id),
        sponsor,
        beneficiary,
        institution,
        escrow_admin,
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

    fn attest(&self, grant_id: u64, term: u32) {
        self.escrow.attest_term(&grant_id, &term, &None);
    }

    /// Attest a term, let its window close, and release it.
    fn release(&self, grant_id: u64, term: u32) {
        self.escrow.attest_term(&grant_id, &term, &None);
        self.advance(WINDOW + 1);
        self.escrow.release_term(&grant_id, &term);
    }

    /// Attest a term and immediately dispute it.
    fn dispute(&self, grant_id: u64, term: u32) {
        self.escrow.attest_term(&grant_id, &term, &None);
        self.escrow.dispute_term(&grant_id, &term);
    }

    fn complete(&self, grant_id: u64) {
        for term in 0..TERMS {
            self.release(grant_id, term);
        }
    }
}

// ----- configuration --------------------------------------------------------

#[test]
fn uninitialized_contract_rejects_every_entry_point() {
    let env = Env::default();
    env.mock_all_auths();
    let escrow = TuitionEscrowClient::new(&env, &env.register(TuitionEscrow, ()));
    let sponsor = Address::generate(&env);
    let beneficiary = Address::generate(&env);
    let institution = Address::generate(&env);
    let token_id = Address::generate(&env);

    assert_escrow_error!(escrow.try_get_config(), EscrowError::NotInitialized);
    assert_escrow_error!(
        escrow.try_create_grant(
            &sponsor,
            &beneficiary,
            &institution,
            &token_id,
            &TERM_AMOUNT,
            &TERMS,
            &None,
        ),
        EscrowError::NotInitialized
    );
    assert_escrow_error!(
        escrow.try_attest_term(&0, &0, &None),
        EscrowError::NotInitialized
    );
    assert_escrow_error!(escrow.try_release_term(&0, &0), EscrowError::NotInitialized);
    assert_escrow_error!(escrow.try_dispute_term(&0, &0), EscrowError::NotInitialized);
    assert_escrow_error!(
        escrow.try_resolve_dispute(&0, &0, &true),
        EscrowError::NotInitialized
    );
    assert_escrow_error!(escrow.try_cancel_grant(&0), EscrowError::NotInitialized);
    assert_escrow_error!(
        escrow.try_sweep(&Vec::new(&env)),
        EscrowError::NotInitialized
    );
    assert_escrow_error!(
        escrow.try_settleable(&Vec::new(&env)),
        EscrowError::NotInitialized
    );
}

#[test]
fn initialize_rejects_a_second_call() {
    let f = setup();
    assert_escrow_error!(
        f.escrow
            .try_initialize(&f.escrow_admin, &f.registry.address, &WINDOW),
        EscrowError::AlreadyInitialized
    );
}

#[test]
fn initialize_rejects_a_zero_dispute_window() {
    let env = Env::default();
    env.mock_all_auths();
    let escrow = TuitionEscrowClient::new(&env, &env.register(TuitionEscrow, ()));
    assert_escrow_error!(
        escrow.try_initialize(&Address::generate(&env), &Address::generate(&env), &0u64),
        EscrowError::InvalidDisputeWindow
    );
}

// ----- grant creation -------------------------------------------------------

#[test]
fn create_grant_rejects_invalid_economics() {
    let f = setup();
    for (amount, terms, expected) in [
        (0i128, TERMS, EscrowError::InvalidAmount),
        (-1i128, TERMS, EscrowError::InvalidAmount),
        (TERM_AMOUNT, 0u32, EscrowError::InvalidTermCount),
    ] {
        assert_escrow_error!(
            f.escrow.try_create_grant(
                &f.sponsor,
                &f.beneficiary,
                &f.institution,
                &f.token.address,
                &amount,
                &terms,
                &None,
            ),
            expected
        );
    }
}

#[test]
fn create_grant_rejects_overflowing_total() {
    let f = setup();
    assert_escrow_error!(
        f.escrow.try_create_grant(
            &f.sponsor,
            &f.beneficiary,
            &f.institution,
            &f.token.address,
            &(i128::MAX / 2),
            &4u32,
            &None,
        ),
        EscrowError::Overflow
    );
}

#[test]
fn create_grant_rejects_unverified_and_unknown_institutions() {
    let f = setup();

    let pending = Address::generate(&f.env);
    f.registry.register(
        &pending,
        &Address::generate(&f.env),
        &String::from_str(&f.env, "Unvetted Academy"),
        &String::from_str(&f.env, "NG"),
    );
    let ghost = Address::generate(&f.env);

    for institution in [pending, ghost] {
        assert_escrow_error!(
            f.escrow.try_create_grant(
                &f.sponsor,
                &f.beneficiary,
                &institution,
                &f.token.address,
                &TERM_AMOUNT,
                &TERMS,
                &None,
            ),
            EscrowError::InstitutionNotVerified
        );
    }
}

// ----- unknown grants and out-of-range terms --------------------------------

#[test]
fn unknown_grant_is_rejected_by_every_entry_point() {
    let f = setup();
    let ghost = 999u64;

    assert_escrow_error!(
        f.escrow.try_attest_term(&ghost, &0, &None),
        EscrowError::GrantNotFound
    );
    assert_escrow_error!(
        f.escrow.try_release_term(&ghost, &0),
        EscrowError::GrantNotFound
    );
    assert_escrow_error!(
        f.escrow.try_dispute_term(&ghost, &0),
        EscrowError::GrantNotFound
    );
    assert_escrow_error!(
        f.escrow.try_resolve_dispute(&ghost, &0, &true),
        EscrowError::GrantNotFound
    );
    assert_escrow_error!(
        f.escrow.try_cancel_grant(&ghost),
        EscrowError::GrantNotFound
    );
    assert_escrow_error!(f.escrow.try_get_grant(&ghost), EscrowError::GrantNotFound);
    assert_escrow_error!(
        f.escrow.try_get_term(&ghost, &0),
        EscrowError::GrantNotFound
    );
    assert_escrow_error!(f.escrow.try_get_terms(&ghost), EscrowError::GrantNotFound);
    assert_escrow_error!(
        f.escrow.try_locked_amount(&ghost),
        EscrowError::GrantNotFound
    );
}

#[test]
fn out_of_range_term_is_rejected_by_every_term_entry_point() {
    let f = setup();
    let grant_id = f.create();

    for term_index in [TERMS, u32::MAX] {
        assert_escrow_error!(
            f.escrow.try_attest_term(&grant_id, &term_index, &None),
            EscrowError::TermNotFound
        );
        assert_escrow_error!(
            f.escrow.try_release_term(&grant_id, &term_index),
            EscrowError::TermNotFound
        );
        assert_escrow_error!(
            f.escrow.try_dispute_term(&grant_id, &term_index),
            EscrowError::TermNotFound
        );
        assert_escrow_error!(
            f.escrow.try_resolve_dispute(&grant_id, &term_index, &true),
            EscrowError::TermNotFound
        );
        assert_escrow_error!(
            f.escrow.try_get_term(&grant_id, &term_index),
            EscrowError::TermNotFound
        );
    }
}

// ----- attestation ----------------------------------------------------------

#[test]
fn attest_rejects_out_of_order_terms() {
    let f = setup();
    let grant_id = f.create();

    // Pending terms that are not the grant's next term.
    for term_index in [1u32, 2, 3] {
        assert_escrow_error!(
            f.escrow.try_attest_term(&grant_id, &term_index, &None),
            EscrowError::OutOfOrderTerm
        );
    }

    // After settling term 0, term 2 is still ahead of next_term (1).
    f.release(grant_id, 0);
    assert_escrow_error!(
        f.escrow.try_attest_term(&grant_id, &2, &None),
        EscrowError::OutOfOrderTerm
    );
}

#[test]
fn attest_rejects_attested_and_disputed_current_terms() {
    let f = setup();

    let attested = f.create();
    f.attest(attested, 0);
    assert_escrow_error!(
        f.escrow.try_attest_term(&attested, &0, &None),
        EscrowError::TermNotPending
    );

    let disputed = f.create();
    f.dispute(disputed, 0);
    assert_escrow_error!(
        f.escrow.try_attest_term(&disputed, &0, &None),
        EscrowError::TermNotPending
    );
}

#[test]
fn attest_rejects_already_released_and_refunded_terms() {
    let f = setup();

    let released = f.create();
    f.release(released, 0);
    assert_escrow_error!(
        f.escrow.try_attest_term(&released, &0, &None),
        EscrowError::OutOfOrderTerm
    );

    let refunded = f.create();
    f.dispute(refunded, 0);
    f.escrow.resolve_dispute(&refunded, &0, &false);
    assert_escrow_error!(
        f.escrow.try_attest_term(&refunded, &0, &None),
        EscrowError::OutOfOrderTerm
    );
}

// ----- release --------------------------------------------------------------

#[test]
fn release_rejects_pending_terms() {
    let f = setup();
    let grant_id = f.create();

    // Current term is pending.
    assert_escrow_error!(
        f.escrow.try_release_term(&grant_id, &0),
        EscrowError::TermNotAttested
    );
    // A future pending term is not attestable out of order either.
    assert_escrow_error!(
        f.escrow.try_release_term(&grant_id, &1),
        EscrowError::TermNotAttested
    );

    f.attest(grant_id, 0);
    assert_escrow_error!(
        f.escrow.try_release_term(&grant_id, &1),
        EscrowError::TermNotAttested
    );
}

#[test]
fn release_rejects_disputed_already_released_and_refunded_terms() {
    let f = setup();

    let disputed = f.create();
    f.dispute(disputed, 0);
    assert_escrow_error!(
        f.escrow.try_release_term(&disputed, &0),
        EscrowError::TermNotAttested
    );

    let released = f.create();
    f.release(released, 0);
    assert_escrow_error!(
        f.escrow.try_release_term(&released, &0),
        EscrowError::TermNotAttested
    );

    let refunded = f.create();
    f.dispute(refunded, 0);
    f.escrow.resolve_dispute(&refunded, &0, &false);
    assert_escrow_error!(
        f.escrow.try_release_term(&refunded, &0),
        EscrowError::TermNotAttested
    );
}

#[test]
fn release_rejects_attested_term_before_window_closes() {
    let f = setup();
    let grant_id = f.create();
    f.attest(grant_id, 0);
    f.advance(WINDOW - 1);

    assert_escrow_error!(
        f.escrow.try_release_term(&grant_id, &0),
        EscrowError::DisputeWindowOpen
    );
}

// ----- disputes -------------------------------------------------------------

#[test]
fn dispute_rejects_pending_terms() {
    let f = setup();
    let grant_id = f.create();

    assert_escrow_error!(
        f.escrow.try_dispute_term(&grant_id, &0),
        EscrowError::TermNotAttested
    );
    assert_escrow_error!(
        f.escrow.try_dispute_term(&grant_id, &1),
        EscrowError::TermNotAttested
    );
}

#[test]
fn dispute_rejects_disputed_released_and_refunded_terms() {
    let f = setup();

    let disputed = f.create();
    f.dispute(disputed, 0);
    assert_escrow_error!(
        f.escrow.try_dispute_term(&disputed, &0),
        EscrowError::TermNotAttested
    );

    let released = f.create();
    f.release(released, 0);
    assert_escrow_error!(
        f.escrow.try_dispute_term(&released, &0),
        EscrowError::TermNotAttested
    );

    let refunded = f.create();
    f.dispute(refunded, 0);
    f.escrow.resolve_dispute(&refunded, &0, &false);
    assert_escrow_error!(
        f.escrow.try_dispute_term(&refunded, &0),
        EscrowError::TermNotAttested
    );
}

#[test]
fn dispute_rejects_terms_at_or_after_window_close() {
    let f = setup();

    // Exactly at release_after the window is already closed.
    let boundary = f.create();
    f.attest(boundary, 0);
    f.advance(WINDOW);
    assert_escrow_error!(
        f.escrow.try_dispute_term(&boundary, &0),
        EscrowError::DisputeWindowClosed
    );

    let late = f.create();
    f.attest(late, 0);
    f.advance(WINDOW + 1);
    assert_escrow_error!(
        f.escrow.try_dispute_term(&late, &0),
        EscrowError::DisputeWindowClosed
    );
}

// ----- dispute resolution ---------------------------------------------------

#[test]
fn resolve_rejects_pending_and_attested_terms() {
    let f = setup();
    let grant_id = f.create();

    assert_escrow_error!(
        f.escrow.try_resolve_dispute(&grant_id, &0, &true),
        EscrowError::TermNotDisputed
    );
    assert_escrow_error!(
        f.escrow.try_resolve_dispute(&grant_id, &0, &false),
        EscrowError::TermNotDisputed
    );

    f.attest(grant_id, 0);
    assert_escrow_error!(
        f.escrow.try_resolve_dispute(&grant_id, &0, &true),
        EscrowError::TermNotDisputed
    );
    assert_escrow_error!(
        f.escrow.try_resolve_dispute(&grant_id, &1, &true),
        EscrowError::TermNotDisputed
    );
}

#[test]
fn resolve_rejects_already_resolved_terms() {
    let f = setup();

    let released = f.create();
    f.dispute(released, 0);
    f.escrow.resolve_dispute(&released, &0, &true);
    assert_escrow_error!(
        f.escrow.try_resolve_dispute(&released, &0, &true),
        EscrowError::TermNotDisputed
    );
    assert_escrow_error!(
        f.escrow.try_resolve_dispute(&released, &0, &false),
        EscrowError::TermNotDisputed
    );

    let refunded = f.create();
    f.dispute(refunded, 0);
    f.escrow.resolve_dispute(&refunded, &0, &false);
    assert_escrow_error!(
        f.escrow.try_resolve_dispute(&refunded, &0, &false),
        EscrowError::TermNotDisputed
    );
    assert_escrow_error!(
        f.escrow.try_resolve_dispute(&refunded, &0, &true),
        EscrowError::TermNotDisputed
    );
}

// ----- cancellation ---------------------------------------------------------

#[test]
fn cancel_rejects_grants_with_an_open_attestation_or_dispute() {
    let f = setup();

    let attested = f.create();
    f.attest(attested, 0);
    assert_escrow_error!(
        f.escrow.try_cancel_grant(&attested),
        EscrowError::SettlementInFlight
    );

    let disputed = f.create();
    f.dispute(disputed, 0);
    assert_escrow_error!(
        f.escrow.try_cancel_grant(&disputed),
        EscrowError::SettlementInFlight
    );

    // The guard also applies to later terms, not only term 0.
    let progressed = f.create();
    f.release(progressed, 0);
    f.attest(progressed, 1);
    assert_escrow_error!(
        f.escrow.try_cancel_grant(&progressed),
        EscrowError::SettlementInFlight
    );
}

#[test]
fn cancel_rejects_completed_and_cancelled_grants() {
    let f = setup();

    let completed = f.create();
    f.complete(completed);
    assert_escrow_error!(
        f.escrow.try_cancel_grant(&completed),
        EscrowError::GrantNotActive
    );

    let cancelled = f.create();
    f.escrow.cancel_grant(&cancelled);
    assert_escrow_error!(
        f.escrow.try_cancel_grant(&cancelled),
        EscrowError::GrantNotActive
    );
}

// ----- terminal grant states ------------------------------------------------

#[test]
fn completed_grant_rejects_every_state_transition() {
    let f = setup();
    let grant_id = f.create();
    f.complete(grant_id);
    assert_eq!(f.escrow.get_grant(&grant_id).status, GrantStatus::Completed);

    for term_index in [0u32, TERMS] {
        assert_escrow_error!(
            f.escrow.try_attest_term(&grant_id, &term_index, &None),
            EscrowError::GrantNotActive
        );
        assert_escrow_error!(
            f.escrow.try_release_term(&grant_id, &term_index),
            EscrowError::GrantNotActive
        );
        assert_escrow_error!(
            f.escrow.try_dispute_term(&grant_id, &term_index),
            EscrowError::GrantNotActive
        );
        assert_escrow_error!(
            f.escrow.try_resolve_dispute(&grant_id, &term_index, &true),
            EscrowError::GrantNotActive
        );
        assert_escrow_error!(
            f.escrow.try_resolve_dispute(&grant_id, &term_index, &false),
            EscrowError::GrantNotActive
        );
    }
    assert_escrow_error!(
        f.escrow.try_cancel_grant(&grant_id),
        EscrowError::GrantNotActive
    );
}

#[test]
fn cancelled_grant_rejects_every_state_transition() {
    let f = setup();
    let grant_id = f.create();
    f.escrow.cancel_grant(&grant_id);
    assert_eq!(f.escrow.get_grant(&grant_id).status, GrantStatus::Cancelled);

    for term_index in [0u32, TERMS] {
        assert_escrow_error!(
            f.escrow.try_attest_term(&grant_id, &term_index, &None),
            EscrowError::GrantNotActive
        );
        assert_escrow_error!(
            f.escrow.try_release_term(&grant_id, &term_index),
            EscrowError::GrantNotActive
        );
        assert_escrow_error!(
            f.escrow.try_dispute_term(&grant_id, &term_index),
            EscrowError::GrantNotActive
        );
        assert_escrow_error!(
            f.escrow.try_resolve_dispute(&grant_id, &term_index, &true),
            EscrowError::GrantNotActive
        );
        assert_escrow_error!(
            f.escrow.try_resolve_dispute(&grant_id, &term_index, &false),
            EscrowError::GrantNotActive
        );
    }
    assert_escrow_error!(
        f.escrow.try_cancel_grant(&grant_id),
        EscrowError::GrantNotActive
    );
}

// ----- batch entry points ---------------------------------------------------

#[test]
fn batch_entry_points_reject_oversized_requests() {
    let f = setup();
    let mut ids = Vec::new(&f.env);
    for i in 0..=MAX_SWEEP as u64 {
        ids.push_back(i);
    }

    assert_escrow_error!(f.escrow.try_sweep(&ids), EscrowError::BatchTooLarge);
    assert_escrow_error!(f.escrow.try_settleable(&ids), EscrowError::BatchTooLarge);
}
