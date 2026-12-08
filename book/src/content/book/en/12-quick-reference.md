---
lang: en
chapterSlug: "12-quick-reference"
chapter: 12
part: part-4
title: "Quick Reference, Shortcuts & Glossary"
subtitle: "Bookmark this page to jump straight to any UI entry, keyboard shortcut, slash command or bilingual term."
description: "At-a-glance task-to-path lookup table, desktop shortcuts, Matrix slash commands, and English/Chinese UI terminology reference."
readingMinutes: 5
tags:
  - Quick reference
  - Shortcuts
  - Slash commands
  - Glossary
---

Keep this page bookmarked for fast lookup during everyday work in Hagency Desktop.

## 1. “I want to…” task lookup

| Goal | Where to go in Hagency Desktop |
| --- | --- |
| Check local hosting or start the background daemon | Sidebar **Agent** → top-right **Hosting** |
| Create a new personal local Agent | **Agent → Agent manager → My Agents → Add Local Agent → New local agent** |
| Open an Agent’s owner private chat | **Agent → My Agents → select Agent → Agent tab → Open private chat** |
| Change model, reasoning effort, web search or workspace | **Agent detail → Model & resources** (stop and start Service to apply) |
| Cap token usage for one Room or one teammate | **Agent detail → Limits** → choose **One Room** or **One member in a Room** |
| Change high-risk tool policy (`Ask / Exact / Full trust`) | **Agent detail → Limits** → High-risk tools |
| Approve or reject pending requests / tool calls | In-chat approval card, or **Agent detail → Service → Pending approvals** |
| Create a team project with a shared local folder | Chat list **`+` → Create a space or room… → Agent space** (enable Shared project folder on creation) |
| Bind an existing Agent to a discussion Room | Room **Chat info → Members → Add agent**, or **Agent detail → Add Room binding** |
| Enable auto-reply inside an activated group thread | **Agent detail → Agent → Advanced Room settings → Room reply behavior** |
| Publish local CLI capacity as a Resource Pool | **Agent → role menu → Resource Owner → Coding Agents** → enroll & publish in **Pool detail** |
| Request a pooled Agent from a teammate’s pool | **Agent → Agent manager → Pools → Request Agent** |
| Approve pool server admission (Server Admin) | **Agent → role menu → Server Admin → Approvals** |
| Pop out the Agent workspace / dock it back | Agent panel header **Pop-out icon** / window header **Dock back** |
| Add or switch saved accounts | **Settings → Account → Saved Accounts** |
| Back up or restore E2EE recovery keys | **Settings → Account → Encryption and recovery** |
| Copy, forward or export an Agent reply | Action bar beneath the reply (**Copy / Forward / MD / PDF**) |

## 2. Desktop keyboard shortcuts

| Shortcut | Action |
| --- | --- |
| `Cmd/Ctrl + =` | Zoom UI in |
| `Cmd/Ctrl + -` | Zoom UI out |
| `Cmd/Ctrl + 0` | Reset UI zoom to `100%` |
| `Enter` / `Cmd+Enter` | Send message (follows your Preferences send-key setting) |
| `↑` (empty composer) | Edit your last sent message |
| `@` | Open real member & Agent mention completion menu |
| `#` | Open room mention completion menu |
| `Esc` | Dismiss dropdown popovers, info tooltips, dialogs and supported native sheets |
| `Tab` | Move focus across native confirmation buttons & sliders (arrow keys / `Home` / `End` adjust sliders) |
| `Shift + Click` | Skip secondary confirmation on invite dialogs |
| `Cmd/Ctrl + K` (in this handbook) | Open instant handbook search |

## 3. Chat slash commands

Start any message with `/` to invoke built-in commands (prefix with `//` to send a literal leading slash):

| Command | Effect |
| --- | --- |
| `/dm @user:server` | Start or open a direct message with a user |
| `/invite @user:server` | Invite a user to the current Room |
| `/whois @user:server` | Inspect user session details |
| `/nick <name>` | Change your display nickname in the current Room |
| `/me <action>` | Send an emote / third-person action |
| `/notice <text>` | Send a notice-styled message |
| `/spoiler <text>` | Send a click-to-reveal spoiler message |
| `/plain <text>` / `/html <text>` | Send plain text or raw HTML |
| `/block @user:server` / `/unblock @user:server` | Block or unblock a user |
| `/leave` | Leave the current Room |

## 4. Bilingual UI & concept glossary

| English term | Chinese UI term | Meaning |
| --- | --- | --- |
| Agent space / Project | Agent 空间 / 项目 | Matrix Space registered as a Hagency Project, optionally bound to a shared project folder |
| Discussion Room | 讨论房间 / 聊天室 | Individual Matrix conversation inside a Space with independent membership and E2EE |
| Local Agent | 本地 Agent | Personal Agent executed directly on your own computer |
| Resource Pool | 资源池 | Owner-published model quota shared with allowlisted teammates |
| Hosting | 资源托管 | Local `owner-daemon` service that executes your Agents on this computer |
| Agent manager / Applicant | Agent 管理者 / 申请者 | Workspace for managing personal Agents and applying to resource pools |
| Resource Owner | 资源所有者 / 资源方 | Workspace for enrolling pools, publishing quotas and reviewing applications |
| Server Admin | 服务器管理员 | Workspace for approving server pool admissions and inspecting connections |
| Owner private chat | 主人私聊 | 1-on-1 private Room created automatically for a local Agent (no `@` needed) |
| Run card | 运行控制卡 | Live card during an active turn offering **Add to current run** and **Stop this run** |
| Approval card | 权限审批卡 | Structured owner decision card (`Approve once / Session / Deny`) |
| Postpaid ledger | 先用后计费账本 | Local usage ledger that checks limits before starting a turn and settles actual usage afterward |
| Retire permanently | 永久停用 Agent | Permanently halts all services and leaves all Rooms while keeping Matrix identity for audit |
| Resume original request | 恢复原请求 | Reconciles an interrupted write operation idempotently using its original `commandId` |
