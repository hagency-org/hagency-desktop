---
lang: en
chapterSlug: 01-overview
chapter: 1
part: part-1
title: "Meet Hagency Desktop"
subtitle: "Understand the clear boundaries between the native client, local owner daemon, coding CLIs and Hagency Server before you begin."
description: "Introduces the Hagency Desktop architecture, local vs server responsibilities, desktop navigation, and the three workspaces inside the Agent panel."
readingMinutes: 5
tags:
  - Architecture
  - Core concepts
  - Workspaces
diagram: architecture
screenshots:
  - desktop-agent-manager
  - workspace-chooser-zh
---

Hagency Desktop is a native Rust and Makepad client for Hagency servers. It brings **Matrix conversations**, **Project Spaces**, and **locally executed AI coding Agents** into one desktop application so developers and teams can assign work, approve tool calls, follow progress and ship results in the same room.

Spending three minutes on the mental model below will save you from ever guessing where a setting lives.

## What is managed where

Hagency keeps collaboration state and local model execution strictly separated:

| Layer | Component | Owns | Explicitly does not own |
| --- | --- | --- | --- |
| Native workspace | **Hagency Desktop** | Matrix chat, Spaces & Rooms, E2EE recovery, Agent settings and approval UI | Never uploads your local CLI credentials to the server |
| Local engine | **Owner Daemon** | CLI auto-discovery, Agent execution, three-layer policies, postpaid ledger, background survival when quitting the window | Never transfers ownership or copies ledgers across computers automatically |
| Coding runtime | **Codex / Claude Code / Octos / Antigravity** | Workspace reads/writes, controlled tool calls and model inference | Requires zero API key copying into Hagency |
| Integrated server | **Hagency Server** (Palpo + Pasion) | Pasion OAuth sign-in, Matrix rooms & encrypted transport, Agent identities, Room bindings and pool admission | Does not approve local models, directories or owner tool policies |

> **Core boundary**: Every personal Agent is permanently owned by its creator. Moving execution to another machine changes the *execution device* only—it never transfers ownership, duplicates local quotas or clears settled token usage.

## Main desktop navigation

The left sidebar gives direct access to six core views:

- **All Rooms**: Direct messages, group rooms, invitations and Space trees. The **`+`** menu beside the search bar creates Spaces or rooms, launches the Article editor, and opens room discovery.
- **Contacts**: Your direct-message contacts and user directory search (same server or federated Matrix IDs).
- **Agent**: Opens the docked **Hagency Agent workspace**. A red indicator appears whenever your account has pending permission requests or pending server-admin admission reviews.
- **Moments**: Activity feed shared with your DM contacts.
- **Mini apps**: Built-in apps and permission-sandboxed mini apps. On wide desktop layouts, Hagency Agent lives directly in the left rail; on narrow/mobile layouts, find Hagency under **Discover → Mini apps**.
- **File Transfer**: A private self-only room for staging notes and files across your devices.

Two high-frequency controls live in the top bar of the docked Agent pane:

- **Hosting**: Verify whether this computer hosts the current account and manage the background owner daemon.
- **Open in a new window**: Pop the Agent workspace into an independent window alongside your rooms. Click **Dock back** at any time to return it to the main window with pages and unsaved drafts intact.

## Three workspaces inside the Agent panel

Opening **Agent** for the first time presents three role cards. One account can switch between workspaces at any time via the top-right role menu, bounded by actual permissions:

1. **Agent manager (Applicant)**: Your primary workspace for using Agents. Tabs are **Home / Agents / Pools / Work**—create and manage local personal Agents, browse and apply to shared resource pools, and inspect local tasks and task graphs.
2. **Resource Owner**: Your workspace for sharing local capacity. Opens directly to **Coding Agents / Pools / Requests**—enroll auto-discovered local CLIs as pools, publish periodic quotas and allowlists, and review incoming applications or tool approvals.
3. **Server Admin**: Enabled only when your account holds server admission rights (`canAdmitResources`). Tabs are **Home / Approvals / Connections / Manage**—review resource-pool admission requests without ever seeing owner credentials, usage ledgers or private chat contents.

## Where to go next

- Self-hosting a server for your team? Start with [Chapter 02: Deploy Hagency Server (Self-Hosting)](../02-deploy-server/).
- Installing for the first time? Continue to [Chapter 03: Install, Sign In & Multi-Account Setup](../03-install-and-signin/).
- Already signed in and ready to connect local CLIs? Jump to [Chapter 04: Local Hosting & the 4 Coding CLIs](../04-local-hosting-and-clis/).
