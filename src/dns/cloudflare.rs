//! Cloudflare DNS. Cloudflare's CLI sign-in (wrangler) cannot edit DNS, so this needs one API token,
//! created once in the browser and kept in the OS secret store.

use super::{Provider, Record};
use crate::config::secrets;
use crate::ui;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

const API: &str = "https://api.cloudflare.com/client/v4";
const KEY: &str = "cloudflare-token";

pub struct Cloudflare {
    token: String,
    zone_id: String,
}

fn call(token: &str, method: &str, path: &str, body: Option<Value>) -> Result<Value> {
    let r = ureq::request(method, &format!("{API}{path}"))
        .set("Authorization", &format!("Bearer {token}"))
        .timeout(std::time::Duration::from_secs(30));
    let res = match body {
        Some(b) => r.send_json(b),
        None => r.call(),
    };
    match res {
        Ok(r) => Ok(r.into_json()?),
        Err(ureq::Error::Status(code, r)) => {
            let v: Value = r.into_json().unwrap_or(Value::Null);
            bail!(
                "Cloudflare HTTP {code}: {}",
                v["errors"][0]["message"]
                    .as_str()
                    .unwrap_or("request failed")
            )
        }
        Err(e) => Err(e.into()),
    }
}

pub fn token() -> Option<String> {
    std::env::var("CLOUDFLARE_API_TOKEN")
        .ok()
        .or_else(|| secrets::get(KEY))
}

pub fn login() -> Result<String> {
    ui::info("Cloudflare needs an API token for DNS (its CLI sign-in cannot edit DNS). One time:");
    ui::info(
        "  1. Open https://dash.cloudflare.com/profile/api-tokens → Create Token → 'Edit zone DNS'",
    );
    ui::info("  2. Zone Resources: All zones (or the zones you want) → Create");
    crate::platform::open_url("https://dash.cloudflare.com/profile/api-tokens");
    let t = ui::secret("Paste the token (hidden; stored in your system secret store)")?;
    let v = call(&t, "GET", "/user/tokens/verify", None)?;
    if v["result"]["status"] != "active" {
        bail!("Cloudflare says this token is not active");
    }
    secrets::set(KEY, &t)?;
    ui::ok("Cloudflare token verified and saved to the secret store");
    Ok(t)
}

impl Cloudflare {
    pub fn connect(zone: &str) -> Result<Cloudflare> {
        let token = match token() {
            Some(t) => t,
            None => login()?,
        };
        let v = call(&token, "GET", &format!("/zones?name={zone}"), None)?;
        let zone_id = v["result"][0]["id"]
            .as_str()
            .with_context(|| format!("{zone} is not visible to this Cloudflare token"))?
            .to_string();
        Ok(Cloudflare { token, zone_id })
    }
}

impl Provider for Cloudflare {
    fn label(&self) -> String {
        "Cloudflare DNS".into()
    }
    fn list(&self, zone: &str) -> Result<Vec<Record>> {
        let v = call(
            &self.token,
            "GET",
            &format!("/zones/{}/dns_records?per_page=1000", self.zone_id),
            None,
        )?;
        Ok(v["result"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|r| {
                let full = r["name"].as_str().unwrap_or("");
                Record {
                    id: r["id"].as_str().map(String::from),
                    name: crate::config::relative(full, zone),
                    rtype: r["type"].as_str().unwrap_or("").into(),
                    value: r["content"].as_str().unwrap_or("").trim_matches('"').into(),
                    priority: r["priority"].as_u64().map(|p| p as u16),
                    system: false,
                }
            })
            .collect())
    }
    fn create(&self, zone: &str, r: &Record) -> Result<()> {
        let mut b = json!({ "type": r.rtype, "name": r.fqdn(zone), "content": r.value, "ttl": 1, "proxied": false });
        if let Some(p) = r.priority {
            b["priority"] = json!(p);
        }
        call(
            &self.token,
            "POST",
            &format!("/zones/{}/dns_records", self.zone_id),
            Some(b),
        )?;
        Ok(())
    }
    fn delete(&self, _zone: &str, r: &Record) -> Result<()> {
        let id = r.id.as_deref().context("record has no id")?;
        call(
            &self.token,
            "DELETE",
            &format!("/zones/{}/dns_records/{id}", self.zone_id),
            None,
        )?;
        Ok(())
    }
}
