---
lang: en
chapterSlug: "06-projects-spaces-rooms"
chapter: 6
part: part-2
title: "Agent Spaces, Discussion Rooms & Shared Project Folders"
subtitle: "Organize people and specialized Agents inside a Matrix Space and connect every room to one shared project directory."
description: "Walks through the 3-step Space/Room wizard, setting a shared project folder at creation time, binding existing Agents, @ mention rules, and Project Access policies."
readingMinutes: 8
tags:
  - Agent Space
  - Shared folder
  - Room bindings
  - Mentions
---

When work grows beyond a solo private chat—whether two teammates sharing one Agent or five specialized Agents collaborating on a codebase—create an **Agent Space** and split discussions into purpose-built Rooms (such as `#requirements`, `#architecture`, `#backend`, `#frontend`, and `#qa-release`).

## 1. The 3-step creation wizard

Click **`+` → Create a space or room…** beside the chat search bar and choose one of three types:

| Choice | Best for | Result |
| --- | --- | --- |
| **Ordinary space** | Organizing human-only chat rooms without Agents | Create rooms inside and invite teammates |
| **Agent space** | Human + Agent project collaboration | Automatically registers as a Hagency Project and supports a Shared project folder |
| **Chat room** | An actual conversation room | Requires choosing a parent Space first; rooms under an Agent Space register to the Project automatically |

> **Spaces are not chat rooms**: Joining a Space never automatically joins its child Rooms. Each Room maintains its own membership, invite permissions and end-to-end encryption setting.

Already have an ordinary Space you want to convert? Open the wizard’s **Manage space** tab and click **Register this space as an Agent project**.

## 2. Shared project folders: configure at creation time!

If you want all local Agents bound to an Agent Space on your computer to share **one unified workspace folder**, remember this crucial rule learned directly in live testing:

> **Timing matters**: Enable **Shared project folder** and enter its folder name **while creating the Agent Space** (or before registering an existing Space as a project). Once a Space is registered as a project, **Manage space** displays the server-confirmed folder name as read-only and does not offer a way to attach or change it afterward.

### Folder naming and location rules

- **Name only (no slashes)**: Up to 64 characters, no `/` or `:`, and cannot begin with `.`.
- **Where it is created**: The completion screen confirms `Server-confirmed shared folder: <name>`. On the first Agent run inside any Room of that Space, Hagency creates the directory on your machine at:

```text
~/Hagency Projects/<folder-name>
```

- **Working with an existing repository**: Clone or copy your repository skeleton into `~/Hagency Projects/<folder-name>` once initialized so every bound Agent in that Space opens inside the exact same repo.

### Alternative: sharing an existing absolute directory across local Codex Agents

If your repository already lives elsewhere (e.g., `~/Projects/my-app`) and you prefer not to move it:

1. In each Agent’s **Model & resources → Advanced settings**, save the exact same existing absolute path.
2. For local **Codex** Agents that need write access, open **Service → Advanced service options**, verify the displayed directory, check the confirmation allowing this Agent to edit the workspace across current and future Rooms, and restart the service.
   - Workspace access defaults to read-only; “Ask owner” alone does not unlock writes.
   - Concurrent updates across Codex Agents are serialized with read-version checks (UTF-8 files up to 128 KiB). External editors do not participate in that lock, so avoid editing the exact same file simultaneously by hand.

## 3. Adding Rooms, inviting teammates & binding Agents

1. **Create Rooms**: Run **`+` → Create a space or room… → Chat room**, select your Agent Space as parent, and keep default E2EE enabled as needed.
2. **Invite teammates**: Use **Chat info → Members → Invite people**. Remind teammates to accept both the Space invite and the individual Room invites.
3. **Bind existing Agents** (never creates duplicate identities) via either entry point:
   - **From the Room**: Open **Chat info → Members → Add agent** and pick from your active local or pooled Agents.
   - **From the Agent**: Open the Agent’s **Agent** tab → **Add Room binding**, choose the exact Project and Room, and submit.
   - **Prerequisite**: The Agent owner must already be a member of the Space and Room with project admission rights. If a brief server hiccup leaves the room preflight list empty, **Add Room binding** from the Agent detail lets you bind directly by Project and Room ID.

> **One Project per Room**: A Room already registered under Project A cannot be re-registered under Project B (`room_already_registered`). Create fresh Rooms inside the new Agent Space instead.

## 4. Mention (`@`) and thread reply rules

Local and pooled Agents follow identical triggering semantics:

- **Owner private chat (just you and the Agent)**: Send messages directly—no `@` needed.
- **Shared Rooms (any room with another human member)**: **Everyone—including the owner—must select the Agent from the real `@` mention completion menu**, including thread follow-ups. Typing plain text without selecting the mention pill does not trigger the Agent.
- **Optional convenience — Auto-reply in thread**: In **Agent detail → Advanced Room settings**, select a shared Room and enable **Auto-reply in the same topic/thread** under Room reply behavior. Once a thread is activated by an `@` mention, follow-ups from any member inside that thread no longer need `@`; new top-level topics still require `@`.

## 5. Project Access policy & Service pause

Project and Room administrators can govern Agent admission under **Agent spaces → View details → Access**:

- **Project scope**: Allow Project members by default, or restrict to specified Project members.
- **Room scope**: Inherit Project permissions, restrict to specified Room members, or disable new Agent connections.
- **Blocklist wins**: When both Allowed and Blocked MXID lists are configured, Blocked always takes precedence.
- **Service pause**: Administrators can pause Agent services across a Project or Room independently. Lifting an admin pause never auto-resumes a binding that the Agent owner paused manually.

Before opening the Room to teammates, lock down budgets and tool boundaries in [Chapter 07: Quotas, Permissions & Human Approvals](../07-quotas-permissions-approvals/).
