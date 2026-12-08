---
lang: en
chapterSlug: "05-create-first-agent"
chapter: 5
part: part-2
title: "Create Your First Personal Agent"
subtitle: "Create a named personal coding Agent in three minutes—no Project or group room required—and start working right inside its private chat."
description: "Step-by-step guide to creating a local Agent, understanding all four Agent detail tabs, starting your first private conversation, and moving execution between devices."
readingMinutes: 7
tags:
  - Personal Agent
  - Private chat
  - Model & resources
  - Service
---

You do **not** need to create a Project Space, invite teammates or publish a resource pool before using your first Agent. A personal local Agent exists independently as a server-wide identity owned by you and automatically gets a private 1-on-1 chat room.

## 1. Open the creation form

1. Click **Agent** in the left sidebar and enter the **Agent manager** workspace.
2. Open the **Agents (My Agents)** tab.
3. Whenever this computer hosts your active account, **Add Local Agent** (or **+ Local Agent**) appears at the top. Click it to open the native **Local agents** panel, then choose **New local agent**.

> Don’t see the button? Check **Hosting** in the panel header first—local Agents can only be created on a computer currently hosting your account.

## 2. Configure the new Agent

Fill in five straightforward fields:

1. **Agent name**: Give it a recognizable name such as `Atlas`, `Reviewer`, or a role name like `Backend Helper`.
2. **Coding agent**: Select from auto-discovered `Codex`, `Claude Code`, `Octos`, or `Antigravity` and confirm the local account status is connected.
3. **Model**: Pick from the real catalog returned by the installed CLI (defaults are labeled). Click **Refresh available models** if the list hasn’t loaded yet.
4. **Reasoning effort**: Pick a supported effort tier (for Octos, reasoning follows the selected Octos profile).
5. **Live web search**: Enabled by default (hidden for Octos). This preference belongs to the Agent and applies across all of its bound rooms; local shell network access stays controlled independently.

Click **Create local agent**. Desktop runs the setup pipeline in sequence: create permanent identity → prepare private workspace → save model profile → start local service → set up the owner private chat.

## 3. A 10-second pre-chat check (field-tested tip)

Before sending your first prompt, open the new Agent’s detail view and verify two things—this avoids the most common “why didn’t my first message reply?” moment:

- Under **Model & resources**, verify that your model and reasoning effort are saved (especially for newly created Codex Agents: if the page notes no model is saved yet, click **Save local model profile** once).
- Under **Service**, confirm the status shows **Running / Enabled** on this device. If it reads **Not running**, click **Start responding**.

## 4. The four Agent detail tabs

Every local Agent’s settings are organized into four focused tabs:

| Tab | What it controls | Common actions |
| --- | --- | --- |
| **Agent** | Identity state, execution device, private chat and Room bindings | Open private chat, turn on one-way E2EE, add Room binding, pause/resume, retire permanently |
| **Model & resources** | Local CLI runtime, account link, model, reasoning effort, web search, workspace | Change model or workspace path, prepare private workspace, disconnect local account |
| **Limits** | Three-layer token ceilings, reset cycles, request mode and tool policy | Set limits for Entire Agent, One Room, or One member in a Room |
| **Service** | Start/stop responding, connected room statuses, shared write opt-in, pending approvals | Start/stop service, pause/resume individual rooms, approve or reject tool calls |

> **When changes take effect**: After saving a different model, workspace or web-search setting, **Stop responding** and **Start responding** again so the running worker picks up the updated profile. Switching runtime types also requires stopping the service first.

## 5. Send your first task in the private chat

On the **Agent** tab, click **Open private chat** (if it is still provisioning, wait a moment for automatic retry or click **Set up / retry private chat**).

Working in the owner private chat is frictionless:

- **No `@` required**: As long as only you and the Agent are in this private room, every message triggers a response directly.
- **Flexible context**: Regular top-level messages share one continuous conversation context; starting a Matrix **Thread** isolates that sub-topic into its own provider context.
- **👀 reaction**: As soon as a model turn actually begins, the Agent adds an `👀` reaction to your message and displays a live Run Card.
- **One-way E2EE**: You can enable end-to-end encryption for the private chat from the Agent tab. Once enabled, it cannot be turned off.

## 6. Moving execution to another machine: Handle on this device

If you work across two computers (say a studio desktop and a laptop):

1. Sign in with the same account on the new machine and ensure **Hosting** is enabled.
2. Open the Agent’s **Agent** tab and locate **Handle on this device**.
3. Check the explicit confirmation (acknowledging that configs and local ledgers do not copy over automatically and unknown runs will not be replayed), then confirm.
4. Review **Model & resources** on the new device, save your local profile, and start responding.

Ready to bring your Agent into a shared project with teammates? Continue to [Chapter 06: Agent Spaces, Discussion Rooms & Shared Project Folders](../06-projects-spaces-rooms/).
