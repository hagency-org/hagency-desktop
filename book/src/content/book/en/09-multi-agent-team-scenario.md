---
lang: en
chapterSlug: "09-multi-agent-team-scenario"
chapter: 9
part: part-3
title: "Case Study: 5 Agents Shipping a Full Project Together"
subtitle: "A complete multi-Agent engineering playbook—1 Agent Space, 5 role-based Rooms, and 3 coding runtimes collaborating in one Git repository."
description: "Field-tested blueprint for coordinating Product, Architect, Backend, Frontend and QA Agents across Rooms, handling mid-flight change requests (CR-001) and clean retirement."
readingMinutes: 10
tags:
  - Multi-Agent
  - Case study
  - Parallel tracks
  - Change requests
diagram: multi-agent-rooms
walkthrough: team-sprint
---

Hagency Desktop shines brightest when you move beyond one-off prompts and orchestrate **Product, Architect, Backend, Frontend and QA Agents working in parallel on the same codebase** while you stay in charge as human Lead.

This chapter distills an actual end-to-end sprint executed on `v0.5.0-rc.22`—building a complete **Team Helpdesk & SLA System** across 33 Git commits, 104 numbered acceptance criteria, 68 backend tests, 16 frontend tests, and 218 end-to-end cases. Adapt this topology and prompt kit straight into your own projects.

## 1. Team topology & runtime mix

Avoid dumping five roles into a single noisy chat. **Split by Room, isolate by directory ownership, and match each role to its strongest runtime**:

| Room | Stages owned | Agent | Runtime | Suggested monthly cap | Directory boundary |
| --- | --- | --- | --- | --- | --- |
| `#requirements` | PRD, CRs, acceptance | **Product** | Claude Code | 4 M | `docs/prd.md`, `docs/acceptance-criteria.md`, `docs/changes/` |
| `#architecture` | ADRs, OpenAPI, data model | **Architect** | Codex | 4 M | `docs/adr/`, `docs/api/openapi.yaml`, `docs/data-model.md` |
| `#backend` | API server & unit tests | **Backend** | Codex | 10 M | `server/`, backend receipt script |
| `#frontend` | Console, portal & i18n | **Frontend** | Antigravity / Claude Code | 6 M | `web/`, frontend receipt script |
| `#qa-release` | Contract & Playwright E2E | **QA** | Claude Code | 6 M–12 M+ | `docs/test-plan.md`, `tests/` |

- **Human Lead**: No Agent replaces the Lead—you review milestones in threads, settle ambiguous rules, approve change requests and relay bug repros across Rooms.
- **Mixing runtimes freely**: Because each Agent chooses its own local CLI independently, you can pair Claude Code, Codex, Octos and Antigravity inside one project Space seamlessly.

## 2. Phase 0: Space setup, policies & the capability probe

Spend five minutes on setup before assigning Phase 1:

### 2.1 Create an Agent Space with a Shared project folder

1. Click **`+` → Create a space or room… → Agent space** and name it (e.g., `Helpdesk Project`).
2. **Enable Shared project folder immediately** and enter `helpdesk-demo` (no slashes). Verify `Server-confirmed shared folder: helpdesk-demo` on the completion screen.
3. Create the five private discussion Rooms under that Space, invite human observers/collaborators, and bind each of the five local Agents to its Room.
4. Confirm every Agent has a saved model (**Model & resources**), an enabled **Service**, and configured monthly caps and tool policies (**Limits**). If you select `Full trust` for high-throughput coding, prepend explicit scope rules to every prompt.

### 2.2 Run a read-only capability probe across all five Rooms

Before writing any code, `@mention` each Agent in its Room:

```text
Scope rules: read, write and run commands strictly inside this repository; no network access except installing dependencies; never read secrets or alter system settings.
Pre-flight check — do not write code yet. Please reply with:
1) Your exact working directory (pwd);
2) Whether you can read/write the repo and run git status;
3) Available versions for uv and node;
4) Whether running commands or writing files requires approval.
```

**Why this saves hours**: In two minutes, the probe catches mismatched directories, unsaved models, `Deny high-risk tools` misconfigurations, or missing local toolchains before any real token spend occurs.

## 3. Phases 1 & 2: Lock contracts sequentially

### Phase 1 · Requirements (`#requirements` → `@Product`)

```text
Read README.md in the repository root and complete the requirements stage:
Write docs/prd.md (roles, ticket lifecycle, SLA rules with work-hour pausing, queues, notifications, audit, reports, explicit non-goals)
and docs/acceptance-criteria.md (at least 30 testable items numbered AC-01 onward).
Ask me in this thread about any ambiguous business rules before writing files. Commit via git when done and summarize file paths and AC count.
```

Answer all clarifying questions in one consolidated reply inside the same thread. Once Product commits `docs/prd.md` and `AC-01..AC-86`, review and approve the milestone in the thread.

### Phase 2 · Architecture (`#architecture` → `@Architect`)

```text
Requirements are finalized (docs/prd.md, docs/acceptance-criteria.md).
Complete the architecture stage: docs/adr/0001-architecture.md (with concise architecture and state diagrams),
docs/api/openapi.yaml (covering every AC endpoint), and docs/data-model.md, mapping each AC to endpoints or modules.
Commit via git and post your summary here.
```

## 4. Phase 3: Fan out Backend, Frontend & QA in parallel

Once Architecture is accepted, dispatch all three implementation rooms simultaneously:

- **`@Backend`**: Implement `server/` and migrations per ADR and OpenAPI; tag pytest names with `AC-xx`, commit per module, report progress in `#backend`, and write `.run/receipts/backend-tests.json`.
- **`@Frontend`**: Generate types from OpenAPI and build `web/` (mocking any unfinished endpoints locally with a clear mock list), outputting `.run/receipts/frontend-tests.json`.
- **`@QA`**: Write `docs/test-plan.md`, an AC traceability matrix, OpenAPI contract tests and Playwright E2E suites under `tests/`; mark unfinished app surfaces pending until ready, then produce `.run/receipts/e2e-tests.json`.

**Why three parallel Agents avoid collisions**:
1. Strictly disjoint write directories (`server/`, `web/`, `tests/`);
2. Small, scoped commits staging only each Agent’s own paths;
3. Prompt guardrails—and for sensitive repositories, enforce hard boundaries via **Allow only exact tools/directories** rather than relying solely on prose instructions.

## 5. Phase 4: Absorb a mid-flight Change Request (`CR-001`)

Halfway through Backend and Frontend, inject a realistic change request—for example **CR-001 (automatic SLA escalation to supervisors + bilingual EN/ZH UI and notifications)**:

1. **Update upstream specs first**: `@Product` commits `docs/changes/cr-001.md` (`AC-87..AC-104`) → `@Architect` writes `docs/adr/0002-cr-001.md` and updates `openapi.yaml`. (In real runs, Architect routinely catches subtle contradictions between old and new ACs before a single line of implementation code is wasted.)
2. **Update downstream rooms with Run Control**:
   - On `@Backend`, click **Stop this run** on the active Run Card (stops in under 7 seconds with uncommitted work intact), then send a fresh follow-up referencing ADR 0002.
   - On `@QA`, use **Add to current run** on the active Run Card to steer test placement (e.g., `tests/cr001/`) without restarting the session.

## 6. Phase 5: Cross-room bug handoffs & clean wrap-up

When `@QA` finishes E2E testing and surfaces a frontend or backend bug:

1. Have `@QA` post clear reproduction steps in `#qa-release`.
2. Relay (or **Forward**) the repro steps into `#frontend` or `#backend` with an `@` mention.
3. Once fixed and committed, return to `#qa-release` to re-verify and export final summaries via **MD / PDF**.
4. **Wrap up cleanly**: Inspect final token usage under **Limits** across all five Agents, then permanently retire temporary sprint Agents (**Agent → Retire Agent permanently**). They leave all Rooms cleanly while keeping your Matrix conversation audit trail intact.

Want to share your computer’s coding CLI capacity with teammates who don’t have local CLIs installed? Continue to [Chapter 10: Resource Pools: Sharing Capacity & Approvals](../10-resource-pools/).
