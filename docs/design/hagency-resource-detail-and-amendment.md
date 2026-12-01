# Resource detail and safe editing boundary

## Integration43 acceptance

The local editor is integrated in the main checkouts. The qualified release
`ffae33ca60c18a7cb7118b3fb3eb52e65dea8dd30c16922b65fcdedad7c35c62`
passed actual EN/light and CN/dark native-window cancellation, saving and
original-command recovery after a lost reply and normal restart. Resource,
namespace, shared quota and allocation identities remain unchanged. Recovery
uses the original receipt without contacting the provider or repeating the edit.
Earlier v9 acceptance covers zero and explicit clearing; clearing means unknown
headroom. Test metadata is offline; real OAuth and provider enrollment are still
pending. Five final captures were inspected, separately from VM/geometry tests.

Exact source and acceptance are under `.run/management43-stage/editor-ui-v10`;
local promotion backups are under `.run/management43-promotion`. Original role
sessions now run45, preserving their SDK/device bindings and original settlement
records; the isolated offline editor fixture is stopped. The following
prerequisite sections retain their historical test scopes. Checkpoint45 adds
[separately reviewed new configurations](hagency-additional-resource-configuration.md);
central amendments and whole-app/platform acceptance are still open.

## Integration43 prerequisite: durable creation and first exposure (historical)

The isolated43 candidate adds schema93 creation/exposure provenance owned by
one physical resource registry. A new resource records its original enrollment
receipt and profile in the same transaction as creation. Existing resources,
including explicit migrations, remain history-unknown. Re-enrollment and another
profile do not manufacture creation proof.

The native contribution adapter commits the resource revision and first attempted
submission before sending HTTP. Capacity-grant consent records exposure in its
original grant transaction. Rejection, lost replies, revocation and restart retain
the first record; SQLite guards reject rewriting or deleting it. A failed creation
or grant transaction leaves no partial provenance. Current authority and resource
revision are checked inside the writer.

Schema admission is explicit in the read-only inventory, source adoption and
original archive binding. Synthetic downgrade fixtures remove the new schema
before exercising older migrations; production upgrades never remove history.
The native HTTP fixture inspects the committed database at request arrival, and
checks storage failure, rejection and lost responses without provider inference.

The provenance prerequisite passed 519 native tests and strict Clippy with both
default and resource-adoption configurations. Evidence and the exact qualified
source delta are retained in `.run/management43-stage/foundation-final-v4`. The
candidate was not promoted or activated at that checkpoint. A subsequent closed editor writer is qualified separately below in the
same isolated stage; the prerequisite results do not qualify those later edits. Resource detail stayed read-only until native model validation,
original-command recovery, review UI and edit/offer race acceptance are complete.
Previously offered resources still require the separate amendment protocol below.


## Integration43 closed writer and native adapter

`EditLocalResource` is an exact in-place operation: command ID, resource ID,
expected definition revision, model/reasoning change and resource-ceiling change.
It has no create, publication, engagement, provider, seat or eligibility fields.
Canonical authorization, positive creation history, absence of first exposure,
resource CAS, retained-hold checks and the original provider/namespace binding
are checked in the same immediate transaction as the change and its receipt.
No seat, account quota, enrollment receipt, namespace or existing allocation is
rewritten. Clearing a resource ceiling yields unknown headroom, not unlimited
capacity. Re-enrolling the initial deterministic definition after editing cannot
silently reinterpret that request as a new resource; explicit duplication remains
separate work.

The native adapter retains private command custody and checks fresh Codex model
metadata inside the original managed namespace without inference. It verifies
current SDK scope after that observation and checks the same namespace again in
the canonical writer. Original committed results recover before provider RPC,
including when the private reply was lost. An uncertain prior attempt followed
by a temporary provider failure remains recoverable under its original ID.
Non-namespace and other-provider catalog adapters are not enabled by this slice.

Baseline native qualification passed 528 tests and strict Clippy under both
feature configurations (`editor-final-v5`). A final native-only recovery-policy
amendment passed 76 tests plus both strict Clippy configurations
(`editor-recovery-v7`); three opt-in real-provider tests remain skipped. At that v7 checkpoint, all store sources remained identical to the
qualified v5 baseline. Its failure-injection test exposed a pre-existing shutdown
error: a missing absolute provider executable acquired uncertain constructor
custody even though no child started. Read-only executable/namespace preflight
now runs before that custody; actual shared probes, spawning and child reaping
retain their existing conservative cleanup rules. These results do not constitute Desktop UI acceptance.
The next isolated amendment projects eligibility from one canonical read
transaction containing authorization, configuration, budget/usage, local name,
creation/exposure history, retained commitments and managed-account state. An
eligible result has `editing.allowed=true` and a null reason. Blocked results
distinguish unknown history, previous offer, local publication, commitments,
unsupported namespace, unavailable account and missing edit permission. Legacy
resources stay history-unknown. This observation is not write authority or proof
of live provider sign-in; the writer and native provider checks remain mandatory.
This amendment passed 18 resource editor/detail/name tests, 49 dependent native
owner tests and both strict Clippy configurations. Exact source and results are
recorded separately in `editor-eligibility-v8`; the 67 tests overlap earlier suites
and are not an additional independent total.

The isolated mini-app now requests the closed `hagency.resources.edit` capability.
Its editor retains the resource ID and definition revision, chooses a qualified
model/reasoning combination, and supports a monthly ceiling (including zero) or
explicit clearing. Empty or fractional values are rejected. Unsent edits remain
in memory while returning to details; only a submitted original request is stored
durably. A changed detail revision resets the draft from current native values.

Native consent first reads canonical current values without creating an intent
or contacting a provider. Save remains disabled while loading or if review fails;
Cancel remains available. The before/after review uses existing Rinx theme tokens
and EN/CN copy. If the original edit already committed, review identifies the
saved original result and offers recovery rather than another edit. Save rechecks
scope, fresh provider metadata and canonical eligibility; unknown replies retain
the original command. Generic host dispatch cannot perform this mutation.

Acceptance for this slice covers exact selection/limits, empty and zero input,
blocked/stale/pending states, native cancel versus save, refresh/restart readback,
original-result recovery, EN/light and CN/dark rendering, and reachable consent
footers. Script VM and geometry checks are distinct from actual native-window
acceptance. Final native acceptance and local source promotion are recorded
above. All four original running sessions are now checkpoint45; the editor behavior above remains qualified by its original43 evidence.


## Next retained editor checkpoint: local resource names

The current original-source audit distinguishes three different fields. The
JavaScript preset has an operator-selected `name`
(`hagency/mockup/app/resources/new/page.jsx`, POST `framework-presets`). Native
`Resource` currently has no corresponding name; its model is not a name and its
capabilities are derived from qualification. Central contribution `label` is
the published association name, and the server has no rename/amendment endpoint.
The original daily rate cap and execution permissions also remain distinct from
the current Rust monthly token ceiling.

The proposed first editor therefore changes **local display metadata only**. It
must not reinterpret the legacy `ConfigureResource` call as an adopted-resource
writer or change the published contribution label. The closed native operation
is `resources.rename {commandId, id, expectedNameRevision, name}`: bounded Unicode
single-line text, optional clearing via empty name, original native command
custody, and exact independent name-revision CAS. List/detail show the name with
the canonical resource ID; admission/grant/project context keeps its original
published label. The review explicitly identifies the change as local.

Implementation is planned in a separate native metadata table, with name and
its own monotonically increasing revision; it is excluded from the effective
resource-definition hash, original grant receipts and provider/seat identity.

The same call may carry an optional `avatar`: the face the resource's coding
agent wears on this device, a short lowercase key the app chooses (such as
`fox`). It is saved under the same revision in its own table
(`owner_resource_display_avatars`, schema 118) and read back with the name; a
rename without one keeps the saved face. It is local display metadata in the
same way as the name.
An effect receipt commits with the metadata under current original
profile/installation authority. Lost replies recover the original receipt;
stale revisions do not overwrite a newer name. A read or rename cannot create a
resource, change model/capabilities/limits, allocate capacity, or release a hold.

The first writer will require the active canonical adopted backing. Legacy
sources remain descriptive/read-only until their exact metadata can be adopted;
no new metadata is written into a fenced original ledger. Native schema83/file085
is reserved for this slice, after the peer-owned schema82 start-intent migration.
No metadata migration or editor production code has been activated at this
planning checkpoint. Startup-failure handling is being completed first.

Required acceptance includes same-model resource disambiguation, original-ID
replay after restart/lost reply, concurrent rename CAS, wrong profile/device or
retired package denial, and proof that resource configuration, budget/seat,
grant and contribution identities remain byte-for-byte unchanged. The full
model/limit/amendment and resource-definition parity gaps below remain open;
local naming does not establish those original operations as accepted.

The next mini-app screen can read a native resource now. Configuration editing
remains unavailable until native provenance proves the resource has never been
offered. This is a deliberate contract boundary, not a UI role inference.

## Read contract implemented in this checkpoint

`hagency.resources.get` accepts only `{id}` and requires `ReadResources`. It
returns a bounded `ResourceDetail` from one SQLite read snapshot: the existing
resource summary and revision, configured ceiling, native model/reasoning
qualification choices, model tier, and observation time. Provider identity,
seat references, credentials, private paths and login URLs are excluded.

In the running42 build, `editing.allowed` is always false with
`contribution_history_not_proven`; isolated43 eligibility is described above.
The bundle detail screen requests only this read grant and uses the existing
Hagency section/detail components:

1. Resource model, reasoning, framework and derived capabilities.
2. Native remaining/total budget, committed/reserved amounts, configured period,
   usage observation and its evidence. Missing usage or limits remain unknown.
3. Local publication status, clearly separate from central admission.
4. A read-only explanation and connection navigation. Refresh retains the exact
   resource ID; vanished resources show unavailable rather than cached editable
   data. Qualified model choices do not prove provider execution readiness.

Evidence: client `management/resource_detail.rs`, `domain/resource_detail.rs`,
`console/native/management.rs`; Desktop `src/host/hagency/resources.rs`.

## Why existing configuration is not safe to expose

Native `ConfigureResource` already retains command identity and checks expected
revision, provider association and current writer authority. Its shape also
allows creating a derived configuration and changing a legacy engagement; those
are wider than this requested editor.

It does not establish that a resource was never contributed. Central
`management_contributions` permanently identifies owner/device/resource and pins
its resource revision. Editing changes that revision, while no amendment route
exists. Revocation does not remove the original record. Paginated absence,
acknowledged/scrubbed intents, a different homeserver/profile or a lost private
journal cannot establish negative history.

Evidence: client `domain/resource_configuration.rs` and
`management/intents.rs`; server `management.rs::create_contribution`,
`verify_contribution`, `resume_contribution`.

## Required native provenance before editing

Add a canonical registry-owned provenance record created atomically with each
new qualified resource: exact installation/resource identity, original creation
receipt digest and an irreversible offer-attempt fence. Imported or pre-existing
resources start as `history_unknown`, never as `never_offered` merely because
local records are absent. This depends on complete source adoption and writer
exclusion; it must cover all profiles and homeservers sharing that resource.

Every admission path must atomically record the first attempted offer and exact
resource revision before HTTP. Rejection, revocation, acknowledgement, retirement
and lost responses never clear that fence. The configuration writer must check
`never_offered`, current resource CAS, original provider/resource binding and
absence of incompatible holds inside its transaction. Native consent/retry
continues using its original command; no browser-supplied eligibility boolean.

Only then add a closed edit request with model/reasoning selection and supported
limit changes. It must force `create=false`, forbid engagement changes and keep
original-command recovery. A concurrent offer either sees the edited revision
or permanently fences the edit before its write.

For previously offered resources, a separate central amendment protocol must
retain the contribution ID/history, pin old/new definitions, invalidate stale
verification and fence affected allocation/executor authority before re-admission.
It must handle retained liabilities; local unpublication is not server withdrawal.

## Preserved parity gaps

The original web editor (`mockup/app/resources/new/page.jsx`) includes a daily
rate cap and execution permissions. Current Rust `Resource`/`Ceiling` represents
tokens and period only, and `ConfigureResource` supports preserve/clear/monthly.
This read projection does not invent or claim support for omitted fields. A
future editor must add explicit storage/enforcement and migration before offering
those controls. Resource templates, deletion, account retirement and contribution
amendment are separate flows; none is a shortcut around this guard.

Remaining identity UX: different native configurations can currently render the
same model/framework and budget (the owner test profile has two such cards).
The instrument probe may select an explicit public ordinal, but that does not
make the resource's identity discoverable to a person. A later list/detail
projection should supply an authoritative resource label and, where visible,
its connection/project context. Do not infer a name from private provider
identity or claim an ordinal independently verifies the underlying resource ID.

## Separate observed UX follow-ups (excluded from local-name changes)

Actual21f manager capture puts removal/cleanup ahead of resource onboarding and
project creation in the overview. Reorder by the main onboarding/project flow
while keeping cleanup reachable; no ordering changes belong in this metadata
checkpoint.

Actual21f setup Continue created the original space/room and invited the assigned
administrator. Existing copy asks both administrator and service account to join;
the typed Confirm path now joins the service after the administrator accepts both
invites. A later copy-only change should tell the administrator to accept both
invites, then Continue to verify membership and join the service. No source/work
authority or native setup stage changes are implied. Root owns the evidence and
actual fixture interactions.
