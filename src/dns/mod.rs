//! DNS: finds who serves a domain's DNS, then reads and changes records through that provider.
//! Registration (the registrar, e.g. Namecheap) and DNS hosting (e.g. Vercel DNS) are separate:
//! records are changed where the nameservers point, which is not always the registrar.

pub mod cloudflare;
pub mod vercel;

use crate::config::{apex, relative, Global};
use crate::{sh, ui};
use anyhow::{bail, Result};

#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub id: Option<String>,
    /// Relative to the zone; "" is the apex.
    pub name: String,
    pub rtype: String,
    pub value: String,
    pub priority: Option<u16>,
    /// Records the provider manages itself (cannot be deleted through the API).
    pub system: bool,
}

impl Record {
    pub fn new(name: &str, rtype: &str, value: &str) -> Record {
        Record {
            id: None,
            name: name.into(),
            rtype: rtype.into(),
            value: value.into(),
            priority: None,
            system: false,
        }
    }
    pub fn mx(name: &str, prio: u16, value: &str) -> Record {
        Record {
            priority: Some(prio),
            ..Record::new(name, "MX", value)
        }
    }
    pub fn fqdn(&self, zone: &str) -> String {
        if self.name.is_empty() {
            zone.to_string()
        } else {
            format!("{}.{zone}", self.name)
        }
    }
    pub fn show(&self, zone: &str) -> String {
        let prio = self.priority.map(|p| format!("{p} ")).unwrap_or_default();
        format!(
            "{:<5} {:<34} {}{}",
            self.rtype,
            self.fqdn(zone),
            prio,
            self.value
        )
    }
    fn same_value(&self, o: &Record) -> bool {
        let n = |s: &str| {
            s.trim()
                .trim_end_matches('.')
                .trim_matches('"')
                .to_lowercase()
        };
        self.rtype == o.rtype
            && self.name == o.name
            && n(&self.value) == n(&o.value)
            && (self.rtype != "MX" || self.priority == o.priority)
    }
}

pub trait Provider {
    fn label(&self) -> String;
    fn list(&self, zone: &str) -> Result<Vec<Record>>;
    fn create(&self, zone: &str, r: &Record) -> Result<()>;
    fn delete(&self, zone: &str, r: &Record) -> Result<()>;
}

/// Identifies a DNS host from its nameservers.
pub fn identify(ns: &[String]) -> &'static str {
    let all = ns.join(" ").to_lowercase();
    if all.contains("vercel-dns.com") {
        "vercel"
    } else if all.contains("cloudflare.com") {
        "cloudflare"
    } else if all.contains("registrar-servers.com") {
        "namecheap"
    } else if all.is_empty() {
        "none"
    } else {
        "other"
    }
}

pub fn nameservers(zone: &str) -> Vec<String> {
    sh::dig("NS", zone, None)
}

/// A provider for the zone, signing in if needed. Unsupported hosts get a manual provider that
/// prints the records to add and then checks them with DNS lookups.
pub fn provider(g: &mut Global, zone: &str) -> Result<Box<dyn Provider>> {
    let ns = nameservers(zone);
    let kind = identify(&ns);
    Ok(match kind {
        "vercel" => Box::new(vercel::Vercel::connect(g, zone)?),
        "cloudflare" => Box::new(cloudflare::Cloudflare::connect(zone)?),
        _ => Box::new(Manual { ns }),
    })
}

/// How a desired record combines with what exists under the same name.
#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    /// Replace A/AAAA/CNAME at this name (a host can point one place).
    Address,
    /// Replace the whole MX set at this name.
    MxSet,
    /// Replace the TXT that starts with this prefix (v=spf1, v=DMARC1, forward-email=…).
    TxtPrefix(&'static str),
    /// Add if missing (CNAME/TXT for DKIM, verification records).
    Add,
}

pub struct Change {
    pub add: Vec<Record>,
    pub remove: Vec<Record>,
}

pub fn plan(existing: &[Record], want: &[(Record, Mode)]) -> Change {
    let mut add = vec![];
    let mut remove: Vec<Record> = vec![];
    for (w, mode) in want {
        if existing.iter().any(|e| e.same_value(w)) && *mode != Mode::MxSet {
            // Address: also drop other addresses at this name.
            if *mode == Mode::Address {
                for e in existing.iter().filter(|e| {
                    e.name == w.name
                        && ["A", "AAAA", "CNAME", "ALIAS"].contains(&e.rtype.as_str())
                        && !e.same_value(w)
                }) {
                    if !remove.contains(e) {
                        remove.push(e.clone());
                    }
                }
            }
            continue;
        }
        let conflicts: Vec<&Record> = existing
            .iter()
            .filter(|e| e.name == w.name)
            .filter(|e| match mode {
                Mode::Address => {
                    ["A", "AAAA", "CNAME", "ALIAS"].contains(&e.rtype.as_str()) && !e.same_value(w)
                }
                Mode::MxSet => e.rtype == "MX" && !want.iter().any(|(x, _)| x.same_value(e)),
                Mode::TxtPrefix(p) => {
                    e.rtype == "TXT"
                        && e.value
                            .trim_matches('"')
                            .to_lowercase()
                            .starts_with(&p.to_lowercase())
                        && !e.same_value(w)
                }
                Mode::Add => false,
            })
            .collect();
        for c in conflicts {
            if !remove.contains(c) {
                remove.push(c.clone());
            }
        }
        if !existing.iter().any(|e| e.same_value(w)) && !add.contains(w) {
            add.push(w.clone());
        }
    }
    Change { add, remove }
}

/// Shows the change, asks, applies it. Returns false if the user declined.
pub fn apply(p: &dyn Provider, zone: &str, want: &[(Record, Mode)], why: &str) -> Result<bool> {
    let existing = p.list(zone)?;
    let ch = plan(&existing, want);
    if ch.add.is_empty() && ch.remove.is_empty() {
        ui::ok(&format!("DNS already correct for {why}"));
        return Ok(true);
    }
    ui::step(&format!("DNS changes on {} for {why}:", p.label()));
    for r in &ch.remove {
        eprintln!("    {} {}", console::style("- remove").red(), r.show(zone));
    }
    for r in &ch.add {
        eprintln!(
            "    {} {}",
            console::style("+ add   ").green(),
            r.show(zone)
        );
    }
    if let Some(sys) = ch.remove.iter().find(|r| r.system) {
        ui::warn(&format!(
            "{} is managed by {} itself (e.g. the domain is attached to a hosted project). Remove the domain from that project first, or pick another hostname.",
            sys.fqdn(zone),
            p.label()
        ));
        bail!("cannot replace a provider-managed record");
    }
    if !ch.remove.is_empty() {
        ui::warn(
            "Removing records changes where that name points. Make sure nothing still needs them.",
        );
    }
    // Replacing records is never auto-approved by --yes: it can take a live site or mailbox offline.
    let go = if ch.remove.is_empty() {
        ui::confirm("Apply these DNS changes?", true)?
    } else {
        ui::ask("Apply these DNS changes?", false)?
    };
    if !go {
        ui::warn("DNS left unchanged");
        return Ok(false);
    }
    for r in &ch.remove {
        p.delete(zone, r)?;
    }
    for r in &ch.add {
        p.create(zone, r)?;
    }
    ui::ok("DNS updated");
    Ok(true)
}

/// Polls the zone's authoritative nameservers until the record is visible.
pub fn wait_visible(zone: &str, r: &Record, secs: u64) -> bool {
    let ns = nameservers(zone);
    let server = ns.first().cloned();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(secs);
    loop {
        let got = sh::dig(&r.rtype, &r.fqdn(zone), server.as_deref());
        let want = r.value.trim_end_matches('.').to_lowercase();
        if got.iter().any(|g| {
            let g = g.to_lowercase();
            g == want || g.ends_with(&format!(" {want}")) || g.trim_matches('"') == want
        }) {
            return true;
        }
        if std::time::Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_secs(5));
    }
}

/// For DNS hosts without an API integration: shows the records and verifies them with lookups.
pub struct Manual {
    pub ns: Vec<String>,
}

impl Provider for Manual {
    fn label(&self) -> String {
        format!(
            "your DNS host ({})",
            self.ns
                .first()
                .cloned()
                .unwrap_or_else(|| "no nameservers".into())
        )
    }
    fn list(&self, zone: &str) -> Result<Vec<Record>> {
        // What the public DNS says for the names we usually manage.
        let mut out = vec![];
        for name in ["", "www"] {
            let fq = if name.is_empty() {
                zone.to_string()
            } else {
                format!("{name}.{zone}")
            };
            for t in ["A", "CNAME"] {
                for v in sh::dig(t, &fq, None) {
                    if t == "A" || sh::dig("A", &fq, None).is_empty() {
                        out.push(Record::new(name, t, &v));
                    }
                }
            }
        }
        Ok(out)
    }
    fn create(&self, zone: &str, r: &Record) -> Result<()> {
        ui::warn(&format!(
            "Add this record at {}: {}",
            self.label(),
            r.show(zone)
        ));
        if !ui::confirm("Added it? (I'll check DNS)", true)? {
            bail!("record not added");
        }
        ui::step("Checking DNS (up to 5 minutes)");
        if !wait_visible(zone, r, 300) {
            bail!(
                "{} is not visible in DNS yet; re-run when it is",
                r.fqdn(zone)
            );
        }
        Ok(())
    }
    fn delete(&self, zone: &str, r: &Record) -> Result<()> {
        ui::warn(&format!(
            "Delete this record at {}: {}",
            self.label(),
            r.show(zone)
        ));
        if !ui::confirm("Deleted it?", true)? {
            bail!("record not deleted");
        }
        Ok(())
    }
}

/// Points a hostname at the server (A record), through whichever provider serves its zone.
pub fn point_host(g: &mut Global, host: &str, ip: &str) -> Result<bool> {
    if host.ends_with(".sslip.io") {
        return Ok(true);
    }
    let zone = g
        .domain_for(host)
        .map(|d| d.name.clone())
        .unwrap_or_else(|| apex(host));
    // Already correct publicly? Then don't bother the provider.
    if sh::dig("A", host, None) == vec![ip.to_string()] && sh::dig("CNAME", host, None).is_empty() {
        ui::ok(&format!("{host} already points to {ip}"));
        return Ok(true);
    }
    let p = provider(g, &zone)?;
    let rec = Record::new(&relative(host, &zone), "A", ip);
    let done = apply(p.as_ref(), &zone, &[(rec.clone(), Mode::Address)], host)?;
    if done {
        ui::step(&format!("Waiting for {host} to resolve to {ip}"));
        if wait_visible(&zone, &rec, 120) {
            ui::ok(&format!("{host} → {ip}"));
        } else {
            ui::warn(&format!(
                "{host} is not answering with {ip} yet; DNS can take a few minutes"
            ));
        }
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_replaces_other_targets_at_the_same_name_only() {
        let existing = vec![
            Record {
                id: Some("1".into()),
                ..Record::new("", "A", "76.76.21.21")
            },
            Record {
                id: Some("2".into()),
                ..Record::new("www", "CNAME", "cname.vercel-dns.com")
            },
        ];
        let ch = plan(
            &existing,
            &[(Record::new("", "A", "10.0.0.1"), Mode::Address)],
        );
        assert_eq!(ch.add, vec![Record::new("", "A", "10.0.0.1")]);
        assert_eq!(ch.remove.len(), 1);
        assert_eq!(ch.remove[0].value, "76.76.21.21");
    }

    #[test]
    fn already_correct_records_change_nothing() {
        let existing = vec![Record::new("api", "A", "10.0.0.1")];
        let ch = plan(
            &existing,
            &[(Record::new("api", "A", "10.0.0.1"), Mode::Address)],
        );
        assert!(ch.add.is_empty() && ch.remove.is_empty());
    }

    #[test]
    fn txt_prefix_replaces_only_matching_txt() {
        let existing = vec![
            Record::new("", "TXT", "v=spf1 include:old.com ~all"),
            Record::new("", "TXT", "google-site-verification=abc"),
        ];
        let ch = plan(
            &existing,
            &[(
                Record::new("", "TXT", "v=spf1 include:new.com ~all"),
                Mode::TxtPrefix("v=spf1"),
            )],
        );
        assert_eq!(ch.remove.len(), 1);
        assert!(ch.remove[0].value.contains("old.com"));
    }

    #[test]
    fn mx_set_is_replaced_as_a_whole() {
        let existing = vec![
            Record::mx("", 10, "mx.old.com"),
            Record::mx("", 20, "mx1.forwardemail.net"),
        ];
        let want = vec![
            (Record::mx("", 10, "mx1.forwardemail.net"), Mode::MxSet),
            (Record::mx("", 10, "mx2.forwardemail.net"), Mode::MxSet),
        ];
        let ch = plan(&existing, &want);
        assert_eq!(ch.add.len(), 2);
        assert_eq!(ch.remove.len(), 2, "old MX and the wrong-priority one go");
    }

    #[test]
    fn dns_hosts_are_identified() {
        assert_eq!(identify(&["ns1.vercel-dns.com".into()]), "vercel");
        assert_eq!(identify(&["ada.ns.cloudflare.com".into()]), "cloudflare");
        assert_eq!(
            identify(&["dns1.registrar-servers.com".into()]),
            "namecheap"
        );
        assert_eq!(identify(&[]), "none");
    }
}
