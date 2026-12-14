# Authentication and secrets

infra's rule: **sign in once, never paste a key twice, never write a secret into a file or a log.**

## What gets reused

| Provider | Source | If it's missing |
|---|---|---|
| Server | Your SSH keys, agent and `~/.ssh/config` (infra calls the system `ssh`) | Set up key-based SSH |
| Oracle Cloud | The OCI CLI's `~/.oci/config` (API key or session token) | `infra login oci` |
| GitHub | The `gh` CLI session | `gh auth login` (optional) |
| Vercel DNS | The Vercel CLI's session file (`com.vercel.cli/auth.json`) | `infra login vercel` (browser) |
| Cloudflare DNS | `CLOUDFLARE_API_TOKEN`, else the OS secret store | `infra login cloudflare` |
| Resend | `RESEND_API_KEY`, else the OS secret store | `infra login resend` |

Cloudflare's `wrangler login` can't edit DNS records, and Resend has no OAuth or CLI sign-in. For
these two infra asks for one token, verifies it with the provider, and stores it.

An expired Vercel session is refreshed with `vercel whoami`. If that doesn't work, infra offers to
sign in again.

## Where secrets live

| Secret | Location |
|---|---|
| Cloudflare token, Resend API key, Resend per-domain sending keys | **OS secret store**: the macOS Keychain (`security`), or the Secret Service on Linux (`secret-tool`, package `libsecret-tools`). Service name: `infra-cli`. |
| App environment (`.env.production`) | Your project folder (added to `.gitignore`) and, on the server, `/opt/infra/projects/<p>/.env` with mode 600 |
| Postgres password and `DATABASE_URL` | Generated **on the server** in `/opt/infra/projects/<p>/db.env` (mode 600); it never leaves the server |

Secrets are passed to helper programs over stdin, never as command-line arguments, so they don't show
up in `ps`. They're never printed. `infra email key --copy` puts a key on the clipboard instead.

Settings files contain no secrets:

- `~/.config/infra/config.toml`: the server (name, IP, SSH target, architecture), known domains,
  Vercel team ID, Let's Encrypt email.
- `infra.toml` in each project: deploy settings. Safe to commit.

## Environment variable overrides

For CI or a machine without a secret store, set these instead:

| Variable | Used for |
|---|---|
| `VERCEL_TOKEN` | Vercel DNS |
| `CLOUDFLARE_API_TOKEN` | Cloudflare DNS |
| `RESEND_API_KEY` | Resend (must be a Full-access key for domain setup) |
| `INFRA_OCI_PROFILE` | OCI CLI profile (default `DEFAULT`) |

## Removing stored secrets

```bash
# macOS
security delete-generic-password -s infra-cli -a resend-api-key
# Linux
secret-tool clear service infra-cli account resend-api-key
```

The account names are `cloudflare-token`, `resend-api-key` and `resend-send-<domain>`.
