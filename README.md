# infra

One CLI for every project: deploy, domains, DNS, HTTPS, business email and the server itself.
No dashboard, no per-project server config, no API keys to copy around.

```bash
cd ~/projects/my-new-business
infra init        # detects the project, asks for a name and a domain
infra deploy      # builds, deploys, points DNS, gets HTTPS, checks it's healthy
```

## Install

```bash
cargo install --path cli       # puts `infra` in ~/.cargo/bin
infra setup                    # once: finds your server, installs the shared HTTPS proxy
```

`infra setup` lists your Oracle Cloud instances through the OCI CLI's existing sign-in. It finds the
one you can already SSH into, using your `~/.ssh/config` aliases and keys, and records it in
`~/.config/infra/config.toml`. Nothing secret is stored there.

## Commands

| | |
|---|---|
| `infra init` | Connect the project in this folder. It detects Next.js, Vite/React, Node, Python (FastAPI/Flask/Django), Rust, Go, static sites, or your own Dockerfile. Writes `infra.toml`, plus a `Dockerfile` if you have none. |
| `infra deploy` | Build, ship, start, health-check, route and get HTTPS. Rolls back to the previous release if the new one is unhealthy. |
| `infra env` | Upload `.env.production` and restart (it is never committed and lives on the server with mode 600). |
| `infra status` | CPU, RAM, swap, disk, network, containers, Docker storage, with advice when resources are tight. Also lists projects. |
| `infra projects` | Every project, its state, URL, memory use and deploy time. |
| `infra logs [p] [-f]` | Logs (default: the project in this folder). |
| `infra restart / stop / start [p]` | Lifecycle. |
| `infra clean` | Remove old releases, stopped containers and build cache. Never volumes or databases. |
| `infra destroy <p> [--purge]` | Remove a project. Volumes are kept unless `--purge`; it asks you to type the names, and backs up to `/opt/infra/backups` first. |
| `infra domain add <d>` | Check registration (whois), find the DNS host, connect to it with your existing sign-in, and attach the domain to this project. |
| `infra domain list / check <d> / point <host>` | Where each domain points, HTTPS status, email records; point a host at the server. |
| `infra email setup <d>` | admin@ / support@ / hello@: receiving, SPF, DKIM, DMARC, and sending (optional). |
| `infra email status <d>` / `infra email smtp [--copy]` | Check email DNS; SMTP settings (the password only goes to the clipboard). |
| `infra server status / setup / ssh / start / stop / reboot` | The VM. start/stop/reboot go through Oracle Cloud. |
| `infra doctor` | Which tools and sign-ins are available. |

Add `-y` to accept defaults. It never approves deletions, and never approves DNS changes that remove records.

## How sign-in works (no API keys to manage)

| Provider | What infra reuses | One-time step if missing |
|---|---|---|
| Oracle Cloud | `~/.oci/config` from the OCI CLI | `infra login oci` (browser) |
| Server | your SSH key and `~/.ssh/config` alias | none |
| GitHub | `gh` CLI sign-in | `gh auth login` |
| Vercel DNS | the Vercel CLI's own session | `infra login vercel` (browser) |
| Cloudflare DNS | a token in the macOS Keychain | `infra login cloudflare`. Cloudflare's CLI sign-in cannot edit DNS, so this one needs a token, created once. |
| Namecheap BasicDNS / others | nothing (no usable API) | infra prints each record, then confirms it with DNS lookups |
| SMTP for sending | created through the OCI CLI, stored in the Keychain | none |

Registrar and DNS host are different things. A domain registered at Namecheap may have its
DNS served by Vercel; records are then changed at Vercel. Namecheap's API needs an account
balance threshold and a whitelisted IP, so it is not used.

## Email: what's actually free

| Need | Recommendation | Cost |
|---|---|---|
| Receive at admin@/support@/hello@ into an inbox you already have | **Forward Email** free plan. Configured purely by DNS, so there's no account. Note: the free plan puts the destination address in a public DNS record. | $0 |
| Real mailboxes | **Zoho Mail Forever Free** (up to 5 users, web and mobile apps, no IMAP). | $0 (Mail Lite ~$1/user/mo for IMAP) |
| Send as the domain (apps, Gmail "Send mail as") | **OCI Email Delivery**, set up through your Oracle sign-in: DKIM, approved senders, SMTP. The free allowance is small (Oracle documents 200/day for trial accounts; Always Free is reportedly ~100/day). | $0 at low volume |
| Self-hosted mail server | Not recommended. OCI blocks outbound port 25 by default, cloud IPs have poor reputation, and a 1 GB VM can't run a full mail stack. | |

## Architecture

```
Mac: infra (Rust) ── ssh (your key, multiplexed) ──▶ your server (e.g. OCI Always Free, Ubuntu 24.04)
  ├─ builds with local Docker when it's running         /opt/infra/proxy     Caddy, host network, :80/:443, automatic HTTPS
  │  (docker save | ssh docker load), else on the       /opt/infra/projects/<p>/  compose.yaml  .env (600)  db.env (600)  project.json
  │  server via DOCKER_HOST=ssh://<server>                 /opt/infra/backups   archives taken before anything is deleted
  ├─ Vercel / Cloudflare APIs for DNS                   each project: own compose project, 127.0.0.1:<port>, memory cap,
  └─ OCI CLI for instances and Email Delivery                         own volumes and optional private Postgres
```

* **Isolation:** each project is its own compose project, bound only to localhost, with a memory limit and log rotation. Postgres is per project, so one project can't break another's data.
* **Routing:** one file per project in `/opt/infra/proxy/sites/`. The config is validated before reload, and the previous file is restored if Caddy rejects it.
* **Releases:** the current and previous images are kept on the server for rollback; older ones are pruned.
* **The 1 GB server:** next to the default memory caps (Next 384 MB, Python 320 MB, static 64 MB, Postgres 192 MB) there is 4 GB of swap. Heavy builds (Next, Rust) run on your Mac when Docker Desktop is running; infra offers to start it.


## Legacy

`infra-legacy` is the earlier bash tool. It provisions an ARM A1 VM with Terraform
(`./infra-legacy up --retry`, which waits for A1 capacity). Its other commands are superseded. If you
get an A1 instance, run `infra setup` and pick it; builds then run natively on arm64.
