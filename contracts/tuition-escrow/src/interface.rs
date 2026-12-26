use soroban_sdk::{Address, Env};

pub trait TuitionEscrowInterface {
    fn initialize(env: Env, admin: Address, registry: Address, dispute_window: u64);
    fn create_grant(
        env: Env,
        sponsor: Address,
        beneficiary: Address,
        institution: Address,
        token: Address,
        term_amount: i128,
        terms_total: u32,
    ) -> u64;
    fn attest_term(env: Env, grant_id: u64, term_index: u32);
    fn release_term(env: Env, grant_id: u64, term_index: u32);
    fn dispute_term(env: Env, grant_id: u64, term_index: u32);
    fn resolve_dispute(env: Env, grant_id: u64, term_index: u32, refund_fraction: u32);
    fn cancel_grant(env: Env, grant_id: u64);
}
