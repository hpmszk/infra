//! Domains: register an owned domain with infra, inspect it, point hosts at the server.

use crate::config::{self, Domain, Global, Project};
use crate::{dns, sh, ui};
use anyhow::{bail, Result};

pub struct Whois {
    pub registered: bool,
    pub registrar: Option<String>,
    pub expires: Option<String>,
}

pub fn whois(zone: &str) -> Whois {
    let out = sh::try_run("whois", &[zone]).unwrap_or_default();
    let low = out.to_lowercase();
    let missing = [
        "no match for",
        "not found",
        "no data found",
        "domain not found",
        "status: free",
        "no entries found",
    ]
    .iter()
    .any(|m| low.contains(m));
    let field = |keys: &[&str]| {
        out.lines().find_map(|l| {
            let t = l.trim();
            keys.iter()
                .find_map(|k| t.strip_prefix(k).map(|v| v.trim().to_string()))
                .filter(|v| !v.is_empty())
        })
    };
    Whois {
        registered: !missing && !out.trim().is_empty(),
        registrar: field(&["Registrar:", "registrar:"]),
        expires: field(&[
            "Registry Expiry Date:",
            "Registrar Registration Expiration Date:",
            "Expiry Date:",
            "paid-till:",
        ])
        .map(|d| d.chars().take(10).collect()),
    }
}

/// Address ranges of common hosts, to explain where a domain points today.
fn host_of(ip: &str) -> Option<&'static str> {
    if ip.starts_with("76.76.21.")
        || ip.starts_with("216.198.79.")
        || ip.starts_with("64.29.17.")
        || ip.starts_with("66.33.60.")
    {
        Some("Vercel")
    } else if ip.starts_with("185.199.10") {
        Some("GitHub Pages")
    } else if ip.starts_with("75.2.60.") || ip.starts_with("99.83.") {
        Some("Netlify")
    } else {
        None
    }
}

pub fn add(g: &mut Global, input: &str) -> Result<()> {
    let host = config::validate_host(input)?;
    let zone = config::apex(&host);
    ui::header(&format!("Adding {zone}"));

    ui::step("Checking registration");
    let w = whois(&zone);
    if !w.registered {
        ui::warn(&format!("{zone} doesn't look registered."));
        ui::info("infra manages DNS for domains you own; buying one happens at a registrar.");
        ui::info(&format!(
            "  Namecheap:  https://www.namecheap.com/domains/registration/results/?domain={zone}"
        ));
        ui::info(&format!("  Cloudflare: https://domains.cloudflare.com/?domain={zone}  (sold at cost, DNS included)"));
        ui::info(&format!("After buying it, run: infra domain add {zone}"));
        bail!("{zone} is not registered yet");
    }
    ui::kv("registrar", w.registrar.as_deref().unwrap_or("unknown"));
    if let Some(e) = &w.expires {
        ui::kv("expires", e);
    }
    let ns = dns::nameservers(&zone);
    let kind = dns::identify(&ns);
    let dns_label = match kind {
        "vercel" => "Vercel DNS (managed by infra through your Vercel sign-in)",
        "cloudflare" => "Cloudflare DNS (managed by infra with a stored token)",
        "namecheap" => "Namecheap BasicDNS (no automation: infra shows records and verifies them)",
        "none" => "no nameservers (registration may be brand new)",
        _ => "another DNS host (infra shows records and verifies them)",
    };
    ui::kv(
        "DNS host",
        &format!("{} — {dns_label}", ns.first().cloned().unwrap_or_default()),
    );
    if kind == "namecheap" {
        ui::info("For hands-off DNS, switch nameservers to a free automated DNS host (Cloudflare or Vercel). Namecheap's own API");
        ui::info("needs a paid-account threshold and a whitelisted IP, so it isn't a good fit.");
    }

    // Current state.
    let a = sh::dig("A", &zone, None);
    let www = sh::dig("A", &format!("www.{zone}"), None);
    let mx = crate::email::mx_lookup(&zone);
    let where_ = |ips: &[String]| -> String {
        if ips.is_empty() {
            return "nothing".into();
        }
        let server = g.server.as_ref().map(|s| s.ip.as_str()).unwrap_or("");
        if ips.iter().any(|i| i == server) {
            return format!("{} (this server)", ips.join(", "));
        }
        match ips.iter().find_map(|i| host_of(i)) {
            Some(h) => format!("{} ({h})", ips.join(", ")),
            None => ips.join(", "),
        }
    };
    ui::kv(&zone, &where_(&a));
    ui::kv(&format!("www.{zone}"), &where_(&www));
    ui::kv(
        "email (MX)",
        &if mx.is_empty() {
            "none".to_string()
        } else {
            mx.join(", ")
        },
    );

    if matches!(kind, "vercel" | "cloudflare") {
        ui::step("Connecting to the DNS provider");
        let p = dns::provider(g, &zone)?;
        let n = p.list(&zone)?.len();
        ui::ok(&format!("{} access works ({n} records)", p.label()));
    }
    g.upsert_domain(Domain {
        name: zone.clone(),
        dns: kind.into(),
        registrar: w.registrar.clone(),
        expires: w.expires.clone(),
    });
    g.save()?;
    ui::ok(&format!("{zone} added"));

    // Attach to the project in this folder.
    let cwd = std::env::current_dir()?;
    if let Some(root) = Project::find(&cwd) {
        let mut p = Project::load(&root)?;
        let options = vec![
            zone.clone(),
            format!("{}.{zone}", p.name),
            format!("app.{zone}"),
            "Don't attach it".into(),
        ];
        let busy = a.iter().any(|i| host_of(i).is_some());
        if busy {
            ui::warn(&format!(
                "{zone} itself currently serves a site elsewhere; a subdomain avoids replacing it."
            ));
        }
        let i = ui::select(
            &format!("Use it for project '{}'?", p.name),
            &options,
            if host == zone && !busy { 0 } else { 1 },
        )?;
        if i < 3 {
            let h = if host != zone && i == 1 {
                host.clone()
            } else {
                options[i].clone()
            };
            if !p.domains.contains(&h) {
                p.domains.push(h.clone());
            }
            if h == zone
                && ui::confirm(&format!("Also serve www.{zone}?"), true)?
                && !p.domains.contains(&format!("www.{zone}"))
            {
                p.domains.push(format!("www.{zone}"));
            }
            p.save(&root)?;
            ui::ok(&format!(
                "{} will serve {}. Run 'infra deploy' to go live.",
                p.name,
                p.domains.join(", ")
            ));
        }
    } else {
        ui::info("Attach it to a project: in the project folder, run 'infra init' (or 'infra domain add' again).");
    }
    if mx.is_empty() {
        ui::info(&format!("Email: infra email setup {zone}"));
    }
    Ok(())
}

pub fn list(g: &Global) -> Result<()> {
    if g.domains.is_empty() {
        ui::info("No domains yet: infra domain add example.com");
        return Ok(());
    }
    let ip = g.server.as_ref().map(|s| s.ip.clone()).unwrap_or_default();
    let mut rows = vec![];
    for d in &g.domains {
        let a = sh::dig("A", &d.name, None);
        let points = if a.contains(&ip) {
            console::style("this server").green().to_string()
        } else {
            a.iter()
                .find_map(|i| host_of(i))
                .map(String::from)
                .unwrap_or_else(|| a.join(","))
        };
        let mx = crate::email::mx_lookup(&d.name);
        let mail = if mx.is_empty() {
            "-".to_string()
        } else {
            crate::email::mx_provider(&mx).to_string()
        };
        rows.push(vec![
            d.name.clone(),
            d.dns.clone(),
            d.registrar.clone().unwrap_or_default(),
            d.expires.clone().unwrap_or_default(),
            points,
            mail,
        ]);
    }
    ui::table(
        &[
            "DOMAIN",
            "DNS",
            "REGISTRAR",
            "EXPIRES",
            "APEX POINTS TO",
            "EMAIL",
        ],
        &rows,
    );
    Ok(())
}

pub fn check(g: &Global, input: &str) -> Result<()> {
    let host = config::validate_host(input)?;
    let zone = g
        .domain_for(&host)
        .map(|d| d.name.clone())
        .unwrap_or_else(|| config::apex(&host));
    let ip = g.server.as_ref().map(|s| s.ip.clone()).unwrap_or_default();
    ui::header(&host.to_string());
    let ns = dns::nameservers(&zone);
    ui::kv("nameservers", &ns.join(", "));
    for h in [host.clone(), format!("www.{zone}")]
        .iter()
        .collect::<std::collections::BTreeSet<_>>()
    {
        let a = sh::dig("A", h, None);
        let mark = if a.contains(&ip) {
            "✓ this server"
        } else if a.is_empty() {
            "✗ no address"
        } else {
            "elsewhere"
        };
        ui::kv(h, &format!("{} {mark}", a.join(", ")));
        if !a.is_empty() {
            match crate::project::https_check(h, 0) {
                Ok(c) => ui::kv("", &format!("✓ HTTPS works (HTTP {c})")),
                Err(e) => ui::kv("", &format!("✗ HTTPS: {e}")),
            }
        }
    }
    let caa = sh::dig("CAA", &zone, None);
    if !caa.is_empty() && !caa.iter().any(|c| c.contains("letsencrypt.org")) {
        ui::warn("A CAA record blocks Let's Encrypt: add 0 issue \"letsencrypt.org\"");
    }
    crate::email::report(&zone);
    Ok(())
}
