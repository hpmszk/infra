//! Resend: sending email from your domains. One full-access API key, created once in the browser
//! and kept in the OS secret store; per-domain sending-only keys are created from it for apps.
//! API: https://resend.com/docs/api-reference

use crate::config::secrets;
use crate::dns::{Mode, Record};
use crate::ui;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

const API: &str = "https://api.resend.com";
const KEY: &str = "resend-api-key";
pub const SMTP_HOST: &str = "smtp.resend.com";

fn send_key_account(zone: &str) -> String {
    format!("resend-send-{zone}")
}

fn call(key: &str, method: &str, path: &str, body: Option<Value>) -> Result<Value> {
    let r = ureq::request(method, &format!("{API}{path}"))
        .set("Authorization", &format!("Bearer {key}"))
        .set("User-Agent", "infra-cli")
        .timeout(std::time::Duration::from_secs(30));
    let res = match body {
        Some(b) => r.send_json(b),
        None => r.call(),
    };
    match res {
        Ok(r) => Ok(r.into_json().unwrap_or(Value::Null)),
        Err(ureq::Error::Status(code, r)) => {
            let v: Value = r.into_json().unwrap_or(Value::Null);
            bail!(
                "Resend HTTP {code}: {}",
                v["message"].as_str().unwrap_or("request failed")
            )
        }
        Err(e) => Err(e.into()),
    }
}

pub fn key() -> Option<String> {
    std::env::var("RESEND_API_KEY")
        .ok()
        .or_else(|| secrets::get(KEY))
}

pub fn login() -> Result<String> {
    ui::info("Resend has no CLI sign-in, so it needs one API key (one time):");
    ui::info("  1. Sign up / sign in at https://resend.com (free: 3,000 emails/month, 100/day)");
    ui::info("  2. API Keys → Create API Key → Permission: Full access → copy it");
    crate::platform::open_url("https://resend.com/api-keys");
    let k = ui::secret("Paste the API key (hidden; stored in your system secret store)")?;
    if !k.starts_with("re_") {
        bail!("Resend keys start with re_");
    }
    call(&k, "GET", "/domains", None).context("Resend rejected the key (it needs Full access)")?;
    secrets::set(KEY, &k)?;
    ui::ok("Resend key verified and saved to the secret store");
    Ok(k)
}

pub fn connect() -> Result<String> {
    match key() {
        Some(k) => Ok(k),
        None => login(),
    }
}

/// The Resend domain for `zone`, created if missing. Returns its full JSON (with DNS records).
pub fn ensure_domain(key: &str, zone: &str) -> Result<Value> {
    let list = call(key, "GET", "/domains", None)?;
    let found = list["data"]
        .as_array()
        .and_then(|a| a.iter().find(|d| d["name"] == zone).cloned());
    let id = match found {
        Some(d) => {
            ui::ok(&format!(
                "{zone} is already in Resend ({})",
                d["status"].as_str().unwrap_or("?")
            ));
            d["id"].as_str().unwrap_or("").to_string()
        }
        None => {
            let regions =
                ["us-east-1", "eu-west-1", "ap-northeast-1", "sa-east-1"].map(String::from);
            let i = ui::select("Send from which Resend region?", &regions, 0)?;
            let d = call(
                key,
                "POST",
                "/domains",
                Some(json!({ "name": zone, "region": regions[i] })),
            )?;
            ui::ok(&format!("Added {zone} to Resend ({})", regions[i]));
            d["id"]
                .as_str()
                .context("Resend returned no domain id")?
                .to_string()
        }
    };
    call(key, "GET", &format!("/domains/{id}"), None)
}

/// Resend's sending records as infra records. Skipped: tracking (stays off) and receiving, whose
/// root MX would take mail away from the domain's mailbox or forwarding provider.
pub fn records(domain: &Value, zone: &str) -> Vec<(Record, Mode)> {
    let mut out = vec![];
    for r in domain["records"].as_array().into_iter().flatten() {
        if r["record"] == "Tracking" || r["record"] == "Receiving" {
            continue;
        }
        let name = r["name"].as_str().unwrap_or("");
        let name = crate::config::relative(name.trim_end_matches('.'), zone);
        let rtype = r["type"].as_str().unwrap_or("");
        let value = r["value"]
            .as_str()
            .unwrap_or("")
            .trim_matches('"')
            .to_string();
        let rec = match rtype {
            "MX" => Record::mx(&name, r["priority"].as_u64().unwrap_or(10) as u16, &value),
            _ => Record::new(&name, rtype, &value),
        };
        let mode = match rtype {
            "MX" => Mode::MxSet,
            "CNAME" => Mode::Address,
            "TXT" if value.starts_with("v=spf1") => Mode::TxtPrefix("v=spf1"),
            "TXT" if value.starts_with("p=") => Mode::TxtPrefix("p="),
            _ => Mode::Add,
        };
        out.push((rec, mode));
    }
    out
}

/// Asks Resend to check the records and waits a little for the result.
pub fn verify(key: &str, domain: &Value, secs: u64) -> Result<String> {
    let id = domain["id"].as_str().context("no domain id")?;
    call(key, "POST", &format!("/domains/{id}/verify"), None)?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(secs);
    loop {
        let d = call(key, "GET", &format!("/domains/{id}"), None)?;
        let st = d["status"].as_str().unwrap_or("unknown").to_string();
        if st == "verified" || st == "failed" || std::time::Instant::now() > deadline {
            return Ok(st);
        }
        std::thread::sleep(std::time::Duration::from_secs(10));
    }
}

/// A sending-only key limited to this domain, for apps and SMTP. Created once, kept in the secret store.
pub fn sending_key(key: &str, domain: &Value, zone: &str) -> Result<String> {
    if let Some(k) = secrets::get(&send_key_account(zone)) {
        return Ok(k);
    }
    let id = domain["id"].as_str().context("no domain id")?;
    let r = call(
        key,
        "POST",
        "/api-keys",
        Some(
            json!({ "name": format!("infra {zone}"), "permission": "sending_access", "domain_id": id }),
        ),
    )?;
    let t = r["token"]
        .as_str()
        .context("Resend returned no key")?
        .to_string();
    secrets::set(&send_key_account(zone), &t)?;
    ui::ok(&format!(
        "Created a sending-only key for {zone} (saved to the secret store)"
    ));
    Ok(t)
}

/// Whether receiving is switched on for this domain in Resend.
pub fn receiving_enabled(domain: &Value) -> bool {
    domain["capabilities"]["receiving"] == "enabled"
}

pub fn stored_sending_key(zone: &str) -> Option<String> {
    secrets::get(&send_key_account(zone))
}

pub fn status(zone: &str) -> Option<String> {
    let k = key()?;
    let list = call(&k, "GET", "/domains", None).ok()?;
    list["data"]
        .as_array()?
        .iter()
        .find(|d| d["name"] == zone)
        .and_then(|d| d["status"].as_str().map(String::from))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dns::plan;

    #[test]
    fn maps_resend_records_without_touching_root_mail() {
        let dom = json!({ "records": [
            { "record": "DKIM", "name": "resend._domainkey", "type": "TXT", "value": "p=MIGfKEY" },
            { "record": "SPF", "name": "send", "type": "MX", "value": "feedback-smtp.us-east-1.amazonses.com", "priority": 10 },
            { "record": "SPF", "name": "send", "type": "TXT", "value": "\"v=spf1 include:amazonses.com ~all\"" },
            { "record": "Tracking", "name": "links.example.com", "type": "CNAME", "value": "links1.resend-dns.com" },
            { "record": "Receiving", "name": "@", "type": "MX", "value": "receive-apne1.forge.rmta.net", "priority": 9 }
        ]});
        let want = records(&dom, "example.com");
        assert_eq!(want.len(), 3, "tracking and receiving records are skipped");
        assert_eq!(want[0].0.name, "resend._domainkey");
        assert_eq!(want[1].0.priority, Some(10));
        assert_eq!(want[2].0.value, "v=spf1 include:amazonses.com ~all");
        // Existing Zoho MX and root SPF must survive.
        let existing = vec![
            Record::mx("", 10, "mx.zoho.com"),
            Record::new("", "TXT", "v=spf1 include:zoho.com ~all"),
        ];
        let ch = plan(&existing, &want);
        assert!(ch.remove.is_empty(), "nothing at the root is removed");
        assert_eq!(ch.add.len(), 3);
    }
}
