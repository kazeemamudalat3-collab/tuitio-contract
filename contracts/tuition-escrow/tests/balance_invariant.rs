//! Balance invariant across multiple concurrent grants.
//!
//! The single-grant property tests already check that the escrow balance
//! matches one grant's liability. This suite keeps three grants with different
//! sizes, terms and sponsors in flight at once, then drives a randomized
//! lifecycle, asserting after every mutation that the escrow holds exactly the
//! sum of `term_amount * unreleased_terms` over all active grants.

use institution_registry::{InstitutionRegistry, InstitutionRegistryClient};
use proptest::prelude::*;
use soroban_sdk::{
    testutils::{Address as _, EnvTestConfig, Ledger as _},
    token, Address, Env, String, Vec,
};
use tuition_escrow::{GrantStatus, TermStatus, TuitionEscrow, TuitionEscrowClient};

const WINDOW: u64 = 7 * 24 * 60 * 60;
const SPONSOR_FUNDING: i128 = 10_000_000_000;

#[derive(Clone, Debug)]
enum Action {
    Attest(usize),
    Release(usize),
    Dispute(usize),
    ResolveRelease(usize),
    ResolveRefund(usize),
    Cancel(usize),
    SweepAll,
    SuspendFirstInstitution,
    VerifyFirstInstitution,
    PassWindow,
    Tick,
}

fn action_strategy() -> impl Strategy<Value = Action> {
    prop_oneof![
        3 => (0usize..3).prop_map(Action::Attest),
        3 => (0usize..3).prop_map(Action::Release),
        2 => (0usize..3).prop_map(Action::Dispute),
        1 => (0usize..3).prop_map(Action::ResolveRelease),
        1 => (0usize..3).prop_map(Action::ResolveRefund),
        1 => (0usize..3).prop_map(Action::Cancel),
        2 => Just(Action::SweepAll),
        1 => Just(Action::SuspendFirstInstitution),
        1 => Just(Action::VerifyFirstInstitution),
        3 => Just(Action::PassWindow),
        2 => Just(Action::Tick),
    ]
}

struct Fixture {
    env: Env,
    registry: InstitutionRegistryClient<'static>,
    escrow: TuitionEscrowClient<'static>,
    token: token::TokenClient<'static>,
    institutions: [Address; 2],
    grants: [u64; 3],
    escrow_address: Address,
}

fn register_and_verify(
    env: &Env,
    registry: &InstitutionRegistryClient,
    institution: &Address,
    payout: &Address,
    name: &str,
) {
    registry.register(
        institution,
        payout,
        &String::from_str(env, name),
        &String::from_str(env, "RW"),
    );
    registry.verify(institution);
}

fn setup(shapes: [(i128, u32); 3]) -> Fixture {
    let env = Env::new_with_config(EnvTestConfig {
        capture_snapshot_at_drop: false,
    });
    env.mock_all_auths();

    let registry_admin = Address::generate(&env);
    let escrow_admin = Address::generate(&env);
    let sponsors = [Address::generate(&env), Address::generate(&env)];
    let beneficiary = Address::generate(&env);
    let institutions = [Address::generate(&env), Address::generate(&env)];
    let payouts = [Address::generate(&env), Address::generate(&env)];
    let token_admin = Address::generate(&env);

    let registry_id = env.register(InstitutionRegistry, ());
    let registry = InstitutionRegistryClient::new(&env, &registry_id);
    registry.initialize(&registry_admin);

    let escrow_id = env.register(TuitionEscrow, ());
    let escrow = TuitionEscrowClient::new(&env, &escrow_id);
    escrow.initialize(&escrow_admin, &registry_id, &WINDOW);

    let sac = env.register_stellar_asset_contract_v2(token_admin);
    let token_id = sac.address();
    let asset = token::StellarAssetClient::new(&env, &token_id);
    asset.mint(&sponsors[0], &SPONSOR_FUNDING);
    asset.mint(&sponsors[1], &SPONSOR_FUNDING);
    let token = token::TokenClient::new(&env, &token_id);

    register_and_verify(
        &env,
        &registry,
        &institutions[0],
        &payouts[0],
        "First School",
    );
    register_and_verify(
        &env,
        &registry,
        &institutions[1],
        &payouts[1],
        "Second School",
    );

    let mut grants = [0u64; 3];
    for (index, (term_amount, terms_total)) in shapes.iter().enumerate() {
        let sponsor = &sponsors[index % 2];
        let institution = &institutions[index % 2];
        grants[index] = escrow.create_grant(
            sponsor,
            &beneficiary,
            institution,
            &token_id,
            term_amount,
            terms_total,
            &None,
        );
    }

    let escrow_address = escrow.address.clone();
    Fixture {
        env,
        registry,
        escrow,
        token,
        institutions,
        grants,
        escrow_address,
    }
}

impl Fixture {
    fn add_to(env: &Env, timestamp: u64, seconds: u64) {
        env.ledger().with_mut(|l| l.timestamp = timestamp + seconds);
    }

    fn apply(&self, action: &Action) {
        match action {
            Action::Attest(index) => {
                let grant_id = self.grants[*index];
                let grant = self.escrow.get_grant(&grant_id);
                let term_index = grant.next_term.min(grant.terms_total.saturating_sub(1));
                let _ = self.escrow.try_attest_term(&grant_id, &term_index, &None);
            }
            Action::Release(index) => {
                let grant_id = self.grants[*index];
                let grant = self.escrow.get_grant(&grant_id);
                let term_index = grant.next_term.min(grant.terms_total.saturating_sub(1));
                let _ = self.escrow.try_release_term(&grant_id, &term_index);
            }
            Action::Dispute(index) => {
                let grant_id = self.grants[*index];
                let grant = self.escrow.get_grant(&grant_id);
                let term_index = grant.next_term.min(grant.terms_total.saturating_sub(1));
                let _ = self.escrow.try_dispute_term(&grant_id, &term_index);
            }
            Action::ResolveRelease(index) => {
                let grant_id = self.grants[*index];
                let grant = self.escrow.get_grant(&grant_id);
                let term_index = grant.next_term.min(grant.terms_total.saturating_sub(1));
                let _ = self
                    .escrow
                    .try_resolve_dispute(&grant_id, &term_index, &true);
            }
            Action::ResolveRefund(index) => {
                let grant_id = self.grants[*index];
                let grant = self.escrow.get_grant(&grant_id);
                let term_index = grant.next_term.min(grant.terms_total.saturating_sub(1));
                let _ = self
                    .escrow
                    .try_resolve_dispute(&grant_id, &term_index, &false);
            }
            Action::Cancel(index) => {
                let _ = self.escrow.try_cancel_grant(&self.grants[*index]);
            }
            Action::SweepAll => {
                let mut ids = Vec::new(&self.env);
                for grant_id in &self.grants {
                    ids.push_back(*grant_id);
                }
                let _ = self.escrow.try_sweep(&ids);
            }
            Action::SuspendFirstInstitution => {
                let _ = self.registry.try_suspend(&self.institutions[0]);
            }
            Action::VerifyFirstInstitution => {
                let _ = self.registry.try_verify(&self.institutions[0]);
            }
            Action::PassWindow => {
                Self::add_to(&self.env, self.env.ledger().timestamp(), WINDOW + 1);
            }
            Action::Tick => {
                Self::add_to(&self.env, self.env.ledger().timestamp(), 60);
            }
        }
    }

    fn assert_balance_invariant(&self, context: &str) {
        let next_grant_id = self.escrow.next_grant_id();
        let mut total_unreleased: i128 = 0;
        let mut total_locked: i128 = 0;

        for grant_id in 0..next_grant_id {
            let grant = self.escrow.get_grant(&grant_id);
            let expected = match grant.status {
                GrantStatus::Active => {
                    let mut unreleased_terms: u32 = 0;
                    for term_index in 0..grant.terms_total {
                        let term = self.escrow.get_term(&grant_id, &term_index);
                        if !matches!(term.status, TermStatus::Released | TermStatus::Refunded) {
                            unreleased_terms += 1;
                        }
                    }
                    assert_eq!(
                        unreleased_terms,
                        grant.terms_total - grant.next_term,
                        "{}: grant {} has {} unreleased terms but next_term is {}/{}",
                        context,
                        grant_id,
                        unreleased_terms,
                        grant.next_term,
                        grant.terms_total
                    );
                    grant.term_amount * i128::from(unreleased_terms)
                }
                GrantStatus::Completed | GrantStatus::Cancelled => 0,
            };

            let locked = self.escrow.locked_amount(&grant_id);
            assert_eq!(
                locked,
                expected,
                "{}: locked_amount({}) is {} but expected {} (status {:?}, next_term {}/{})",
                context,
                grant_id,
                locked,
                expected,
                grant.status,
                grant.next_term,
                grant.terms_total
            );
            total_locked += locked;
            total_unreleased += expected;
        }

        let balance = self.token.balance(&self.escrow_address);
        assert_eq!(
            balance, total_unreleased,
            "{}: escrow holds {} tokens but active grants have {} unreleased terms",
            context, balance, total_unreleased
        );
        assert_eq!(
            balance, total_locked,
            "{}: escrow holds {} tokens but locked_amount totals {}",
            context, balance, total_locked
        );
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    /// Three concurrent grants with different amounts, term counts and sponsors
    /// keep the escrow balance equal to the sum of every active grant's
    /// unreleased terms, whatever sequence of mutations runs.
    #[test]
    fn multi_grant_escrow_balance_matches_unreleased_terms(
        amount_a in 1i128..500,
        terms_a in 1u32..5,
        amount_b in 1i128..500,
        terms_b in 1u32..5,
        amount_c in 1i128..500,
        terms_c in 1u32..5,
        actions in proptest::collection::vec(action_strategy(), 1..30),
    ) {
        let f = setup([(amount_a, terms_a), (amount_b, terms_b), (amount_c, terms_c)]);
        f.assert_balance_invariant("after setup");

        for (step, action) in actions.iter().enumerate() {
            f.apply(action);
            f.assert_balance_invariant(&format!("after step {} ({:?})", step, action));
        }
    }
}

/// Deterministic walk through the main settlement paths, checking the same
/// invariant after every mutation and after a batch sweep.
#[test]
fn mixed_lifecycle_preserves_balance_across_concurrent_grants() {
    let f = setup([(100_000_000, 2), (25_000_000, 3), (7_000_000, 1)]);
    f.assert_balance_invariant("after setup");

    // Grant 0: attest term 0, pass the window and release it.
    f.apply(&Action::Attest(0));
    f.assert_balance_invariant("after grant 0 attest");
    f.apply(&Action::PassWindow);
    f.apply(&Action::Release(0));
    f.assert_balance_invariant("after grant 0 release");

    // Grant 1: attest term 0, dispute inside the window and refund it.
    f.apply(&Action::Attest(1));
    f.assert_balance_invariant("after grant 1 attest");
    f.apply(&Action::Dispute(1));
    f.assert_balance_invariant("after grant 1 dispute");
    f.apply(&Action::ResolveRefund(1));
    f.assert_balance_invariant("after grant 1 refund");

    // Grant 2: cancel before any term is attested.
    f.apply(&Action::Cancel(2));
    f.assert_balance_invariant("after grant 2 cancel");

    // Grant 0: attest term 1 and settle it through a batch sweep.
    f.apply(&Action::Attest(0));
    f.assert_balance_invariant("after grant 0 second attest");
    f.apply(&Action::PassWindow);
    f.apply(&Action::SweepAll);
    f.assert_balance_invariant("after sweep");

    // Grant 1: attest term 1, dispute it, award it to the institution.
    f.apply(&Action::Attest(1));
    f.assert_balance_invariant("after grant 1 second attest");
    f.apply(&Action::Dispute(1));
    f.apply(&Action::PassWindow);
    // The dispute window closed, so resolve_dispute can still award it.
    f.apply(&Action::ResolveRelease(1));
    f.assert_balance_invariant("after grant 1 second resolve");

    // Grant 0 should be completed and holding nothing; total balance is now
    // entirely backed by grant 1's final term.
    let grant0 = f.escrow.get_grant(&f.grants[0]);
    assert_eq!(grant0.status, GrantStatus::Completed);
    assert_eq!(f.escrow.locked_amount(&f.grants[0]), 0);

    // Finish grant 1's last term by sweeping after its window.
    f.apply(&Action::Attest(1));
    f.apply(&Action::PassWindow);
    f.apply(&Action::SweepAll);
    f.assert_balance_invariant("after final sweep");
    let grant1 = f.escrow.get_grant(&f.grants[1]);
    assert_eq!(grant1.status, GrantStatus::Completed);
    assert_eq!(f.token.balance(&f.escrow_address), 0);
    assert_eq!(f.escrow.locked_amount(&f.grants[1]), 0);
}
