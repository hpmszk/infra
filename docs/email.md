# Business email

`infra email setup example.com` gives a domain working addresses (by default `admin@`, `support@` and
`hello@`) and every DNS record mail needs. The records are SPF, DKIM, DMARC and MX. You see every DNS
change before it's applied.

## Receiving and sending are different services

| Job | Options infra sets up | Cost |
|---|---|---|
| **Receiving** into an inbox you already have | [Forward Email](https://forwardemail.net) free plan, configured purely through DNS | $0 |
| **Receiving** into real mailboxes | [Zoho Mail](https://www.zoho.com/mail/) Forever Free: up to 5 users, web and mobile apps (no IMAP on the free plan) | $0 |
| **Receiving** with a provider you already use | Google Workspace, Microsoft 365, Zoho, Migadu, ImprovMX… are detected from MX and kept | your plan |
| **Sending** from apps and from your mail client | [Resend](https://resend.com): free 3,000/month, 100/day, a few domains (check their current pricing) | $0 to start |

Running your own mail server isn't offered. Most clouds (including Oracle) block outbound port 25,
cloud IPs have poor sender reputation, and small VMs can't run a full mail stack.

## What `infra email setup` does

1. **Detects the current mail provider** from the domain's MX records.
   - If there is one, it's kept. infra adds its SPF include, and for Zoho walks you through
     publishing its DKIM key.
   - If there's none, you pick:
     - **Forward Email:** you give the inbox to forward to and the addresses (default
       `admin,support,hello`). infra adds `MX mx1/mx2.forwardemail.net` and a `forward-email=` TXT
       rule. On the free plan the destination address is readable in public DNS; Forward Email's
       paid plan hides it.
     - **Zoho Mail:** opens Zoho's sign-up, takes the `zoho-verification=` value and the DKIM key you
       paste, and adds the MX, verification and DKIM records.
2. **Sets up sending with Resend** (you can decline).
   - Adds the domain to Resend, or reuses it if it's already there, in the region you choose.
   - Writes Resend's records: DKIM at `resend._domainkey`, plus MX and SPF at `send.<domain>`, which
     is the bounce/return-path domain. They never clash with the receiving provider's records at the
     root.
   - Asks Resend to verify, and waits up to two minutes. If DNS is slower, Resend keeps checking;
     see `infra email status`.
   - Creates a **sending-only API key limited to this domain** and keeps it in the OS secret store.
3. **Writes SPF** at the root, merging the receiving provider's include into any SPF record that's
   already there. Nothing existing is dropped.
4. **Writes DMARC** at `_dmarc`, with reports to `admin@<domain>`. The policy is `quarantine` when a
   DKIM key exists, otherwise `none` (monitor only). An existing DMARC record is only replaced if
   you agree.
5. **Checks** that every record is visible on the authoritative nameservers, and prints the report.

## Using it

**In an app**, run this in the project folder:

```bash
infra email key example.com --env     # writes RESEND_API_KEY, SMTP_* and EMAIL_FROM to .env.production
infra env                             # uploads it and restarts the app
```

Then use the [Resend SDK or API](https://resend.com/docs) with `RESEND_API_KEY`, or any SMTP library:

| Setting | Value |
|---|---|
| Host | `smtp.resend.com` |
| Port | `587` (STARTTLS) or `465` (SSL) |
| Username | `resend` |
| Password | the sending key |

**From Gmail** (reply as `admin@example.com`): Settings → Accounts → *Send mail as* → add the address
with the SMTP settings above. `infra email key example.com --copy` puts the password on the
clipboard.

## Why not Resend for receiving?

Resend can receive mail, but it delivers it to your code through webhooks, not to a mailbox. It also
needs the domain's lowest-priority MX record, which would take mail away from your mailbox or
forwarding provider. infra therefore uses Resend for sending only: it never writes Resend's receiving
record, and warns if receiving is switched on in Resend while another provider handles your mail.

## Checking

```bash
infra email status example.com
```

```
Email for example.com
  MX        ✓ Zoho Mail (10 mx.zoho.com, 20 mx2.zoho.com, 50 mx3.zoho.com)
  SPF       ✓ v=spf1 include:zoho.com ~all
  DKIM      ✓ selectors: zmail, resend
  DMARC     ✓ v=DMARC1; p=quarantine; rua=mailto:admin@example.com; adkim=r; aspf=r
  sending   ✓ Resend: verified
```
