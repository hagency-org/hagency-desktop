# A spending limit for a borrowed Agent

Proposal for #347. The decision concerns what an owner can promise when lending a period allowance. Shared Codex is the first acceptance target.

## Current behavior

A shared Agent with a 40,000-token allocation completed a turn that settled at 61,240 tokens. The borrowing client and the owner ledger agreed. Issue #347 describes another shared Agent whose fourth turn started with about 1,043 tokens left and used 10,642. The next request was refused.

The [admission implementation](../../crates/hagency-client/native/hagency-store/src/domain/owner_resources/capacity/managed_agents/custody/shared_execution/attempt_work.rs) compares retained usage with the effective ceiling. The [postpaid tests](../../crates/hagency-client/native/hagency-store/src/domain/owner_resources/shared_successor_call_tests.rs) require fresh work to stop at exhaustion and an issued call to remain eligible to renew and finish. The [settlement tests](../../crates/hagency-client/native/hagency-store/src/domain/owner_resources/managed_settlement_tests.rs) retain actual usage even when it exceeds the allocation. Clamping the receipt to 40,000 in the first example would lose 21,240 tokens of real usage.

## Decision requested

Keep postpaid admission for existing authorizations. Offer a separate, explicitly selected hard period limit only for providers that can enforce a conservative upper bound before incurring usage. A change of mode requires an owner-approved grant revision. Borrowers must be able to discover the mode from the effective grant.

A provider that only reports tokens after completing an upstream call can support an advisory stop on observed exhaustion. A model turn may generate multiple upstream requests and tool continuations before that observation arrives. Such a stop cannot guarantee a hard spending limit. Prove the capabilities of each supported CLI and version before allowing owners to select a hard limit. Decline a hard-limit grant on unsupported execution hosts.

## Accounting contract for a hard limit

1. Before dispatch, compute an enforceable worst-case charge for the entire operation covered by the reservation. Include billable input, output, tool continuations and context carried into subsequent requests. An output-token parameter alone bounds only part of the charge. If the adapter can gate every upstream request, it may reserve separately at each boundary.
2. In the authoritative ledger writer, admit only if settled charges plus unresolved liability plus the new reservation fit within the effective grant and period. Pin the reservation to the original period and an idempotent operation ID. Concurrent callers cannot both spend the same remainder.
3. On definitive completion, replace the hold with the actual provider charge once. Preserve unresolved liability across crashes, cancellation, lost acknowledgements and period rollover. Reconciliation of a late receipt releases only unused capacity. An unexpected provider overrun is charged in full and recorded as a breached guarantee.
4. Keep reservations and settlement in the native owner ledger. The room and the borrowing client read the same effective limit, held usage, settled usage and enforcement mode. Replaying a room message cannot reuse a spent hold.

## Acceptance cases

| Case | Expected result |
| --- | --- |
| 1,043 tokens available and the next operation may cost 10,642 | A hard-limit host refuses before sending a provider request, or enforces a verified bound within 1,043. |
| Two simultaneous requests each fit separately | The serialized reservations together stay inside the effective ceiling. |
| Long tool loop, large cached prefix, or resumed provider session | Every billable continuation is covered. No cache-read component is charged twice. |
| Lost reply, repeated settlement, or late usage after rollover | The original liability survives, settles once in its original period, and cannot fund a duplicate call. |
| Existing postpaid grant reaches the limit during a turn | The issued call may finish, all observed tokens are retained, and fresh exhausted work is refused. |
| Provider reports only final usage | Hard-limit mode is unavailable. Any advisory stop is described as best effort. |

Before changing defaults, demonstrate the first four cases with provider evidence from an actual borrowed Agent and reconcile both clients to the owner ledger.
