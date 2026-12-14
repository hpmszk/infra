# Troubleshooting

Start with `infra doctor`, then `infra status`.

## Setup

**`SSH as '…' failed`.** infra uses non-interactive SSH (`BatchMode`). Check `ssh <target> true`
works without a password prompt. Load your key into the agent or set `IdentityFile` in
`~/.ssh/config`.

**`Another proxy is serving ports 80/443 … can't read`.** Only simple `caddy reverse-proxy` containers
can be adopted. Stop the other proxy (`docker stop <name>`), or move its sites into infra, then run
`infra setup` again.

**Sites don't load from the internet but work on the server.** Open TCP 80 and 443 (and UDP 443 for
HTTP/3) in the cloud firewall. On OCI that's the subnet's security list. infra handles the VM's
iptables, not the cloud firewall.

## Deploy

**`Health check failed … no healthy answer on port N`.** The app must listen on `0.0.0.0` (not
`localhost`) and on `$PORT`, which equals `port` in `infra.toml`. Look at the log excerpt printed
above the error. The previous release keeps running.

**`the app exited`.** Usually a missing environment variable or a crash on start: `infra logs`.

**The build is slow or runs out of memory on a small server.** Build locally:
`infra deploy --build local` (start Docker Desktop on macOS), or set `build = "local"` in
`infra.toml`. Next.js images are much smaller with `output: "standalone"`.

**`NEXT_PUBLIC_*` / `VITE_*` changes don't show up.** They're compiled into the bundle: run
`infra deploy`, not `infra env`.

## HTTPS and DNS

**`no HTTPS answer yet (DNS or certificate pending)`.** Check `infra domain check <host>`:

- The host must resolve to the server. New records can take a few minutes.
- A CAA record must allow `letsencrypt.org`.
- Proxied Cloudflare records (orange cloud) hide the server. infra creates DNS-only records.

Caddy's own log says what it's waiting for: `infra server ssh docker logs --tail 50 infra-proxy`.

**`cannot replace a provider-managed record`.** On Vercel, a domain attached to a Vercel project
has system records. Remove the domain from the Vercel project, or use a subdomain for the server.

**Vercel: `is not in your Vercel account or its teams`.** Sign in with the account that owns the
domain: `infra login vercel`.

## Email

**Resend stays `pending`.** DNS can take a while. Run `infra email status <domain>`, or re-run
`infra email setup <domain>`, which is idempotent and asks Resend to check again.

**Mail arrives at the wrong provider** (for example Resend instead of Zoho). Mail goes to the MX
record with the lowest priority number; `infra email status` shows which provider that is. Remove the
unwanted MX record at your DNS host, or turn receiving off at that provider.

**Mail to the domain bounces.** It has no MX: `infra email setup <domain>` and choose a receiving
option.

**Forwarding doesn't arrive.** Forward Email reads only the first `forward-email=` TXT record. Keep
a single one (infra replaces rather than adds).

## Disk and memory

- `infra status` lists the biggest memory users and storage; `infra clean` frees space without
  touching data.
- On 1 GB servers, keep memory limits tight and stop idle projects with `infra stop <project>`.
