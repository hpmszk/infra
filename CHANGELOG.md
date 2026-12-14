# Changelog

All notable changes to this project are documented here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.1.0] - 2026-12-14

First release.

### Added
- `infra setup`: finds the server (OCI CLI + `~/.ssh/config`), installs Docker if missing, opens
  ports 80/443, and installs a shared Caddy proxy with automatic HTTPS. It can adopt an existing simple Caddy
  reverse proxy, with automatic rollback.
- `infra init`: detects Next.js, Vite/React and other static-build apps, Node, Python, Rust, Go,
  static sites and custom Dockerfiles, and writes `infra.toml` plus a Dockerfile when missing.
- `infra deploy`: local (cross-arch) or server builds, `.env.production` upload, per-project
  Compose stacks bound to localhost with memory limits, optional private Postgres and persistent
  volume, health checks with automatic rollback, routing, DNS and HTTPS verification.
- Project operations: `projects`, `logs`, `restart`, `stop`, `start`, `env`, and `destroy`, which
  keeps data unless `--purge` and backs up before deleting.
- Server operations: `status` (resources, containers and storage, with advice), `clean`,
  `server ssh|start|stop|reboot`.
- Domains: `domain add|list|check|point`, with whois, DNS-host detection, Vercel DNS (reuses the Vercel
  CLI sign-in), Cloudflare DNS, and a verified manual fallback.
- Email: `email setup|status|key`. Receiving is kept, or set up with Forward Email or Zoho Mail.
  Sending uses Resend (domain, records, verification, sending-only key). SPF merge and DMARC.
- Secrets in the macOS Keychain or the Linux Secret Service; `infra login`, `infra doctor`,
  `infra completions`.

[Unreleased]: https://github.com/hpmszk/infra/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/hpmszk/infra/releases/tag/v0.1.0
