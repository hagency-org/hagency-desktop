---
lang: en
chapter: 2
part: part-1
chapterSlug: "02-deploy-server"
title: "Deploy Hagency Server (Self-Hosting)"
subtitle: "Self-host the integrated Rust server with three PostgreSQL databases, Pasion auth, and a TLS reverse proxy."
description: "Covers Hagency Server architecture (embedded Palpo, Pasion, and management UI), Docker bootstrap command, protected admin setup, resource-pool feature gates, and version alignment."
readingMinutes: 5
tags: ["Deployment", "Hagency Server", "Docker", "PostgreSQL", "TLS"]
screenshots: []
---

If your team already operates a Hagency Server and gave you its URL, skip straight to [Chapter 03: Install Desktop & Pasion Sign-in](../03-install-and-signin/). Follow this chapter when deploying a dedicated Server for your organization.

## 1. Architecture: One Process, Three Databases

Hagency Server is an integrated Rust service that embeds **Palpo (Matrix core), Pasion (OAuth / PKCE authentication), and the management web UI** together:

| Component | Responsibility | Key notes |
| --- | --- | --- |
| **Hagency Server** | Matrix messaging, Pasion auth, Project/Agent/Pool management APIs | Built-in integrated Agent Appservice; no per-Fleet registration |
| **PostgreSQL (3 DBs)** | Single PostgreSQL instance hosting isolated databases | Holds separate `Hagency`, `Palpo`, and `Pasion` databases |
| **TLS Reverse Proxy** | Terminates HTTPS and proxies requests to Server | Required for production domains and Pasion OAuth callbacks |

> **Do not substitute standalone Palpo**: A generic Matrix or standalone Palpo server does not expose Hagency management APIs or Pasion discovery, so Desktop sign-in rejects it. Do not use retired Node installers or legacy Fleet callback setups either.

## 2. Bootstrap Configuration with Docker

Clone `hagency-server` and generate configuration for your own public origin and server name (replace the example domain with yours):

```bash
git clone https://github.com/hagency-org/hagency-server.git
cd hagency-server

# Review README.md and docs/guide.md first for toolchain & asset prerequisites
just init-docker \
  --origin https://matrix.example.org \
  --server-name matrix.example.org
```

Before starting the stack, confirm:

1. **Origin & DNS**: `--origin` resolves over HTTPS from every team member's Desktop client and matches your `--server-name`.
2. **PostgreSQL & Assets**: Prepare PostgreSQL, Pasion resources, and built frontend assets per `docs/guide.md`.
3. **Bootstrap Administrator**: Create the first admin account through a **protected password file** rather than leaving secrets in shell history or tracked config files.

## 3. Feature Gates & Resource Pool Switches

Management behavior and resource-pool sharing use separate configuration gates—enable only what your deployment needs:

- **`HAGENCY_ENABLE_RESOURCE_POOLS`**: Turns on default resource-pool and admission behavior so Owners can publish pools and teammates can request Agents.
- **Explicit TOML Precedence**: Explicit TOML settings always override environment-variable defaults.
- **Self-Registration Gate**: If Pasion declares registration support, Desktop shows a **Create account** button (`prompt=create`); when disabled on Server, the button stays hidden automatically.

## 4. Post-Deployment Verification & Version Alignment

Once Server and your TLS reverse proxy are up, verify these four items before inviting teammates:

1. **TLS & Discovery**: Confirm `https://matrix.example.org` serves a valid certificate and advertises Hagency protocol discovery.
2. **Desktop Sign-in Test**: Install Desktop ([Chapter 03](../03-install-and-signin/)), enter your origin, and confirm the Pasion browser OAuth callback completes cleanly.
3. **Admin Approvals**: Sign in with the bootstrap admin account to verify pool admission controls (if enabled).
4. **Match Versions Across All Three**: Use matching **Hagency Desktop, local owner daemon, and Hagency Server** releases, and read forward-only migration notes + back up PostgreSQL before upgrading.

Next: continue to [Chapter 03: Install Desktop & Pasion Sign-in](../03-install-and-signin/).
