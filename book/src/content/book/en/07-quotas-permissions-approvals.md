---
lang: en
chapterSlug: "07-quotas-permissions-approvals"
chapter: 7
part: part-2
title: "Quotas, Permissions & Human Approvals"
subtitle: "Combine three-layer token limits, postpaid ledger accounting and structured approval cards so you stay firmly in control of cost and host safety."
description: "Deep dive into Entire Agent / Room / Member policies, postpaid token accounting including cache reads, four high-risk tool modes, and interactive approval cards."
readingMinutes: 8
tags:
  - 3-layer limits
  - Postpaid ledger
  - Tool policy
  - Approval cards
diagram: permission-layers
---

Inviting a coding CLI into a team chat naturally raises two questions: **“Can a single run unexpectedly burn through my budget?”** and **“Can a teammate make my Agent run risky shell commands on my laptop without my consent?”**

Hagency answers both through **three-layer policy intersections**, a **local postpaid ledger**, and **structured approval cards**.

## 1. Three policy layers—all enforced simultaneously

Open any local Agent’s **Limits (Usage & limits)** tab and configure rules independently across three scopes:

1. **Entire Agent**: Global token ceiling and default policies for this Agent.
2. **One Room**: Room-specific budget and tool policy (inherits the Agent layer when left unset).
3. **One member in a Room**: Enter a teammate’s full MXID (e.g. `@teammate:example.org`), click **Load member settings**, and cap that specific requester inside that Room.

**Key enforcement rules**:

- **All layers apply together**: Setting the Agent layer to *No token limit* never bypasses a finite Room or member limit.
- **Any Deny blocks execution**: If any layer denies requests or high-risk tools, the operation is blocked.
- **Per-member isolation**: Verified in live testing—when one teammate hits their member cap and gets blocked, the owner and other teammates inside the exact same Room continue receiving responses normally.

## 2. Token ceilings & postpaid accounting

For each scope, pick **No token limit** or **Limited tokens**, paired with one of three reset schedules:

- `Never (cumulative)`: Lifetime ceiling with no automatic reset.
- `Daily (UTC)`: Resets daily at 00:00 UTC.
- `Monthly (UTC)`: Resets on the 1st of each month at 00:00 UTC.

> **Zero vs Unset**: Setting a limit to `0` immediately stops new usage in that scope. Leaving a scope unset (`No token limit`) means unrestricted.

### Crucial accounting facts from real testing

1. **Postpaid settlement**: Hagency checks settled usage **before starting each new turn**, and intentionally does **not** kill an admitted task mid-flight. A very long single turn (such as a full end-to-end test suite loop) can therefore finish noticeably above its configured cap before settling. The very next turn is blocked immediately by the local ledger without calling the model, posting a clear notice in the room.
2. **Cache reads count toward input tokens**: Long coding sessions repeatedly read large cached contexts, which accumulate rapidly in `input` token totals. Plan generous monthly ceilings for heavy coding Agents and check `Used {spent} tokens · reserved {held}` between phases.
3. **Unknown usage is never guessed as zero**: If an interrupted call leaves usage unmeasured, it remains recorded as pending measurement—completed answers are never discarded and the model is never re-run just to estimate billing.

## 3. Request handling & high-risk tool policies

Each layer also separates **request admission** from **tool execution**:

### Request handling

- **Allow requests**: Eligible messages start immediately.
- **Ask owner per request**: Each incoming request pops an approval card for the owner; clicking **Approve once** starts the turn, while **Deny** replies immediately without invoking the model.
- **Deny requests**: Rejects incoming requests in that scope.

### High-risk tool modes

| Mode | Behavior | Best suited for |
| --- | --- | --- |
| **Deny high-risk tools** | Blocks shell execution and risky writes (safest default) | Q&A rooms, documentation review, open discussion channels |
| **Ask owner per tool** | Sends every high-risk tool call with exact arguments to the owner for decision | Sensitive repositories and early trials with new teammates |
| **Allow only exact tools/directories** | Requires both exact tool name(s) and absolute directory path(s) | Multi-member coding rooms needing hard filesystem guardrails |
| **Full trust (unrestricted)** | Permits high-risk tools without per-call prompts (**Note**: at the Agent layer, Full trust applies to the owner’s own messages; permitting teammates requires configuring the Room or member layer explicitly) | High-velocity coding sprints—always pair with clear prompt scope constraints |

> **Troubleshooting tip**: If an Agent configured with `Deny high-risk tools` receives a task that tries to run shell commands (such as `git status` or tests), some runtimes end the turn with no assistant text once every tool call is refused. Always check **Limits** first if an Agent appears silent or reports a local profile error on command tasks.

## 4. Using structured approval cards (never reply “yes” in chat)

Ordinary chat replies like “yes” or “approved” **never** authorize tools or requests. Every owner decision goes through structured UI controls:

- **Where to review**:
  - Live **Permission cards** inside the conversation;
  - **Agent detail → Service → Pending approvals** (auto-refreshes every 3 seconds while open; the sidebar **Agent** icon polls globally every 10 seconds and shows a red dot).
- **What you inspect**: Exact tool name, Room, requester, working directory, risk level, expiry countdown, and exact parameters.
- **Available decisions**: **Approve once**, **Always approve for this session** (when supported), or **Deny**.
- **E2EE guard**: In encrypted rooms, approval buttons stay disabled until room keys arrive so you never approve unreadable parameters.
- **Single-submission guard**: Once submitted, a decision cannot be double-submitted; if status refresh fails for more than 10 seconds, action buttons disable cleanly to prevent stale clicks.

With budgets and permissions dialed in, learn how to steer active runs and ship artifacts efficiently in [Chapter 08: Daily Collaboration: Run Control, Timers & Delivery](../08-daily-agent-collaboration/).
