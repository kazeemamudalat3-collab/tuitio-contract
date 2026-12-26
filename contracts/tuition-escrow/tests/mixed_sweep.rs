//! Integration test for a sweep batch containing a mix of eligible and
//! ineligible grants.
//!
//! Only the grant whose current term is attested, past its dispute window and
//! backed by a verified institution should settle. The returned count must
//! match that exactly, and every other entry in the batch must be skipped
//! without moving funds or changing state.

use institution_registry::{InstitutionRegistry, InstitutionRegistryClient};
use soroban_sdk::{
    testutils::{Address as _, EnvTestConfig, Ledger as _},
    token, Address, Env, String, Vec,
};
use tuition_escrow::{EscrowError, GrantStatus, TermStatus, TuitionEscrow, TuitionEscrowClient};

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
    due_payout: Address,
    window_payout: Address,
    cancelled_payout: Address,
    suspended_payout: Address,
    due_grant: u64,
    window_grant: u64,
    cancelled_grant: u64,
    suspended_grant: u64,
    suspended_institution: Address,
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

fn setup() -> Fixture {
    let env = Env::new_with_config(EnvTestConfig {
        capture_snapshot_at_drop: false,
    });
    env.mock_all_auths();

    let registry_admin = Address::generate(&env);
    let escrow_admin = Address::generate(&env);
    let sponsor = Address::generate(&env);
    let beneficiary = Address::generate(&env);
    let due_institution = Address::generate(&env);
    let window_institution = Address::generate(&env);
    let cancelled_institution = Address::generate(&env);
    let suspended_institution = Address::generate(&env);
    let due_payout = Address::generate(&env);
    let window_payout = Address::generate(&env);
    let cancelled_payout = Address::generate(&env);
    let suspended_payout = Address::generate(&env);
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

    register_and_verify(&env, &registry, &due_institution, &due_payout, "Due School");
    register_and_verify(
        &env,
        &registry,
        &window_institution,
        &window_payout,
        "Window School",
    );
    register_and_verify(
        &env,
        &registry,
        &cancelled_institution,
        &cancelled_payout,
        "Cancelled School",
    );
    register_and_verify(
        &env,
        &registry,
        &suspended_institution,
        &suspended_payout,
        "Suspended School",
    );

    let due_grant = escrow.create_grant(
        &sponsor,
        &beneficiary,
        &due_institution,
        &token_id,
        &TERM_AMOUNT,
        &TERMS,
        &None,
    );
    let window_grant = escrow.create_grant(
        &sponsor,
        &beneficiary,
        &window_institution,
        &token_id,
        &TERM_AMOUNT,
        &TERMS,
        &None,
    );
    let cancelled_grant = escrow.create_grant(
        &sponsor,
        &beneficiary,
        &cancelled_institution,
        &token_id,
        &TERM_AMOUNT,
        &TERMS,
        &None,
    );
    let suspended_grant = escrow.create_grant(
        &sponsor,
        &beneficiary,
        &suspended_institution,
        &token_id,
        &TERM_AMOUNT,
        &TERMS,
        &None,
    );

    let escrow_address = escrow.address.clone();

    Fixture {
        env,
        registry,
        escrow,
        token,
        sponsor,
        due_payout,
        window_payout,
        cancelled_payout,
        suspended_payout,
        due_grant,
        window_grant,
        cancelled_grant,
        suspended_grant,
        suspended_institution,
        escrow_address,
    }
}

fn advance(env: &Env, seconds: u64) {
    let now = env.ledger().timestamp();
    env.ledger().with_mut(|l| l.timestamp = now + seconds);
}

#[test]
fn mixed_sweep_settles_only_due_grants_and_returns_the_exact_count() {
    let f = setup();
    let total = TERM_AMOUNT * i128::from(TERMS);

    // Close the cancelled grant while its first term is still pending.
    f.escrow.cancel_grant(&f.cancelled_grant);
    assert_eq!(
        f.escrow.get_grant(&f.cancelled_grant).status,
        GrantStatus::Cancelled
    );

    // Attest the due and soon-to-be-suspended grants, then let their window
    // elapse.
    f.escrow.attest_term(&f.due_grant, &0, &None);
    f.escrow.attest_term(&f.suspended_grant, &0, &None);
    advance(&f.env, WINDOW + 1);

    // Attest the in-window grant afterwards so it is still inside its window,
    // and suspend the last institution so its payout resolves to an error.
    f.escrow.attest_term(&f.window_grant, &0, &None);
    f.registry.suspend(&f.suspended_institution);
    let window_term = f.escrow.get_term(&f.window_grant, &0);
    assert_eq!(window_term.status, TermStatus::Attested);
    assert!(f.env.ledger().timestamp() < window_term.release_after);

    let unknown = f.escrow.next_grant_id();
    let ids = Vec::from_array(
        &f.env,
        [
            f.due_grant,
            f.window_grant,
            f.cancelled_grant,
            unknown,
            f.suspended_grant,
        ],
    );

    let due = f.escrow.settleable(&ids);
    assert_eq!(due.len(), 1);
    assert_eq!(due.get(0), Some(f.due_grant));

    assert_eq!(f.escrow.sweep(&ids), 1);

    // The due grant settled its first term only.
    assert_eq!(
        f.escrow.get_term(&f.due_grant, &0).status,
        TermStatus::Released
    );
    let due_grant = f.escrow.get_grant(&f.due_grant);
    assert_eq!(due_grant.status, GrantStatus::Active);
    assert_eq!(due_grant.next_term, 1);
    assert_eq!(f.token.balance(&f.due_payout), TERM_AMOUNT);
    assert_eq!(f.escrow.locked_amount(&f.due_grant), TERM_AMOUNT);

    // The in-window grant was skipped.
    let window_grant = f.escrow.get_grant(&f.window_grant);
    assert_eq!(window_grant.status, GrantStatus::Active);
    assert_eq!(window_grant.next_term, 0);
    assert_eq!(
        f.escrow.get_term(&f.window_grant, &0).status,
        TermStatus::Attested
    );
    assert_eq!(f.token.balance(&f.window_payout), 0);
    assert_eq!(f.escrow.locked_amount(&f.window_grant), total);

    // The cancelled grant was skipped and its refund was not replayed.
    let cancelled_grant = f.escrow.get_grant(&f.cancelled_grant);
    assert_eq!(cancelled_grant.status, GrantStatus::Cancelled);
    assert_eq!(cancelled_grant.next_term, 0);
    assert_eq!(
        f.escrow.get_term(&f.cancelled_grant, &0).status,
        TermStatus::Pending
    );
    assert_eq!(f.token.balance(&f.cancelled_payout), 0);
    assert_eq!(f.escrow.locked_amount(&f.cancelled_grant), 0);

    // The unknown id was skipped.
    assert_eq!(
        f.escrow.try_get_grant(&unknown).err().unwrap().unwrap(),
        EscrowError::GrantNotFound
    );

    // The suspended institution's due term was skipped.
    let suspended_grant = f.escrow.get_grant(&f.suspended_grant);
    assert_eq!(suspended_grant.status, GrantStatus::Active);
    assert_eq!(suspended_grant.next_term, 0);
    assert_eq!(
        f.escrow.get_term(&f.suspended_grant, &0).status,
        TermStatus::Attested
    );
    assert_eq!(f.token.balance(&f.suspended_payout), 0);
    assert_eq!(f.escrow.locked_amount(&f.suspended_grant), total);

    // Funds moved exactly once: the cancelled grant was refunded at cancel
    // time, one term was paid to the due payout, and the rest stays locked.
    assert_eq!(f.token.balance(&f.escrow_address), TERM_AMOUNT * 5);
    assert_eq!(f.token.balance(&f.sponsor), FUNDING - TERM_AMOUNT * 6);

    // A second sweep of the same batch is a no-op.
    assert_eq!(f.escrow.sweep(&ids), 0);
    assert_eq!(f.token.balance(&f.due_payout), TERM_AMOUNT);
    assert_eq!(f.token.balance(&f.escrow_address), TERM_AMOUNT * 5);
}
