# Command reference

Global option: `-y, --yes` answers yes to ordinary confirmations and takes the default for optional
questions. It never approves deletions, typed confirmations, or DNS changes that remove records.

Commands that take an optional `[project]` use the project in the current folder (`infra.toml`) when
it's omitted.

## Setup and sign-in

### `infra setup`
First-run setup: finds the server (OCI CLI + `~/.ssh/config`, or asks for an SSH target), asks for an
optional Let's Encrypt email, installs Docker if missing, opens 80/443 and installs the shared HTTPS
proxy. Safe to re-run.

### `infra doctor`
Lists tools and sign-ins (OCI CLI, `gh`, Docker, Vercel, Resend, Cloudflare), whether the server
answers over SSH, whether the proxy is running, and the Docker Compose version on the server.

### `infra login <provider>`
One-time sign-in:

| Provider | How |
|---|---|
| `vercel` | Runs `vercel login` (browser). infra reuses the Vercel CLI's session afterwards. |
| `cloudflare` | Opens the API tokens page; paste an "Edit zone DNS" token. Verified, then stored in the OS secret store. |
| `resend` | Opens Resend's API keys page; paste a **Full access** key. Verified, then stored in the OS secret store. |
| `oci` | Runs `oci session authenticate` (browser). |

### `infra completions <shell>`
Prints completions for `bash`, `zsh`, `fish`, `elvish` or `powershell`.

```bash
infra completions zsh > ~/.zfunc/_infra        # then: fpath+=(~/.zfunc); autoload -U compinit; compinit
infra completions bash > ~/.local/share/bash-completion/completions/infra
infra completions fish > ~/.config/fish/completions/infra.fish
```

## Projects

### `infra init [dir]`
Connects a project folder: detects the stack, asks for name, address, port, Postgres and persistent
files, and writes `infra.toml` (plus a `Dockerfile` and `.dockerignore` if missing). Running it again
offers to reconfigure.

| Detected | Kind | Default port | Image |
|---|---|---|---|
| `Dockerfile` | `docker` | its `EXPOSE`, else 8080 | yours |
| `next` dependency | `next` | 3000 | standalone build if `output: "standalone"`, else `next start` |
| Vite, CRA, Vue CLI, Astro, SvelteKit (no server start script) | `spa` | 8080 | built with Node, served by Caddy with SPA fallback |
| other `package.json` | `node` | 3000 | `npm start` (npm, pnpm, yarn and bun lockfiles) |
| `Cargo.toml` | `rust` | 8080 | release build of the package's binary |
| `go.mod` | `go` | 8080 | static binary on Alpine |
| `pyproject.toml` / `requirements.txt` / `*.py` | `python` | 8000 | uv; uvicorn (FastAPI), gunicorn (Flask/Django), else `python main.py` |
| `index.html` | `static` | 8080 | Caddy file server |

Your app must listen on `0.0.0.0` and the port in `$PORT`.

#### `infra.toml`

```toml
name = "my-app"            # project name on the server (lowercase, digits, dashes)
kind = "next"
port = 3000                # port inside the container; also passed as $PORT
domains = ["example.com", "www.example.com"]   # empty = <name>.<ip>.sslip.io
health = "/"               # checked after each deploy; any answer < 500 is healthy
memory = "384m"            # container memory limit
env_file = ".env.production"
dockerfile = "Dockerfile"
build = "auto"             # auto | local | server
volume = false             # mount a persistent volume at /data
postgres = false           # private Postgres; DATABASE_URL is injected
web = true                 # false = background worker with no URL
```

### `infra deploy [--build local|server] [--skip-dns]`
Points DNS, builds, uploads `.env.production`, starts, health-checks (rolling back on failure),
routes, and verifies HTTPS. Without `infra.toml` it runs `infra init` first. The current and previous
images are kept on the server; older ones are removed.

### `infra env`
Uploads this project's `.env.production` and recreates the app container. Values used at *build*
time (`NEXT_PUBLIC_*`, `VITE_*`) need a full `infra deploy`.

### `infra projects`
Lists every project (and adopted external sites): kind, state, URL, memory and last deploy.

### `infra logs [project] [-f] [-n N]`
The last `N` lines (default 200) of all of the project's containers, with timestamps. `-f` follows.

### `infra restart | stop | start [project]`
`stop` keeps everything; `start` brings the project back.

### `infra destroy <project> [--purge]`
Asks you to type the project name. It then stops and removes the containers, images and route,
copies the project's settings to `/opt/infra/backups/<project>-<time>/` on the server, and offers to
remove its DNS records. Volumes (database, files) are **kept** unless you pass `--purge`. That asks
for a second typed confirmation, and archives each volume to the backup folder before deleting it.

## Server

### `infra status`
Memory, swap, CPU, disk and network throughput; every container with CPU and memory; Docker
storage (images, containers, volumes, build cache); then the project list. When resources are
short it names the biggest consumers and what to do.

### `infra clean`
Lists and (after asking) removes old release images that aren't the current or previous release,
stopped project containers, untagged images and the build cache. Volumes are never removed. It
lists unattached ones so you can decide.

### `infra server status | setup | ssh [cmd…] | start | stop | reboot`
`status` and `setup` are described above. `ssh` opens a shell (or runs a command). `start`, `stop`
and `reboot` act on the VM through the OCI CLI; `stop` asks first.

## Domains

### `infra domain add <domain>`
Checks registration (whois): registrar and expiry. Identifies the DNS host from the nameservers,
connects to it, shows where the apex, `www` and mail point today, and saves the domain. Inside a
project folder it offers to attach the domain (or a subdomain) to the project. An unregistered
domain gets links to buy it; infra doesn't buy domains.

### `infra domain list`
All domains: DNS host, registrar, expiry, where the apex points, and the mail provider.

### `infra domain check <domain|host>`
Nameservers, addresses (marking this server), HTTPS status, CAA problems, and the email report.

### `infra domain point <host>`
Creates or replaces the A record so `host` points at the server. Existing records are shown first.

## Email

### `infra email setup <domain>`
Receiving: keeps an existing provider and completes its DNS, or sets up Forward Email or Zoho Mail.
Sending: adds the domain to Resend, writes its records, verifies it, and creates a sending-only key.
It then writes SPF and DMARC. Every DNS change is shown before it's applied. See [email.md](email.md).

### `infra email status <domain>`
MX, SPF, DKIM (common selectors), DMARC, forwarding rules and the Resend verification status.

### `infra email key <domain> [--copy] [--env]`
The domain's Resend sending-only key. `--copy` puts it on the clipboard. `--env` writes
`RESEND_API_KEY`, `SMTP_HOST`, `SMTP_PORT`, `SMTP_USER`, `SMTP_PASS` and `EMAIL_FROM` into this
project's env file (gitignored); then run `infra env` or `infra deploy`.
