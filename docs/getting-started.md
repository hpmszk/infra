# Getting started

This takes you from a server and a project folder to a live HTTPS site with business email.

## 1. A server

Any Ubuntu or Debian machine you can SSH into with a key will do. If you don't have one,
[Oracle Cloud Always Free](https://www.oracle.com/cloud/free/) includes small VMs at no cost:

- **Ampere A1** (Arm, up to 4 cores and 24 GB RAM). The best choice, but capacity is often
  "out of host capacity" in busy regions; keep retrying, or upgrade the account to Pay As You Go,
  which keeps Always Free resources free.
- **VM.Standard.E2.1.Micro** (x86, 1 GB RAM). Always available. Fine for static sites and small
  APIs; build heavy apps (Next.js, Rust) on your computer (see below).

Make sure you can log in:

```bash
ssh ubuntu@203.0.113.10        # or an alias from ~/.ssh/config
```

A `Host` alias in `~/.ssh/config` is recommended; infra finds it automatically:

```
Host myserver
  HostName 203.0.113.10
  User ubuntu
  IdentityFile ~/.ssh/myserver_key
```

The server's cloud firewall (on OCI: the subnet's *security list*) must allow inbound TCP 22, 80
and 443. infra opens 80/443 in the VM's own iptables for you.

## 2. Install infra

```bash
curl -fsSL https://raw.githubusercontent.com/hpmszk/infra/main/install.sh | sh
infra doctor
```

`infra doctor` lists the tools and sign-ins infra found. Only `ssh` and `docker` are required.

## 3. Connect the server

```bash
infra setup
```

`infra setup`:

1. Looks for your Oracle Cloud instances through the OCI CLI (if it's signed in) and matches their IPs
   against `~/.ssh/config`. Otherwise it asks for an SSH target such as `myserver` or `ubuntu@203.0.113.10`.
2. Asks for an optional email for Let's Encrypt expiry notices.
3. Installs Docker if it's missing (after asking).
4. Opens ports 80/443 in iptables and installs the shared HTTPS proxy (Caddy).

If another reverse proxy already serves ports 80/443, infra can take over **simple Caddy
`reverse-proxy` setups**. It copies their routes and certificates, stops the old proxy (it doesn't
delete it), and restores it automatically if anything fails. It always asks first. Other proxies
(nginx, complex Caddyfiles) have to be moved or stopped by hand.

Settings are saved in `~/.config/infra/config.toml`. It holds no secrets.

## 4. Add your domain (optional)

```bash
infra domain add example.com
```

infra checks the domain is registered (whois), shows the registrar and the DNS host, and connects
to the DNS host with your existing sign-in:

| DNS host (from the nameservers) | What happens |
|---|---|
| Vercel DNS | Reuses the Vercel CLI session; runs `vercel login` in your browser if needed |
| Cloudflare | Asks once for an API token ("Edit zone DNS") and stores it in the OS secret store |
| Anything else (e.g. Namecheap BasicDNS) | Shows each record to add, then confirms it with DNS lookups |

Without a domain, every project still gets a working HTTPS address:
`https://<project>.<server-ip-with-dashes>.sslip.io`.

## 5. Deploy a project

```bash
cd ~/projects/my-app
infra init
infra deploy
```

`infra init` detects the stack and asks a few questions (name, address, port, Postgres, persistent
files). It writes:

- `infra.toml`: the project's deploy settings. Commit it.
- `Dockerfile` and `.dockerignore`, only if you don't have them. Edit them freely.
- `.env.production` is added to `.gitignore`. Put secrets and settings there; `infra deploy` uploads
  it to the server (mode 600) and it never goes into git.

`infra deploy`:

1. Points DNS for each hostname at the server.
2. Builds the image: on your computer if local Docker is running (cross-built for the server's
   architecture and streamed over SSH), otherwise on the server. On small servers infra offers to
   start Docker Desktop (macOS) first. Force either with `--build local` or `--build server`.
3. Uploads `.env.production` and starts the new release.
4. Health-checks it on the server. Any HTTP answer below 500 on `health` (default `/`) counts as
   healthy. If it fails, the previous release is restored and the logs are shown.
5. Adds the route to the proxy; Caddy gets the certificate.
6. Checks `https://` from your computer.

## 6. Email

```bash
infra email setup example.com
```

This sets up receiving (forwarding or mailboxes), sending through Resend, and SPF, DKIM and DMARC.
See [email.md](email.md).

## 7. Day to day

```bash
infra status            # server resources + all projects
infra logs -f           # this project's logs
infra env               # after editing .env.production
infra deploy            # ship a new version
infra clean             # free disk space
```
