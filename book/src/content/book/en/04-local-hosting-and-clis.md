---
lang: en
chapterSlug: "04-local-hosting-and-clis"
chapter: 4
part: part-1
title: "Local Hosting & the 4 Coding CLIs"
subtitle: "Turn your computer into a local Agent host and auto-discover signed-in Codex, Claude Code, Octos and Antigravity CLIs without copying API keys."
description: "Explains local Hosting setup, background daemon persistence, auto-discovery and minimum versions for all four supported CLIs, PATH troubleshooting and per-profile Disconnect."
readingMinutes: 6
tags:
  - Hosting
  - Auto-discovery
  - Codex
  - Claude Code
  - Octos
  - Antigravity
screenshots:
  - cli-autodiscovery
---

In Hagency, coding work runs on the **owner’s computer**, not on the server. Before creating a personal local Agent or publishing a resource pool, make sure two prerequisites are in place:

1. This computer is set up for **Hosting** under your active account;
2. At least one supported local coding CLI is installed, up to date, and signed in locally.

## 1. Enable local Hosting

Click **Agent** in the left rail, then open **Hosting** in the top-right header of the Agent panel:

- **First-time setup**: Click **Set up hosting**, finish the browser authorization flow, and start the hosting service (**Start hosting service**).
- **Survives quitting the app (macOS)**: On macOS, hosting runs as a dedicated LaunchAgent (`owner-daemon`). Quitting the Hagency Desktop window does **not** interrupt active Agent runs—progress updates and final answers continue arriving in your Matrix rooms.
- **Windows & Linux**: Hosting runs inside the application process; let active runs complete before closing the window.
- **Stopping explicitly**: Use **Pause / Resume / Stop hosting** whenever you want to halt local execution cleanly. Never trigger **Hosting Setup** from a secondary isolated test profile on a machine that already has an installed Hagency Desktop service.

## 2. Auto-discovery across 4 local coding runtimes

Starting with `v0.5.0-rc.22`, Hagency Desktop automatically locates installed coding CLIs across macOS, Linux and Windows—including launches from Finder, Dock, Start Menu and background services—and reuses your existing local CLI sign-ins directly.

| Runtime | Minimum version | Sign-in reuse | Highlights |
| --- | --- | --- | --- |
| **Codex** | `≥ 0.167.0` | Reuses local Codex login (separate login mode also available) | Supports Live web search and serialized multi-Agent shared workspace editing |
| **Claude Code** | `≥ 2.1.322` | Sign in locally first; Hagency exposes Sonnet / Opus / Haiku aliases and effort tiers | Shared and pooled runs execute under Seatbelt / container confinement without loading owner hooks |
| **Octos** | Local profile configured | Auto-discovers all local Octos profiles (distinct profiles for the same model stay separate) | Great for local models, self-hosted endpoints and custom provider routing |
| **Antigravity (`agy`)** | `≥ 1.5.16` (ACP v1) | Reuses local `agy` login over ACP v1 | Multi-step coding generation with configurable reasoning effort |

> **Zero credential copying**: Tokens and API keys remain inside each CLI’s native credential store. Hagency persists only your account’s connection preference.

## 3. Quick terminal preflight check

Before opening the New Agent form, take 30 seconds to check which binaries appear first on your `PATH`:

```sh
which codex && codex --version
which claude && claude --version
which agy && agy --version
```

### Real-world gotcha: an older CLI shadowing a newer install on `PATH`

One of the most frequent setup snags in live testing happens when an outdated global package (for example an older `codex 0.152.0` installed under global `pnpm`) appears earlier in `PATH` than a newer installation.

If the daemon resolves a binary older than the minimum version, enrollment or Agent creation will refuse it. To fix:

1. Inspect every matching binary with `which -a codex` (or `where codex` on Windows).
2. Upgrade or uninstall the outdated binary that appears first.
3. Return to Hagency’s **Model & resources** or **Coding Agents** view and click Refresh—the updated version is detected immediately.

## 4. What Connect and Disconnect actually do

Under **Model & resources → Advanced settings**, you will see **Connect my local account** and **Disconnect local account**:

- **Connect**: Links your current Matrix account in Hagency to your existing local CLI sign-in.
- **Disconnect**: Only removes that Hagency-side association for the active Matrix account. It **never** logs you out of your everyday terminal CLI.
- **Account-scoped persistence**: Disconnecting a CLI under Account A never affects Account B on the same computer.

With local hosting active and at least one CLI ready, move straight to [Chapter 05: Create Your First Personal Agent](../05-create-first-agent/).
