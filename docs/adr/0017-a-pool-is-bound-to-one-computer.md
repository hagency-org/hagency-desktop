# ADR 0017: A resource pool is bound to one computer

- Date: 2026-11-29
- Status: Accepted; in review (Desktop, with the server's
  `contribution-account-v1`).
- Scope: Hagency Desktop and its embedded Hagency Client, and the server's
  contribution route.

## Context

A resource pool runs a coding tool on the owner's computer. Each offer of a
pool to a server (a contribution) names the device that runs it. Nothing
stopped an owner from offering a pool of the same Claude or Codex account again
from another computer, under the same Hagency account: the server compared
only resource ids, and a resource id is made on each computer. The two pools
then share one provider limit that neither computer sees whole.

Hagency's rule is that a pool is bound to the computer and the user that made
it, and that a phone signed in to the same account never runs a pool.

## Decision

**The account an offer names.** When the Desktop offers a pool to a server
(`hagency.connections.create`), the offer names the provider account its
resource runs on (`accountKey`). The key is a digest of the owner's profile
and the verified provider account (`owner_resource_accounts.provider_digest`,
for an account of kind `verified_provider`). It is the same on every computer
the owner signs in on with the same Claude or Codex account. It is read
natively and never given to a script.

An account the owner mapped, as an Octos profile is, reads differently on each
computer: its offer names no account, and the rule is only stated for it.

**The server's check.** The server refuses an offer that names an account
while a pool of the same account of the same owner is open on another device
(`contribution_account_on_another_device`, 409). A pool holds the account
until it is withdrawn or rejected, its admission request expires, its device
is revoked or its ledger is replaced. The same computer may offer several
pools of one account. The account is not part of the command's replay digest:
an offer first sent without it is answered with its first receipt when it is
sent again with it, so saved commands keep their identity.

The server says it reads the account with the discovery capability
`contribution-account-v1`. The Desktop asks discovery before it sends an offer
that has an account, and sends none to a server without the capability.

**What the owner reads.** The new-pool page, the account page's pool section,
the connect step and the native enrollment review say that a pool is bound to
this computer and the owner's account. The "Move to a New Computer" guide now
closes the pools on the old computer first; the new computer's pools are
created after that.

**Phones.** On Android, iOS and OpenHarmony the mini-app's services that make,
offer or publish a pool are refused before anything is asked
(`pool_needs_computer`): enrolling an account's resource, adding a pool,
publishing a resource, connecting a pool to a server and reviewing its
published grant. Reading pools and closing a pool's connection stay open.

## Consequences

- Moving to a new computer has a gap: the old pools are closed before the new
  ones are approved, and Agents request the new pools again.
- Offers made before this change name no account and hold none. Existing
  duplicates are left as they are.
- A pool whose computer is lost holds its account until it is withdrawn. The
  server takes the withdrawal from any of the owner's devices, or from the
  administrator.
- The Desktop's contribution reoffer has no server route today; when it gets
  one, it must name the account too.
