---
lang: en
chapterSlug: "11-lifecycle-recovery-troubleshooting"
chapter: 11
part: part-4
title: "Lifecycle, Recovery & Troubleshooting"
subtitle: "Know the exact difference between pausing, leaving and retiring, recover idempotently from network drops, and solve the most common field issues fast."
description: "Covers pause/stop/leave/retire semantics, restart auto-recovery rules, unfinished command recovery (commandId), device re-authorization and a practical troubleshooting matrix."
readingMinutes: 8
tags:
  - Lifecycle
  - Restart recovery
  - Idempotent commands
  - Troubleshooting
---

A reliable daily workspace needs predictable behavior when the network drops, a computer restarts, or a server briefly returns 503. This chapter documents Hagency Desktop’s lifecycle semantics and a field-tested troubleshooting reference.

## 1. Pause vs Stop vs Leave Room vs Retire permanently

Avoid accidental cleanups by keeping these four actions distinct:

| Action | Where to find it | Scope affected | Reversible? |
| --- | --- | --- | --- |
| **Pause Room** | Agent detail → Service → Connected Rooms | Pauses only the selected Room; private chat and other Rooms stay active | Yes — click **Resume** |
| **Stop responding** | Agent detail → Service | Stops local processing for this scope and **excludes it from restart auto-recovery** | Yes — click **Start responding** |
| **Leave this Room** | Agent detail → Agent → Advanced Room settings | Removes the Agent from the selected Room and unbinds it; chat history remains | Yes — re-bind later |
| **Retire Agent permanently** | Agent detail → Agent bottom (checkbox confirmation) | Permanently halts all Rooms, leaves every Room, moves Agent to `Retired`; Matrix identity remains for audit history | **No — permanent** |

> **Two practical cautions**:
> 1. Right after clicking **Leave this Room**, the room dropdown automatically switches back to the **Owner private chat**. Before confirming a second leave action, always double-check which room is selected and uncheck the confirmation box if needed.
> 2. Messages sent to a paused Room may begin running once you click **Resume**. Verify whether queued test messages are still relevant before resuming a paused Room.

## 2. Restart auto-recovery rules

When you reboot your machine or restart Hagency Desktop normally:

- **Auto-recovers**: Scopes in the current format that were explicitly **Started** and **not** explicitly **Stopped**, after re-verifying owner identity, device assignment, lease, saved model and workspace.
- **Does not auto-recover**: Scopes where you clicked **Stop responding**, or scopes blocked by missing model/workspace, revoked room membership, or execution assigned to another device. Desktop surfaces the exact blocker instead of silently re-running inference or stealing a lease.
- **Quitting Desktop ≠ Stopping**: Closing the Desktop window normally preserves active recovery intent.

## 3. Recovering unfinished commands (`outcome_unknown`)

Every critical write action (pool creation, publication, application, approval, binding, policy save) persists a durable `commandId` locally **before** sending its HTTP request:

- If connectivity drops, the app exits mid-flight, or the server times out, Desktop displays an **outcome unknown — safe to retry** notice and temporarily disables further write buttons to prevent inconsistent mutations.
- Once back online or restarted, open **Unfinished requests** at the top of the list and click **Resume original request** (or **Retry original request**). Reusing the original `commandId` lets the server reconcile cleanly without creating duplicate rooms or duplicate charges.
- **Tip during brief server 503 blips**: If a single policy save becomes stuck in an unknown receipt state during a server blip, refresh to verify the live policy state; if re-saving the exact same combination continues referencing the expired receipt, saving a slightly different value once and then restoring your target setting once the server stabilizes clears the path cleanly.

## 4. Moving to a new computer or fresh data directory

If you sign in with the same account on a new machine or clean data directory:

- Under **Pools → This computer**, device status reports **Needs re-authorization**.
- Click **Re-authorize this computer**, verify the server, account, and old vs new device session on the native confirmation sheet, and confirm to restore pool publication and approval capability on this device.
- Remember to restore your encrypted room keys separately via **Settings → Account → Encryption and recovery**.

## 5. Field-tested troubleshooting matrix

| Symptom / Error | Likely cause | Fix |
| --- | --- | --- |
| Server rejected during sign-in | Entered a standard Matrix server lacking Hagency discovery / Pasion OAuth | Enter your compatible Hagency Server HTTPS origin or verify server configuration |
| Codex reports unsupported configuration or outdated version | An older `codex` binary (`< 0.167.0`, e.g., legacy global pnpm) sits earlier in `PATH` | Run `which -a codex`, upgrade or remove the older binary, then refresh models in Desktop |
| Newly created Agent doesn’t reply or shows `no active Agent runtime` | Initial model save or service start didn’t complete (occasionally seen on fresh Codex setup or startup timeout) | Open **Model & resources**, save the model explicitly, then click **Stop → Start responding** in **Service** |
| Agent finishes with no text and logs `profile_or_local_state_unavailable` | Policy is set to `Deny high-risk tools`, every shell command was refused, and the runtime returned empty text | Check **Limits** and adjust High-risk tools to `Ask owner per tool`, `Exact rules`, or `Full trust` as intended |
| Cannot find Shared project folder input in Manage space | Shared project folders must be configured before the Space is registered as a Project | Create a new Agent Space with Shared project folder enabled, then create Rooms inside it |
| Agent ignores messages in a group Room | Message didn’t use a real `@` mention from the picker, or that Room is paused | Type `@` and pick the Agent from the completion list; confirm the Room reads `Enabled` in **Service** |
| Room replies that settled usage reached the current limit | At least one of Entire Agent, Room, or Member limits has been reached (postpaid check) | Check all three scopes under **Limits** and raise the ceiling or wait for the UTC reset |
| Detail panel stuck on “Checking execution device…” with 503 / `device_transport_unavailable` | Transient server storage 503 delaying management reads | No reinstall needed—wait a few seconds and click Refresh; the daemon retries automatically with backoff |
| Encrypted room shows `Unable to decrypt` or disabled approval buttons | Device hasn’t received room keys yet | Open **Settings → Account → Encryption and recovery** to restore keys and allow key sync to finish |
| Local Agents show waiting to retry after switching accounts and back | Switching accounts in the same window paused parts of the active session runtime | Open each affected Agent’s **Service** tab and click **Stop → Start responding** once |
| Teammates cannot find your newly created resource pool | Pool is still an unpublished draft, waiting for Server Admin admission, or teammate isn’t in the allowlist | Verify publication status and allowlist in Pool detail; if pending admission, ask a Server Admin to approve under **Approvals** |

Finish up with our bookmarkable cheat sheet in [Chapter 12: Quick Reference, Shortcuts & Glossary](../12-quick-reference/).
