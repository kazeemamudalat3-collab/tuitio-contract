#![allow(clippy::inconsistent_digit_grouping)]

use institution_registry::{InstitutionRegistry, InstitutionRegistryClient};
use soroban_sdk::{
    testutils::{
        storage::{Instance as _, Persistent as _},
        Address as _, Ledger as _,
    },
    token, Address, Env, String,
};
use tuition_escrow::{DataKey, GrantStatus, TermStatus, TuitionEscrow, TuitionEscrowClient};

const TERM_AMOUNT: i128 = 50_0000000;
const TERMS: u32 = 2;
const WINDOW: u64 = 7 * 24 * 60 * 60;
const SPONSOR_FUNDING: i128 = 1_000_0000000;
const DAY_IN_LEDGERS: u32 = 17_280;
const ENTRY_TTL_THRESHOLD: u32 = DAY_IN_LEDGERS * 30;
const ENTRY_TTL_EXTEND: u32 = DAY_IN_LEDGERS * 90;
const INSTANCE_TTL_THRESHOLD: u32 = DAY_IN_LEDGERS * 30;
const INSTANCE_TTL_EXTEND: u32 = DAY_IN_LEDGERS * 60;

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
    env.ledger().with_mut(|l| l.timestamp = 1_700_000_000);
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
        &String::from_str(&env, "TTL Grant College"),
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

    fn advance_ledgers(&self, ledgers: u32) {
        self.env.ledger().with_mut(|l| {
            l.sequence_number = l.sequence_number.saturating_add(ledgers);
        });
    }

    fn ttls(&self, grant_id: u64) -> (u32, u32, u32) {
        self.env.as_contract(&self.escrow.address, || {
            let grant = self
                .env
                .storage()
                .persistent()
                .get_ttl(&DataKey::Grant(grant_id));
            let term = self
                .env
                .storage()
                .persistent()
                .get_ttl(&DataKey::Term(grant_id, 0));
            let instance = self.env.storage().instance().get_ttl();
            (grant, term, instance)
        })
    }
}

#[test]
fn reads_extend_term_and_instance_ttls_at_thresholds() {
    let f = setup();
    let grant_id = f.create();
    f.escrow.attest_term(&grant_id, &0, &None);

    assert_eq!(
        f.ttls(grant_id),
        (ENTRY_TTL_EXTEND, ENTRY_TTL_EXTEND, INSTANCE_TTL_EXTEND)
    );

    // 40 days: entry TTL is still above threshold (864,000 ledgers left), so
    // reading the grant leaves it alone, while the instance has fallen below
    // its 30-day threshold and is bounced back to 60 days.
    f.advance_ledgers(DAY_IN_LEDGERS * 40);
    let grant = f.escrow.get_grant(&grant_id);
    assert_eq!(grant.terms_total, TERMS);
    assert_eq!(
        f.ttls(grant_id),
        (
            ENTRY_TTL_EXTEND - DAY_IN_LEDGERS * 40,
            ENTRY_TTL_EXTEND - DAY_IN_LEDGERS * 40,
            INSTANCE_TTL_EXTEND,
        )
    );

    // 60 days: both grant and term reach the 30-day threshold. Reading the
    // term through get_term extends the grant, term and instance entries.
    f.advance_ledgers(DAY_IN_LEDGERS * 20);
    let term = f.escrow.get_term(&grant_id, &0);
    assert_eq!(term.status, TermStatus::Attested);
    let (grant_ttl, term_ttl, instance_ttl) = f.ttls(grant_id);
    assert_eq!(grant_ttl, ENTRY_TTL_EXTEND);
    assert_eq!(term_ttl, ENTRY_TTL_EXTEND);
    assert_eq!(instance_ttl, INSTANCE_TTL_EXTEND - DAY_IN_LEDGERS * 20);
}

#[test]
fn periodic_reads_keep_grant_term_and_instance_alive_for_three_years() {
    let f = setup();
    let grant_id = f.create();
    f.escrow.attest_term(&grant_id, &0, &None);

    for _ in 0..(365 * 3 / 20) {
        f.advance_ledgers(DAY_IN_LEDGERS * 20);

        let grant = f.escrow.get_grant(&grant_id);
        assert_eq!(grant.terms_total, TERMS);
        assert_eq!(grant.status, GrantStatus::Active);
        assert_eq!(grant.sponsor, f.sponsor);
        assert_eq!(grant.next_term, 0);

        let term = f.escrow.get_term(&grant_id, &0);
        assert_eq!(term.status, TermStatus::Attested);
        assert_eq!(term.attested_at, 1_700_000_000);
        assert_eq!(term.release_after, term.attested_at + WINDOW);

        let (grant_ttl, term_ttl, instance_ttl) = f.ttls(grant_id);
        assert!(grant_ttl > ENTRY_TTL_THRESHOLD);
        assert!(term_ttl > ENTRY_TTL_THRESHOLD);
        assert!(instance_ttl > INSTANCE_TTL_THRESHOLD);
    }
}

#[test]
fn config_reads_keep_instance_ttl_extended() {
    let f = setup();
    let grant_id = f.create();
    f.escrow.attest_term(&grant_id, &0, &None);

    // Cross the instance threshold without touching the grant first, so the
    // config read is what refreshes the instance TTL.
    f.advance_ledgers(DAY_IN_LEDGERS * 40);
    let config = f.escrow.get_config();
    assert_eq!(config.dispute_window, WINDOW);

    let (grant_ttl, term_ttl, instance_ttl) = f.ttls(grant_id);
    assert_eq!(grant_ttl, ENTRY_TTL_EXTEND - DAY_IN_LEDGERS * 40);
    assert_eq!(term_ttl, ENTRY_TTL_EXTEND - DAY_IN_LEDGERS * 40);
    assert_eq!(instance_ttl, INSTANCE_TTL_EXTEND);
}
