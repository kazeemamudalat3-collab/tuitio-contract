#![cfg(test)]

use super::*;
use soroban_sdk::testutils::Ledger as _;
use soroban_sdk::{
    testutils::Address as _, testutils::Events as _, testutils::MockAuth,
    testutils::MockAuthInvoke, xdr, Env, Event, FromVal, IntoVal, String, Vec,
};

fn setup() -> (Env, InstitutionRegistryClient<'static>, Address) {
    let env = Env::default();
    env.mock_all_auths();
    let admin = Address::generate(&env);
    let id = env.register(InstitutionRegistry, ());
    let client = InstitutionRegistryClient::new(&env, &id);
    client.initialize(&admin);
    (env, client, admin)
}

/// Registers a fresh institution and returns its address.
fn register_named(
    env: &Env,
    client: &InstitutionRegistryClient,
    name: &str,
    country: &str,
) -> Address {
    let school = Address::generate(env);
    let payout = Address::generate(env);
    client.register(
        &school,
        &payout,
        &String::from_str(env, name),
        &String::from_str(env, country),
    );
    school
}

fn register_school(env: &Env, client: &InstitutionRegistryClient) -> (Address, Address) {
    let school = Address::generate(env);
    let payout = Address::generate(env);
    client.register(
        &school,
        &payout,
        &String::from_str(env, "Kigali Technical College"),
        &String::from_str(env, "RW"),
    );
    (school, payout)
}

#[test]
fn initialize_sets_admin_and_zero_count() {
    let (_env, client, admin) = setup();
    assert_eq!(client.admin(), admin);
    assert_eq!(client.count(), 0);
}

#[test]
fn initialize_is_single_shot() {
    let (env, client, _admin) = setup();
    let other = Address::generate(&env);
    let err = client.try_initialize(&other).err().unwrap().unwrap();
    assert_eq!(err, RegistryError::AlreadyInitialized);
}

#[test]
fn register_creates_pending_record() {
    let (env, client, _admin) = setup();
    let (school, payout) = register_school(&env, &client);

    let record = client.get_institution(&school);
    assert_eq!(record.status, InstitutionStatus::Pending);
    assert_eq!(record.payout, payout);
    assert_eq!(record.admin, school);
    assert_eq!(client.count(), 1);
    // Pending institutions must not be payable.
    assert!(!client.is_verified(&school));
}

#[test]
fn register_rejects_duplicate_address() {
    let (env, client, _admin) = setup();
    let (school, payout) = register_school(&env, &client);
    let err = client
        .try_register(
            &school,
            &payout,
            &String::from_str(&env, "Second Attempt"),
            &String::from_str(&env, "RW"),
        )
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, RegistryError::InstitutionExists);
}

#[test]
fn re_register_cannot_reset_a_verified_institution() {
    let (env, client, _admin) = setup();
    let (school, payout) = register_school(&env, &client);
    client.verify(&school);
    let verified = client.get_institution(&school);

    let err = client
        .try_register(
            &school,
            &Address::generate(&env),
            &String::from_str(&env, "Attempted Takeover"),
            &String::from_str(&env, "NG"),
        )
        .err()
        .unwrap()
        .unwrap();

    assert_eq!(err, RegistryError::InstitutionExists);
    let after = client.get_institution(&school);
    assert_eq!(after.status, InstitutionStatus::Verified);
    assert_eq!(after.payout, payout);
    assert_eq!(after.name, verified.name);
    assert_eq!(after.registered_at, verified.registered_at);
    assert_eq!(client.count(), 1);
}

#[test]
fn re_register_cannot_reset_a_suspended_institution() {
    let (env, client, _admin) = setup();
    let (school, payout) = register_school(&env, &client);
    client.verify(&school);
    client.suspend(&school);
    let suspended = client.get_institution(&school);

    let err = client
        .try_register(
            &school,
            &Address::generate(&env),
            &String::from_str(&env, "Attempted Takeover"),
            &String::from_str(&env, "NG"),
        )
        .err()
        .unwrap()
        .unwrap();

    assert_eq!(err, RegistryError::InstitutionExists);
    let after = client.get_institution(&school);
    assert_eq!(after.status, InstitutionStatus::Suspended);
    assert_eq!(after.payout, payout);
    assert_eq!(after.name, suspended.name);
    assert_eq!(after.registered_at, suspended.registered_at);
    assert_eq!(client.count(), 1);
}

#[test]
fn register_rejects_bad_metadata() {
    let (env, client, _admin) = setup();
    let school = Address::generate(&env);
    let payout = Address::generate(&env);

    // Empty name.
    let err = client
        .try_register(
            &school,
            &payout,
            &String::from_str(&env, ""),
            &String::from_str(&env, "RW"),
        )
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, RegistryError::InvalidMetadata);

    // Country code that is not ISO alpha-2.
    let err = client
        .try_register(
            &school,
            &payout,
            &String::from_str(&env, "Valid Name"),
            &String::from_str(&env, "RWA"),
        )
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, RegistryError::InvalidMetadata);
}

#[test]
fn verify_makes_institution_payable() {
    let (env, client, _admin) = setup();
    let (school, payout) = register_school(&env, &client);

    client.verify(&school);

    assert!(client.is_verified(&school));
    assert_eq!(client.payout_of(&school), payout);
    assert_eq!(
        client.get_institution(&school).status,
        InstitutionStatus::Verified
    );
}

#[test]
fn verify_rejects_already_verified() {
    let (env, client, _admin) = setup();
    let (school, _payout) = register_school(&env, &client);
    client.verify(&school);
    let err = client.try_verify(&school).err().unwrap().unwrap();
    assert_eq!(err, RegistryError::InvalidStatus);
}

#[test]
fn verify_rejects_unknown_institution() {
    let (env, client, _admin) = setup();
    let ghost = Address::generate(&env);
    let err = client.try_verify(&ghost).err().unwrap().unwrap();
    assert_eq!(err, RegistryError::InstitutionNotFound);
}

#[test]
fn suspend_blocks_payout_lookup() {
    let (env, client, _admin) = setup();
    let (school, _payout) = register_school(&env, &client);
    client.verify(&school);

    client.suspend(&school);

    // Suspension has a 24-hour (86400s) grace period.
    assert!(
        client.is_verified(&school),
        "should be active during appeal window"
    );

    // After 24 hours, it is fully suspended.
    let mut info = env.ledger().get();
    info.timestamp += 86401;
    env.ledger().set(info);

    assert!(!client.is_verified(&school));
    let err = client.try_payout_of(&school).err().unwrap().unwrap();
    assert_eq!(err, RegistryError::InvalidStatus);
}

#[test]
fn suspend_requires_verified_state() {
    let (env, client, _admin) = setup();
    let (school, _payout) = register_school(&env, &client);
    // Still Pending, never verified.
    let err = client.try_suspend(&school).err().unwrap().unwrap();
    assert_eq!(err, RegistryError::InvalidStatus);
}

#[test]
fn suspended_institution_can_be_reinstated() {
    let (env, client, _admin) = setup();
    let (school, _payout) = register_school(&env, &client);
    client.verify(&school);
    client.suspend(&school);

    client.verify(&school);

    assert!(client.is_verified(&school));
}

#[test]
fn update_payout_rotates_address() {
    let (env, client, _admin) = setup();
    let (school, _payout) = register_school(&env, &client);
    client.verify(&school);
    let new_payout = Address::generate(&env);

    client.update_payout(&school, &new_payout);

    assert_eq!(client.payout_of(&school), new_payout);
}

// ----- payout rotation and custody events -----------------------------------

fn assert_payout_updated_event(
    env: &Env,
    contract_id: &Address,
    institution: &Address,
    old_payout: &Address,
    new_payout: &Address,
) {
    let events = env.events().all().filter_by_contract(contract_id);
    assert_eq!(
        events.events().len(),
        1,
        "expected exactly one payout_updated event"
    );

    let emitted = &events.events()[0];
    let expected = events::PayoutUpdated {
        institution: institution.clone(),
        old_payout: old_payout.clone(),
        new_payout: new_payout.clone(),
    }
    .to_xdr(env, contract_id);
    assert_eq!(emitted, &expected);

    // Also pin the raw XDR event schema consumed by the off-chain indexer
    // (`payout_updated` topic, indexed `institution`, and `old_payout` /
    // `new_payout` data map entries) so any wire-format drift fails here.
    let xdr::ContractEventBody::V0(body) = &emitted.body;
    assert_eq!(body.topics.len(), 2);
    assert_eq!(
        body.topics[0],
        xdr::ScVal::Symbol("payout_updated".try_into().unwrap())
    );
    assert_eq!(
        body.topics[1],
        xdr::ScVal::from_val(env, &institution.to_val())
    );

    let xdr::ScVal::Map(Some(entries)) = &body.data else {
        panic!("expected payout_updated data to be a non-empty ScMap");
    };
    assert_eq!(entries.len(), 2);

    let find_field = |name: &str| -> &xdr::ScVal {
        let key = xdr::ScVal::Symbol(name.try_into().unwrap());
        &entries
            .iter()
            .find(|entry| entry.key == key)
            .unwrap_or_else(|| panic!("missing `{name}` field in payout_updated event"))
            .val
    };
    assert_eq!(
        find_field("old_payout"),
        &xdr::ScVal::from_val(env, &old_payout.to_val())
    );
    assert_eq!(
        find_field("new_payout"),
        &xdr::ScVal::from_val(env, &new_payout.to_val())
    );
}

#[test]
fn update_payout_emits_event_with_old_and_new_addresses() {
    let (env, client, _admin) = setup();
    let (school, old_payout) = register_school(&env, &client);
    client.verify(&school);
    let new_payout = Address::generate(&env);

    client.update_payout(&school, &new_payout);

    assert_payout_updated_event(&env, &client.address, &school, &old_payout, &new_payout);
    assert_eq!(client.payout_of(&school), new_payout);
}

#[test]
fn update_payout_tracks_consecutive_rotations() {
    let (env, client, _admin) = setup();
    let (school, first_payout) = register_school(&env, &client);
    client.verify(&school);
    let second_payout = Address::generate(&env);
    let third_payout = Address::generate(&env);

    client.update_payout(&school, &second_payout);
    assert_payout_updated_event(
        &env,
        &client.address,
        &school,
        &first_payout,
        &second_payout,
    );

    client.update_payout(&school, &third_payout);
    assert_payout_updated_event(
        &env,
        &client.address,
        &school,
        &second_payout,
        &third_payout,
    );
    assert_eq!(client.payout_of(&school), third_payout);
}

#[test]
fn update_payout_emits_no_event_when_address_is_unchanged() {
    let (env, client, _admin) = setup();
    let (school, payout) = register_school(&env, &client);
    client.verify(&school);

    client.update_payout(&school, &payout);

    assert_eq!(
        env.events().all().events().len(),
        0,
        "unchanged payout rotation must not emit a custody-change event"
    );
    assert_eq!(client.payout_of(&school), payout);
}

#[test]
fn update_payout_works_and_emits_event_for_pending_institution() {
    let (env, client, _admin) = setup();
    let (school, old_payout) = register_school(&env, &client);
    let new_payout = Address::generate(&env);

    client.update_payout(&school, &new_payout);

    assert_payout_updated_event(&env, &client.address, &school, &old_payout, &new_payout);
    assert_eq!(client.get_institution(&school).payout, new_payout);
}

#[test]
fn update_payout_rejects_unknown_institution_and_emits_no_event() {
    let (env, client, _admin) = setup();
    let ghost = Address::generate(&env);
    let new_payout = Address::generate(&env);

    let err = client
        .try_update_payout(&ghost, &new_payout)
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, RegistryError::InstitutionNotFound);
    assert_eq!(env.events().all().events().len(), 0);
}

#[test]
fn update_payout_requires_institution_admin_auth() {
    let env = Env::default();
    env.mock_all_auths();
    let registry_admin = Address::generate(&env);
    let id = env.register(InstitutionRegistry, ());
    let client = InstitutionRegistryClient::new(&env, &id);
    client.initialize(&registry_admin);
    let (school, original_payout) = register_school(&env, &client);
    client.verify(&school);
    let new_payout = Address::generate(&env);

    // Neither an unrelated address nor the registry admin may rotate a school's
    // payout address — only the institution's own admin can, even for a no-op.
    let intruder = Address::generate(&env);
    for unauthorized in [&intruder, &registry_admin] {
        for candidate in [&new_payout, &original_payout] {
            env.mock_auths(&[MockAuth {
                address: unauthorized,
                invoke: &MockAuthInvoke {
                    contract: &id,
                    fn_name: "update_payout",
                    args: (school.clone(), candidate.clone()).into_val(&env),
                    sub_invokes: &[],
                },
            }]);
            assert!(client.try_update_payout(&school, candidate).is_err());
            assert_eq!(env.events().all().events().len(), 0);
        }
    }

    assert_eq!(client.payout_of(&school), original_payout);
}

#[test]
fn is_verified_is_false_for_unknown_address() {
    let (env, client, _admin) = setup();
    let ghost = Address::generate(&env);
    assert!(!client.is_verified(&ghost));
}

// ----- dispute contact metadata ---------------------------------------------

#[test]
fn register_defaults_contact_metadata_to_none() {
    let (env, client, _admin) = setup();
    let (school, _payout) = register_school(&env, &client);

    let record = client.get_institution(&school);
    assert_eq!(record.contact_hash, None);
    assert_eq!(record.contact_channel, None);
}

#[test]
fn institution_can_set_and_clear_contact_metadata() {
    let (env, client, _admin) = setup();
    let (school, _payout) = register_school(&env, &client);
    let hash = String::from_str(
        &env,
        "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
    );
    let channel = String::from_str(&env, "disputes@school.example");

    client.update_contact(&school, &Some(hash.clone()), &Some(channel.clone()));

    let record = client.get_institution(&school);
    assert_eq!(record.contact_hash, Some(hash));
    assert_eq!(record.contact_channel, Some(channel));

    client.update_contact(&school, &None, &None);

    let cleared = client.get_institution(&school);
    assert_eq!(cleared.contact_hash, None);
    assert_eq!(cleared.contact_channel, None);
}

#[test]
fn update_contact_rejects_empty_metadata() {
    let (env, client, _admin) = setup();
    let (school, _payout) = register_school(&env, &client);
    let empty = String::from_str(&env, "");

    let err = client
        .try_update_contact(&school, &Some(empty), &None)
        .err()
        .unwrap()
        .unwrap();
    assert_eq!(err, RegistryError::InvalidMetadata);
}

#[test]
fn update_contact_requires_the_institution_admin() {
    let (env, client, _admin) = setup();
    let (school, _payout) = register_school(&env, &client);
    env.set_auths(&[]);

    assert!(client.try_update_contact(&school, &None, &None).is_err());
}

// ----- two-step administration handover -------------------------------------

#[test]
fn proposing_an_admin_does_not_move_the_role() {
    let (env, client, admin) = setup();
    let incoming = Address::generate(&env);

    client.propose_admin(&incoming);

    assert_eq!(client.admin(), admin);
    assert_eq!(client.pending_admin(), Some(incoming));
}

#[test]
fn the_outgoing_admin_keeps_its_powers_until_acceptance() {
    let (env, client, _admin) = setup();
    let (school, _payout) = register_school(&env, &client);
    let incoming = Address::generate(&env);

    client.propose_admin(&incoming);

    // Still the admin, so verification must still work.
    client.verify(&school);
    assert!(client.is_verified(&school));
}

#[test]
fn accepting_transfers_control() {
    let (env, client, _admin) = setup();
    let incoming = Address::generate(&env);
    client.propose_admin(&incoming);

    client.accept_admin();

    assert_eq!(client.admin(), incoming);
    assert_eq!(client.pending_admin(), None);
}

#[test]
fn an_address_that_was_not_proposed_cannot_accept() {
    let env = Env::default();
    env.mock_all_auths();
    let admin = Address::generate(&env);
    let id = env.register(InstitutionRegistry, ());
    let client = InstitutionRegistryClient::new(&env, &id);
    client.initialize(&admin);
    let incoming = Address::generate(&env);
    client.propose_admin(&incoming);

    // Authorise an unrelated address and nobody else. `accept_admin` requires
    // the proposed address, so the handover must not complete.
    let intruder = Address::generate(&env);
    env.mock_auths(&[MockAuth {
        address: &intruder,
        invoke: &MockAuthInvoke {
            contract: &id,
            fn_name: "accept_admin",
            args: Vec::new(&env),
            sub_invokes: &[],
        },
    }]);

    assert!(client.try_accept_admin().is_err());
    assert_eq!(client.admin(), admin);
    assert_eq!(client.pending_admin(), Some(incoming));
}

#[test]
fn accepting_without_a_proposal_is_rejected() {
    let (_env, client, _admin) = setup();
    let err = client.try_accept_admin().err().unwrap().unwrap();
    assert_eq!(err, RegistryError::NoPendingAdmin);
}

#[test]
fn proposing_again_overwrites_the_pending_admin() {
    let (env, client, _admin) = setup();
    let first = Address::generate(&env);
    let second = Address::generate(&env);

    client.propose_admin(&first);
    client.propose_admin(&second);
    client.accept_admin();

    assert_eq!(client.admin(), second);
}

#[test]
fn the_admin_can_cancel_a_pending_handover() {
    let (env, client, admin) = setup();
    let incoming = Address::generate(&env);
    client.propose_admin(&incoming);

    client.cancel_admin_proposal();

    assert_eq!(client.pending_admin(), None);
    assert_eq!(client.admin(), admin);
    let err = client.try_accept_admin().err().unwrap().unwrap();
    assert_eq!(err, RegistryError::NoPendingAdmin);
}

#[test]
fn cancelling_without_a_proposal_is_rejected() {
    let (_env, client, _admin) = setup();
    let err = client.try_cancel_admin_proposal().err().unwrap().unwrap();
    assert_eq!(err, RegistryError::NoPendingAdmin);
}

#[test]
fn count_tracks_registrations() {
    let (env, client, _admin) = setup();
    register_school(&env, &client);
    register_school(&env, &client);
    register_school(&env, &client);
    assert_eq!(client.count(), 3);
}

// ----- headline stats -------------------------------------------------------

#[test]
fn stats_start_at_zero() {
    let (_env, client, _admin) = setup();
    let stats = client.stats();
    assert_eq!(stats.total_count, 0);
    assert_eq!(stats.verified_count, 0);
}

#[test]
fn stats_count_pending_separately_from_verified() {
    let (env, client, _admin) = setup();
    let pending = register_named(&env, &client, "Pending College", "RW");
    let verified = register_named(&env, &client, "Verified Institute", "NG");
    client.verify(&verified);

    let stats = client.stats();
    assert_eq!(stats.total_count, 2);
    assert_eq!(stats.verified_count, 1);
    assert!(!client.is_verified(&pending));
}

#[test]
fn stats_decrement_when_verified_institution_is_suspended() {
    let (env, client, _admin) = setup();
    let (school, _payout) = register_school(&env, &client);
    client.verify(&school);
    assert_eq!(client.stats().verified_count, 1);

    client.suspend(&school);
    let suspended = client.stats();
    assert_eq!(suspended.total_count, 1);
    assert_eq!(suspended.verified_count, 0);

    // Reinstating the same institution increments the counter again without
    // changing the total.
    client.verify(&school);
    let reinstated = client.stats();
    assert_eq!(reinstated.total_count, 1);
    assert_eq!(reinstated.verified_count, 1);
}

#[test]
fn stats_ignore_rejected_verify_calls() {
    let (env, client, _admin) = setup();
    let (school, _payout) = register_school(&env, &client);
    client.verify(&school);

    let err = client.try_verify(&school).err().unwrap().unwrap();
    assert_eq!(err, RegistryError::InvalidStatus);
    assert_eq!(client.stats().verified_count, 1);
}

#[test]
fn stats_agree_with_count_and_verified_flags() {
    let (env, client, _admin) = setup();
    let first = register_named(&env, &client, "First", "RW");
    let second = register_named(&env, &client, "Second", "RW");
    let third = register_named(&env, &client, "Third", "RW");
    let fourth = register_named(&env, &client, "Fourth", "RW");
    client.verify(&first);
    client.verify(&second);
    client.verify(&third);
    client.suspend(&second);
    client.verify(&second);
    client.suspend(&first);

    let stats = client.stats();
    assert_eq!(stats.total_count, client.count());
    assert_eq!(stats.total_count, 4);
    assert_eq!(stats.verified_count, 2);

    // Suspension carries a 24-hour appeal window during which is_verified
    // still reports true, so step past it before comparing the flags with the
    // counters. verified_count drops at suspension time, which is what makes
    // the counter and the flag disagree until the window closes.
    let mut info = env.ledger().get();
    info.timestamp += 86401;
    env.ledger().set(info);

    assert!(!client.is_verified(&first));
    assert!(client.is_verified(&second));
    assert!(client.is_verified(&third));
    assert!(!client.is_verified(&fourth));
}

// ----- paginated listing ----------------------------------------------------

#[test]
fn list_returns_registration_order() {
    let (env, client, _admin) = setup();
    let first = register_named(&env, &client, "First College", "RW");
    let second = register_named(&env, &client, "Second Institute", "NG");
    let third = register_named(&env, &client, "Third Academy", "KE");

    let page = client.list(&0, &10);
    assert_eq!(page.len(), 3);
    assert_eq!(page.get(0).unwrap(), first);
    assert_eq!(page.get(1).unwrap(), second);
    assert_eq!(page.get(2).unwrap(), third);
}

#[test]
fn list_pages_through_the_registry() {
    let (env, client, _admin) = setup();
    let a = register_named(&env, &client, "A", "RW");
    let b = register_named(&env, &client, "B", "RW");
    let c = register_named(&env, &client, "C", "RW");

    let first = client.list(&0, &2);
    assert_eq!(first.len(), 2);
    assert_eq!(first.get(0).unwrap(), a);
    assert_eq!(first.get(1).unwrap(), b);

    let second = client.list(&2, &2);
    assert_eq!(second.len(), 1, "last page is short");
    assert_eq!(second.get(0).unwrap(), c);
}

#[test]
fn list_past_the_end_is_empty_not_an_error() {
    let (env, client, _admin) = setup();
    register_named(&env, &client, "Only", "RW");
    assert_eq!(client.list(&1, &10).len(), 0);
    assert_eq!(client.list(&99, &10).len(), 0);
}

#[test]
fn list_on_an_empty_registry_is_empty() {
    let (_env, client, _admin) = setup();
    assert_eq!(client.list(&0, &10).len(), 0);
}

#[test]
fn list_rejects_a_zero_limit() {
    let (env, client, _admin) = setup();
    register_named(&env, &client, "Only", "RW");
    assert_eq!(client.list(&0, &0).len(), 0);
}

#[test]
fn list_clamps_an_oversized_limit() {
    let (env, client, _admin) = setup();
    register_named(&env, &client, "A", "RW");
    register_named(&env, &client, "B", "RW");

    // Asking for more than MAX_PAGE must not error; it returns what exists.
    let page = client.list(&0, &(MAX_PAGE + 5_000));
    assert_eq!(page.len(), 2);
}

#[test]
fn list_includes_unverified_and_suspended_institutions() {
    let (env, client, _admin) = setup();
    let pending = register_named(&env, &client, "Pending School", "RW");
    let verified = register_named(&env, &client, "Verified School", "RW");
    client.verify(&verified);
    let suspended = register_named(&env, &client, "Suspended School", "RW");
    client.verify(&suspended);
    client.suspend(&suspended);

    // list is an index of the registry, not a filter on status; callers decide
    // what to do with each record.
    let page = client.list(&0, &10);
    assert_eq!(page.len(), 3);
    assert_eq!(page.get(0).unwrap(), pending);
    assert_eq!(page.get(1).unwrap(), verified);
    assert_eq!(page.get(2).unwrap(), suspended);
}

#[test]
fn list_agrees_with_count() {
    let (env, client, _admin) = setup();
    for _ in 0..5 {
        register_named(&env, &client, "School", "RW");
    }
    assert_eq!(client.count(), 5);
    assert_eq!(client.list(&0, &100).len(), client.count());
}

#[test]
fn initialize_emits_a_genesis_event() {
    let env = Env::default();
    env.mock_all_auths();
    let admin = Address::generate(&env);
    let id = env.register(InstitutionRegistry, ());
    let client = InstitutionRegistryClient::new(&env, &id);

    client.initialize(&admin);

    // The registry's configuration must be recoverable from the event log
    // alone, so an indexer never has to be told the admin out of band.
    assert_eq!(
        env.events().all().events().len(),
        1,
        "initialize should publish exactly one genesis event"
    );
}

fn events_from(env: &Env, contract_id: &Address) -> usize {
    env.events()
        .all()
        .filter_by_contract(contract_id)
        .events()
        .len()
}

#[test]
fn full_state_machine_walk_emits_one_event_per_transition() {
    let env = Env::default();
    env.mock_all_auths();
    let admin = Address::generate(&env);
    let id = env.register(InstitutionRegistry, ());
    let client = InstitutionRegistryClient::new(&env, &id);
    client.initialize(&admin);
    assert_eq!(events_from(&env, &id), 1);

    let school = Address::generate(&env);
    let payout = Address::generate(&env);
    client.register(
        &school,
        &payout,
        &String::from_str(&env, "State Machine College"),
        &String::from_str(&env, "RW"),
    );

    assert_eq!(events_from(&env, &id), 1);
    assert_eq!(
        client.get_institution(&school).status,
        InstitutionStatus::Pending
    );
    assert!(!client.is_verified(&school));
    assert_eq!(
        client.try_payout_of(&school).err().unwrap().unwrap(),
        RegistryError::InvalidStatus
    );

    client.verify(&school);
    assert_eq!(events_from(&env, &id), 1);
    assert_eq!(
        client.get_institution(&school).status,
        InstitutionStatus::Verified
    );
    assert!(client.is_verified(&school));
    assert_eq!(client.payout_of(&school), payout);

    client.suspend(&school);
    assert_eq!(events_from(&env, &id), 1);
    assert_eq!(
        client.get_institution(&school).status,
        InstitutionStatus::Suspended
    );
    // Stays true until the appeal window closes; payouts are blocked at once.
    assert!(client.is_verified(&school));
    assert_eq!(
        client.try_payout_of(&school).err().unwrap().unwrap(),
        RegistryError::InvalidStatus
    );

    client.verify(&school);
    assert_eq!(events_from(&env, &id), 1);
    assert_eq!(
        client.get_institution(&school).status,
        InstitutionStatus::Verified
    );
    assert!(client.is_verified(&school));
    assert_eq!(client.payout_of(&school), payout);
}

#[test]
fn invalid_transitions_leave_state_untouched_and_emit_nothing() {
    let env = Env::default();
    env.mock_all_auths();
    let admin = Address::generate(&env);
    let id = env.register(InstitutionRegistry, ());
    let client = InstitutionRegistryClient::new(&env, &id);
    client.initialize(&admin);
    let (school, payout) = register_school(&env, &client);
    let pending = client.get_institution(&school);

    // Pending -> Suspended is not a legal transition.
    assert_eq!(
        client.try_suspend(&school).err().unwrap().unwrap(),
        RegistryError::InvalidStatus
    );
    assert_eq!(events_from(&env, &id), 0);
    assert_eq!(
        client.get_institution(&school).status,
        InstitutionStatus::Pending
    );

    client.verify(&school);
    assert_eq!(events_from(&env, &id), 1);
    let verified = client.get_institution(&school);

    // Verified -> Verified is rejected and leaves the record unchanged.
    assert_eq!(
        client.try_verify(&school).err().unwrap().unwrap(),
        RegistryError::InvalidStatus
    );
    assert_eq!(events_from(&env, &id), 0);
    assert_eq!(client.get_institution(&school).status, verified.status);

    client.suspend(&school);
    assert_eq!(events_from(&env, &id), 1);

    // Suspended -> Suspended is rejected.
    assert_eq!(
        client.try_suspend(&school).err().unwrap().unwrap(),
        RegistryError::InvalidStatus
    );
    assert_eq!(events_from(&env, &id), 0);
    assert_eq!(
        client.get_institution(&school).status,
        InstitutionStatus::Suspended
    );

    // Re-verification restores payable status without losing the record.
    client.verify(&school);
    assert_eq!(events_from(&env, &id), 1);
    let restored = client.get_institution(&school);
    assert_eq!(restored.status, InstitutionStatus::Verified);
    assert_eq!(restored.admin, school);
    assert_eq!(restored.payout, payout);
    assert_eq!(restored.registered_at, pending.registered_at);
    assert_eq!(pending.status, InstitutionStatus::Pending);
}
