//! Business email per domain: receiving (mailboxes or forwarding), sending, SPF, DKIM, DMARC.
//!
//! Receiving
//!   • keep an existing mailbox provider (Zoho, Google, Microsoft…) and complete its DNS
//!   • Forward Email, free: admin@/support@/hello@ forward to an inbox you already have
//!   • Zoho Mail Forever Free: real mailboxes (5 users, web + mobile apps), guided sign-up
//! Sending (optional)
//!   • Resend: one API key, then infra adds the domain, writes its DKIM/SPF records to your DNS,
//!     verifies it, and makes a sending-only key for apps and Gmail "Send mail as" (SMTP).
//!     Free: 3,000 emails/month, 100/day. Its SPF/bounce records live on send.<domain>, so
//!     they never clash with your mailbox provider.

use crate::config::Global;
use crate::dns::{self, Mode, Record};
use crate::{resend, sh, ui};
use anyhow::{bail, Context, Result};

/// MX records that accept mail. A "null MX" (`0 .`, RFC 7505) means the domain takes no mail.
pub fn real_mx(answers: Vec<String>) -> Vec<String> {
    answers
        .into_iter()
        .filter(|m| m.split_whitespace().nth(1).is_some_and(|h| h != "."))
        .collect()
}

/// The domain's mail servers, as `<priority> <host>`.
pub fn mx_lookup(zone: &str) -> Vec<String> {
    real_mx(sh::dig("MX", zone, None))
}

/// The provider that actually gets the mail (lowest priority number), and any others listed.
pub fn mx_routing(mx: &[String]) -> (&'static str, Vec<&'static str>) {
    let mut sorted: Vec<(u32, &String)> = mx
        .iter()
        .map(|m| {
            (
                m.split_whitespace()
                    .next()
                    .and_then(|p| p.parse().ok())
                    .unwrap_or(u32::MAX),
                m,
            )
        })
        .collect();
    sorted.sort_by_key(|(p, _)| *p);
    let primary = sorted
        .first()
        .map(|(_, m)| mx_provider(std::slice::from_ref(*m)))
        .unwrap_or("none");
    let mut others = vec![];
    for (_, m) in &sorted {
        let p = mx_provider(std::slice::from_ref(*m));
        if p != primary && !others.contains(&p) {
            others.push(p);
        }
    }
    (primary, others)
}

pub fn mx_provider(mx: &[String]) -> &'static str {
    let all = mx.join(" ").to_lowercase();
    if all.contains("zoho") {
        "Zoho Mail"
    } else if all.contains("google") || all.contains("gmail") {
        "Google Workspace"
    } else if all.contains("outlook") || all.contains("microsoft") {
        "Microsoft 365"
    } else if all.contains("forwardemail") {
        "Forward Email"
    } else if all.contains("mx.cloudflare.net") {
        "Cloudflare Email Routing"
    } else if all.contains("improvmx") {
        "ImprovMX"
    } else if all.contains("rmta.net") || all.contains("resend") {
        "Resend"
    } else if all.contains("migadu") {
        "Migadu"
    } else if all.is_empty() {
        "none"
    } else {
        "other"
    }
}

fn spf_for(provider: &str, mx: &[String]) -> Option<String> {
    let all = mx.join(" ").to_lowercase();
    match provider {
        "Zoho Mail" => {
            let tld = [
                "zoho.eu",
                "zoho.in",
                "zoho.com.au",
                "zoho.jp",
                "zoho.com.cn",
            ]
            .into_iter()
            .find(|t| all.contains(t))
            .unwrap_or("zoho.com");
            Some(format!("include:{tld}"))
        }
        "Google Workspace" => Some("include:_spf.google.com".into()),
        "Microsoft 365" => Some("include:spf.protection.outlook.com".into()),
        "Forward Email" => Some("include:spf.forwardemail.net".into()),
        "Cloudflare Email Routing" => Some("include:_spf.mx.cloudflare.net".into()),
        "ImprovMX" => Some("include:spf.improvmx.com".into()),
        "Migadu" => Some("include:spf.migadu.com".into()),
        _ => None,
    }
}

/// Adds includes to an existing SPF record (or makes one), keeping everything already there.
pub fn merge_spf(existing: Option<&str>, includes: &[String]) -> String {
    let base = existing.unwrap_or("v=spf1 ~all");
    let mut parts: Vec<String> = base.split_whitespace().map(String::from).collect();
    let all_idx = parts
        .iter()
        .position(|p| p.ends_with("all"))
        .unwrap_or(parts.len());
    let mut add: Vec<String> = includes
        .iter()
        .filter(|i| !parts.contains(i))
        .cloned()
        .collect();
    add.dedup();
    for (k, i) in add.into_iter().enumerate() {
        parts.insert(all_idx + k, i);
    }
    if !parts.iter().any(|p| p.ends_with("all")) {
        parts.push("~all".into());
    }
    parts.join(" ")
}

const DKIM_SELECTORS: &[&str] = &[
    "default",
    "zmail",
    "google",
    "selector1",
    "selector2",
    "s1",
    "s2",
    "k1",
    "mail",
    "dkim",
    "resend",
    "fm1",
];

fn find_dkim(zone: &str) -> Vec<String> {
    let mut out = vec![];
    for s in DKIM_SELECTORS {
        let n = format!("{s}._domainkey.{zone}");
        if !sh::dig("TXT", &n, None).is_empty() || !sh::dig("CNAME", &n, None).is_empty() {
            out.push(s.to_string());
        }
    }
    out
}

pub fn report(zone: &str) {
    let mx = mx_lookup(zone);
    let txt = sh::dig("TXT", zone, None);
    let spf = txt.iter().find(|t| t.to_lowercase().starts_with("v=spf1"));
    let dmarc = sh::dig("TXT", &format!("_dmarc.{zone}"), None)
        .into_iter()
        .find(|t| t.to_lowercase().starts_with("v=dmarc1"));
    let dkim = find_dkim(zone);
    let mark = |ok: bool| {
        if ok {
            console::style("✓").green().to_string()
        } else {
            console::style("✗").red().to_string()
        }
    };
    ui::header(&format!("Email for {zone}"));
    ui::kv(
        "MX",
        &format!(
            "{} {}",
            mark(!mx.is_empty()),
            if mx.is_empty() {
                "none: mail to this domain bounces".into()
            } else {
                format!("{} ({})", mx_routing(&mx).0, mx.join(", "))
            }
        ),
    );
    let (primary, others) = mx_routing(&mx);
    if !others.is_empty() {
        ui::warn(&format!(
            "Mail is delivered to {primary} first (lowest MX priority); the other servers ({}) are only used when {primary} is unreachable.",
            others.join(", ")
        ));
    }
    ui::kv(
        "SPF",
        &format!(
            "{} {}",
            mark(spf.is_some()),
            spf.cloned()
                .unwrap_or_else(|| "missing: receivers may treat your mail as spam".into())
        ),
    );
    ui::kv(
        "DKIM",
        &format!(
            "{} {}",
            mark(!dkim.is_empty()),
            if dkim.is_empty() {
                "no key at common selectors".into()
            } else {
                format!("selectors: {}", dkim.join(", "))
            }
        ),
    );
    ui::kv(
        "DMARC",
        &format!(
            "{} {}",
            mark(dmarc.is_some()),
            dmarc.unwrap_or_else(|| "missing".into())
        ),
    );
    if let Some(st) = resend::status(zone) {
        ui::kv(
            "sending",
            &format!("{} Resend: {st}", mark(st == "verified")),
        );
    }
    for t in txt.iter().filter(|t| t.starts_with("forward-email=")) {
        ui::kv(
            "forwarding",
            &t.split(',')
                .map(|r| {
                    r.split(':')
                        .next()
                        .unwrap_or("")
                        .trim_start_matches("forward-email=")
                        .to_string()
                })
                .collect::<Vec<_>>()
                .join(", "),
        );
    }
}

pub fn setup(g: &mut Global, zone_in: &str) -> Result<()> {
    let zone = crate::config::validate_host(zone_in)?;
    let zone = g
        .domain_for(&zone)
        .map(|d| d.name.clone())
        .unwrap_or_else(|| crate::config::apex(&zone));
    ui::header(&format!("Business email for {zone}"));
    let p = dns::provider(g, &zone)?;
    let records = p.list(&zone)?;
    let mx_now: Vec<String> = records
        .iter()
        .filter(|r| r.rtype == "MX" && r.name.is_empty())
        .map(|r| r.value.clone())
        .collect();
    let mx_now = if mx_now.is_empty() {
        mx_lookup(&zone)
    } else {
        mx_now
    };
    let provider = mx_routing(&mx_now).0;
    let spf_now = records
        .iter()
        .find(|r| {
            r.rtype == "TXT" && r.name.is_empty() && r.value.to_lowercase().starts_with("v=spf1")
        })
        .map(|r| r.value.clone());

    let mut want: Vec<(Record, Mode)> = vec![];
    let mut includes: Vec<String> = vec![];
    let mut has_dkim = !find_dkim(&zone).is_empty();
    let mut identities = vec![
        format!("admin@{zone}"),
        format!("support@{zone}"),
        format!("hello@{zone}"),
    ];

    // ---- receiving
    if provider != "none" {
        ui::ok(&format!(
            "Mail for {zone} is hosted by {provider}; keeping it and completing its DNS."
        ));
        includes.extend(spf_for(provider, &mx_now));
        if provider == "Zoho Mail" && !has_dkim {
            dkim_paste(&zone, "Zoho Mail: Admin Console → Domains → {zone} → Email Configuration → DKIM → Add (selector 'zmail') → copy the TXT value", &mut want)?;
            has_dkim = want.iter().any(|(r, _)| r.name.ends_with("_domainkey"));
        }
        ui::info(&format!(
            "Create the mailboxes or aliases {} in {provider} if they don't exist yet.",
            identities.join(", ")
        ));
    } else {
        let options = vec![
            "Forward to an inbox I already have (free, Forward Email): nothing new to check"
                .to_string(),
            "Real mailboxes with Zoho Mail Forever Free (up to 5 users, web + mobile apps)"
                .to_string(),
            "Skip receiving for now".to_string(),
        ];
        match ui::select("How should mail to this domain be received?", &options, 0)? {
            0 => {
                let dest = ui::input(
                    "Your existing inbox to forward to (e.g. you@gmail.com)",
                    None,
                )?;
                if !dest.contains('@') {
                    bail!("that isn't an email address");
                }
                ui::warn(&format!("Forward Email's free plan reads the destination from a public DNS record, so {dest} becomes visible in {zone}'s DNS."));
                ui::info("Its paid plan ($3/mo) hides it and adds sending and storage.");
                if !ui::confirm("Continue with free forwarding?", true)? {
                    bail!("stopped; nothing changed");
                }
                let extra = ui::input(
                    "Addresses to forward (comma-separated)",
                    Some("admin,support,hello"),
                )?;
                identities = extra
                    .split(',')
                    .map(|a| format!("{}@{zone}", a.trim()))
                    .filter(|a| !a.starts_with('@'))
                    .collect();
                let rule = extra
                    .split(',')
                    .map(|a| format!("{}:{dest}", a.trim()))
                    .collect::<Vec<_>>()
                    .join(",");
                want.push((Record::mx("", 10, "mx1.forwardemail.net"), Mode::MxSet));
                want.push((Record::mx("", 10, "mx2.forwardemail.net"), Mode::MxSet));
                want.push((
                    Record::new("", "TXT", &format!("forward-email={rule}")),
                    Mode::TxtPrefix("forward-email="),
                ));
                includes.push("include:spf.forwardemail.net".into());
            }
            1 => {
                ui::step("Zoho Mail sign-up (one time, in your browser)");
                ui::info("1. Sign up at https://www.zoho.com/mail/zohomail-pricing.html → 'Forever Free' (bottom of the page)");
                ui::info(&format!(
                    "2. Add the domain {zone} and choose TXT verification"
                ));
                crate::platform::open_url("https://www.zoho.com/mail/zohomail-pricing.html");
                let v = ui::input(
                    "Paste Zoho's verification TXT value (zoho-verification=…)",
                    None,
                )?;
                if !v.starts_with("zoho-verification=") {
                    bail!("expected a value starting with zoho-verification=");
                }
                let dc = ui::input(
                    "Zoho data centre domain (zoho.com, zoho.eu, zoho.in…)",
                    Some("zoho.com"),
                )?;
                want.push((
                    Record::new("", "TXT", &v),
                    Mode::TxtPrefix("zoho-verification="),
                ));
                want.push((Record::mx("", 10, &format!("mx.{dc}")), Mode::MxSet));
                want.push((Record::mx("", 20, &format!("mx2.{dc}")), Mode::MxSet));
                want.push((Record::mx("", 50, &format!("mx3.{dc}")), Mode::MxSet));
                includes.push(format!("include:{dc}"));
                dkim_paste(&zone, "Zoho: Domains → Email Configuration → DKIM → Add selector 'zmail' → copy the TXT value (or leave empty and run this again later)", &mut want)?;
                has_dkim = want.iter().any(|(r, _)| r.name.ends_with("_domainkey"));
                ui::info(&format!(
                    "Then in Zoho click Verify, and create users/aliases: {}",
                    identities.join(", ")
                ));
            }
            _ => ui::info("Receiving skipped."),
        }
    }

    // ---- sending
    let mut sending = None;
    if ui::confirm(
        "Set up sending from this domain with Resend (for apps and Gmail 'Send mail as')?",
        true,
    )? {
        let key = resend::connect()?;
        let dom = resend::ensure_domain(&key, &zone)?;
        if resend::receiving_enabled(&dom) && !matches!(provider, "none" | "Resend") {
            ui::warn(&format!(
                "Receiving is enabled for {zone} in Resend. Its MX record would take mail away from {provider}, so infra leaves it out."
            ));
            ui::info("To receive with Resend instead, turn receiving off in your current provider first; otherwise turn it off in Resend (Domains → receiving).");
        }
        want.extend(resend::records(&dom, &zone));
        has_dkim = true;
        sending = Some((key, dom));
    }

    // ---- SPF + DMARC
    if !includes.is_empty() {
        let spf = merge_spf(spf_now.as_deref(), &includes);
        want.push((Record::new("", "TXT", &spf), Mode::TxtPrefix("v=spf1")));
    }
    let dmarc_exists = records
        .iter()
        .any(|r| r.name == "_dmarc" && r.rtype == "TXT");
    if !dmarc_exists || ui::confirm("Replace the existing DMARC policy?", false)? {
        let policy = if has_dkim { "quarantine" } else { "none" };
        want.push((
            Record::new(
                "_dmarc",
                "TXT",
                &format!("v=DMARC1; p={policy}; rua=mailto:admin@{zone}; adkim=r; aspf=r"),
            ),
            Mode::TxtPrefix("v=DMARC1"),
        ));
        if policy == "none" {
            ui::info("DMARC starts in monitor mode (p=none) because no DKIM key exists yet; run this again after adding DKIM to tighten it.");
        }
    }

    if want.is_empty() {
        ui::ok("Nothing to change");
    } else {
        dns::apply(p.as_ref(), &zone, &want, &format!("email on {zone}"))?;
    }

    ui::step("Waiting for the records to be visible");
    let mut pending = vec![];
    for (r, _) in &want {
        if !dns::wait_visible(&zone, r, 60) {
            pending.push(r.show(&zone));
        }
    }
    for x in &pending {
        ui::warn(&format!("not visible yet: {x}"));
    }
    report(&zone);
    if let Some((key, dom)) = sending {
        ui::step("Asking Resend to verify the domain");
        match resend::verify(&key, &dom, 120)?.as_str() {
            "verified" => ui::ok(&format!("Resend: {zone} verified, ready to send")),
            st => ui::warn(&format!("Resend: {zone} is '{st}'. DNS can take a while; Resend keeps checking (see 'infra email status {zone}').")),
        }
        resend::sending_key(&key, &dom, &zone)?;
        ui::header("Sending mail");
        ui::kv("from", &identities.join(", "));
        ui::kv(
            "SMTP",
            &format!(
                "{}  port 587 (STARTTLS) or 465 (SSL), username 'resend'",
                resend::SMTP_HOST
            ),
        );
        ui::kv("password/API key", &format!("infra email key {zone} --copy   (or --env to add it to this project's .env.production)"));
        ui::info(&format!("Gmail: Settings → Accounts → 'Send mail as' → add admin@{zone} with the SMTP settings above."));
    }
    Ok(())
}

fn dkim_paste(zone: &str, how: &str, want: &mut Vec<(Record, Mode)>) -> Result<()> {
    ui::info(&format!(
        "DKIM signs your mail. Its key is created inside the mail provider: {}",
        how.replace("{zone}", zone)
    ));
    let sel = ui::input("DKIM selector (empty to skip)", Some("zmail"))?;
    if sel.is_empty() {
        return Ok(());
    }
    let v = ui::input(
        "DKIM TXT value (v=DKIM1; k=rsa; p=…), empty to skip",
        Some(""),
    )?;
    if v.is_empty() {
        return Ok(());
    }
    if !v.contains("p=") {
        bail!("that doesn't look like a DKIM key (no p=)");
    }
    want.push((
        Record::new(&format!("{sel}._domainkey"), "TXT", v.trim_matches('"')),
        Mode::Add,
    ));
    Ok(())
}

/// The domain's sending key: to the clipboard, or into the current project's env file.
pub fn key(zone_in: &str, copy: bool, env: bool) -> Result<()> {
    let zone = crate::config::apex(&crate::config::validate_host(zone_in)?);
    let k = resend::stored_sending_key(&zone).with_context(|| {
        format!("no sending key for {zone} yet: run 'infra email setup {zone}'")
    })?;
    ui::kv(
        "SMTP",
        &format!("{}:587  username 'resend'", resend::SMTP_HOST),
    );
    if copy {
        crate::platform::copy(&k)?;
        ui::ok("Sending key copied to the clipboard");
    }
    if env {
        let root = crate::project::current_root()?;
        let p = crate::config::Project::load(&root)?;
        let path = root.join(&p.env_file);
        let cur = std::fs::read_to_string(&path).unwrap_or_default();
        let mut lines: Vec<String> = cur
            .lines()
            .filter(|l| {
                ![
                    "RESEND_API_KEY=",
                    "SMTP_HOST=",
                    "SMTP_PORT=",
                    "SMTP_USER=",
                    "SMTP_PASS=",
                    "EMAIL_FROM=",
                ]
                .iter()
                .any(|k| l.starts_with(k))
            })
            .map(String::from)
            .collect();
        lines.push(format!("RESEND_API_KEY={k}"));
        lines.push(format!("SMTP_HOST={}", resend::SMTP_HOST));
        lines.push("SMTP_PORT=587".into());
        lines.push("SMTP_USER=resend".into());
        lines.push(format!("SMTP_PASS={k}"));
        lines.push(format!("EMAIL_FROM=hello@{zone}"));
        std::fs::write(&path, lines.join("\n") + "\n")?;
        crate::detect::protect_env(&root, &p.env_file)?;
        ui::ok(&format!("Added RESEND_API_KEY and SMTP_* to {} (gitignored). Apply with 'infra env' or 'infra deploy'.", p.env_file));
    }
    if !copy && !env {
        ui::kv("key", "(in the secret store: --copy or --env)");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spf_merge_keeps_existing_mechanisms() {
        assert_eq!(
            merge_spf(None, &["include:zoho.com".into()]),
            "v=spf1 include:zoho.com ~all"
        );
        assert_eq!(
            merge_spf(
                Some("v=spf1 ip4:1.2.3.4 -all"),
                &["include:zoho.com".into(), "ip4:1.2.3.4".into()]
            ),
            "v=spf1 ip4:1.2.3.4 include:zoho.com -all"
        );
        assert_eq!(
            merge_spf(Some("v=spf1 include:a.com"), &[]),
            "v=spf1 include:a.com ~all"
        );
    }

    #[test]
    fn mail_providers_are_recognised() {
        assert_eq!(mx_provider(&["10 mx.zoho.com".into()]), "Zoho Mail");
        assert_eq!(
            mx_provider(&["1 aspmx.l.google.com".into()]),
            "Google Workspace"
        );
        assert_eq!(
            mx_provider(&["10 mx1.forwardemail.net".into()]),
            "Forward Email"
        );
        assert_eq!(mx_provider(&[]), "none");
        assert!(
            real_mx(vec!["0".into(), "0 .".into()]).is_empty(),
            "null MX means no mail"
        );
        assert_eq!(
            real_mx(vec!["10 mx.zoho.com".into()]),
            vec!["10 mx.zoho.com"]
        );
        assert_eq!(
            spf_for("Zoho Mail", &["10 mx.zoho.eu".into()]).unwrap(),
            "include:zoho.eu"
        );
    }
}
