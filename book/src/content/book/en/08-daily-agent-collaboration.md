---
lang: en
chapterSlug: "08-daily-agent-collaboration"
chapter: 8
part: part-2
title: "Daily Collaboration: Run Control, Timers & Delivery"
subtitle: "Stay in the driver’s seat during long coding turns—ask clarifying questions first, inject instructions mid-run, stop cleanly, schedule timers and export deliverables."
description: "Practical techniques verified on rc.22: Q&A before writing, Run Cards (Add to current run and Stop & Resume), surviving app restarts, timers, Copy/Forward/Export, and file exchange."
readingMinutes: 8
tags:
  - Run cards
  - Add to current run
  - Timers
  - Markdown & PDF export
---

Unlike simple single-shot chat assistants, local coding Agents regularly run multi-step engineering tasks lasting several minutes. Effective collaboration depends on **keeping live steering controls inside the conversation**.

All seven techniques below were verified end to end on `v0.5.0-rc.22`.

## 1. Have Agents ask clarifying questions first

For specs, architecture designs, or high-impact refactors, end your opening prompt with an explicit checkpoint:

```text
If any business rule or edge case is ambiguous, list your questions in this thread first—do not guess. Wait for my answers before writing files or committing.
```

- The Agent replies inside the thread with structured Markdown questions (numbered lists, tables, inline code) and pauses.
- Reply once in the same thread with your decisions (include the `@` mention in shared rooms); the Agent resumes with full thread context.
- When a runtime emits interactive **Question cards**, you can pick single/multi-select answers or type a custom response (`Other`); up to 3 cards render per message, and expired cards allow the Agent to proceed gracefully.

## 2. Steer active runs with the Run Card

Once your message begins executing, an `👀` reaction appears alongside a live **Run Card** showing the runtime, live status, and two steering controls:

### Option A: Add to current run

Best when the overall direction is right and you want to inject a refinement (for example, *“Place all CR-001 tests under `tests/cr001/` and leave `server/` untouched”*).

1. Type the follow-up note directly into the Run Card input and click **Add to current run**.
2. Watch the delivery states progress cleanly: **`Sending…` → `Sent, waiting for Agent confirmation` → `Agent accepted`**.
3. The refinement merges into the active turn without creating a duplicate message thread or second Run Card.

### Option B: Stop this run and resume cleanly

Best when requirements pivot or you want to redirect a large turn immediately.

1. Click **Stop this run**. In live testing, runs stop cleanly in **under 7 seconds** and transition to `Stopped`.
2. **Uncommitted changes stay safely in the working tree** with no corrupted files or stale `.git/index.lock`.
3. Send your revised request in the room (e.g., *“Inspect the uncommitted changes already in the workspace and continue with the updated spec”*). The Agent picks up right where it stopped without redoing completed commits.

> **Duplicate-send protection**: If an instruction delivery drops mid-network with an unknown outcome, Desktop never auto-resends it blindly. Use **Restore unsent instructions** to inspect and decide explicitly.

## 3. Quit the window without stopping active runs

On macOS installed builds, the background `owner-daemon` executes local Agents independently of the desktop UI window:

- Quitting Hagency Desktop (`Quit Hagency`) during an active run does **not** interrupt the Agent. Mid-run progress updates and the final answer continue posting to the Matrix room normally.
- Reopening Hagency Desktop brings you back to the chat list; opening that Room shows every progress update and final commit report delivered while the window was closed.

## 4. One-shot Agent timers

Ask an Agent right inside a thread to schedule a follow-up check or reminder (for example, *“Set a 2-minute timer in this thread to remind me to check usage”* or *“Check back in 90 seconds after the script finishes”*):

- The Agent posts an immediate confirmation that the timer is set.
- When due (typically within a few seconds of the target time), the Agent wakes automatically and posts its reminder or check-in directly back into the **original thread**.

## 5. Rich Markdown rendering & answer export

Agent replies render headings, tables, syntax-highlighted code blocks, and Mermaid diagrams (up to 8 diagrams per message, max 16 KiB source each; larger blocks fall back cleanly to raw code).

Every Agent answer includes four direct delivery actions:

- **Copy**: Copies the exact raw Markdown (preserving headings, tables and Mermaid fences byte for byte).
- **Forward**: Relays the answer to another room or DM (multi-select forwarding supports 1–100 messages, or bundled chat history up to 32 KiB).
  - *Tip*: Prefix room names by project (such as `Helpdesk-Backend` vs `Billing-Backend`) so identically named rooms across different Spaces remain easy to distinguish in the Forward picker.
- **Export Markdown (`MD`)**: Saves a `.md` file via the native Save dialog matching the copied Markdown byte for byte.
- **Export PDF**: Generates a clean, readable local PDF including tables and CJK typography (Mermaid blocks render as readable source code inside PDFs).

> **Mermaid readability tip**: Ask Agents to keep chat Mermaid diagrams concise (**8–12 nodes with short edge labels**). Very wide graphs or dense edge labels can shrink or overlap in narrower room panes.

## 6. Exchanging files inside admitted Rooms

- Attach files or paste screenshots directly from your clipboard in the input bar (warnings appear for files over 10 MB or 0 bytes; uploads run one at a time).
- Codex and Claude Agents can publish output files back to the admitted Matrix room up to **64 files and 64 MiB per request**. Hitting the transfer limit returns a tool error without killing the run.
- Remember that mentioning a local path in text does **not** deliver the file to teammates—ask the Agent to attach the file to the room or commit it to the shared repository.

## 7. Standing room instructions (Room Roles)

Agents can save standing instructions for a specific Room (for example, *“Keep temporary files under `.run/tmp/`”* or *“Only stage your own directory on commit”*) so future turns inherit them automatically.

Because Desktop does not yet provide a dedicated UI panel to inspect saved room roles, if an Agent keeps following an outdated preference from an earlier turn, simply instruct it explicitly in that Room:

```text
Update your standing role for this room: when I ask you to commit, stage only the directories you own and commit normally.
```

Ready to put all of these skills together at team scale? Continue to [Chapter 09: Case Study: 5 Agents Shipping a Full Project Together](../09-multi-agent-team-scenario/).
