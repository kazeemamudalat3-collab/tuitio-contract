# Error reference

Both contracts return typed `contracterror` enums. Soroban surfaces them as
`Error(Contract, #N)` where `N` is the numeric code below; generated clients
expose the same values as `EscrowError` and `RegistryError` variants.

Authorisation failures are not part of these enums. A missing or wrong signer
fails at the host layer with `Error(Auth, InvalidAction)` before the contract
body runs, so clients should treat that as a wallet or signer problem rather
than a contract error.

## `EscrowError` (`tuition-escrow`)

| Code | Variant | Cause | Client handling |
| ---- | ------- | ----- | --------------- |
| 1 | `AlreadyInitialized` | `initialize` was called on an escrow that already has a config. | Treat as a deployment wiring issue. Read `get_config` instead of retrying. |
| 2 | `NotInitialized` | A state-changing entrypoint or config-dependent read ran before setup. Simple view helpers such as `next_grant_id` return defaults instead. | Deploy or initialise the escrow first; surface a configuration error. |
| 3 | `GrantNotFound` | No grant is stored under the supplied `grant_id`. | Check the id against `next_grant_id`; do not retry blindly. |
| 4 | `TermNotFound` | `term_index` is outside `0..terms_total` for the grant. | Clamp or correct the index using `get_grant(grant_id).terms_total`. |
| 5 | `InstitutionNotVerified` | `create_grant` named an institution that the registry does not report as `Verified`. | Register and verify the institution through the registry before creating the grant. |
| 6 | `InvalidAmount` | `term_amount` is zero or negative. | Reject the input client-side; send a positive `i128` amount. |
| 7 | `InvalidTermCount` | `terms_total` is zero. | Send at least one term. |
| 8 | `GrantNotActive` | A mutating call targeted a `Cancelled` or `Completed` grant. | Refresh `get_grant`; treat the grant as closed unless a new grant is intended. |
| 9 | `TermNotPending` | `attest_term` targeted a term that is already attested or disputed. | Refresh `get_term`; only the pending next term can be attested. |
| 10 | `TermNotAttested` | `release_term` or `dispute_term` targeted a pending, released, or refunded term. | Refresh `get_term` and wait for attestation before releasing or disputing. |
| 11 | `TermNotDisputed` | `resolve_dispute` targeted a term that is not under dispute. | Refresh `get_term`; only a disputed term can be resolved. |
| 12 | `OutOfOrderTerm` | `attest_term` targeted a term other than `grant.next_term`. | Attest terms in order using `get_grant(grant_id).next_term`. |
| 13 | `DisputeWindowOpen` | `release_term` was called before `term.release_after`. | Wait until ledger time reaches `release_after`, or let `sweep` settle it later. |
| 14 | `DisputeWindowClosed` | `dispute_term` was called at or after `term.release_after`. | The window has passed; settlement is owed and the sponsor can no longer dispute. |
| 15 | `Overflow` | `term_amount * terms_total`, a cancel refund, or a locked-amount calculation overflowed `i128`. | Reduce `term_amount` or `terms_total` so the total fits in `i128`. |
| 16 | `SettlementInFlight` | `cancel_grant` was called while the next term is attested or disputed. | Wait for the sponsor or admin to settle the open term, then cancel the remainder. |
| 17 | `InvalidDisputeWindow` | `initialize` received a zero `dispute_window`. | Deploy with a positive number of seconds. |
| 18 | `BatchTooLarge` | `sweep` or `settleable` received more than 20 grant ids. | Chunk the ids into batches of at most 20. |
| 19 | `InvalidEvidenceHash` | `attest_term` received an `evidence_hash` that was empty or longer than `MAX_EVIDENCE_HASH_LEN`. | Send a non-empty hash within the length limit, or omit it entirely. |
| 20 | `TemplateNotFound` | A grant-template id was supplied that no template is stored under. | Create the template first, or read the stored ids before referencing one. |
| 21 | `InvalidBatchSize` | `set_max_batch_size` received zero or a value above `MAX_BATCH_SIZE_CEILING`. | Choose a size between 1 and the ceiling so a batch stays inside the ledger resource budget. |

## `RegistryError` (`institution-registry`)

| Code | Variant | Cause | Client handling |
| ---- | ------- | ----- | --------------- |
| 1 | `AlreadyInitialized` | `initialize` was called on a registry that already has an admin. | Treat as a deployment wiring issue. Read `admin` instead of retrying. |
| 2 | `NotInitialized` | A call that needs the admin or config ran before `initialize`. | Initialise the registry first. |
| 3 | `NotAdmin` | Reserved for explicit admin checks. Current entrypoints enforce admin with `require_auth`, so a wrong signer fails with `Error(Auth, InvalidAction)` before this code is returned. | Sign with the admin account or ask the admin to perform the action. |
| 4 | `InstitutionNotFound` | No institution record exists for the supplied address. | Register the institution first; check `count` or `get_institution`. |
| 5 | `InstitutionExists` | The address is already registered; registration will not overwrite it. | Use the existing record or a different institution address. |
| 6 | `InvalidStatus` | The transition is not allowed from the current status, or `payout_of` was called for a non-verified institution. | Refresh `get_institution`; only pending to verified, verified to suspended, and suspended to verified are valid. |
| 7 | `InvalidMetadata` | `name` is empty or over 128 bytes, or `country` is not exactly two bytes. | Fix the metadata and resubmit. |
| 8 | `NoPendingAdmin` | `accept_admin` or `cancel_admin_proposal` ran without an outstanding handover. | Check `pending_admin` before calling; propose an admin first. |

Note: `RegistryError::InvalidStatus` shares numeric code 6 with
`EscrowError::InvalidAmount`. When an escrow call fails inside a registry
sub-call, check the diagnostic events or the failing contract id to tell the
two apart.
