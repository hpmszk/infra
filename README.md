# infra

[![CI](https://github.com/hpmszk/infra/actions/workflows/ci.yml/badge.svg)](https://github.com/hpmszk/infra/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/hpmszk/infra)](https://github.com/hpmszk/infra/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

**One CLI to run all your projects on your own server: deploy, domains, DNS, HTTPS and business email.**
No dashboard, no per-project server config, no API keys to copy around.

```bash
cd ~/projects/my-new-business
infra init      # detects the project, picks a name and a domain
infra deploy    # builds, ships, points DNS, gets HTTPS, checks health, rolls back on failure
```

```
Deploying my-new-business → my-server (203.0.113.10)
→ DNS for my-new-business.com
✓ my-new-business.com → 203.0.113.10
→ Building infra/my-new-business:20261214093012-3f2a1c9 on the server
✓ Image ready on the server
✓ Uploaded .env.production (kept private on the server)
✓ App is healthy
✓ Routed my-new-business.com, www.my-new-business.com
✓ https://my-new-business.com → HTTP 200

Live: https://my-new-business.com  https://www.my-new-business.com
```

## What it does

- **Deploys anything.** It detects Next.js, Vite/React and other static-build apps, Node, Python
  (FastAPI/Flask/Django), Rust, Go, plain static sites, or your own `Dockerfile`, and writes a
  Dockerfile if you don't have one.
- **Runs many projects on one server.** Each project is its own Docker Compose project, bound to
  localhost, with a memory limit, its own volumes and an optional private Postgres. One shared Caddy
  proxy gives every project automatic HTTPS from Let's Encrypt.
- **Deploys safely.** Every deploy is health-checked; a failing release rolls back to the previous
  one automatically.
- **Manages domains and DNS.** It finds where a domain's DNS is hosted and writes records through
  that provider (Vercel DNS, Cloudflare). Other DNS hosts get the exact records to add, which infra
  then checks with live lookups.
- **Sets up business email.** It handles admin@, support@ and hello@: receiving (forwarding or
  mailboxes), sending through [Resend](https://resend.com), and SPF, DKIM and DMARC records, all
  written to DNS and verified.
- **Operates the server.** `infra status` shows memory, CPU, disk, network, containers and
  storage, with advice when resources run short. `infra clean` frees space without touching data.
- **Reuses the sign-ins you already have.** It uses your SSH keys, the OCI CLI, the Vercel CLI and
  `gh`. The few tokens it needs (Resend, Cloudflare) are asked for once and kept in the OS secret
  store, never in files.

## Install

**Prebuilt binary** (macOS and Linux, x86_64 and arm64):

```bash
curl -fsSL https://raw.githubusercontent.com/hpmszk/infra/main/install.sh | sh
```

**With Cargo:**

```bash
cargo install --git https://github.com/hpmszk/infra --tag v0.1.1
```

**From source:**

```bash
git clone https://github.com/hpmszk/infra && cd infra && cargo install --path .
```

Shell completions: `infra completions zsh > ~/.zfunc/_infra` (also `bash`, `fish`, `elvish`, `powershell`).

## Requirements

| Where | What |
|---|---|
| Your computer | `ssh`, the `docker` CLI (Docker Desktop optional: local builds are faster), `dig`, `whois`, `curl`. macOS or Linux. |
| Server | Ubuntu/Debian with Docker Engine and Compose v2, reachable over SSH with a key, and a user in the `docker` group with `sudo`. An [Oracle Cloud Always Free](https://www.oracle.com/cloud/free/) VM works well. |
| Optional | The OCI CLI (finds your Oracle VMs; start/stop/reboot), the Vercel CLI (Vercel DNS), a Resend account (sending email). |

## Quick start

```bash
infra setup                  # finds your server, installs the shared HTTPS proxy (once)
infra domain add example.com # optional: register a domain you own with infra
cd ~/projects/my-app
infra init                   # name, address, port, database, persistent files
infra deploy
infra email setup example.com
```

See [Getting started](docs/getting-started.md) for the full walk-through.

## Commands

| Command | What it does |
|---|---|
| `infra setup` | Finds your server and installs or updates the shared proxy |
| `infra doctor` | Shows which tools and sign-ins are available |
| `infra login <vercel\|cloudflare\|resend\|oci>` | One-time sign-in to a provider |
| `infra init` | Connects the project in this folder |
| `infra deploy [--build local\|server] [--skip-dns]` | Builds and deploys it |
| `infra env` | Uploads `.env.production` and restarts the project |
| `infra status` / `infra projects` | Server resources, and every project |
| `infra logs [p] [-f] [-n N]` | Shows a project's logs |
| `infra restart` / `stop` / `start [p]` | Lifecycle |
| `infra destroy <p> [--purge]` | Removes a project; data is kept unless `--purge`, which backs it up first |
| `infra clean` | Removes old releases, stopped containers and build cache, never data |
| `infra server status\|setup\|ssh\|start\|stop\|reboot` | The server itself |
| `infra domain add\|list\|check\|point` | Domains and DNS |
| `infra email setup\|status\|key` | Business email |
| `infra completions <shell>` | Prints shell completions |

The full reference with examples is in [docs/commands.md](docs/commands.md).
Add `-y` to accept defaults. It never approves deletions, and never approves DNS changes that remove records.

## Documentation

- [Getting started](docs/getting-started.md): from a fresh server to a live site
- [Commands](docs/commands.md): every command and option
- [Authentication](docs/authentication.md): which sign-ins are reused, and where secrets live
- [Email](docs/email.md): receiving, sending with Resend, SPF, DKIM and DMARC
- [Architecture](docs/architecture.md): what runs where, isolation, routing, releases
- [Troubleshooting](docs/troubleshooting.md)
- [Contributing](CONTRIBUTING.md) · [Security](SECURITY.md) · [Changelog](CHANGELOG.md)

## Status

`infra` is young (0.x). It is used against real servers, but expect rough edges and command changes
before 1.0. Issues and pull requests are welcome.

## License

[MIT](LICENSE)
