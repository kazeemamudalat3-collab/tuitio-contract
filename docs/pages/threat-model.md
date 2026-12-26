# Threat model

The contracts are unaudited. This page lists every privileged action, who can
perform it, and what limits it.

## Roles and actions

| Action | Registry admin | Escrow admin | Sponsor | Institution | Anyone |
| --- | --- | --- | --- | --- | --- |
| `verify`, `suspend` an institution | yes | | | | |
| `propose_admin`, `cancel_admin_proposal` (registry) | yes | | | | |
| `register`, `update_payout` | | | | own record | |
| `resolve_dispute` | | yes | | | |
| `create_grant` | | | own funds | | |
| `dispute_term`, `cancel_grant` | | | own grant | | |
| `attest_term` | | | | own grant | |
| `release_term`, `sweep`, `prune` | | | | | yes |

`accept_admin` is callable only by the proposed registry admin. `initialize` on
each contract is callable once by whoever calls it first, so deploy and
initialize together.

## Trust assumptions

| Assumption | Mitigation today | Gap not mitigated |
| --- | --- | --- |
| The institution attests honestly, although it is also the payee | Attesting moves no money; the sponsor can dispute inside the dispute window | A sponsor who does not watch the window loses the term |
| The sponsor is not abusing disputes | A dispute only freezes the term; the escrow admin decides | No deadline for the admin to decide, so a disputed term can stay frozen |
| The escrow admin is honest and available | It can only pay the institution's payout address or refund the sponsor | It alone decides disputes, and it cannot be rotated |
| The registry admin is honest | Suspension blocks release; it cannot move escrowed funds | It can verify a bad institution, or suspend a good one and block its payments |
| The institution's key is safe | Suspension stops further payments | `update_payout` takes effect at once, with no delay |
| Funds are never stranded | A disputed term can be refunded by the admin | An attested, undisputed term of a suspended institution cannot be released, disputed after the window, or cancelled |

## Cancellation

`cancel_grant` refunds every unsettled term and is refused while the current
term is attested or disputed.
