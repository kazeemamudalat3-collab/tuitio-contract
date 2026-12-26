#![cfg(test)]
// Constants group digits to mirror USDC's 7-decimal precision (50_0000000 = 50 USDC).
#![allow(clippy::inconsistent_digit_grouping)]

use super::*;
use institution_registry::{InstitutionRegistry, InstitutionRegistryClient};
use soroban_sdk::{
    testutils::{
        storage::Persistent as _, Address as _, Events as _, Ledger as _, MockAuth, MockAuthInvoke,
    },
    token, vec, Address, Env, Event, IntoVal, String, Val,
};

/// One academic term, priced in USDC's 7 decimals. 50.0000000 USDC.
const TERM_AMOUNT: i128 = 50_0000000;
const TERMS: u32 = 4;
const WINDOW: u64 = 7 * 24 * 60 * 60; // 7 days
const SPONSOR_FUNDING: i128 = 10_000_0000000;

struct Fixture<'a> {
    env: Env,
    escrow: TuitionEscrowClient<'a>,
    registry: InstitutionRegistryClient<'a>,
    token: token::TokenClient<'a>,
    sponsor: Address,
    beneficiary: Address,
    institution: Address,
    school_payout: Address,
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
        school_payout,
        escrow_admin,
    }
}

impl Fixture<'_> {
    fn create(&self) -> u64 {
        self.create_with_window(None)
    }

    /// Replace the blanket auth mock with a signature from `signer` only.
    fn sign_only(&self, signer: &Address, fn_name: &'static str, args: Vec<Val>) {
        self.env.mock_auths(&[MockAuth {
            address: signer,
            invoke: &MockAuthInvoke {
                contract: &self.escrow.address,
                fn_name,
                args,
                sub_invokes: &[],
            },
        }]);
    }

    fn create_with_window(&self, dispute_window: Option<u64>) -> u64 {
        self.escrow.create_grant(
            &self.sponsor,
            &self.beneficiary,
            &self.institution,
            &self.token.address,
            &TERM_AMOUNT,
            &TERMS,
            &dispute_window,
        )
    }

    fn advance(&self, seconds: u64) {
        let now = self.env.ledger().timestamp();
        self.env.ledger().with_mut(|l| l.timestamp = now + seconds);
    }

    /// Attest a term and let its dispute window elapse.
    fn attest_and_wait(&self, grant_id: u64, term: u32) {
        self.escrow.attest_term(&grant_id, &term, &None);
        self.advance(WINDOW + 1);
    }
}

// ----- creation -------------------------------------------------------------

#[test]
fn create_grant_pulls_full_commitment_into_escrow() {
    let f = setup();
    let grant_id = f.create();

    let total = TERM_AMOUNT * i128::from(TERMS);
    assert_eq!(f.token.balance(&f.escrow.address), total);
    assert_eq!(f.token.balance(&f.sponsor), SPONSOR_FUNDING - total);
    assert_eq!(f.escrow.locked_amount(&grant_id), total);

    let grant = f.escrow.get_grant(&grant_id);
    assert_eq!(grant.status, GrantStatus::Active);
    assert_eq!(grant.next_term, 0);
    assert_eq!(grant.terms_total, TERMS);
    assert_eq!(grant.beneficiary, f.beneficiary);
}

#[test]
fn escrow_invariant_tracks_each_token_independently() {
    let f = setup();
    let first_grant = f.create();

    let second_token_admin = Address::generate(&f.env);
    let second_token_id = f.env.register_stellar_asset_contract_v2(second_token_admin);
    let second_token_id = second_token_id.address();
    token::StellarAssetClient::new(&f.env, &second_token_id).mint(&f.sponsor, &SPONSOR_FUNDING);
    let second_token = token::TokenClient::new(&f.env, &second_token_id);
    let second_grant = f.escrow.create_grant(
        &f.sponsor,
        &f.beneficiary,
        &f.institution,
        &second_token_id,
        &TERM_AMOUNT,
        &TERMS,
        &None,
    );

    f.attest_and_wait(first_grant, 0);
    f.escrow.release_term(&first_grant, &0);

    assert_eq!(
        f.token.balance(&f.escrow.address),
        TERM_AMOUNT * i128::from(TERMS - 1)
    );
    assert_eq!(
        second_token.balance(&f.escrow.address),
        TERM_AMOUNT * i128::from(TERMS)
    );
    assert_eq!(
        f.escrow.locked_amount(&second_grant),
        TERM_AMOUNT * i128::from(TERMS)
    );
}

#[test]
fn create_grant_rejects_unverified_institution() {
    let f = setup();
    let unverified = Address::generate(&f.env);
    f.registry.register(
        &unverified,
        &Address::generate(&f.env),
        &String::from_str(&f.env, "Unvetted Academy"),
        &String::from_str(&f.env, "NG"),
    );
    // Registered but still Pending.
    let err = f
        .escrow
        .try_create_grant(
            &f.sponsor,
            &f.beneficiary,
            &unverified,
            &f.token.address,
            &TERM_AMOUNT,
            &TERMS,
            &None,
        )
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::InstitutionNotVerified);
}

#[test]
fn create_grant_rejects_unknown_institution() {
    let f = setup();
    let ghost = Address::generate(&f.env);
    let err = f
        .escrow
        .try_create_grant(
            &f.sponsor,
            &f.beneficiary,
            &ghost,
            &f.token.address,
            &TERM_AMOUNT,
            &TERMS,
            &None,
        )
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::InstitutionNotVerified);
}

#[test]
fn create_grant_rejects_bad_economics() {
    let f = setup();
    for (amount, terms, expected) in [
        (0i128, TERMS, EscrowError::InvalidAmount),
        (-1i128, TERMS, EscrowError::InvalidAmount),
        (TERM_AMOUNT, 0u32, EscrowError::InvalidTermCount),
    ] {
        let err = f
            .escrow
            .try_create_grant(
                &f.sponsor,
                &f.beneficiary,
                &f.institution,
                &f.token.address,
                &amount,
                &terms,
                &None,
            )
            .err()
            .unwrap()
            .unwrap();
        assert_eq!(err, expected);
    }
}

#[test]
fn create_grant_rejects_overflowing_total() {
    let f = setup();
    let err = f
        .escrow
        .try_create_grant(
            &f.sponsor,
            &f.beneficiary,
            &f.institution,
            &f.token.address,
            &(i128::MAX / 2),
            &4u32,
            &None,
        )
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::Overflow);
}

#[test]
fn grant_ids_increment() {
    let f = setup();
    assert_eq!(f.create(), 0);
    assert_eq!(f.create(), 1);
    assert_eq!(f.escrow.next_grant_id(), 2);
}

// ----- attestation ----------------------------------------------------------

#[test]
fn attest_starts_window_without_moving_funds() {
    let f = setup();
    let grant_id = f.create();
    let escrow_balance = f.token.balance(&f.escrow.address);

    f.escrow.attest_term(&grant_id, &0, &None);

    // This is the core safety property of attestation: it is a claim, not a payment.
    assert_eq!(f.token.balance(&f.escrow.address), escrow_balance);
    assert_eq!(f.token.balance(&f.school_payout), 0);

    let term = f.escrow.get_term(&grant_id, &0);
    assert_eq!(term.status, TermStatus::Attested);
    assert_eq!(term.release_after, term.attested_at + WINDOW);
}

#[test]
fn attest_must_follow_term_order() {
    let f = setup();
    let grant_id = f.create();
    let err = f
        .escrow
        .try_attest_term(&grant_id, &2, &None)
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::OutOfOrderTerm);
}

#[test]
fn attest_rejects_term_beyond_grant() {
    let f = setup();
    let grant_id = f.create();
    let err = f
        .escrow
        .try_attest_term(&grant_id, &TERMS, &None)
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::TermNotFound);
}

#[test]
fn attest_rejects_double_attestation() {
    let f = setup();
    let grant_id = f.create();
    f.escrow.attest_term(&grant_id, &0, &None);
    let err = f
        .escrow
        .try_attest_term(&grant_id, &0, &None)
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::TermNotPending);
}

#[test]
fn attest_records_an_optional_evidence_hash() {
    let f = setup();
    let grant_id = f.create();
    let evidence = String::from_str(
        &f.env,
        "bafybeigdyrzt5sfp7udm7hu76uh7y26nf3efuylqabf3oclgtqy55fbzdi",
    );

    f.escrow.attest_term(&grant_id, &0, &Some(evidence.clone()));

    let term = f.escrow.get_term(&grant_id, &0);
    assert_eq!(term.status, TermStatus::Attested);
    assert_eq!(term.evidence_hash, Some(evidence));
}

#[test]
fn attest_rejects_an_empty_evidence_hash() {
    let f = setup();
    let grant_id = f.create();
    let empty = String::from_str(&f.env, "");
    let err = f
        .escrow
        .try_attest_term(&grant_id, &0, &Some(empty))
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::InvalidEvidenceHash);
}

#[test]
fn beneficiary_grants_lists_each_students_grants() {
    let f = setup();
    let first = f.create();
    let second = f.create();
    let other_student = Address::generate(&f.env);
    let other_grant = f.escrow.create_grant(
        &f.sponsor,
        &other_student,
        &f.institution,
        &f.token.address,
        &TERM_AMOUNT,
        &TERMS,
        &None,
    );

    let mine = f.escrow.beneficiary_grants(&f.beneficiary);
    assert_eq!(mine.len(), 2);
    assert_eq!(mine.get(0).unwrap(), first);
    assert_eq!(mine.get(1).unwrap(), second);

    let theirs = f.escrow.beneficiary_grants(&other_student);
    assert_eq!(theirs.len(), 1);
    assert_eq!(theirs.get(0).unwrap(), other_grant);
}

#[test]
fn beneficiary_grants_is_empty_for_an_unknown_address() {
    let f = setup();
    assert_eq!(
        f.escrow
            .beneficiary_grants(&Address::generate(&f.env))
            .len(),
        0
    );
}

// ----- release --------------------------------------------------------------

#[test]
fn release_is_blocked_while_window_is_open() {
    let f = setup();
    let grant_id = f.create();
    f.escrow.attest_term(&grant_id, &0, &None);
    f.advance(WINDOW - 10);

    let err = f
        .escrow
        .try_release_term(&grant_id, &0)
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::DisputeWindowOpen);
}

#[test]
fn release_pays_the_school_not_the_student() {
    let f = setup();
    let grant_id = f.create();
    f.attest_and_wait(grant_id, 0);

    f.escrow.release_term(&grant_id, &0);

    assert_eq!(f.token.balance(&f.school_payout), TERM_AMOUNT);
    // The leakage this protocol exists to prevent.
    assert_eq!(f.token.balance(&f.beneficiary), 0);
    assert_eq!(
        f.escrow.locked_amount(&grant_id),
        TERM_AMOUNT * i128::from(TERMS - 1)
    );
    assert_eq!(f.escrow.get_grant(&grant_id).next_term, 1);
    assert_eq!(
        f.escrow.get_term(&grant_id, &0).status,
        TermStatus::Released
    );
}

#[test]
fn release_requires_attestation_first() {
    let f = setup();
    let grant_id = f.create();
    let err = f
        .escrow
        .try_release_term(&grant_id, &0)
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::TermNotAttested);
}

#[test]
fn release_cannot_run_twice() {
    let f = setup();
    let grant_id = f.create();
    f.attest_and_wait(grant_id, 0);
    f.escrow.release_term(&grant_id, &0);

    let err = f
        .escrow
        .try_release_term(&grant_id, &0)
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::TermNotAttested);
}

#[test]
fn full_lifecycle_completes_the_grant() {
    let f = setup();
    let grant_id = f.create();

    for term in 0..TERMS {
        f.attest_and_wait(grant_id, term);
        f.escrow.release_term(&grant_id, &term);
    }

    let grant = f.escrow.get_grant(&grant_id);
    assert_eq!(grant.status, GrantStatus::Completed);
    assert_eq!(grant.next_term, TERMS);
    assert_eq!(
        f.token.balance(&f.school_payout),
        TERM_AMOUNT * i128::from(TERMS)
    );
    assert_eq!(f.token.balance(&f.escrow.address), 0);
    assert_eq!(f.escrow.locked_amount(&grant_id), 0);
}

#[test]
fn completed_grant_rejects_further_attestation() {
    let f = setup();
    let grant_id = f.create();
    for term in 0..TERMS {
        f.attest_and_wait(grant_id, term);
        f.escrow.release_term(&grant_id, &term);
    }
    let err = f
        .escrow
        .try_attest_term(&grant_id, &0, &None)
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::GrantNotActive);
}

#[test]
#[should_panic]
fn release_traps_for_a_suspended_institution() {
    let f = setup();
    let grant_id = f.create();
    f.attest_and_wait(grant_id, 0);

    // Fraud discovered between attestation and release.
    f.registry.suspend(&f.institution);

    // payout_of traps for a suspended institution, so the transfer cannot happen.
    f.escrow.release_term(&grant_id, &0);
}

// ----- disputes -------------------------------------------------------------

#[test]
fn dispute_freezes_the_term() {
    let f = setup();
    let grant_id = f.create();
    f.escrow.attest_term(&grant_id, &0, &None);

    f.escrow.dispute_term(&grant_id, &0);

    assert_eq!(
        f.escrow.get_term(&grant_id, &0).status,
        TermStatus::Disputed
    );

    // Even after the window elapses, a disputed term cannot be released.
    f.advance(WINDOW + 1);
    let err = f
        .escrow
        .try_release_term(&grant_id, &0)
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::TermNotAttested);
}

#[test]
fn dispute_is_rejected_after_window_closes() {
    let f = setup();
    let grant_id = f.create();
    f.attest_and_wait(grant_id, 0);

    let err = f
        .escrow
        .try_dispute_term(&grant_id, &0)
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::DisputeWindowClosed);
}

#[test]
fn dispute_requires_an_attested_term() {
    let f = setup();
    let grant_id = f.create();
    let err = f
        .escrow
        .try_dispute_term(&grant_id, &0)
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::TermNotAttested);
}

#[test]
fn resolving_for_the_school_pays_out_and_advances() {
    let f = setup();
    let grant_id = f.create();
    f.escrow.attest_term(&grant_id, &0, &None);
    f.escrow.dispute_term(&grant_id, &0);

    f.escrow.resolve_dispute(&grant_id, &0, &true);

    assert_eq!(f.token.balance(&f.school_payout), TERM_AMOUNT);
    assert_eq!(
        f.token.balance(&f.sponsor),
        SPONSOR_FUNDING - TERM_AMOUNT * i128::from(TERMS)
    );
    assert_eq!(
        f.escrow.get_term(&grant_id, &0).status,
        TermStatus::Released
    );
    assert_eq!(f.escrow.get_grant(&grant_id).next_term, 1);
}

#[test]
fn resolving_for_the_sponsor_refunds_and_advances() {
    let f = setup();
    let grant_id = f.create();
    let after_funding = f.token.balance(&f.sponsor);
    f.escrow.attest_term(&grant_id, &0, &None);
    f.escrow.dispute_term(&grant_id, &0);

    f.escrow.resolve_dispute(&grant_id, &0, &false);

    assert_eq!(f.token.balance(&f.school_payout), 0);
    assert_eq!(f.token.balance(&f.sponsor), after_funding + TERM_AMOUNT);
    assert_eq!(
        f.escrow.get_term(&grant_id, &0).status,
        TermStatus::Refunded
    );
    // A refunded term still consumes its slot; the grant moves on.
    assert_eq!(f.escrow.get_grant(&grant_id).next_term, 1);
}

#[test]
fn resolve_requires_a_disputed_term() {
    let f = setup();
    let grant_id = f.create();
    f.escrow.attest_term(&grant_id, &0, &None);
    let err = f
        .escrow
        .try_resolve_dispute(&grant_id, &0, &true)
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::TermNotDisputed);
}

#[test]
fn grant_can_finish_through_a_refunded_term() {
    let f = setup();
    let grant_id = f.create();

    // Term 0 disputed and refunded, terms 1..n released normally.
    f.escrow.attest_term(&grant_id, &0, &None);
    f.escrow.dispute_term(&grant_id, &0);
    f.escrow.resolve_dispute(&grant_id, &0, &false);

    for term in 1..TERMS {
        f.attest_and_wait(grant_id, term);
        f.escrow.release_term(&grant_id, &term);
    }

    assert_eq!(f.escrow.get_grant(&grant_id).status, GrantStatus::Completed);
    assert_eq!(
        f.token.balance(&f.school_payout),
        TERM_AMOUNT * i128::from(TERMS - 1)
    );
    assert_eq!(f.token.balance(&f.escrow.address), 0);
}

// ----- cancellation ---------------------------------------------------------

#[test]
fn cancel_refunds_every_unsettled_term() {
    let f = setup();
    let grant_id = f.create();
    f.attest_and_wait(grant_id, 0);
    f.escrow.release_term(&grant_id, &0);

    f.escrow.cancel_grant(&grant_id);

    let grant = f.escrow.get_grant(&grant_id);
    assert_eq!(grant.status, GrantStatus::Cancelled);
    assert_eq!(f.token.balance(&f.escrow.address), 0);
    assert_eq!(f.token.balance(&f.school_payout), TERM_AMOUNT);
    assert_eq!(f.token.balance(&f.sponsor), SPONSOR_FUNDING - TERM_AMOUNT);
    assert_eq!(f.escrow.locked_amount(&grant_id), 0);
}

#[test]
fn cancel_is_refused_while_a_claim_is_open() {
    let f = setup();
    let grant_id = f.create();
    f.escrow.attest_term(&grant_id, &0, &None);

    let err = f.escrow.try_cancel_grant(&grant_id).err().unwrap().unwrap();
    assert_eq!(err, EscrowError::SettlementInFlight);
}

#[test]
fn cancel_is_refused_while_a_dispute_is_open() {
    let f = setup();
    let grant_id = f.create();
    f.escrow.attest_term(&grant_id, &0, &None);
    f.escrow.dispute_term(&grant_id, &0);

    let err = f.escrow.try_cancel_grant(&grant_id).err().unwrap().unwrap();
    assert_eq!(err, EscrowError::SettlementInFlight);
}

#[test]
fn cancel_refund_equals_exactly_the_remaining_terms() {
    for settled in 0..TERMS {
        let f = setup();
        let grant_id = f.create();
        for term in 0..settled {
            f.attest_and_wait(grant_id, term);
            f.escrow.release_term(&grant_id, &term);
        }
        let remaining = TERMS - settled;
        let sponsor_before = f.token.balance(&f.sponsor);

        f.escrow.cancel_grant(&grant_id);

        let expected_refund = TERM_AMOUNT * i128::from(remaining);
        assert_eq!(
            f.token.balance(&f.sponsor),
            sponsor_before + expected_refund,
            "settled {settled} of {TERMS}: refund must equal remaining terms"
        );
        assert_eq!(
            f.token.balance(&f.escrow.address),
            0,
            "no tokens remain stranded after cancelling"
        );
        assert_eq!(f.escrow.locked_amount(&grant_id), 0);
        assert_eq!(f.escrow.get_grant(&grant_id).status, GrantStatus::Cancelled);
    }
}

#[test]
fn cancel_cannot_run_twice() {
    let f = setup();
    let grant_id = f.create();
    f.escrow.cancel_grant(&grant_id);
    let err = f.escrow.try_cancel_grant(&grant_id).err().unwrap().unwrap();
    assert_eq!(err, EscrowError::GrantNotActive);
}

#[test]
fn cancelling_a_completed_grant_is_refused() {
    let f = setup();
    let grant_id = f.create();
    for term in 0..TERMS {
        f.attest_and_wait(grant_id, term);
        f.escrow.release_term(&grant_id, &term);
    }
    let err = f.escrow.try_cancel_grant(&grant_id).err().unwrap().unwrap();
    assert_eq!(err, EscrowError::GrantNotActive);
}

// ----- lifecycle totals -----------------------------------------------------

#[test]
fn lifecycle_totals_track_released_refunded_and_disputed_amounts() {
    let f = setup();
    let grant_id = f.create();

    // Term 0 released normally.
    f.attest_and_wait(grant_id, 0);
    f.escrow.release_term(&grant_id, &0);

    // Term 1 disputed and refunded to the sponsor.
    f.escrow.attest_term(&grant_id, &1, &None);
    f.escrow.dispute_term(&grant_id, &1);
    f.escrow.resolve_dispute(&grant_id, &1, &false);

    // Remaining terms released normally, completing the grant.
    for term in 2..TERMS {
        f.attest_and_wait(grant_id, term);
        f.escrow.release_term(&grant_id, &term);
    }

    let grant = f.escrow.get_grant(&grant_id);
    assert_eq!(grant.status, GrantStatus::Completed);
    assert_eq!(grant.total_released, TERM_AMOUNT * i128::from(TERMS - 1));
    assert_eq!(grant.total_refunded, TERM_AMOUNT);
    assert_eq!(grant.total_disputed, TERM_AMOUNT);
}

#[test]
fn cancellation_totals_include_the_remainder_refund() {
    let f = setup();
    let grant_id = f.create();
    f.attest_and_wait(grant_id, 0);
    f.escrow.release_term(&grant_id, &0);

    f.escrow.cancel_grant(&grant_id);

    let grant = f.escrow.get_grant(&grant_id);
    assert_eq!(grant.status, GrantStatus::Cancelled);
    assert_eq!(grant.total_released, TERM_AMOUNT);
    assert_eq!(grant.total_refunded, TERM_AMOUNT * i128::from(TERMS - 1));
    assert_eq!(grant.total_disputed, 0);
}

#[test]
fn completing_a_grant_emits_the_lifecycle_summary_event() {
    let f = setup();
    let grant_id = f.create();
    for term in 0..TERMS - 1 {
        f.attest_and_wait(grant_id, term);
        f.escrow.release_term(&grant_id, &term);
    }
    f.attest_and_wait(grant_id, TERMS - 1);

    f.escrow.release_term(&grant_id, &(TERMS - 1));

    let expected = events::GrantLifecycleComplete {
        grant_id,
        status: GrantStatus::Completed,
        total_released: TERM_AMOUNT * i128::from(TERMS),
        total_refunded: 0,
        total_disputed: 0,
    };
    let expected = expected.to_xdr(&f.env, &f.escrow.address);
    let emitted = f.env.events().all().filter_by_contract(&f.escrow.address);
    assert!(
        emitted.events().iter().any(|event| event == &expected),
        "completion must emit the lifecycle summary event"
    );
}

#[test]
fn cancelling_a_grant_emits_the_lifecycle_summary_event() {
    let f = setup();
    let grant_id = f.create();

    f.escrow.cancel_grant(&grant_id);

    let expected = events::GrantLifecycleComplete {
        grant_id,
        status: GrantStatus::Cancelled,
        total_released: 0,
        total_refunded: TERM_AMOUNT * i128::from(TERMS),
        total_disputed: 0,
    };
    let expected = expected.to_xdr(&f.env, &f.escrow.address);
    let emitted = f.env.events().all().filter_by_contract(&f.escrow.address);
    assert!(
        emitted.events().iter().any(|event| event == &expected),
        "cancellation must emit the lifecycle summary event"
    );
}

// ----- pruning --------------------------------------------------------------

#[test]
fn prune_removes_only_completed_or_cancelled_grants() {
    let f = setup();
    let completed = f.create();
    let cancelled = f.create();
    let active = f.create();

    for term in 0..TERMS {
        f.attest_and_wait(completed, term);
        f.escrow.release_term(&completed, &term);
    }
    f.escrow.cancel_grant(&cancelled);

    let pruned = f
        .escrow
        .prune(&vec![&f.env, completed, cancelled, active, 99]);

    assert_eq!(pruned, 2);
    assert_eq!(
        f.escrow.try_get_grant(&completed).err().unwrap().unwrap(),
        EscrowError::GrantNotFound
    );
    assert_eq!(
        f.escrow.try_get_grant(&cancelled).err().unwrap().unwrap(),
        EscrowError::GrantNotFound
    );
    assert_eq!(f.escrow.get_grant(&active).status, GrantStatus::Active);
}

#[test]
fn prune_rejects_an_oversized_batch() {
    let f = setup();
    let mut ids = soroban_sdk::Vec::new(&f.env);
    for id in 0..=MAX_PRUNE as u64 {
        ids.push_back(id);
    }

    let err = f.escrow.try_prune(&ids).err().unwrap().unwrap();
    assert_eq!(err, EscrowError::BatchTooLarge);
}

#[test]
fn prune_removes_pruned_grants_from_the_beneficiary_index() {
    let f = setup();
    let completed = f.create();
    let cancelled = f.create();
    let active = f.create();

    for term in 0..TERMS {
        f.attest_and_wait(completed, term);
        f.escrow.release_term(&completed, &term);
    }
    f.escrow.cancel_grant(&cancelled);

    f.escrow.prune(&vec![&f.env, completed, cancelled, active]);

    let grants = f.escrow.beneficiary_grants(&f.beneficiary);
    assert_eq!(grants.len(), 1);
    assert_eq!(grants.get(0).unwrap(), active);
}

// ----- configuration and lookups --------------------------------------------

#[test]
fn initialize_is_single_shot() {
    let f = setup();
    let err = f
        .escrow
        .try_initialize(&f.escrow_admin, &f.registry.address, &WINDOW)
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::AlreadyInitialized);
}

#[test]
fn initialize_rejects_zero_dispute_window() {
    let env = Env::default();
    env.mock_all_auths();
    let escrow = TuitionEscrowClient::new(&env, &env.register(TuitionEscrow, ()));
    let err = escrow
        .try_initialize(&Address::generate(&env), &Address::generate(&env), &0u64)
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::InvalidDisputeWindow);
}

#[test]
fn config_is_readable() {
    let f = setup();
    let config = f.escrow.get_config();
    assert_eq!(config.admin, f.escrow_admin);
    assert_eq!(config.registry, f.registry.address);
    assert_eq!(config.dispute_window, WINDOW);
    assert_eq!(config.max_batch_size, MAX_SWEEP);
}

#[test]
fn unknown_grant_is_reported() {
    let f = setup();
    let err = f.escrow.try_get_grant(&999).err().unwrap().unwrap();
    assert_eq!(err, EscrowError::GrantNotFound);
}

#[test]
fn unattested_terms_default_to_pending() {
    let f = setup();
    let grant_id = f.create();
    let term = f.escrow.get_term(&grant_id, &3);
    assert_eq!(term.status, TermStatus::Pending);
    assert_eq!(term.attested_at, 0);
    assert_eq!(term.release_after, 0);
}

#[test]
fn get_terms_returns_the_full_timeline_in_order() {
    let f = setup();
    let grant_id = f.create();
    // Settle the first term; the rest have never been stored.
    f.attest_and_wait(grant_id, 0);
    f.escrow.release_term(&grant_id, &0);

    let terms = f.escrow.get_terms(&grant_id);
    assert_eq!(terms.len(), TERMS);
    // Position is the term index: the settled one first, then synthesised
    // Pending defaults for the terms that were never written.
    assert_eq!(terms.get(0).unwrap().status, TermStatus::Released);
    for i in 1..TERMS {
        let term = terms.get(i).unwrap();
        assert_eq!(term.status, TermStatus::Pending);
        assert_eq!(term.attested_at, 0);
        assert_eq!(term.release_after, 0);
    }
}

#[test]
fn get_terms_reports_unknown_grant() {
    let f = setup();
    let err = f.escrow.try_get_terms(&999).err().unwrap().unwrap();
    assert_eq!(err, EscrowError::GrantNotFound);
}

// ----- term counts ----------------------------------------------------------

#[test]
fn term_counts_on_fresh_grant_are_all_pending() {
    let f = setup();
    let grant_id = f.create();

    assert_eq!(
        f.escrow.term_counts(&grant_id),
        TermCounts {
            pending: TERMS,
            attested: 0,
            disputed: 0,
            released: 0,
            refunded: 0,
        }
    );
}

#[test]
fn term_counts_tracks_every_status_through_lifecycle() {
    let f = setup();
    let grant_id = f.create();

    // Term 0: Pending -> Attested -> Released
    f.escrow.attest_term(&grant_id, &0, &None);
    assert_eq!(
        f.escrow.term_counts(&grant_id),
        TermCounts {
            pending: TERMS - 1,
            attested: 1,
            disputed: 0,
            released: 0,
            refunded: 0,
        }
    );
    f.advance(WINDOW + 1);
    f.escrow.release_term(&grant_id, &0);
    assert_eq!(
        f.escrow.term_counts(&grant_id),
        TermCounts {
            pending: TERMS - 1,
            attested: 0,
            disputed: 0,
            released: 1,
            refunded: 0,
        }
    );

    // Term 1: Attested -> Disputed -> Refunded
    f.escrow.attest_term(&grant_id, &1, &None);
    f.escrow.dispute_term(&grant_id, &1);
    assert_eq!(
        f.escrow.term_counts(&grant_id),
        TermCounts {
            pending: TERMS - 2,
            attested: 0,
            disputed: 1,
            released: 1,
            refunded: 0,
        }
    );
    f.escrow.resolve_dispute(&grant_id, &1, &false);
    assert_eq!(
        f.escrow.term_counts(&grant_id),
        TermCounts {
            pending: TERMS - 2,
            attested: 0,
            disputed: 0,
            released: 1,
            refunded: 1,
        }
    );

    // Term 2: Attested -> Disputed -> Released
    f.escrow.attest_term(&grant_id, &2, &None);
    assert_eq!(
        f.escrow.term_counts(&grant_id),
        TermCounts {
            pending: TERMS - 3,
            attested: 1,
            disputed: 0,
            released: 1,
            refunded: 1,
        }
    );
    f.escrow.dispute_term(&grant_id, &2);
    assert_eq!(
        f.escrow.term_counts(&grant_id),
        TermCounts {
            pending: TERMS - 3,
            attested: 0,
            disputed: 1,
            released: 1,
            refunded: 1,
        }
    );
    f.escrow.resolve_dispute(&grant_id, &2, &true);
    assert_eq!(
        f.escrow.term_counts(&grant_id),
        TermCounts {
            pending: TERMS - 3,
            attested: 0,
            disputed: 0,
            released: 2,
            refunded: 1,
        }
    );

    // Final term 3: Attested -> Released (grant completes)
    f.attest_and_wait(grant_id, 3);
    f.escrow.release_term(&grant_id, &3);
    assert_eq!(f.escrow.get_grant(&grant_id).status, GrantStatus::Completed);
    assert_eq!(
        f.escrow.term_counts(&grant_id),
        TermCounts {
            pending: 0,
            attested: 0,
            disputed: 0,
            released: 3,
            refunded: 1,
        }
    );
}

#[test]
fn term_counts_on_cancelled_grant_matches_get_terms() {
    let f = setup();
    let grant_id = f.create();

    // Release term 0, refund term 1 via dispute, then cancel the rest.
    f.attest_and_wait(grant_id, 0);
    f.escrow.release_term(&grant_id, &0);
    f.escrow.attest_term(&grant_id, &1, &None);
    f.escrow.dispute_term(&grant_id, &1);
    f.escrow.resolve_dispute(&grant_id, &1, &false);
    f.escrow.cancel_grant(&grant_id);

    assert_eq!(
        f.escrow.term_counts(&grant_id),
        TermCounts {
            pending: TERMS - 2,
            attested: 0,
            disputed: 0,
            released: 1,
            refunded: 1,
        }
    );
}

#[test]
fn term_counts_handles_single_term_grant() {
    let f = setup();
    let grant_id = f.escrow.create_grant(
        &f.sponsor,
        &f.beneficiary,
        &f.institution,
        &f.token.address,
        &TERM_AMOUNT,
        &1u32,
        &None,
    );

    assert_eq!(
        f.escrow.term_counts(&grant_id),
        TermCounts {
            pending: 1,
            ..Default::default()
        }
    );
    f.escrow.attest_term(&grant_id, &0, &None);
    assert_eq!(
        f.escrow.term_counts(&grant_id),
        TermCounts {
            attested: 1,
            ..Default::default()
        }
    );
    f.advance(WINDOW + 1);
    f.escrow.release_term(&grant_id, &0);
    assert_eq!(
        f.escrow.term_counts(&grant_id),
        TermCounts {
            released: 1,
            ..Default::default()
        }
    );
}

#[test]
fn term_counts_reports_unknown_grant() {
    let f = setup();
    let err = f.escrow.try_term_counts(&999).err().unwrap().unwrap();
    assert_eq!(err, EscrowError::GrantNotFound);
}

// ----- authorisation --------------------------------------------------------

#[test]
#[should_panic]
fn attest_requires_the_institution_signature() {
    let f = setup();
    let grant_id = f.create();
    // Drop the blanket auth mock so require_auth is actually enforced.
    f.env.set_auths(&[]);
    f.escrow.attest_term(&grant_id, &0, &None);
}

#[test]
#[should_panic]
fn cancel_requires_the_sponsor_signature() {
    let f = setup();
    let grant_id = f.create();
    f.env.set_auths(&[]);
    f.escrow.cancel_grant(&grant_id);
}

#[test]
#[should_panic]
fn resolve_dispute_requires_the_admin_signature() {
    let f = setup();
    let grant_id = f.create();
    f.escrow.attest_term(&grant_id, &0, &None);
    f.escrow.dispute_term(&grant_id, &0);
    f.env.set_auths(&[]);
    f.escrow.resolve_dispute(&grant_id, &0, &true);
}

#[test]
fn initialize_emits_a_genesis_event() {
    let env = Env::default();
    env.mock_all_auths();
    let admin = Address::generate(&env);
    let registry = Address::generate(&env);
    let escrow_id = env.register(TuitionEscrow, ());
    let escrow = TuitionEscrowClient::new(&env, &escrow_id);

    escrow.initialize(&admin, &registry, &WINDOW);

    let expected = crate::events::EscrowInitialized {
        admin: admin.clone(),
        registry: registry.clone(),
        dispute_window: WINDOW,
        initialized_at: env.ledger().timestamp(),
    };
    assert!(has_event(&env, &escrow_id, &expected));
}

// ----- batch sweep ----------------------------------------------------------

#[test]
fn sweep_settles_every_due_term() {
    let f = setup();
    let a = f.create();
    let b = f.create();
    f.escrow.attest_term(&a, &0, &None);
    f.escrow.attest_term(&b, &0, &None);
    f.advance(WINDOW + 1);

    let released = f.escrow.sweep(&vec![&f.env, a, b]);

    assert_eq!(released, 2);
    assert_eq!(f.token.balance(&f.school_payout), TERM_AMOUNT * 2);
    assert_eq!(f.escrow.get_term(&a, &0).status, TermStatus::Released);
    assert_eq!(f.escrow.get_term(&b, &0).status, TermStatus::Released);
    assert_eq!(f.escrow.get_grant(&a).next_term, 1);
}

#[test]
fn sweep_skips_terms_still_inside_their_window() {
    let f = setup();
    let due = f.create();
    let fresh = f.create();
    f.escrow.attest_term(&due, &0, &None);
    f.advance(WINDOW + 1);
    // Attested after the clock moved, so this one is still disputable.
    f.escrow.attest_term(&fresh, &0, &None);

    let released = f.escrow.sweep(&vec![&f.env, due, fresh]);

    assert_eq!(released, 1, "only the grant past its window settles");
    assert_eq!(f.escrow.get_term(&due, &0).status, TermStatus::Released);
    assert_eq!(f.escrow.get_term(&fresh, &0).status, TermStatus::Attested);
}

#[test]
fn sweep_skips_unattested_cancelled_and_unknown_grants() {
    let f = setup();
    let due = f.create();
    let unattested = f.create();
    let cancelled = f.create();
    f.escrow.attest_term(&due, &0, &None);
    f.advance(WINDOW + 1);
    f.escrow.cancel_grant(&cancelled);

    // 999 does not exist at all.
    let released = f
        .escrow
        .sweep(&vec![&f.env, due, unattested, cancelled, 999]);

    assert_eq!(released, 1);
    assert_eq!(
        f.escrow.get_term(&unattested, &0).status,
        TermStatus::Pending
    );
    assert_eq!(
        f.escrow.get_grant(&cancelled).status,
        GrantStatus::Cancelled
    );
}

/// The reason the cross-contract call goes through `try_`: a suspended
/// institution makes `payout_of` trap, and that must not take the whole batch
/// down with it.
#[test]
fn sweep_isolates_a_suspended_institution() {
    let f = setup();
    let blocked = f.create();
    f.escrow.attest_term(&blocked, &0, &None);
    f.advance(WINDOW + 1);

    // A second institution that is still in good standing.
    let other_school = Address::generate(&f.env);
    let other_payout = Address::generate(&f.env);
    f.registry.register(
        &other_school,
        &other_payout,
        &String::from_str(&f.env, "Second College"),
        &String::from_str(&f.env, "NG"),
    );
    f.registry.verify(&other_school);
    let healthy = f.escrow.create_grant(
        &f.sponsor,
        &f.beneficiary,
        &other_school,
        &f.token.address,
        &TERM_AMOUNT,
        &TERMS,
        &None,
    );
    f.escrow.attest_term(&healthy, &0, &None);
    f.advance(WINDOW + 1);

    // Fraud found at the first school after it had already attested.
    f.registry.suspend(&f.institution);

    let released = f.escrow.sweep(&vec![&f.env, blocked, healthy]);

    assert_eq!(released, 1, "the healthy grant still settles");
    assert_eq!(f.token.balance(&other_payout), TERM_AMOUNT);
    // The suspended school is paid nothing and its term stays claimable.
    assert_eq!(f.escrow.get_term(&blocked, &0).status, TermStatus::Attested);
    assert_eq!(f.token.balance(&f.school_payout), 0);
}

#[test]
fn sweep_rejects_an_oversized_batch() {
    let f = setup();
    let mut ids = soroban_sdk::Vec::new(&f.env);
    for i in 0..=MAX_SWEEP as u64 {
        ids.push_back(i);
    }
    let err = f.escrow.try_sweep(&ids).err().unwrap().unwrap();
    assert_eq!(err, EscrowError::BatchTooLarge);
}

#[test]
fn sweep_of_an_empty_batch_releases_nothing() {
    let f = setup();
    assert_eq!(f.escrow.sweep(&vec![&f.env]), 0);
}

#[test]
fn sweep_completes_a_grant_on_its_final_term() {
    let f = setup();
    let grant_id = f.create();
    // Settle every term but the last through the normal path.
    for term in 0..TERMS - 1 {
        f.attest_and_wait(grant_id, term);
        f.escrow.release_term(&grant_id, &term);
    }
    f.attest_and_wait(grant_id, TERMS - 1);

    assert_eq!(f.escrow.sweep(&vec![&f.env, grant_id]), 1);
    assert_eq!(f.escrow.get_grant(&grant_id).status, GrantStatus::Completed);
    assert_eq!(f.token.balance(&f.escrow.address), 0);
}

#[test]
fn sweep_is_idempotent_once_settled() {
    let f = setup();
    let grant_id = f.create();
    f.attest_and_wait(grant_id, 0);

    assert_eq!(f.escrow.sweep(&vec![&f.env, grant_id]), 1);
    // Nothing is attested now, so a repeat sweep pays nothing more.
    assert_eq!(f.escrow.sweep(&vec![&f.env, grant_id]), 0);
    assert_eq!(f.token.balance(&f.school_payout), TERM_AMOUNT);
}

// ----- storage TTL ----------------------------------------------------------

/// A multi-year grant must stay readable even when the ledger moves far past
/// the entry and instance TTL windows, provided the entries are touched on
/// the contract's `extend_ttl` cadence.
#[test]
fn grant_and_term_entries_survive_a_multi_year_grant() {
    let f = setup();
    let grant_id = f.create();
    f.escrow.attest_term(&grant_id, &0, &None);

    // Step just past the 90-day entry TTL minus the 30-day threshold, so each
    // read finds the entries near expiry and extends them back to 90 days.
    let step_ledgers = DAY_IN_LEDGERS * 61;
    let step_seconds = 61 * 24 * 60 * 60;
    let four_years = DAY_IN_LEDGERS * 365 * 4;
    let mut elapsed: u32 = 0;

    while elapsed < four_years {
        f.env.ledger().with_mut(|l| {
            l.sequence_number += step_ledgers;
            l.timestamp += step_seconds;
        });
        elapsed += step_ledgers;

        let grant = f.escrow.get_grant(&grant_id);
        assert_eq!(grant.status, GrantStatus::Active);
        let term = f.escrow.get_term(&grant_id, &0);
        assert_eq!(term.status, TermStatus::Attested);

        let (grant_ttl, term_ttl) = f.env.as_contract(&f.escrow.address, || {
            (
                f.env
                    .storage()
                    .persistent()
                    .get_ttl(&DataKey::Grant(grant_id)),
                f.env
                    .storage()
                    .persistent()
                    .get_ttl(&DataKey::Term(grant_id, 0)),
            )
        });
        assert_eq!(grant_ttl, ENTRY_TTL_EXTEND);
        assert_eq!(term_ttl, ENTRY_TTL_EXTEND);
    }

    assert!(elapsed >= four_years);
    assert_eq!(f.escrow.get_grant(&grant_id).status, GrantStatus::Active);
    assert_eq!(
        f.escrow.get_term(&grant_id, &0).status,
        TermStatus::Attested
    );
}

// ----- settleable preview ----------------------------------------------------

#[test]
fn settleable_returns_only_the_grants_past_their_window() {
    let f = setup();
    let due = f.create();
    let fresh = f.create();
    f.escrow.attest_term(&due, &0, &None);
    f.advance(WINDOW + 1);
    // Attested after the clock moved, so this one is still disputable.
    f.escrow.attest_term(&fresh, &0, &None);

    let queue = f.escrow.settleable(&vec![&f.env, due, fresh]);

    assert_eq!(
        queue.len(),
        1,
        "only the grant past its window is settleable"
    );
    assert_eq!(queue.get(0).unwrap(), due);
    // A preview moves no money and does not settle anything.
    assert_eq!(f.escrow.get_term(&due, &0).status, TermStatus::Attested);
    assert_eq!(f.token.balance(&f.school_payout), 0);
}

#[test]
fn settleable_skips_unknown_cancelled_and_unattested_grants() {
    let f = setup();
    let due = f.create();
    let unattested = f.create();
    let cancelled = f.create();
    f.escrow.attest_term(&due, &0, &None);
    f.advance(WINDOW + 1);
    f.escrow.cancel_grant(&cancelled);

    // 999 does not exist at all.
    let queue = f
        .escrow
        .settleable(&vec![&f.env, due, unattested, cancelled, 999]);

    assert_eq!(queue.len(), 1);
    assert_eq!(queue.get(0).unwrap(), due);
}

/// A term the registry would refuse to pay out is not in fact settleable, so it
/// must not appear in the queue — the same suspension guard `sweep` applies.
#[test]
fn settleable_excludes_a_suspended_institution() {
    let f = setup();
    let blocked = f.create();
    f.escrow.attest_term(&blocked, &0, &None);
    f.advance(WINDOW + 1);

    assert_eq!(
        f.escrow.settleable(&vec![&f.env, blocked]).len(),
        1,
        "due while the school is in good standing"
    );

    f.registry.suspend(&f.institution);

    assert_eq!(
        f.escrow.settleable(&vec![&f.env, blocked]).len(),
        0,
        "suspended school drops out of the settlement queue"
    );
}

/// The whole point of the view: whatever it returns can be handed straight to
/// `sweep` and every entry settles, with none skipped.
#[test]
fn settleable_output_feeds_sweep_with_no_skips() {
    let f = setup();
    let due = f.create();
    let fresh = f.create();
    f.escrow.attest_term(&due, &0, &None);
    f.advance(WINDOW + 1);
    f.escrow.attest_term(&fresh, &0, &None);

    let queue = f.escrow.settleable(&vec![&f.env, due, fresh]);
    let released = f.escrow.sweep(&queue);

    assert_eq!(released, queue.len(), "every queued grant settles");
    assert_eq!(released, 1);
    assert_eq!(f.escrow.get_term(&due, &0).status, TermStatus::Released);
}

#[test]
fn settleable_rejects_an_oversized_batch() {
    let f = setup();
    let mut ids = soroban_sdk::Vec::new(&f.env);
    for i in 0..=MAX_SWEEP as u64 {
        ids.push_back(i);
    }
    let err = f.escrow.try_settleable(&ids).err().unwrap().unwrap();
    assert_eq!(err, EscrowError::BatchTooLarge);
}

#[test]
fn batch_configuration_defaults_and_updates() {
    let f = setup();
    assert_eq!(f.escrow.get_max_batch_size(), MAX_SWEEP);
    assert_eq!(f.escrow.get_config().max_batch_size, MAX_SWEEP);

    f.escrow.set_max_batch_size(&2);
    assert_eq!(f.escrow.get_max_batch_size(), 2);
    assert_eq!(f.escrow.get_config().max_batch_size, 2);
}

#[test]
fn batch_configuration_accepts_ceiling_and_rejects_out_of_range() {
    let f = setup();

    let err = f.escrow.try_set_max_batch_size(&0).err().unwrap().unwrap();
    assert_eq!(err, EscrowError::InvalidBatchSize);

    let err = f
        .escrow
        .try_set_max_batch_size(&(MAX_BATCH_SIZE_CEILING + 1))
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::InvalidBatchSize);

    f.escrow.set_max_batch_size(&MAX_BATCH_SIZE_CEILING);
    assert_eq!(f.escrow.get_max_batch_size(), MAX_BATCH_SIZE_CEILING);

    f.escrow.set_max_batch_size(&1);
    assert_eq!(f.escrow.get_max_batch_size(), 1);
}

#[test]
#[should_panic]
fn set_max_batch_size_requires_admin_signature() {
    let f = setup();
    f.env.set_auths(&[]);
    f.escrow.set_max_batch_size(&5);
}

#[test]
fn sweep_respects_the_configured_batch_limit() {
    let f = setup();
    f.escrow.set_max_batch_size(&2);

    let first = f.create();
    let second = f.create();
    let third = f.create();
    f.escrow.attest_term(&first, &0, &None);
    f.escrow.attest_term(&second, &0, &None);
    f.advance(WINDOW + 1);

    let allowed = vec![&f.env, first, second];
    assert_eq!(f.escrow.sweep(&allowed), 2);

    let too_many = vec![&f.env, first, second, third];
    let err = f.escrow.try_sweep(&too_many).err().unwrap().unwrap();
    assert_eq!(err, EscrowError::BatchTooLarge);
}

#[test]
fn settleable_respects_the_configured_batch_limit() {
    let f = setup();
    f.escrow.set_max_batch_size(&2);

    let first = f.create();
    let second = f.create();
    let third = f.create();
    f.escrow.attest_term(&first, &0, &None);
    f.escrow.attest_term(&second, &0, &None);
    f.advance(WINDOW + 1);

    let allowed = vec![&f.env, first, second];
    assert_eq!(f.escrow.settleable(&allowed), allowed);

    let too_many = vec![&f.env, first, second, third];
    let err = f.escrow.try_settleable(&too_many).err().unwrap().unwrap();
    assert_eq!(err, EscrowError::BatchTooLarge);
}

// ----- boundary values ------------------------------------------------------

#[test]
fn zero_amount_grant_is_rejected_without_moving_funds() {
    let f = setup();
    let sponsor_before = f.token.balance(&f.sponsor);
    let escrow_before = f.token.balance(&f.escrow.address);
    let next_id_before = f.escrow.next_grant_id();

    let err = f
        .escrow
        .try_create_grant(
            &f.sponsor,
            &f.beneficiary,
            &f.institution,
            &f.token.address,
            &0,
            &3,
            &None,
        )
        .err()
        .unwrap()
        .unwrap();

    assert_eq!(err, EscrowError::InvalidAmount);
    assert_eq!(f.token.balance(&f.sponsor), sponsor_before);
    assert_eq!(f.token.balance(&f.escrow.address), escrow_before);
    assert_eq!(f.escrow.next_grant_id(), next_id_before);
}

#[test]
fn single_term_grant_completes_on_its_only_release() {
    let f = setup();
    let payout_before = f.token.balance(&f.school_payout);
    let grant_id = f.escrow.create_grant(
        &f.sponsor,
        &f.beneficiary,
        &f.institution,
        &f.token.address,
        &TERM_AMOUNT,
        &1,
        &None,
    );

    assert_eq!(f.escrow.locked_amount(&grant_id), TERM_AMOUNT);
    assert_eq!(f.escrow.get_grant(&grant_id).terms_total, 1);

    f.escrow.attest_term(&grant_id, &0, &None);
    f.advance(WINDOW);
    f.escrow.release_term(&grant_id, &0);

    let grant = f.escrow.get_grant(&grant_id);
    assert_eq!(grant.status, GrantStatus::Completed);
    assert_eq!(grant.next_term, 1);
    assert_eq!(
        f.token.balance(&f.school_payout),
        payout_before + TERM_AMOUNT
    );
    assert_eq!(f.token.balance(&f.escrow.address), 0);
    assert_eq!(f.escrow.locked_amount(&grant_id), 0);
}

#[test]
fn one_stroop_terms_release_exactly_one_stroop_each() {
    let f = setup();
    let amount = 1i128;
    let terms = 3u32;
    let payout_before = f.token.balance(&f.school_payout);
    let grant_id = f.escrow.create_grant(
        &f.sponsor,
        &f.beneficiary,
        &f.institution,
        &f.token.address,
        &amount,
        &terms,
        &None,
    );

    for term in 0..terms {
        f.escrow.attest_term(&grant_id, &term, &None);
        f.advance(WINDOW);
        f.escrow.release_term(&grant_id, &term);
        assert_eq!(
            f.escrow.get_term(&grant_id, &term).status,
            TermStatus::Released
        );
        assert_eq!(
            f.token.balance(&f.school_payout),
            payout_before + i128::from(term + 1)
        );
    }

    assert_eq!(f.escrow.get_grant(&grant_id).status, GrantStatus::Completed);
    assert_eq!(
        f.token.balance(&f.school_payout),
        payout_before + i128::from(terms)
    );
    assert_eq!(f.token.balance(&f.escrow.address), 0);
    assert_eq!(f.escrow.locked_amount(&grant_id), 0);
}

#[test]
fn identical_term_amounts_settle_their_own_share_each_term() {
    let f = setup();
    let amount = 1_234_567i128;
    let terms = 3u32;
    let total = amount * i128::from(terms);
    let payout_before = f.token.balance(&f.school_payout);
    let grant_id = f.escrow.create_grant(
        &f.sponsor,
        &f.beneficiary,
        &f.institution,
        &f.token.address,
        &amount,
        &terms,
        &None,
    );

    assert_eq!(f.escrow.locked_amount(&grant_id), total);

    for term in 0..terms {
        f.escrow.attest_term(&grant_id, &term, &None);
        f.advance(WINDOW + 1);
        f.escrow.release_term(&grant_id, &term);

        let settled = amount * i128::from(term + 1);
        let grant = f.escrow.get_grant(&grant_id);
        assert_eq!(grant.next_term, term + 1);
        assert_eq!(f.token.balance(&f.school_payout), payout_before + settled);
        assert_eq!(f.escrow.locked_amount(&grant_id), total - settled);
    }

    assert_eq!(f.escrow.get_grant(&grant_id).status, GrantStatus::Completed);
}

// ----- multi-token ---------------------------------------------------------

#[test]
fn multi_token_grant_pays_and_refunds_each_term_in_its_own_token() {
    let f = setup();
    let issuer = Address::generate(&f.env);
    let other_id = f.env.register_stellar_asset_contract_v2(issuer).address();
    token::StellarAssetClient::new(&f.env, &other_id).mint(&f.sponsor, &SPONSOR_FUNDING);
    let other = token::TokenClient::new(&f.env, &other_id);

    let grant_id = f.escrow.create_multi_token_grant(
        &f.sponsor,
        &f.beneficiary,
        &f.institution,
        &vec![&f.env, f.token.address.clone(), other_id.clone()],
        &vec![&f.env, TERM_AMOUNT, 2 * TERM_AMOUNT],
    );
    f.attest_and_wait(grant_id, 0);
    f.escrow.release_term(&grant_id, &0);
    assert_eq!(f.token.balance(&f.school_payout), TERM_AMOUNT);
    assert_eq!(other.balance(&f.school_payout), 0);

    let grant = f.escrow.get_grant(&grant_id);
    assert_eq!(grant.total_released, TERM_AMOUNT);
    assert!(f
        .escrow
        .beneficiary_grants(&f.beneficiary)
        .contains(grant_id));

    f.escrow.cancel_grant(&grant_id);
    assert_eq!(other.balance(&f.sponsor), SPONSOR_FUNDING);
    assert_eq!(other.balance(&f.escrow.address), 0);
}

#[test]
fn multi_token_grant_rejects_mismatched_lists() {
    let f = setup();
    assert!(f
        .escrow
        .try_create_multi_token_grant(
            &f.sponsor,
            &f.beneficiary,
            &f.institution,
            &vec![&f.env, f.token.address.clone()],
            &vec![&f.env, TERM_AMOUNT, TERM_AMOUNT],
        )
        .is_err());
}

// ----- partial release -----------------------------------------------------

#[test]
fn partial_release_pays_part_then_the_remainder() {
    let f = setup();
    let grant_id = f.create();
    f.attest_and_wait(grant_id, 0);
    let part = TERM_AMOUNT / 5;

    f.escrow.release_partial(&grant_id, &0, &part);
    assert_eq!(f.token.balance(&f.school_payout), part);
    assert_eq!(
        f.escrow.locked_amount(&grant_id),
        TERM_AMOUNT * i128::from(TERMS) - part
    );

    f.escrow.release_term(&grant_id, &0);
    assert_eq!(f.token.balance(&f.school_payout), TERM_AMOUNT);
    assert_eq!(f.escrow.get_grant(&grant_id).total_released, TERM_AMOUNT);
}

#[test]
fn partial_release_is_refused_early_or_for_the_whole_term() {
    let f = setup();
    let grant_id = f.create();
    f.escrow.attest_term(&grant_id, &0, &None);
    assert!(f.escrow.try_release_partial(&grant_id, &0, &1).is_err());

    f.advance(WINDOW + 1);
    assert!(f.escrow.try_release_partial(&grant_id, &0, &0).is_err());
    assert!(f
        .escrow
        .try_release_partial(&grant_id, &0, &TERM_AMOUNT)
        .is_err());
}

// ----- templates -----------------------------------------------------------

#[test]
fn grant_from_template_uses_stored_terms() {
    let f = setup();
    let template = f.escrow.create_template(&f.sponsor, &TERM_AMOUNT, &TERMS);
    let grant_id = f.escrow.create_grant_from_template(
        &f.sponsor,
        &f.beneficiary,
        &f.institution,
        &f.token.address,
        &template,
    );

    let grant = f.escrow.get_grant(&grant_id);
    assert_eq!(grant.term_amount, TERM_AMOUNT);
    assert_eq!(grant.terms_total, TERMS);
    assert_eq!(
        f.token.balance(&f.escrow.address),
        TERM_AMOUNT * i128::from(TERMS)
    );
}

#[test]
fn templates_reject_bad_input_and_unknown_ids() {
    let f = setup();
    assert!(f
        .escrow
        .try_create_template(&f.sponsor, &0, &TERMS)
        .is_err());
    assert!(f
        .escrow
        .try_create_template(&f.sponsor, &TERM_AMOUNT, &0)
        .is_err());
    assert!(f
        .escrow
        .try_create_grant_from_template(
            &f.sponsor,
            &f.beneficiary,
            &f.institution,
            &f.token.address,
            &99,
        )
        .is_err());
}

// ----- per-grant dispute window ---------------------------------------------

#[test]
fn create_grant_defaults_to_config_dispute_window() {
    let f = setup();
    let grant_id = f.create_with_window(None);

    let grant = f.escrow.get_grant(&grant_id);
    assert_eq!(grant.dispute_window, WINDOW);

    f.escrow.attest_term(&grant_id, &0, &None);
    let term = f.escrow.get_term(&grant_id, &0);
    assert_eq!(term.release_after, term.attested_at + WINDOW);
}

#[test]
fn create_grant_accepts_shorter_custom_dispute_window() {
    let f = setup();
    let custom_window: u64 = 2 * 24 * 60 * 60; // 2 days (< 7-day contract default)
    let grant_id = f.create_with_window(Some(custom_window));

    assert_eq!(f.escrow.get_grant(&grant_id).dispute_window, custom_window);

    f.escrow.attest_term(&grant_id, &0, &None);
    let term = f.escrow.get_term(&grant_id, &0);
    assert_eq!(term.release_after, term.attested_at + custom_window);

    // Still locked just before the custom window closes.
    f.advance(custom_window - 1);
    let err = f
        .escrow
        .try_release_term(&grant_id, &0)
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::DisputeWindowOpen);

    // Once the 2-day window closes, disputes are rejected and release succeeds
    // even though the contract-wide 7-day default has not elapsed.
    f.advance(1);
    let err = f
        .escrow
        .try_dispute_term(&grant_id, &0)
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::DisputeWindowClosed);

    f.escrow.release_term(&grant_id, &0);
    assert_eq!(
        f.escrow.get_term(&grant_id, &0).status,
        TermStatus::Released
    );
    assert_eq!(f.token.balance(&f.school_payout), TERM_AMOUNT);
}

#[test]
fn create_grant_accepts_longer_custom_dispute_window() {
    let f = setup();
    let long_window: u64 = 30 * 24 * 60 * 60; // 30 days (> 7-day contract default)
    let grant_id = f.create_with_window(Some(long_window));

    assert_eq!(f.escrow.get_grant(&grant_id).dispute_window, long_window);
    f.escrow.attest_term(&grant_id, &0, &None);

    // Passing the 7-day contract default does NOT open release for a 30-day grant.
    f.advance(WINDOW + 1);
    let err = f
        .escrow
        .try_release_term(&grant_id, &0)
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::DisputeWindowOpen);

    // The sponsor can still dispute after the contract default has passed.
    f.escrow.dispute_term(&grant_id, &0);
    assert_eq!(
        f.escrow.get_term(&grant_id, &0).status,
        TermStatus::Disputed
    );
}

#[test]
fn create_grant_accepts_boundary_dispute_windows() {
    let f = setup();
    let min_id = f.create_with_window(Some(MIN_DISPUTE_WINDOW));
    let max_id = f.create_with_window(Some(MAX_DISPUTE_WINDOW));

    assert_eq!(
        f.escrow.get_grant(&min_id).dispute_window,
        MIN_DISPUTE_WINDOW
    );
    assert_eq!(
        f.escrow.get_grant(&max_id).dispute_window,
        MAX_DISPUTE_WINDOW
    );
}

#[test]
fn create_grant_rejects_out_of_range_dispute_windows() {
    let f = setup();
    let initial_balance = f.token.balance(&f.sponsor);

    for bad_window in [
        0u64,
        MIN_DISPUTE_WINDOW - 1,
        MAX_DISPUTE_WINDOW + 1,
        u64::MAX,
    ] {
        let err = f
            .escrow
            .try_create_grant(
                &f.sponsor,
                &f.beneficiary,
                &f.institution,
                &f.token.address,
                &TERM_AMOUNT,
                &TERMS,
                &Some(bad_window),
            )
            .err()
            .unwrap()
            .unwrap();
        assert_eq!(err, EscrowError::InvalidDisputeWindow);
    }

    // Rejected calls must not pull any funds or allocate grant ids.
    assert_eq!(f.token.balance(&f.sponsor), initial_balance);
    assert_eq!(f.token.balance(&f.escrow.address), 0);
    assert_eq!(f.escrow.next_grant_id(), 0);
}

#[test]
fn grants_with_different_windows_settle_independently() {
    let f = setup();
    let short_window: u64 = 24 * 60 * 60; // 1 day
    let long_window: u64 = 30 * 24 * 60 * 60; // 30 days

    let short_grant = f.create_with_window(Some(short_window));
    let default_grant = f.create_with_window(None);
    let long_grant = f.create_with_window(Some(long_window));

    f.escrow.attest_term(&short_grant, &0, &None);
    f.escrow.attest_term(&default_grant, &0, &None);
    f.escrow.attest_term(&long_grant, &0, &None);

    let batch = vec![&f.env, short_grant, default_grant, long_grant];

    // After 1 day: only the short-window grant is settleable.
    f.advance(short_window);
    assert_eq!(f.escrow.settleable(&batch), vec![&f.env, short_grant]);
    assert_eq!(f.escrow.sweep(&batch), 1);
    assert_eq!(
        f.escrow.get_term(&short_grant, &0).status,
        TermStatus::Released
    );
    assert_eq!(
        f.escrow.get_term(&default_grant, &0).status,
        TermStatus::Attested
    );
    assert_eq!(
        f.escrow.get_term(&long_grant, &0).status,
        TermStatus::Attested
    );

    // After 7 days total: the default-window grant becomes settleable.
    f.advance(WINDOW - short_window);
    assert_eq!(f.escrow.settleable(&batch), vec![&f.env, default_grant]);
    assert_eq!(f.escrow.sweep(&batch), 1);
    assert_eq!(
        f.escrow.get_term(&default_grant, &0).status,
        TermStatus::Released
    );
    assert_eq!(
        f.escrow.get_term(&long_grant, &0).status,
        TermStatus::Attested
    );

    // After 30 days total: the long-window grant finally settles.
    f.advance(long_window - WINDOW);
    assert_eq!(f.escrow.settleable(&batch), vec![&f.env, long_grant]);
    assert_eq!(f.escrow.sweep(&batch), 1);
    assert_eq!(
        f.escrow.get_term(&long_grant, &0).status,
        TermStatus::Released
    );
}

#[test]
fn attest_term_rejects_timestamp_overflow() {
    let f = setup();
    let grant_id = f.create_with_window(Some(MIN_DISPUTE_WINDOW));
    f.env
        .ledger()
        .with_mut(|l| l.timestamp = u64::MAX - MIN_DISPUTE_WINDOW + 1);

    let err = f
        .escrow
        .try_attest_term(&grant_id, &0, &None)
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::Overflow);
}

// ----- per-sponsor grant index ----------------------------------------------

#[test]
fn grants_by_sponsor_returns_creation_order() {
    let f = setup();
    let first = f.create();
    let second = f.create();
    let third = f.create();

    let page = f.escrow.grants_by_sponsor(&f.sponsor, &0, &10);
    assert_eq!(page.len(), 3);
    assert_eq!(page.get(0).unwrap(), first);
    assert_eq!(page.get(1).unwrap(), second);
    assert_eq!(page.get(2).unwrap(), third);
}

#[test]
fn grants_by_sponsor_pages_through_index() {
    let f = setup();
    let a = f.create();
    let b = f.create();
    let c = f.create();

    let first = f.escrow.grants_by_sponsor(&f.sponsor, &0, &2);
    assert_eq!(first.len(), 2);
    assert_eq!(first.get(0).unwrap(), a);
    assert_eq!(first.get(1).unwrap(), b);

    let second = f.escrow.grants_by_sponsor(&f.sponsor, &2, &2);
    assert_eq!(second.len(), 1, "last page is short");
    assert_eq!(second.get(0).unwrap(), c);
}

#[test]
fn grants_by_sponsor_isolates_different_sponsors() {
    let f = setup();
    let other_sponsor = Address::generate(&f.env);
    token::StellarAssetClient::new(&f.env, &f.token.address).mint(&other_sponsor, &SPONSOR_FUNDING);

    // Interleave grant creations across both sponsors so global grant ids
    // are non-contiguous within each sponsor's index.
    let a0 = f.create();
    let b0 = f.escrow.create_grant(
        &other_sponsor,
        &f.beneficiary,
        &f.institution,
        &f.token.address,
        &TERM_AMOUNT,
        &TERMS,
        &None,
    );
    let a1 = f.create();
    let b1 = f.escrow.create_grant(
        &other_sponsor,
        &f.beneficiary,
        &f.institution,
        &f.token.address,
        &TERM_AMOUNT,
        &TERMS,
        &None,
    );
    let a2 = f.create();

    assert_eq!(f.escrow.sponsor_grant_count(&f.sponsor), 3);
    assert_eq!(f.escrow.sponsor_grant_count(&other_sponsor), 2);

    let a_grants = f.escrow.grants_by_sponsor(&f.sponsor, &0, &10);
    assert_eq!(a_grants.len(), 3);
    assert_eq!(a_grants.get(0).unwrap(), a0);
    assert_eq!(a_grants.get(1).unwrap(), a1);
    assert_eq!(a_grants.get(2).unwrap(), a2);

    let b_grants = f.escrow.grants_by_sponsor(&other_sponsor, &0, &10);
    assert_eq!(b_grants.len(), 2);
    assert_eq!(b_grants.get(0).unwrap(), b0);
    assert_eq!(b_grants.get(1).unwrap(), b1);
}

#[test]
fn grants_by_sponsor_spans_multiple_institutions() {
    let f = setup();
    let second_school = Address::generate(&f.env);
    f.registry.register(
        &second_school,
        &Address::generate(&f.env),
        &String::from_str(&f.env, "Second College"),
        &String::from_str(&f.env, "KE"),
    );
    f.registry.verify(&second_school);

    let g0 = f.create();
    let g1 = f.escrow.create_grant(
        &f.sponsor,
        &f.beneficiary,
        &second_school,
        &f.token.address,
        &TERM_AMOUNT,
        &TERMS,
        &None,
    );

    assert_eq!(f.escrow.sponsor_grant_count(&f.sponsor), 2);
    let page = f.escrow.grants_by_sponsor(&f.sponsor, &0, &10);
    assert_eq!(page.len(), 2);
    assert_eq!(page.get(0).unwrap(), g0);
    assert_eq!(page.get(1).unwrap(), g1);
}

#[test]
fn grants_by_sponsor_past_the_end_is_empty_not_an_error() {
    let f = setup();
    f.create();
    assert_eq!(f.escrow.grants_by_sponsor(&f.sponsor, &1, &10).len(), 0);
    assert_eq!(f.escrow.grants_by_sponsor(&f.sponsor, &99, &10).len(), 0);
    assert_eq!(
        f.escrow.grants_by_sponsor(&f.sponsor, &u32::MAX, &10).len(),
        0
    );
}

#[test]
fn grants_by_sponsor_unknown_sponsor_is_empty() {
    let f = setup();
    f.create();
    let unknown = Address::generate(&f.env);

    assert_eq!(f.escrow.sponsor_grant_count(&unknown), 0);
    assert_eq!(f.escrow.grants_by_sponsor(&unknown, &0, &10).len(), 0);
}

#[test]
fn grants_by_sponsor_zero_limit_returns_empty() {
    let f = setup();
    f.create();
    assert_eq!(f.escrow.grants_by_sponsor(&f.sponsor, &0, &0).len(), 0);
}

#[test]
fn grants_by_sponsor_clamps_oversized_limit() {
    let f = setup();
    let total = MAX_PAGE + 2;
    for _ in 0..total {
        f.escrow.create_grant(
            &f.sponsor,
            &f.beneficiary,
            &f.institution,
            &f.token.address,
            &1,
            &1,
            &None,
        );
    }

    // Asking for more than MAX_PAGE must not error; it caps the page at MAX_PAGE.
    let first = f
        .escrow
        .grants_by_sponsor(&f.sponsor, &0, &(MAX_PAGE + 5_000));
    assert_eq!(first.len(), MAX_PAGE);
    assert_eq!(first.get(0).unwrap(), 0);
    assert_eq!(first.get(MAX_PAGE - 1).unwrap(), u64::from(MAX_PAGE - 1));

    let rest = f.escrow.grants_by_sponsor(&f.sponsor, &MAX_PAGE, &10);
    assert_eq!(rest.len(), 2);
    assert_eq!(rest.get(0).unwrap(), u64::from(MAX_PAGE));
    assert_eq!(rest.get(1).unwrap(), u64::from(MAX_PAGE + 1));
}

#[test]
fn grants_by_sponsor_retains_completed_and_cancelled_grants() {
    let f = setup();
    let active = f.create();
    let completed = f.create();
    let cancelled = f.create();

    for term in 0..TERMS {
        f.attest_and_wait(completed, term);
        f.escrow.release_term(&completed, &term);
    }
    f.escrow.cancel_grant(&cancelled);

    assert_eq!(f.escrow.get_grant(&active).status, GrantStatus::Active);
    assert_eq!(
        f.escrow.get_grant(&completed).status,
        GrantStatus::Completed
    );
    assert_eq!(
        f.escrow.get_grant(&cancelled).status,
        GrantStatus::Cancelled
    );

    // The index records every grant the sponsor created regardless of status;
    // callers filter by status if they want only active grants.
    assert_eq!(f.escrow.sponsor_grant_count(&f.sponsor), 3);
    let page = f.escrow.grants_by_sponsor(&f.sponsor, &0, &10);
    assert_eq!(page.len(), 3);
    assert_eq!(page.get(0).unwrap(), active);
    assert_eq!(page.get(1).unwrap(), completed);
    assert_eq!(page.get(2).unwrap(), cancelled);
}

#[test]
fn grants_by_sponsor_ignores_failed_grant_creation() {
    let f = setup();
    let ghost_school = Address::generate(&f.env);

    assert!(f
        .escrow
        .try_create_grant(
            &f.sponsor,
            &f.beneficiary,
            &ghost_school,
            &f.token.address,
            &TERM_AMOUNT,
            &TERMS,
            &None,
        )
        .is_err());
    assert!(f
        .escrow
        .try_create_grant(
            &f.sponsor,
            &f.beneficiary,
            &f.institution,
            &f.token.address,
            &0,
            &TERMS,
            &None,
        )
        .is_err());
    assert!(f
        .escrow
        .try_create_grant(
            &f.sponsor,
            &f.beneficiary,
            &f.institution,
            &f.token.address,
            &TERM_AMOUNT,
            &0,
            &None,
        )
        .is_err());

    assert_eq!(f.escrow.sponsor_grant_count(&f.sponsor), 0);
    assert_eq!(f.escrow.grants_by_sponsor(&f.sponsor, &0, &10).len(), 0);
}

#[test]
fn grants_by_sponsor_agrees_with_sponsor_grant_count() {
    let f = setup();
    for _ in 0..5 {
        f.create();
    }
    assert_eq!(f.escrow.sponsor_grant_count(&f.sponsor), 5);
    assert_eq!(
        f.escrow.grants_by_sponsor(&f.sponsor, &0, &MAX_PAGE).len(),
        f.escrow.sponsor_grant_count(&f.sponsor)
    );
}

// ----- event emission -------------------------------------------------------

#[test]
fn create_grant_emits_grant_created() {
    let f = setup();
    let grant_id = f.create();
    let total = TERM_AMOUNT * i128::from(TERMS);
    let expected = crate::events::GrantCreated {
        grant_id,
        sponsor: f.sponsor.clone(),
        institution: f.institution.clone(),
        beneficiary: f.beneficiary.clone(),
        token: f.token.address.clone(),
        term_amount: TERM_AMOUNT,
        terms_total: TERMS,
        total_funded: total,
    };
    assert!(has_event(&f.env, &f.escrow.address, &expected));
}

#[test]
fn attest_term_emits_term_attested() {
    let f = setup();
    let grant_id = f.create();
    let now = f.env.ledger().timestamp();
    f.escrow.attest_term(&grant_id, &0, &None);
    let expected = crate::events::TermAttested {
        grant_id,
        term_index: 0,
        institution: f.institution.clone(),
        attested_at: now,
        evidence_hash: None,
        release_after: now + WINDOW,
    };
    assert!(has_event(&f.env, &f.escrow.address, &expected));
}

#[test]
fn release_term_emits_term_released() {
    let f = setup();
    let grant_id = f.create();
    f.attest_and_wait(grant_id, 0);
    f.escrow.release_term(&grant_id, &0);
    let expected = crate::events::TermReleased {
        grant_id,
        term_index: 0,
        payout: f.school_payout.clone(),
        amount: TERM_AMOUNT,
    };
    assert!(has_event(&f.env, &f.escrow.address, &expected));
}

#[test]
fn dispute_term_emits_term_disputed() {
    let f = setup();
    let grant_id = f.create();
    f.escrow.attest_term(&grant_id, &0, &None);
    let disputed_at = f.env.ledger().timestamp();
    f.escrow.dispute_term(&grant_id, &0);
    let expected = crate::events::TermDisputed {
        grant_id,
        term_index: 0,
        sponsor: f.sponsor.clone(),
        disputed_at,
    };
    assert!(has_event(&f.env, &f.escrow.address, &expected));
}

#[test]
fn resolve_dispute_release_emits_dispute_resolved() {
    let f = setup();
    let grant_id = f.create();
    f.escrow.attest_term(&grant_id, &0, &None);
    f.escrow.dispute_term(&grant_id, &0);
    f.escrow.resolve_dispute(&grant_id, &0, &true);
    let expected = crate::events::DisputeResolved {
        grant_id,
        term_index: 0,
        released: true,
        amount: TERM_AMOUNT,
    };
    assert!(has_event(&f.env, &f.escrow.address, &expected));
}

#[test]
fn resolve_dispute_refund_emits_refund_and_dispute_resolved() {
    let f = setup();
    let grant_id = f.create();
    f.escrow.attest_term(&grant_id, &0, &None);
    f.escrow.dispute_term(&grant_id, &0);
    f.escrow.resolve_dispute(&grant_id, &0, &false);

    let refunded = crate::events::TermRefunded {
        grant_id,
        term_index: 0,
        sponsor: f.sponsor.clone(),
        amount: TERM_AMOUNT,
    };
    let resolved = crate::events::DisputeResolved {
        grant_id,
        term_index: 0,
        released: false,
        amount: TERM_AMOUNT,
    };
    let all = f.env.events().all();
    let expected_refund = refunded.to_xdr(&f.env, &f.escrow.address);
    let expected_resolved = resolved.to_xdr(&f.env, &f.escrow.address);
    let events = all.events();
    assert!(events.iter().any(|e| e == &expected_refund));
    assert!(events.iter().any(|e| e == &expected_resolved));
}

#[test]
fn cancel_grant_emits_grant_cancelled() {
    let f = setup();
    let grant_id = f.create();
    f.escrow.cancel_grant(&grant_id);
    let expected = crate::events::GrantCancelled {
        grant_id,
        sponsor: f.sponsor.clone(),
        terms_refunded: TERMS,
        amount_refunded: TERM_AMOUNT * i128::from(TERMS),
    };
    assert!(has_event(&f.env, &f.escrow.address, &expected));
}

#[test]
fn grant_completion_emits_grant_completed() {
    let f = setup();
    let grant_id = f.create();
    for term in 0..TERMS {
        f.attest_and_wait(grant_id, term);
        f.escrow.release_term(&grant_id, &term);
    }
    let expected = crate::events::GrantCompleted {
        grant_id,
        terms_total: TERMS,
    };
    assert!(has_event(&f.env, &f.escrow.address, &expected));
}

#[test]
fn sweep_emits_term_released_for_each_settled_term() {
    let f = setup();
    let a = f.create();
    let b = f.create();
    f.escrow.attest_term(&a, &0, &None);
    f.escrow.attest_term(&b, &0, &None);
    f.advance(WINDOW + 1);
    f.escrow.sweep(&vec![&f.env, a, b]);

    let ev_a = crate::events::TermReleased {
        grant_id: a,
        term_index: 0,
        payout: f.school_payout.clone(),
        amount: TERM_AMOUNT,
    };
    let ev_b = crate::events::TermReleased {
        grant_id: b,
        term_index: 0,
        payout: f.school_payout.clone(),
        amount: TERM_AMOUNT,
    };
    let all = f.env.events().all();
    let events = all.events();
    assert!(events
        .iter()
        .any(|e| e == &ev_a.to_xdr(&f.env, &f.escrow.address)));
    assert!(events
        .iter()
        .any(|e| e == &ev_b.to_xdr(&f.env, &f.escrow.address)));
}

// ----- overflow guards ------------------------------------------------------

#[test]
fn create_grant_rejects_overflow_at_i128_max_boundary() {
    let f = setup();
    let err = f
        .escrow
        .try_create_grant(
            &f.sponsor,
            &f.beneficiary,
            &f.institution,
            &f.token.address,
            &i128::MAX,
            &2u32,
            &None,
        )
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::Overflow);
}

#[test]
fn create_grant_rejects_overflow_just_past_safe_boundary() {
    let f = setup();
    let term_amount = i128::MAX / 2 + 1;
    let err = f
        .escrow
        .try_create_grant(
            &f.sponsor,
            &f.beneficiary,
            &f.institution,
            &f.token.address,
            &term_amount,
            &2u32,
            &None,
        )
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::Overflow);
}

#[test]
fn create_grant_accepts_max_safe_boundary() {
    let f = setup();
    let term_amount = i128::MAX / 2;
    let total = term_amount * 2;
    let token_admin = Address::generate(&f.env);
    let sac = f
        .env
        .register_stellar_asset_contract_v2(token_admin.clone());
    let token_id = sac.address();
    token::StellarAssetClient::new(&f.env, &token_id).mint(&f.sponsor, &total);
    let grant_id = f.escrow.create_grant(
        &f.sponsor,
        &f.beneficiary,
        &f.institution,
        &token_id,
        &term_amount,
        &2u32,
        &None,
    );
    assert_eq!(f.escrow.locked_amount(&grant_id), total);
}

#[test]
fn locked_amount_reports_overflow_for_malformed_stored_grant() {
    let f = setup();
    let grant_id = f.create();
    let bad = Grant {
        sponsor: f.sponsor.clone(),
        beneficiary: f.beneficiary.clone(),
        institution: f.institution.clone(),
        token: f.token.address.clone(),
        term_amount: i128::MAX,
        terms_total: 2,
        next_term: 0,
        status: GrantStatus::Active,
        created_at: 0,
        total_released: 0,
        total_refunded: 0,
        total_disputed: 0,
        dispute_window: WINDOW,
    };
    f.env.as_contract(&f.escrow.address, || {
        f.env
            .storage()
            .persistent()
            .set(&DataKey::Grant(grant_id), &bad);
    });
    let err = f
        .escrow
        .try_locked_amount(&grant_id)
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, EscrowError::Overflow);
}

#[test]
fn cancel_grant_of_malformed_stored_grant_cannot_drain_the_escrow() {
    let f = setup();
    let grant_id = f.create();
    let bad = Grant {
        sponsor: f.sponsor.clone(),
        beneficiary: f.beneficiary.clone(),
        institution: f.institution.clone(),
        token: f.token.address.clone(),
        term_amount: i128::MAX,
        terms_total: 2,
        next_term: 0,
        status: GrantStatus::Active,
        created_at: 0,
        total_released: 0,
        total_refunded: 0,
        total_disputed: 0,
        dispute_window: WINDOW,
    };
    f.env.as_contract(&f.escrow.address, || {
        f.env
            .storage()
            .persistent()
            .set(&DataKey::Grant(grant_id), &bad);
    });
    // cancel_grant pays each remaining term before it sums them, so the token
    // contract rejects the impossible transfer before the sum can overflow:
    // the Overflow guard on that sum is unreachable from here. What matters is
    // the outcome, so assert that -- the call fails and the escrow keeps every
    // stroop. A cross-contract failure arrives as the token's own error code,
    // which decodes into EscrowError by raw discriminant and so names a
    // variant that means nothing here; only that it failed is meaningful.
    let held = f.token.balance(&f.escrow.address);
    assert!(f.escrow.try_cancel_grant(&grant_id).is_err());
    assert_eq!(f.token.balance(&f.escrow.address), held);
    assert_eq!(
        f.escrow.get_grant(&grant_id).status,
        GrantStatus::Active,
        "a failed cancellation must not move the grant out of Active"
    );
}

// ----- end-to-end integration ----------------------------------------------

/// Drives the full cross-contract lifecycle: register -> verify -> create ->
/// attest -> suspend -> dispute -> resolve(refund). Proves a suspended
/// institution's term unwinds to a sponsor refund with funds never stranded.
#[test]
fn end_to_end_mid_grant_suspension_refunds_without_stranding_funds() {
    let f = setup();
    let grant_id = f.create();
    let total = TERM_AMOUNT * i128::from(TERMS);
    assert_eq!(f.token.balance(&f.escrow.address), total);

    f.attest_and_wait(grant_id, 0);
    f.escrow.release_term(&grant_id, &0);
    assert_eq!(f.token.balance(&f.school_payout), TERM_AMOUNT);

    f.escrow.attest_term(&grant_id, &1, &None);
    f.registry.suspend(&f.institution);

    f.escrow.dispute_term(&grant_id, &1);
    f.escrow.resolve_dispute(&grant_id, &1, &false);

    assert_eq!(f.token.balance(&f.school_payout), TERM_AMOUNT);
    let sponsor_after_dispute = SPONSOR_FUNDING - total + TERM_AMOUNT; // funded minus term0 paid, plus term1 refunded
    assert_eq!(f.token.balance(&f.sponsor), sponsor_after_dispute);
    assert_eq!(
        f.escrow.get_term(&grant_id, &1).status,
        TermStatus::Refunded
    );
    assert_eq!(f.escrow.get_grant(&grant_id).next_term, 2);
    assert_eq!(f.escrow.get_grant(&grant_id).status, GrantStatus::Active);

    f.escrow.cancel_grant(&grant_id);

    assert_eq!(f.escrow.get_grant(&grant_id).status, GrantStatus::Cancelled);
    assert_eq!(f.token.balance(&f.sponsor), SPONSOR_FUNDING - TERM_AMOUNT);
    assert_eq!(f.token.balance(&f.school_payout), TERM_AMOUNT);
    assert_eq!(f.token.balance(&f.escrow.address), 0);
    assert_eq!(f.escrow.locked_amount(&grant_id), 0);
}

fn has_event<T: soroban_sdk::events::Event>(env: &Env, contract: &Address, event: &T) -> bool {
    let expected = event.to_xdr(env, contract);
    env.events().all().events().iter().any(|e| e == &expected)
}

// ----- wrong-signer authorisation ------------------------------------------
#[test]
fn attest_rejects_a_wrong_signer() {
    let f = setup();
    let grant_id = f.create();
    let wrong = Address::generate(&f.env);

    f.sign_only(&wrong, "attest_term", (grant_id, 0u32).into_val(&f.env));

    assert!(
        f.escrow.try_attest_term(&grant_id, &0, &None).is_err(),
        "a signature from a third party must not attest a term"
    );
    assert_eq!(f.escrow.get_term(&grant_id, &0).status, TermStatus::Pending);
}
#[test]
fn dispute_rejects_a_wrong_signer() {
    let f = setup();
    let grant_id = f.create();
    f.escrow.attest_term(&grant_id, &0, &None);
    let wrong = Address::generate(&f.env);

    f.sign_only(&wrong, "dispute_term", (grant_id, 0u32).into_val(&f.env));

    assert!(
        f.escrow.try_dispute_term(&grant_id, &0).is_err(),
        "a signature from a third party must not dispute a term"
    );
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
    let wrong = Address::generate(&f.env);

    f.sign_only(
        &wrong,
        "resolve_dispute",
        (grant_id, 0u32, true).into_val(&f.env),
    );

    assert!(
        f.escrow.try_resolve_dispute(&grant_id, &0, &true).is_err(),
        "a signature from a third party must not resolve a dispute"
    );
    assert_eq!(
        f.escrow.get_term(&grant_id, &0).status,
        TermStatus::Disputed
    );
}
#[test]
fn cancel_rejects_a_wrong_signer() {
    let f = setup();
    let grant_id = f.create();
    let wrong = Address::generate(&f.env);

    f.sign_only(&wrong, "cancel_grant", (grant_id,).into_val(&f.env));

    assert!(
        f.escrow.try_cancel_grant(&grant_id).is_err(),
        "a signature from a third party must not cancel a grant"
    );
    assert_eq!(f.escrow.get_grant(&grant_id).status, GrantStatus::Active);
}
#[test]
fn sweep_mixed_batch_settles_exactly_the_due_grants() {
    let f = setup();
    let due = f.create();

    // A second school whose grant will be blocked by suspension.
    let suspended_school = Address::generate(&f.env);
    let suspended_payout = Address::generate(&f.env);
    f.registry.register(
        &suspended_school,
        &suspended_payout,
        &String::from_str(&f.env, "Suspended College"),
        &String::from_str(&f.env, "NG"),
    );
    f.registry.verify(&suspended_school);
    let blocked = f.escrow.create_grant(
        &f.sponsor,
        &f.beneficiary,
        &suspended_school,
        &f.token.address,
        &TERM_AMOUNT,
        &TERMS,
        &None,
    );

    // Both grants are attested before the clock moves, so both are due.
    f.escrow.attest_term(&due, &0, &None);
    f.escrow.attest_term(&blocked, &0, &None);
    f.advance(WINDOW + 1);

    // Attested after the clock moved: still inside its dispute window.
    let inside_window = f.create();
    f.escrow.attest_term(&inside_window, &0, &None);

    // Cancelled before this batch runs.
    let cancelled = f.create();
    f.escrow.cancel_grant(&cancelled);

    // Fraud found at the second school after it had already attested.
    f.registry.suspend(&suspended_school);

    // Mix all five kinds in one batch. 999 is unknown.
    let ids = vec![&f.env, due, inside_window, cancelled, 999, blocked];
    let released = f.escrow.sweep(&ids);

    assert_eq!(released, 1, "only the one due grant settles");
    assert_eq!(f.escrow.get_term(&due, &0).status, TermStatus::Released);
    assert_eq!(f.token.balance(&f.school_payout), TERM_AMOUNT);

    assert_eq!(
        f.escrow.get_term(&inside_window, &0).status,
        TermStatus::Attested
    );
    assert_eq!(
        f.escrow.get_grant(&cancelled).status,
        GrantStatus::Cancelled
    );
    assert_eq!(f.escrow.get_term(&blocked, &0).status, TermStatus::Attested);
    assert_eq!(f.token.balance(&suspended_payout), 0);
}
