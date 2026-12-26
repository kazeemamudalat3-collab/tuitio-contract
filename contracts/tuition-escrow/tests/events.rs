//! Event-emission assertions for every escrow state transition.
//!
//! Topic names, topic ordering, and data-map keys are the contract between the
//! escrow and the backend indexer. These tests decode the raw contract events
//! instead of the typed structs so a change to any field name, type, or order
//! fails here before it reaches downstream consumers.

use institution_registry::{InstitutionRegistry, InstitutionRegistryClient};
use soroban_sdk::{
    testutils::{Address as _, EnvTestConfig, Events as _, Ledger as _},
    token,
    xdr::{ContractEvent, ContractEventBody, ScMap, ScVal},
    Address, Env, String,
};
use tuition_escrow::{EscrowError, TuitionEscrow, TuitionEscrowClient};

const TERM_AMOUNT: i128 = 50_0000000;
const WINDOW: u64 = 7 * 24 * 60 * 60;
const FUNDING: i128 = 100_000_000_000;

struct Fixture {
    env: Env,
    escrow: TuitionEscrowClient<'static>,
    registry_id: Address,
    token_id: Address,
    escrow_id: Address,
    admin: Address,
    sponsor: Address,
    beneficiary: Address,
    institution: Address,
    school_payout: Address,
}

fn setup() -> Fixture {
    let env = Env::new_with_config(EnvTestConfig {
        capture_snapshot_at_drop: false,
    });
    env.mock_all_auths();

    let registry_admin = Address::generate(&env);
    let admin = Address::generate(&env);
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
    escrow.initialize(&admin, &registry_id, &WINDOW);

    let sac = env.register_stellar_asset_contract_v2(token_admin);
    let token_id = sac.address();
    token::StellarAssetClient::new(&env, &token_id).mint(&sponsor, &FUNDING);

    registry.register(
        &institution,
        &school_payout,
        &String::from_str(&env, "Event School"),
        &String::from_str(&env, "RW"),
    );
    registry.verify(&institution);

    Fixture {
        env,
        escrow,
        registry_id,
        token_id,
        escrow_id,
        admin,
        sponsor,
        beneficiary,
        institution,
        school_payout,
    }
}

impl Fixture {
    fn create_grant_with_terms(&self, terms_total: u32) -> u64 {
        self.escrow.create_grant(
            &self.sponsor,
            &self.beneficiary,
            &self.institution,
            &self.token_id,
            &TERM_AMOUNT,
            &terms_total,
            &None,
        )
    }

    fn events(&self) -> std::vec::Vec<ContractEvent> {
        escrow_events(&self.env, &self.escrow_id)
    }

    fn advance(&self, seconds: u64) {
        let now = self.env.ledger().timestamp();
        self.env.ledger().with_mut(|l| l.timestamp = now + seconds);
    }
}

fn escrow_events(env: &Env, escrow_id: &Address) -> std::vec::Vec<ContractEvent> {
    let all = env.events().all();
    let filtered = all.filter_by_contract(escrow_id);
    filtered.events().to_vec()
}

fn event_body(event: &ContractEvent) -> &soroban_sdk::xdr::ContractEventV0 {
    let ContractEventBody::V0(v0) = &event.body;
    v0
}

fn symbol_name(value: &ScVal) -> &str {
    match value {
        ScVal::Symbol(symbol) => {
            std::str::from_utf8(symbol.0.as_vec()).expect("topic symbol must be utf8")
        }
        other => panic!("expected symbol, got {other:?}"),
    }
}

fn event_name(event: &ContractEvent) -> &str {
    symbol_name(topic(event, 0))
}

fn topic_count(event: &ContractEvent) -> usize {
    event_body(event).topics.iter().count()
}

fn topic(event: &ContractEvent, index: usize) -> &ScVal {
    event_body(event)
        .topics
        .get(index)
        .unwrap_or_else(|| panic!("event {} missing topic {index}", event_name(event)))
}

fn data_map(event: &ContractEvent) -> &ScMap {
    match &event_body(event).data {
        ScVal::Map(Some(map)) => map,
        other => panic!("event {} data is not a map: {other:?}", event_name(event)),
    }
}

fn data_value<'a>(event: &'a ContractEvent, key: &str) -> &'a ScVal {
    let matches: std::vec::Vec<&ScVal> = data_map(event)
        .0
        .iter()
        .filter(|entry| symbol_name(&entry.key) == key)
        .map(|entry| &entry.val)
        .collect();
    assert_eq!(
        matches.len(),
        1,
        "event {} should carry exactly one `{key}` field",
        event_name(event)
    );
    matches[0]
}

fn assert_sequence(events: &[ContractEvent], expected: &[&str]) {
    let names: std::vec::Vec<&str> = events.iter().map(event_name).collect();
    assert_eq!(names, expected);
}

fn assert_topic_symbol(event: &ContractEvent, index: usize, expected: &str) {
    assert_eq!(symbol_name(topic(event, index)), expected);
}

fn assert_topic_u64(event: &ContractEvent, index: usize, expected: u64) {
    assert_u64(topic(event, index), expected, "topic");
}

fn assert_topic_u32(event: &ContractEvent, index: usize, expected: u32) {
    assert_u32(topic(event, index), expected, "topic");
}

fn assert_topic_address(event: &ContractEvent, index: usize, expected: &Address) {
    assert_address(topic(event, index), expected, "topic");
}

fn assert_data_keys(event: &ContractEvent, expected: &[&str]) {
    let mut actual: std::vec::Vec<std::string::String> = data_map(event)
        .0
        .iter()
        .map(|entry| symbol_name(&entry.key).to_string())
        .collect();
    actual.sort();

    let mut expected: std::vec::Vec<std::string::String> =
        expected.iter().map(|key| key.to_string()).collect();
    expected.sort();

    assert_eq!(
        actual,
        expected,
        "event {} data map keys changed",
        event_name(event)
    );
}

fn assert_data_u64(event: &ContractEvent, key: &str, expected: u64) {
    assert_u64(data_value(event, key), expected, key);
}

fn assert_data_u32(event: &ContractEvent, key: &str, expected: u32) {
    assert_u32(data_value(event, key), expected, key);
}

fn assert_data_i128(event: &ContractEvent, key: &str, expected: i128) {
    assert_i128(data_value(event, key), expected, key);
}

fn assert_data_bool(event: &ContractEvent, key: &str, expected: bool) {
    match data_value(event, key) {
        ScVal::Bool(actual) => assert_eq!(*actual, expected, "field `{key}`"),
        other => panic!("field `{key}` expected bool, got {other:?}"),
    }
}

fn assert_data_address(event: &ContractEvent, key: &str, expected: &Address) {
    assert_address(data_value(event, key), expected, key);
}

fn assert_u64(value: &ScVal, expected: u64, context: &str) {
    match value {
        ScVal::U64(actual) => assert_eq!(*actual, expected, "{context}"),
        other => panic!("{context}: expected u64, got {other:?}"),
    }
}

fn assert_u32(value: &ScVal, expected: u32, context: &str) {
    match value {
        ScVal::U32(actual) => assert_eq!(*actual, expected, "{context}"),
        other => panic!("{context}: expected u32, got {other:?}"),
    }
}

fn assert_i128(value: &ScVal, expected: i128, context: &str) {
    match value {
        ScVal::I128(parts) => {
            let actual = (i128::from(parts.hi) << 64) | i128::from(parts.lo);
            assert_eq!(actual, expected, "{context}");
        }
        other => panic!("{context}: expected i128, got {other:?}"),
    }
}

fn assert_address(value: &ScVal, expected: &Address, context: &str) {
    assert_eq!(value, &ScVal::from(expected), "{context}");
}

fn assert_initialized_event(
    event: &ContractEvent,
    admin: &Address,
    registry: &Address,
    window: u64,
    timestamp: u64,
) {
    assert_eq!(event_name(event), "escrow_initialized");
    assert_eq!(topic_count(event), 2);
    assert_topic_symbol(event, 0, "escrow_initialized");
    assert_topic_address(event, 1, admin);
    assert_data_keys(event, &["registry", "dispute_window", "initialized_at"]);
    assert_data_address(event, "registry", registry);
    assert_data_u64(event, "dispute_window", window);
    assert_data_u64(event, "initialized_at", timestamp);
}

fn assert_created_event(
    event: &ContractEvent,
    f: &Fixture,
    grant_id: u64,
    term_amount: i128,
    terms_total: u32,
) {
    assert_eq!(event_name(event), "grant_created");
    assert_eq!(topic_count(event), 4);
    assert_topic_symbol(event, 0, "grant_created");
    assert_topic_u64(event, 1, grant_id);
    assert_topic_address(event, 2, &f.sponsor);
    assert_topic_address(event, 3, &f.institution);
    assert_data_keys(
        event,
        &[
            "beneficiary",
            "token",
            "term_amount",
            "terms_total",
            "total_funded",
        ],
    );
    assert_data_address(event, "beneficiary", &f.beneficiary);
    assert_data_address(event, "token", &f.token_id);
    assert_data_i128(event, "term_amount", term_amount);
    assert_data_u32(event, "terms_total", terms_total);
    assert_data_i128(event, "total_funded", term_amount * i128::from(terms_total));
}

fn assert_attested_event(
    event: &ContractEvent,
    grant_id: u64,
    term_index: u32,
    institution: &Address,
    attested_at: u64,
    release_after: u64,
) {
    assert_eq!(event_name(event), "term_attested");
    assert_eq!(topic_count(event), 3);
    assert_topic_symbol(event, 0, "term_attested");
    assert_topic_u64(event, 1, grant_id);
    assert_topic_u32(event, 2, term_index);
    assert_data_keys(
        event,
        &[
            "institution",
            "attested_at",
            "release_after",
            "evidence_hash",
        ],
    );
    assert_data_address(event, "institution", institution);
    assert_data_u64(event, "attested_at", attested_at);
    assert_data_u64(event, "release_after", release_after);
}

fn assert_released_event(
    event: &ContractEvent,
    grant_id: u64,
    term_index: u32,
    payout: &Address,
    amount: i128,
) {
    assert_eq!(event_name(event), "term_released");
    assert_eq!(topic_count(event), 3);
    assert_topic_symbol(event, 0, "term_released");
    assert_topic_u64(event, 1, grant_id);
    assert_topic_u32(event, 2, term_index);
    assert_data_keys(event, &["payout", "amount"]);
    assert_data_address(event, "payout", payout);
    assert_data_i128(event, "amount", amount);
}

fn assert_completed_event(event: &ContractEvent, grant_id: u64, terms_total: u32) {
    assert_eq!(event_name(event), "grant_completed");
    assert_eq!(topic_count(event), 2);
    assert_topic_symbol(event, 0, "grant_completed");
    assert_topic_u64(event, 1, grant_id);
    assert_data_keys(event, &["terms_total"]);
    assert_data_u32(event, "terms_total", terms_total);
}

fn assert_disputed_event(
    event: &ContractEvent,
    grant_id: u64,
    term_index: u32,
    sponsor: &Address,
    disputed_at: u64,
) {
    assert_eq!(event_name(event), "term_disputed");
    assert_eq!(topic_count(event), 3);
    assert_topic_symbol(event, 0, "term_disputed");
    assert_topic_u64(event, 1, grant_id);
    assert_topic_u32(event, 2, term_index);
    assert_data_keys(event, &["sponsor", "disputed_at"]);
    assert_data_address(event, "sponsor", sponsor);
    assert_data_u64(event, "disputed_at", disputed_at);
}

fn assert_resolved_event(
    event: &ContractEvent,
    grant_id: u64,
    term_index: u32,
    released: bool,
    amount: i128,
) {
    assert_eq!(event_name(event), "dispute_resolved");
    assert_eq!(topic_count(event), 3);
    assert_topic_symbol(event, 0, "dispute_resolved");
    assert_topic_u64(event, 1, grant_id);
    assert_topic_u32(event, 2, term_index);
    assert_data_keys(event, &["released", "amount"]);
    assert_data_bool(event, "released", released);
    assert_data_i128(event, "amount", amount);
}

fn assert_refunded_event(
    event: &ContractEvent,
    grant_id: u64,
    term_index: u32,
    sponsor: &Address,
    amount: i128,
) {
    assert_eq!(event_name(event), "term_refunded");
    assert_eq!(topic_count(event), 3);
    assert_topic_symbol(event, 0, "term_refunded");
    assert_topic_u64(event, 1, grant_id);
    assert_topic_u32(event, 2, term_index);
    assert_data_keys(event, &["sponsor", "amount"]);
    assert_data_address(event, "sponsor", sponsor);
    assert_data_i128(event, "amount", amount);
}

fn assert_cancelled_event(
    event: &ContractEvent,
    grant_id: u64,
    sponsor: &Address,
    terms_refunded: u32,
    amount_refunded: i128,
) {
    assert_eq!(event_name(event), "grant_cancelled");
    assert_eq!(topic_count(event), 2);
    assert_topic_symbol(event, 0, "grant_cancelled");
    assert_topic_u64(event, 1, grant_id);
    assert_data_keys(event, &["sponsor", "terms_refunded", "amount_refunded"]);
    assert_data_address(event, "sponsor", sponsor);
    assert_data_u32(event, "terms_refunded", terms_refunded);
    assert_data_i128(event, "amount_refunded", amount_refunded);
}

fn assert_no_events(f: &Fixture, context: &str) {
    let emitted = f.events();
    assert!(
        emitted.is_empty(),
        "{context} emitted unexpected events: {:?}",
        emitted.iter().map(event_name).collect::<std::vec::Vec<_>>()
    );
}

fn expect_err<T, E>(
    result: Result<Result<T, E>, Result<EscrowError, soroban_sdk::InvokeError>>,
    expected: EscrowError,
) {
    match result {
        Err(Ok(err)) => assert_eq!(err, expected),
        Err(Err(_)) => panic!("expected a contract error, got a host failure"),
        Ok(_) => panic!("expected an error, but the call succeeded"),
    }
}

#[test]
fn initialize_emits_configuration_event() {
    let env = Env::new_with_config(EnvTestConfig {
        capture_snapshot_at_drop: false,
    });
    env.mock_all_auths();
    env.ledger().with_mut(|l| l.timestamp = 1_234);

    let admin = Address::generate(&env);
    let registry_id = env.register(InstitutionRegistry, ());
    let escrow_id = env.register(TuitionEscrow, ());
    let escrow = TuitionEscrowClient::new(&env, &escrow_id);
    escrow.initialize(&admin, &registry_id, &WINDOW);

    let events = escrow_events(&env, &escrow_id);
    assert_sequence(&events, &["escrow_initialized"]);
    assert_initialized_event(&events[0], &admin, &registry_id, WINDOW, 1_234);
}

#[test]
fn create_grant_emits_grant_created_with_full_schedule() {
    let f = setup();
    assert_eq!(f.escrow.next_grant_id(), 0);
    let grant_id = f.create_grant_with_terms(3);
    assert_eq!(grant_id, 0);

    let events = f.events();
    assert_sequence(&events, &["grant_created"]);
    assert_created_event(&events[0], &f, 0, TERM_AMOUNT, 3);
    let second_id = f.create_grant_with_terms(1);
    assert_eq!(second_id, 1);
    let second_events = f.events();
    assert_sequence(&second_events, &["grant_created"]);
    assert_created_event(&second_events[0], &f, 1, TERM_AMOUNT, 1);
}

#[test]
fn attest_term_emits_term_attested_with_window() {
    let f = setup();
    let grant_id = f.create_grant_with_terms(2);

    f.advance(500);
    let now = f.env.ledger().timestamp();
    f.escrow.attest_term(&grant_id, &0, &None);

    let events = f.events();
    assert_sequence(&events, &["term_attested"]);
    assert_attested_event(&events[0], grant_id, 0, &f.institution, now, now + WINDOW);
}

#[test]
fn release_term_emits_term_released() {
    let f = setup();
    let grant_id = f.create_grant_with_terms(2);

    f.advance(100);
    f.escrow.attest_term(&grant_id, &0, &None);
    f.advance(WINDOW);
    f.escrow.release_term(&grant_id, &0);

    let events = f.events();
    assert_sequence(&events, &["term_released"]);
    assert_released_event(&events[0], grant_id, 0, &f.school_payout, TERM_AMOUNT);
}

#[test]
fn release_of_last_term_emits_completed_before_released() {
    let f = setup();
    let grant_id = f.create_grant_with_terms(1);

    f.advance(100);
    f.escrow.attest_term(&grant_id, &0, &None);
    f.advance(WINDOW);
    f.escrow.release_term(&grant_id, &0);

    let events = f.events();
    assert_sequence(
        &events,
        &[
            "grant_completed",
            "grant_lifecycle_complete",
            "term_released",
        ],
    );
    assert_completed_event(&events[0], grant_id, 1);
    assert_released_event(&events[2], grant_id, 0, &f.school_payout, TERM_AMOUNT);
}

#[test]
fn sweep_emits_released_events_only_for_settled_grants_in_batch_order() {
    let f = setup();
    let first = f.create_grant_with_terms(2);
    let skipped = f.create_grant_with_terms(2);
    let third = f.create_grant_with_terms(2);
    assert_eq!((first, skipped, third), (0, 1, 2));

    f.advance(100);
    f.escrow.attest_term(&first, &0, &None);
    f.escrow.attest_term(&third, &0, &None);
    f.advance(WINDOW);

    let batch = soroban_sdk::Vec::from_array(&f.env, [first, skipped, third]);
    let released = f.escrow.sweep(&batch);
    assert_eq!(released, 2);

    let events = f.events();
    assert_sequence(&events, &["term_released", "term_released"]);
    assert_released_event(&events[0], first, 0, &f.school_payout, TERM_AMOUNT);
    assert_released_event(&events[1], third, 0, &f.school_payout, TERM_AMOUNT);
}

#[test]
fn sweep_of_final_term_emits_grant_completed_before_term_released() {
    let f = setup();
    let grant_id = f.create_grant_with_terms(1);

    f.advance(100);
    f.escrow.attest_term(&grant_id, &0, &None);
    f.advance(WINDOW);

    let batch = soroban_sdk::Vec::from_array(&f.env, [grant_id]);
    let released = f.escrow.sweep(&batch);
    assert_eq!(released, 1);

    let events = f.events();
    assert_sequence(
        &events,
        &[
            "grant_completed",
            "grant_lifecycle_complete",
            "term_released",
        ],
    );
    assert_completed_event(&events[0], grant_id, 1);
    assert_released_event(&events[2], grant_id, 0, &f.school_payout, TERM_AMOUNT);
}

#[test]
fn dispute_term_emits_term_disputed() {
    let f = setup();
    let grant_id = f.create_grant_with_terms(2);

    f.advance(100);
    f.escrow.attest_term(&grant_id, &0, &None);
    f.advance(50);
    let now = f.env.ledger().timestamp();
    f.escrow.dispute_term(&grant_id, &0);

    let events = f.events();
    assert_sequence(&events, &["term_disputed"]);
    assert_disputed_event(&events[0], grant_id, 0, &f.sponsor, now);
}

#[test]
fn resolve_dispute_release_true_emits_dispute_resolved() {
    let f = setup();
    let grant_id = f.create_grant_with_terms(2);

    f.advance(100);
    f.escrow.attest_term(&grant_id, &0, &None);
    f.advance(10);
    f.escrow.dispute_term(&grant_id, &0);
    f.escrow.resolve_dispute(&grant_id, &0, &true);

    let events = f.events();
    assert_sequence(&events, &["dispute_resolved"]);
    assert_resolved_event(&events[0], grant_id, 0, true, TERM_AMOUNT);
}

#[test]
fn resolve_dispute_release_false_emits_refund_then_resolved() {
    let f = setup();
    let grant_id = f.create_grant_with_terms(2);

    f.advance(100);
    f.escrow.attest_term(&grant_id, &0, &None);
    f.advance(10);
    f.escrow.dispute_term(&grant_id, &0);
    f.escrow.resolve_dispute(&grant_id, &0, &false);

    let events = f.events();
    assert_sequence(&events, &["term_refunded", "dispute_resolved"]);
    assert_refunded_event(&events[0], grant_id, 0, &f.sponsor, TERM_AMOUNT);
    assert_resolved_event(&events[1], grant_id, 0, false, TERM_AMOUNT);
}

#[test]
fn resolving_final_disputed_term_emits_grant_completed() {
    let release_won = setup();
    let released_grant = release_won.create_grant_with_terms(1);
    release_won.advance(100);
    release_won.escrow.attest_term(&released_grant, &0, &None);
    release_won.advance(10);
    release_won.escrow.dispute_term(&released_grant, &0);
    release_won
        .escrow
        .resolve_dispute(&released_grant, &0, &true);
    let events = release_won.events();
    assert_sequence(
        &events,
        &[
            "grant_completed",
            "grant_lifecycle_complete",
            "dispute_resolved",
        ],
    );
    assert_completed_event(&events[0], released_grant, 1);
    assert_resolved_event(&events[2], released_grant, 0, true, TERM_AMOUNT);

    let refund_won = setup();
    let refunded_grant = refund_won.create_grant_with_terms(1);
    refund_won.advance(100);
    refund_won.escrow.attest_term(&refunded_grant, &0, &None);
    refund_won.advance(10);
    refund_won.escrow.dispute_term(&refunded_grant, &0);
    refund_won
        .escrow
        .resolve_dispute(&refunded_grant, &0, &false);
    let events = refund_won.events();
    assert_sequence(
        &events,
        &[
            "term_refunded",
            "grant_completed",
            "grant_lifecycle_complete",
            "dispute_resolved",
        ],
    );
    assert_refunded_event(
        &events[0],
        refunded_grant,
        0,
        &refund_won.sponsor,
        TERM_AMOUNT,
    );
    assert_completed_event(&events[1], refunded_grant, 1);
    assert_resolved_event(&events[3], refunded_grant, 0, false, TERM_AMOUNT);
}

#[test]
fn cancel_grant_emits_grant_cancelled_for_unstarted_grant() {
    let f = setup();
    let grant_id = f.create_grant_with_terms(3);
    f.escrow.cancel_grant(&grant_id);

    let events = f.events();
    assert_sequence(&events, &["grant_cancelled", "grant_lifecycle_complete"]);
    assert_cancelled_event(&events[0], grant_id, &f.sponsor, 3, TERM_AMOUNT * 3);
}

#[test]
fn cancel_grant_after_partial_settlement_reports_remaining_terms() {
    let f = setup();
    let grant_id = f.create_grant_with_terms(3);

    f.advance(100);
    f.escrow.attest_term(&grant_id, &0, &None);
    f.advance(WINDOW);
    f.escrow.release_term(&grant_id, &0);
    f.escrow.cancel_grant(&grant_id);

    let events = f.events();
    assert_sequence(&events, &["grant_cancelled", "grant_lifecycle_complete"]);
    assert_cancelled_event(&events[0], grant_id, &f.sponsor, 2, TERM_AMOUNT * 2);
}

#[test]
fn failed_transitions_emit_no_events() {
    let f = setup();
    let grant_id = f.create_grant_with_terms(2);
    expect_err(
        f.escrow.try_initialize(&f.admin, &f.registry_id, &WINDOW),
        EscrowError::AlreadyInitialized,
    );
    assert_no_events(&f, "re-initialize");
    expect_err(
        f.escrow.try_create_grant(
            &f.sponsor,
            &f.beneficiary,
            &f.institution,
            &f.token_id,
            &0,
            &2,
            &None,
        ),
        EscrowError::InvalidAmount,
    );
    assert_no_events(&f, "create_grant with zero amount");
    expect_err(
        f.escrow.try_attest_term(&grant_id, &1, &None),
        EscrowError::OutOfOrderTerm,
    );
    assert_no_events(&f, "out-of-order attestation");
    expect_err(
        f.escrow.try_release_term(&grant_id, &0),
        EscrowError::TermNotAttested,
    );
    assert_no_events(&f, "release of pending term");
    expect_err(
        f.escrow.try_dispute_term(&grant_id, &0),
        EscrowError::TermNotAttested,
    );
    assert_no_events(&f, "dispute of pending term");
    expect_err(
        f.escrow.try_resolve_dispute(&grant_id, &0, &true),
        EscrowError::TermNotDisputed,
    );
    assert_no_events(&f, "resolve of pending term");

    f.advance(100);
    f.escrow.attest_term(&grant_id, &0, &None);
    expect_err(
        f.escrow.try_release_term(&grant_id, &0),
        EscrowError::DisputeWindowOpen,
    );
    assert_no_events(&f, "release before window close");
    expect_err(
        f.escrow.try_cancel_grant(&grant_id),
        EscrowError::SettlementInFlight,
    );
    assert_no_events(&f, "cancel with open attestation");
    expect_err(
        f.escrow.try_dispute_term(&grant_id, &1),
        EscrowError::TermNotAttested,
    );
    assert_no_events(&f, "dispute of future term");

    f.advance(WINDOW);
    expect_err(
        f.escrow.try_dispute_term(&grant_id, &0),
        EscrowError::DisputeWindowClosed,
    );
    assert_no_events(&f, "dispute after window close");
}
