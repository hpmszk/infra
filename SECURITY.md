# Security

## Reporting a vulnerability

Please **don't open a public issue** for security problems. Report them privately through
[GitHub security advisories](https://github.com/hpmszk/infra/security/advisories/new). You'll get a
reply within a week.

## How infra handles secrets

- Provider tokens (Cloudflare, Resend) live in the OS secret store (macOS Keychain or Linux Secret
  Service), never in files. Environment variables can be used instead.
- Secrets are passed to helper programs over stdin, never as command-line arguments, and are never
  printed.
- App environment files are uploaded with mode 600. Database credentials are generated on the
  server and never leave it.
- Settings files (`~/.config/infra/config.toml`, `infra.toml`) contain no secrets.

See [docs/authentication.md](docs/authentication.md).

## What infra changes on your server

- Installs Docker (if missing, after asking) and adds your SSH user to the `docker` group. Membership
  of that group is effectively root.
- Adds iptables rules for ports 80/443 (tagged `infra-web`) and persists them in
  `/etc/iptables/rules.v4`, keeping a backup.
- Creates `/opt/infra` and runs one Caddy container with host networking. Project apps listen only
  on `127.0.0.1`.
