//! Typed contract events consumed by the `tuitio-backend` indexer.
//!
//! Topic names and field order are a public interface. Changing them breaks
//! downstream consumers and requires an indexer migration.

use crate::types::GrantStatus;
use soroban_sdk::{contractevent, Address, String};

/// A sponsor created and fully funded a grant.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GrantCreated {
    #[topic]
    pub grant_id: u64,
    #[topic]
    pub sponsor: Address,
    #[topic]
    pub institution: Address,
    pub beneficiary: Address,
    pub token: Address,
    pub term_amount: i128,
    pub terms_total: u32,
    pub total_funded: i128,
}

/// An institution attested that a term was completed. Starts the dispute window.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TermAttested {
    #[topic]
    pub grant_id: u64,
    #[topic]
    pub term_index: u32,
    pub institution: Address,
    pub attested_at: u64,
    pub release_after: u64,
    /// Optional off-chain proof hash submitted alongside the attestation.
    pub evidence_hash: Option<String>,
}

/// Term funds moved to the institution's payout address.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TermReleased {
    #[topic]
    pub grant_id: u64,
    #[topic]
    pub term_index: u32,
    pub payout: Address,
    pub amount: i128,
}

/// Sponsor objected to an attestation inside the dispute window.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TermDisputed {
    #[topic]
    pub grant_id: u64,
    #[topic]
    pub term_index: u32,
    pub sponsor: Address,
    pub disputed_at: u64,
}

/// Admin resolved a disputed term.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DisputeResolved {
    #[topic]
    pub grant_id: u64,
    #[topic]
    pub term_index: u32,
    /// True when funds went to the institution, false when refunded to sponsor.
    pub released: bool,
    pub amount: i128,
}

/// Term funds returned to the sponsor.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TermRefunded {
    #[topic]
    pub grant_id: u64,
    #[topic]
    pub term_index: u32,
    pub sponsor: Address,
    pub amount: i128,
}

/// Sponsor cancelled a grant; unsettled terms were refunded in one transfer.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GrantCancelled {
    #[topic]
    pub grant_id: u64,
    pub sponsor: Address,
    pub terms_refunded: u32,
    pub amount_refunded: i128,
}

/// Every term of a grant has settled.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GrantCompleted {
    #[topic]
    pub grant_id: u64,
    pub terms_total: u32,
}

/// The grant reached a terminal state, either fully settled or cancelled.
///
/// This is the single summary event an indexer can use to detect a finished
/// grant without scanning every term. `status` is `Completed` (1) when every
/// term settled or `Cancelled` (2) when the sponsor withdrew the remainder.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GrantLifecycleComplete {
    #[topic]
    pub grant_id: u64,
    pub status: GrantStatus,
    pub total_released: i128,
    pub total_refunded: i128,
    pub total_disputed: i128,
}

/// A completed or cancelled grant record was removed from persistent storage.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GrantPruned {
    #[topic]
    pub grant_id: u64,
}

/// The escrow was configured. Records the registry it trusts and the dispute
/// window it enforces, so both are auditable from the event log alone.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EscrowInitialized {
    #[topic]
    pub admin: Address,
    pub registry: Address,
    pub dispute_window: u64,
    pub initialized_at: u64,
}

/// Part of an attested term was paid; the rest stays locked.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TermPartiallyReleased {
    #[topic]
    pub grant_id: u64,
    #[topic]
    pub term_index: u32,
    pub payout: Address,
    pub amount: i128,
}
