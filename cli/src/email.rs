//! Business email per domain: receiving (mailboxes or forwarding), sending, SPF, DKIM, DMARC.
//!
//! Receiving
//!   • keep an existing mailbox provider (Zoho, Google, Microsoft…) and complete its DNS
//!   • Forward Email, free: admin@/support@/hello@ forward to an inbox you already have
//!   • Zoho Mail Forever Free: real mailboxes (5 users, web + mobile apps), guided sign-up
//! Sending (optional)
//!   • OCI Email Delivery through your existing Oracle sign-in: DKIM, approved senders and
//!     SMTP for apps or Gmail "Send mail as". Free allowance is small (about 100/day).

use crate::config::{secrets, Global};
use crate::dns::{self, Mode, Record};
use crate::{oci, sh, ui};
use anyhow::{bail, Context, Result};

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
            let tld = ["zoho.eu", "zoho.in", "zoho.com.au", "zoho.jp", "zoho.com.cn"].into_iter().find(|t| all.contains(t)).unwrap_or("zoho.com");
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
    let all_idx = parts.iter().position(|p| p.ends_with("all")).unwrap_or(parts.len());
    let mut add: Vec<String> = includes.iter().filter(|i| !parts.contains(i)).cloned().collect();
    add.dedup();
    for (k, i) in add.into_iter().enumerate() {
        parts.insert(all_idx + k, i);
    }
    if !parts.iter().any(|p| p.ends_with("all")) {
        parts.push("~all".into());
    }
    parts.join(" ")
}

const DKIM_SELECTORS: &[&str] = &["default", "zmail", "google", "selector1", "selector2", "s1", "s2", "k1", "mail", "dkim", "resend", "fm1"];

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
    let mx = sh::dig("MX", zone, None);
    let txt = sh::dig("TXT", zone, None);
    let spf = txt.iter().find(|t| t.to_lowercase().starts_with("v=spf1"));
    let dmarc = sh::dig("TXT", &format!("_dmarc.{zone}"), None).into_iter().find(|t| t.to_lowercase().starts_with("v=dmarc1"));
    let dkim = find_dkim(zone);
    let mark = |ok: bool| if ok { console::style("✓").green().to_string() } else { console::style("✗").red().to_string() };
    ui::header(&format!("Email for {zone}"));
    ui::kv("MX", &format!("{} {}", mark(!mx.is_empty()), if mx.is_empty() { "none: mail to this domain bounces".into() } else { format!("{} ({})", mx_provider(&mx), mx.join(", ")) }));
    ui::kv("SPF", &format!("{} {}", mark(spf.is_some()), spf.cloned().unwrap_or_else(|| "missing: receivers may treat your mail as spam".into())));
    ui::kv("DKIM", &format!("{} {}", mark(!dkim.is_empty()), if dkim.is_empty() { "no key at common selectors".into() } else { format!("selectors: {}", dkim.join(", ")) }));
    ui::kv("DMARC", &format!("{} {}", mark(dmarc.is_some()), dmarc.unwrap_or_else(|| "missing".into())));
    for t in txt.iter().filter(|t| t.starts_with("forward-email=")) {
        ui::kv("forwarding", &t.split(',').map(|r| r.split(':').next().unwrap_or("").trim_start_matches("forward-email=").to_string()).collect::<Vec<_>>().join(", "));
    }
}

pub fn setup(g: &mut Global, zone_in: &str) -> Result<()> {
    let zone = crate::config::validate_host(zone_in)?;
    let zone = g.domain_for(&zone).map(|d| d.name.clone()).unwrap_or_else(|| crate::config::apex(&zone));
    ui::header(&format!("Business email for {zone}"));
    let p = dns::provider(g, &zone)?;
    let records = p.list(&zone)?;
    let mx_now: Vec<String> = records.iter().filter(|r| r.rtype == "MX" && r.name.is_empty()).map(|r| r.value.clone()).collect();
    let mx_now = if mx_now.is_empty() { sh::dig("MX", &zone, None) } else { mx_now };
    let provider = mx_provider(&mx_now);
    let spf_now = records.iter().find(|r| r.rtype == "TXT" && r.name.is_empty() && r.value.to_lowercase().starts_with("v=spf1")).map(|r| r.value.clone());

    let mut want: Vec<(Record, Mode)> = vec![];
    let mut includes: Vec<String> = vec![];
    let mut has_dkim = !find_dkim(&zone).is_empty();
    let mut identities = vec![format!("admin@{zone}"), format!("support@{zone}"), format!("hello@{zone}")];

    // ---- receiving
    if provider != "none" {
        ui::ok(&format!("Mail for {zone} is hosted by {provider}; keeping it and completing its DNS."));
        includes.extend(spf_for(provider, &mx_now));
        if provider == "Zoho Mail" && !has_dkim {
            dkim_paste(&zone, "Zoho Mail: Admin Console → Domains → {zone} → Email Configuration → DKIM → Add (selector 'zmail') → copy the TXT value", &mut want)?;
            has_dkim = want.iter().any(|(r, _)| r.name.ends_with("_domainkey"));
        }
        ui::info(&format!("Create the mailboxes or aliases {} in {provider} if they don't exist yet.", identities.join(", ")));
    } else {
        let options = vec![
            "Forward to an inbox I already have (free, Forward Email): nothing new to check".to_string(),
            "Real mailboxes with Zoho Mail Forever Free (up to 5 users, web + mobile apps)".to_string(),
            "Skip receiving for now".to_string(),
        ];
        match ui::select("How should mail to this domain be received?", &options, 0)? {
            0 => {
                let dest = ui::input("Your existing inbox to forward to (e.g. you@gmail.com)", None)?;
                if !dest.contains('@') {
                    bail!("that isn't an email address");
                }
                ui::warn(&format!("Forward Email's free plan reads the destination from a public DNS record, so {dest} becomes visible in {zone}'s DNS."));
                ui::info("Its paid plan ($3/mo) hides it and adds sending and storage.");
                if !ui::confirm("Continue with free forwarding?", true)? {
                    bail!("stopped; nothing changed");
                }
                let extra = ui::input("Addresses to forward (comma-separated)", Some("admin,support,hello"))?;
                identities = extra.split(',').map(|a| format!("{}@{zone}", a.trim())).filter(|a| !a.starts_with('@')).collect();
                let rule = extra.split(',').map(|a| format!("{}:{dest}", a.trim())).collect::<Vec<_>>().join(",");
                want.push((Record::mx("", 10, "mx1.forwardemail.net"), Mode::MxSet));
                want.push((Record::mx("", 10, "mx2.forwardemail.net"), Mode::MxSet));
                want.push((Record::new("", "TXT", &format!("forward-email={rule}")), Mode::TxtPrefix("forward-email=")));
                includes.push("include:spf.forwardemail.net".into());
            }
            1 => {
                ui::step("Zoho Mail sign-up (one time, in your browser)");
                ui::info("1. Sign up at https://www.zoho.com/mail/zohomail-pricing.html → 'Forever Free' (bottom of the page)");
                ui::info(&format!("2. Add the domain {zone} and choose TXT verification"));
                let _ = std::process::Command::new("open").arg("https://www.zoho.com/mail/zohomail-pricing.html").status();
                let v = ui::input("Paste Zoho's verification TXT value (zoho-verification=…)", None)?;
                if !v.starts_with("zoho-verification=") {
                    bail!("expected a value starting with zoho-verification=");
                }
                let dc = ui::input("Zoho data centre domain (zoho.com, zoho.eu, zoho.in…)", Some("zoho.com"))?;
                want.push((Record::new("", "TXT", &v), Mode::TxtPrefix("zoho-verification=")));
                want.push((Record::mx("", 10, &format!("mx.{dc}")), Mode::MxSet));
                want.push((Record::mx("", 20, &format!("mx2.{dc}")), Mode::MxSet));
                want.push((Record::mx("", 50, &format!("mx3.{dc}")), Mode::MxSet));
                includes.push(format!("include:{dc}"));
                dkim_paste(&zone, "Zoho: Domains → Email Configuration → DKIM → Add selector 'zmail' → copy the TXT value (or leave empty and run this again later)", &mut want)?;
                has_dkim = want.iter().any(|(r, _)| r.name.ends_with("_domainkey"));
                ui::info(&format!("Then in Zoho click Verify, and create users/aliases: {}", identities.join(", ")));
            }
            _ => ui::info("Receiving skipped."),
        }
    }

    // ---- sending
    let mut smtp = None;
    if oci::available() && ui::confirm("Set up sending through Oracle Cloud Email Delivery (DKIM-signed, for apps and Gmail 'Send mail as')?", provider == "none")? {
        let region = oci::region().unwrap_or_default();
        match oci_sending(&zone, &identities, &mut want) {
            Ok(()) => {
                includes.push(format!("include:{}", oci::spf_include(&region)));
                has_dkim = true;
                smtp = Some(region);
            }
            Err(e) => ui::warn(&format!("OCI Email Delivery couldn't be set up: {e}")),
        }
    }

    // ---- SPF + DMARC
    if !includes.is_empty() {
        let spf = merge_spf(spf_now.as_deref(), &includes);
        want.push((Record::new("", "TXT", &spf), Mode::TxtPrefix("v=spf1")));
    }
    let dmarc_exists = records.iter().any(|r| r.name == "_dmarc" && r.rtype == "TXT");
    if !dmarc_exists || ui::confirm("Replace the existing DMARC policy?", false)? {
        let policy = if has_dkim { "quarantine" } else { "none" };
        want.push((Record::new("_dmarc", "TXT", &format!("v=DMARC1; p={policy}; rua=mailto:admin@{zone}; adkim=r; aspf=r")), Mode::TxtPrefix("v=DMARC1")));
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
    if let Some(region) = smtp {
        smtp_info(&region, &zone)?;
    }
    Ok(())
}

fn dkim_paste(zone: &str, how: &str, want: &mut Vec<(Record, Mode)>) -> Result<()> {
    ui::info(&format!("DKIM signs your mail. Its key is created inside the mail provider: {}", how.replace("{zone}", zone)));
    let sel = ui::input("DKIM selector (empty to skip)", Some("zmail"))?;
    if sel.is_empty() {
        return Ok(());
    }
    let v = ui::input("DKIM TXT value (v=DKIM1; k=rsa; p=…), empty to skip", Some(""))?;
    if v.is_empty() {
        return Ok(());
    }
    if !v.contains("p=") {
        bail!("that doesn't look like a DKIM key (no p=)");
    }
    want.push((Record::new(&format!("{sel}._domainkey"), "TXT", v.trim_matches('"')), Mode::Add));
    Ok(())
}

/// Email domain + DKIM + approved senders in OCI Email Delivery.
fn oci_sending(zone: &str, identities: &[String], want: &mut Vec<(Record, Mode)>) -> Result<()> {
    let t = oci::tenancy()?;
    ui::step("OCI Email Delivery: email domain");
    let list = oci::call(&["email", "domain", "list", "--compartment-id", &t, "--name", zone])?;
    let existing = list["data"]["items"].as_array().and_then(|a| a.iter().find(|d| d["lifecycle-state"] != "DELETED").cloned());
    let domain_id = match existing {
        Some(d) => d["id"].as_str().unwrap_or("").to_string(),
        None => {
            oci::call(&["email", "domain", "create", "--compartment-id", &t, "--name", zone])?;
            let mut id = String::new();
            for _ in 0..30 {
                let l = oci::call(&["email", "domain", "list", "--compartment-id", &t, "--name", zone])?;
                if let Some(d) = l["data"]["items"].as_array().and_then(|a| a.iter().find(|d| d["lifecycle-state"] == "ACTIVE")) {
                    id = d["id"].as_str().unwrap_or("").to_string();
                    break;
                }
                std::thread::sleep(std::time::Duration::from_secs(3));
            }
            if id.is_empty() {
                bail!("email domain was created but didn't become active");
            }
            id
        }
    };
    ui::ok(&format!("Email domain {zone}"));

    ui::step("OCI Email Delivery: DKIM key");
    let dk = oci::call(&["email", "dkim", "list", "--email-domain-id", &domain_id])?;
    let mut dkim = dk["data"]["items"].as_array().and_then(|a| a.iter().find(|d| d["lifecycle-state"] != "DELETED" && d["lifecycle-state"] != "FAILED").cloned());
    if dkim.is_none() {
        let region_short = oci::region().unwrap_or_default().split('-').nth(1).unwrap_or("oci").chars().take(3).collect::<String>();
        let ym = sh::run("date", &["-u", "+%Y%m"]).unwrap_or_default().trim().to_string();
        let selector = format!("{}-{region_short}-{ym}", zone.split('.').next().unwrap_or("infra"));
        let created = oci::call(&["email", "dkim", "create", "--email-domain-id", &domain_id, "--name", &selector])?;
        dkim = Some(created["data"].clone());
    }
    let dkim = dkim.unwrap();
    let id = dkim["id"].as_str().context("DKIM has no id")?.to_string();
    let full = oci::call(&["email", "dkim", "get", "--dkim-id", &id])?;
    let sub = full["data"]["dns-subdomain-name"].as_str().context("DKIM record name missing")?;
    let target = full["data"]["cname-record-value"].as_str().context("DKIM CNAME target missing")?;
    want.push((Record::new(&crate::config::relative(sub.trim_end_matches('.'), zone), "CNAME", target), Mode::Add));
    ui::ok(&format!("DKIM selector {} ({})", full["data"]["name"].as_str().unwrap_or(""), full["data"]["lifecycle-state"].as_str().unwrap_or("")));

    ui::step("OCI Email Delivery: approved senders");
    for addr in identities {
        let l = oci::call(&["email", "sender", "list", "--compartment-id", &t, "--email-address", addr])?;
        let exists = l["data"].as_array().map(|a| a.iter().any(|s| s["lifecycle-state"] != "DELETED")).unwrap_or(false);
        if !exists {
            oci::call(&["email", "sender", "create", "--compartment-id", &t, "--email-address", addr])?;
        }
        ui::ok(&format!("{addr} may send"));
    }
    Ok(())
}

/// SMTP settings; the password is created once, stored in the Keychain and only copied to the clipboard.
pub fn smtp_info(region: &str, zone: &str) -> Result<()> {
    let host = format!("smtp.email.{region}.oci.oraclecloud.com");
    let mut user = secrets::get("oci-smtp-username");
    if user.is_none() {
        if !ui::confirm("Create SMTP credentials for sending (stored in your macOS Keychain)?", true)? {
            return Ok(());
        }
        let uid = oci::conf("user").context("the OCI profile has no user OCID")?;
        let c = oci::call(&["iam", "smtp-credential", "create", "--user-id", &uid, "--description", "infra-cli"])?;
        let u = c["data"]["username"].as_str().context("no username returned")?.to_string();
        let pw = c["data"]["password"].as_str().context("no password returned")?;
        secrets::set("oci-smtp-username", &u)?;
        secrets::set("oci-smtp-password", pw)?;
        user = Some(u);
        ui::ok("SMTP credentials created and saved to the Keychain");
    }
    ui::header("Sending mail");
    ui::kv("SMTP server", &format!("{host}  port 587 (STARTTLS)"));
    ui::kv("username", user.as_deref().unwrap_or(""));
    ui::kv("password", "infra email smtp --copy  (copies it to the clipboard)");
    ui::info(&format!("Gmail: Settings → Accounts → 'Send mail as' → add admin@{zone} with the server above."));
    ui::info("Apps: use the same SMTP settings, From: an approved sender (admin@, support@, hello@).");
    Ok(())
}

pub fn smtp(copy: bool) -> Result<()> {
    let region = oci::region().context("no OCI region configured")?;
    let user = secrets::get("oci-smtp-username").context("no SMTP credentials yet: run 'infra email setup <domain>' and enable sending")?;
    ui::kv("SMTP server", &format!("smtp.email.{region}.oci.oraclecloud.com:587"));
    ui::kv("username", &user);
    if copy {
        let pw = secrets::get("oci-smtp-password").context("password missing from the Keychain")?;
        use std::io::Write;
        let mut c = std::process::Command::new("pbcopy").stdin(std::process::Stdio::piped()).spawn()?;
        c.stdin.take().unwrap().write_all(pw.as_bytes())?;
        c.wait()?;
        ui::ok("Password copied to the clipboard");
    } else {
        ui::kv("password", "(in the Keychain: --copy puts it on the clipboard)");
    }
    Ok(())
}
