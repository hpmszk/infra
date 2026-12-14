# Architecture

```
Your computer                                   Server (Ubuntu, Docker)
┌──────────────────────────┐   ssh (your key,   ┌──────────────────────────────────────────────┐
│ infra (one Rust binary)   │   one shared       │ infra-proxy  Caddy, host network, :80/:443    │
│                           │   connection) ───▶ │   /opt/infra/proxy/sites/<project>.caddy      │
│  docker buildx (optional) │ ── docker save ──▶ │                                               │
│  Vercel / Cloudflare API  │   | docker load    │ infra-<project>  (one compose project each)   │
│  Resend API               │                    │   app  → 127.0.0.1:<port>, memory limit       │
│  OCI CLI                  │                    │   db   → private Postgres (optional)          │
└──────────────────────────┘                    │   volumes: data, pgdata (labelled for backup) │
                                                └──────────────────────────────────────────────┘
```

infra keeps no service of its own on the server: just Docker, one Caddy container, and files in
`/opt/infra`. Everything is driven over SSH from your computer.

## Server layout

```
/opt/infra/
  proxy/
    compose.yaml          Caddy (caddy:2-alpine), network_mode: host, 160 MB limit
    Caddyfile             global options + `import /etc/caddy/sites/*.caddy`
    sites/<project>.caddy one route per project (ext-<name>.caddy for adopted sites)
  projects/<project>/
    compose.yaml          generated on every deploy
    .env                  your .env.production (600)
    db.env                Postgres credentials, generated on the server (600)
    project.json          host port, domains, current and previous image, deploy time
  backups/                settings and volume archives taken before destroy/purge (700)
```

## Isolation

Each project is its own Compose project, `infra-<name>`:

- The app's port is published **only on 127.0.0.1**, on a port infra allocates (10001 and up), so
  only the proxy can reach it.
- A **memory limit** (`memory` in `infra.toml`) keeps one project from starving the others.
- **Own volumes**, labelled `infra.project` and `infra.backup`, and an optional **private Postgres**
  (`postgres:17-alpine`, 192 MB limit) on the project's own network.
- **Log rotation**: json-file driver, 10 MB × 3.
- `restart: unless-stopped` and `init: true`.

## Routing and HTTPS

Caddy runs with host networking. Each project's route is a small site block:

```
# project my-app
example.com, www.example.com {
	encode zstd gzip
	reverse_proxy 127.0.0.1:10001
}
```

Before every reload infra runs `caddy validate`. If Caddy rejects the new config, the previous
route file is restored. Caddy gets and renews Let's Encrypt certificates on its own. Hosts without a
domain use `<name>.<ip-with-dashes>.sslip.io`, which resolves to the server with no DNS setup.

## Builds and releases

- **Image tag:** `infra/<project>:<UTC timestamp>-<git short sha>`.
- **Local build** (Docker running on your computer): `docker buildx build --platform linux/<server
  arch> --load`, then `docker save | ssh -C … docker load`. No registry is needed.
- **Server build**: `DOCKER_HOST=ssh://<server> docker build`. The build context streams over SSH
  and `.dockerignore` applies.
- **Health check**: up to 2 minutes of polling `http://127.0.0.1:<port><health>`. It fails early if
  the container exits.
- **Rollback**: on failure, the compose file is rewritten with the previous image and restarted, and
  the failed image is deleted.
- **Retention**: the current and previous images are kept; older ones are removed after each deploy.

## DNS changes

Every DNS change goes through one plan-and-apply step:

1. Read the zone's records from the provider.
2. Compute additions and removals by record kind:
   - Addresses replace A/AAAA/CNAME at the same name.
   - MX sets are replaced as a whole.
   - TXT records are replaced by prefix (`v=spf1`, `v=DMARC1`, `forward-email=`).
   - DKIM and verification records are only added.
3. Show the plan and ask. Removals are never auto-approved by `--yes`.
4. Apply, then poll the authoritative nameservers until the records are visible.

Records the provider manages itself (for example Vercel's records for a domain attached to a Vercel
project) are never deleted. infra explains what to do instead.

## Taking over an existing proxy

`infra setup` can adopt a container that serves ports 80/443 with `caddy reverse-proxy --from <host>
--to <service>:<port>`, as long as that service is published on the host:

1. Writes `sites/ext-<project>.caddy` for each such route.
2. Copies the old proxy's `/data` (certificates) into the new proxy's volume.
3. Sets the old proxy's restart policy to `no` and stops it. It is not deleted.
4. Starts `infra-proxy` and checks each adopted host answers through it.
5. If anything fails, it stops the new proxy and starts the old one again.

If the adopted app's own deploy script would start its old proxy again, change that script to skip
it, for example `docker compose up -d --scale caddy=0`.

## Source layout

| File | Responsibility |
|---|---|
| `src/main.rs` | Command-line interface (clap), `setup`, `doctor` |
| `src/project.rs` | init, deploy, health check, rollback, logs, lifecycle, destroy |
| `src/server.rs` | proxy setup and takeover, Docker install, routes, status, clean, discovery |
| `src/detect.rs` + `src/templates/` | stack detection and Dockerfile templates |
| `src/dns/` | plan/apply engine; Vercel and Cloudflare providers; manual fallback |
| `src/domain.rs` | whois, domain add/list/check |
| `src/email.rs`, `src/resend.rs` | email setup and the Resend API |
| `src/oci.rs` | OCI CLI wrapper (instances, VM actions) |
| `src/ssh.rs`, `src/sh.rs` | SSH (multiplexed) and local commands |
| `src/config.rs`, `src/platform.rs` | settings files; secret store, browser and clipboard per OS |
| `src/ui.rs` | output, prompts and tables |
