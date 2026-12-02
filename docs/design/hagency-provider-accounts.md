# Provider account management

Hagency keeps no sign-in of its own. Each coding agent's own CLI or app signs it
in on the owner's computer, and Hagency makes pools from that sign-in.

## The owner's own sign-ins

- Codex: the owner signs in with the Codex CLI (`codex login`), then connects
  that local sign-in for local Agents ("Connect my local account" in the native
  panel, which records `provider-choice.json`). Hagency neither starts, cancels
  nor ends a Codex sign-in. A Codex pool runs on the owner's own Codex home.
- Claude Code: its own sign-in, or an API key or endpoint token in its settings.
- Octos: each Octos profile on this computer.

When a sign-in is missing, a request answers `provider_connection_required`, and
the mini app tells the owner how to sign in with that agent's own tool.

## Accounts

`hagency.accounts.list` and `.get` need `ReadAccounts`. Their inputs are opaque
identifiers and cursors only. Replies are bounded pages without provider account
IDs, credential references, paths, seats or authorization URLs. Reads neither
probe nor sign in to a provider, and they change no reservation. An account is
one of two kinds:

- `local_configuration`: one of the owner's own sign-ins above. The Codex
  sign-in is `account_codex`, with every Codex pool counted under it. It is not
  listed until the owner connects it, and its revision is the connected home,
  not what is in it.
- `resource_binding` (state `linked`): a pool's recorded binding to a provider
  account, shown with the pools it serves. It is never offered for a new pool.

`hagency.accounts.models` needs `ReadAccountModels`. It observes the sign-in
again at the time and returns public model fields only. `hagency.accounts.enroll`
needs `EnrollResources` and a native confirmation. It observes the sign-in again,
and the new pool is bound to the provider account observed when it is created.
Pools created again by the same saved command are new pools, as for Claude Code.

A coding agent's page is a single page, without tabs. It shows how the agent
signs in, then the pools made from it: each pool's model, whether it is
published, and how much of its month is left. New Pool on that page chooses this
agent. Last comes server access, which each pool's own page manages.

## Separate Codex sign-in folders are retired

Hagency no longer prepares, signs in to, retires or launches from separate Codex
sign-in folders. A pool still bound to one never runs again:

- It is hidden from the resource catalogue, and admission, dispatch, editing and
  publishing refuse it. No account lists or counts it.
- The owner can still delete it. It is never moved onto the owner's own sign-in,
  whose quota it never drew on.
- A saved request to prepare, sign in to or retire a folder still decodes, but
  it is never replayed: retrying it answers `management_operation_retired`.
- `hagency.accounts.prepare`, `login` and `retire` are no longer services: the
  app contract, the Desktop and the native host no longer have them, and a
  manifest naming one names an unknown capability.

## Changing a pool

A pool's settings are not changed in place. The edit review refuses any request
other than a monthly-maximum amendment with `new_pool_required`, before any
provider is observed, and the owner makes a new pool with the settings wanted.
The pool's detail reports `new_pool_required` as its editing reason when nothing
else blocks it.

The monthly maximum of an offered pool changes through a native amendment. The
request names the reviewed `expectedCeilingSequence` and changes nothing else.
See the [resource plan](hagency-resource-detail-and-amendment.md).
