use soroban_sdk::{contracttype, Address, String};

/// Lifecycle of a whole grant.
#[contracttype]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum GrantStatus {
    /// Terms remain to be settled.
    Active = 0,
    /// Every term was released or refunded.
    Completed = 1,
    /// The sponsor withdrew before all terms settled; remainder refunded.
    Cancelled = 2,
}

/// Lifecycle of a single term within a grant.
///
/// Terms settle strictly in order. A term moves
/// `Pending -> Attested -> Released`, or diverts through
/// `Disputed -> Released | Refunded` when the sponsor objects.
#[contracttype]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum TermStatus {
    /// Awaiting the institution's attestation.
    Pending = 0,
    /// Institution attested; the sponsor's dispute window is running.
    Attested = 1,
    /// Sponsor objected inside the window; awaiting admin resolution.
    Disputed = 2,
    /// Funds transferred to the institution's payout address.
    Released = 3,
    /// Funds returned to the sponsor.
    Refunded = 4,
}

/// Protocol configuration, set once at initialization.
#[contracttype]
#[derive(Clone, Debug)]
pub struct Config {
    /// Resolves disputes. Intentionally a distinct role from the registry admin.
    pub admin: Address,
    /// `institution-registry` contract consulted for payee legitimacy.
    pub registry: Address,
    /// Default seconds a sponsor has to dispute after an attestation, used when
    /// a grant does not specify a custom window.
    pub dispute_window: u64,
    /// Maximum number of grants processed by a single batched call.
    pub max_batch_size: u32,
}

/// A sponsor's commitment to fund one student at one institution.
///
/// The full amount (`term_amount * terms_total`) is transferred into the
/// contract at creation, so a grant is always fully collateralised. The
/// beneficiary never has a claim on the principal — only the institution's
/// registered payout address can receive it.
#[contracttype]
#[derive(Clone, Debug)]
pub struct Grant {
    pub sponsor: Address,
    /// The student. Recorded for attribution and off-chain display only;
    /// this address can never receive escrowed funds.
    pub beneficiary: Address,
    /// Institution address as registered in `institution-registry`.
    pub institution: Address,
    /// SEP-41 token held in escrow, normally USDC.
    pub token: Address,
    /// Amount released per term, in the token's smallest unit.
    pub term_amount: i128,
    pub terms_total: u32,
    /// Index of the next term to settle. Equals `terms_total` when done.
    pub next_term: u32,
    pub status: GrantStatus,
    pub created_at: u64,
    /// Cumulative amount paid to the institution across settled terms.
    pub total_released: i128,
    /// Cumulative amount returned to the sponsor, including cancellation refunds.
    pub total_refunded: i128,
    /// Cumulative amount of terms that entered dispute.
    pub total_disputed: i128,
    /// Effective seconds a sponsor has to dispute an attestation for this
    /// grant — either the per-grant override passed at creation or the
    /// contract-wide default from [`Config`].
    pub dispute_window: u64,
}

/// Per-term settlement state.
#[contracttype]
#[derive(Clone, Debug)]
pub struct Term {
    pub status: TermStatus,
    /// Ledger timestamp of the institution's attestation, 0 if never attested.
    pub attested_at: u64,
    /// Earliest timestamp at which `release_term` may run, 0 if not attested.
    pub release_after: u64,
    /// Optional document proof submitted with the attestation, such as an
    /// IPFS CID or a SHA-256 hex digest.
    pub evidence_hash: Option<String>,
}

/// Counts of a grant's terms grouped by [`TermStatus`].
///
/// Returned by `term_counts` so a client can render progress without pulling
/// the full per-term timeline. The five fields always sum to `grant.terms_total`.
#[contracttype]
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct TermCounts {
    pub pending: u32,
    pub attested: u32,
    pub disputed: u32,
    pub released: u32,
    pub refunded: u32,
}

/// Contract version reported by [`crate::TuitionEscrow::version`].
pub const CONTRACT_VERSION: &str = "0.1.0";

#[contracttype]
#[derive(Clone)]
pub enum DataKey {
    Config,
    /// Semver version stored at initialization so it survives upgrades.
    Version,
    /// Next grant id to allocate.
    NextGrantId,
    /// Grant record by id.
    Grant(u64),
    /// Term record by (grant id, term index).
    Term(u64, u32),
    /// Grant ids created for a beneficiary, in creation order.
    BeneficiaryGrants(Address),
    /// (token, amount) of one term in a multi-token grant.
    TermAsset(u64, u32),
    /// Set for a grant created with per-term tokens. Its absence means every
    /// term pays the grant's own token and amount, which lets a reader price
    /// the whole grant without opening each term.
    MultiToken(u64),
    /// Amount already claimed from a term by partial release.
    Claimed(u64, u32),
    NextTemplateId,
    /// (term_amount, terms_total) by template id.
    Template(u64),
    /// Monotonic count of grants created by a sponsor.
    SponsorGrantCount(Address),
    /// Grant id by (sponsor, creation position), so a sponsor's grants can be
    /// walked on-chain without loading every grant in the contract.
    SponsorGrantAt(Address, u32),
}

/// Maximum accepted length for an evidence hash, in bytes.
pub const MAX_EVIDENCE_HASH_LEN: u32 = 256;

/// Largest page returned by paginated index views, to keep a call inside the
/// ledger's read budget regardless of what the caller asks for.
///
/// Mainnet allows 400 ledger entries in a transaction's footprint. A page of
/// 100 would spend a quarter of that on one read and leave little room for the
/// rest of the transaction, so the cap is half that.
pub const MAX_PAGE: u32 = 50;
