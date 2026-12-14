//! Vercel DNS. Reuses the Vercel CLI's own sign-in (`vercel login`, a browser flow): no API key to copy.

use super::{Provider, Record};
use crate::config::{secrets, Global};
use crate::{sh, ui};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

const API: &str = "https://api.vercel.com";

pub struct Vercel {
    token: String,
    team: Option<String>,
}

fn cli_auth_files() -> Vec<std::path::PathBuf> {
    let home = std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default());
    vec![
        home.join("Library/Application Support/com.vercel.cli/auth.json"),
        home.join(".local/share/com.vercel.cli/auth.json"),
        home.join(".config/com.vercel.cli/auth.json"),
    ]
}

/// Token from the environment, the secret store, or the Vercel CLI's sign-in file.
pub fn token() -> Option<String> {
    if let Ok(t) = std::env::var("VERCEL_TOKEN") {
        return Some(t);
    }
    if let Some(t) = secrets::get("vercel-token") {
        return Some(t);
    }
    for f in cli_auth_files() {
        if let Ok(s) = std::fs::read_to_string(&f) {
            if let Ok(v) = serde_json::from_str::<Value>(&s) {
                if let Some(t) = v["token"].as_str().filter(|t| !t.is_empty()) {
                    return Some(t.to_string());
                }
            }
        }
    }
    None
}

fn req(token: &str, method: &str, path: &str, team: Option<&str>) -> ureq::Request {
    let mut url = format!("{API}{path}");
    if let Some(t) = team {
        url.push_str(if url.contains('?') { "&" } else { "?" });
        url.push_str(&format!("teamId={t}"));
    }
    ureq::request(method, &url)
        .set("Authorization", &format!("Bearer {token}"))
        .timeout(std::time::Duration::from_secs(30))
}

fn err_text(e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(code, r) => {
            let body: Value = r.into_json().unwrap_or(Value::Null);
            format!(
                "HTTP {code}: {}",
                body["error"]["message"]
                    .as_str()
                    .unwrap_or("request failed")
            )
        }
        other => other.to_string(),
    }
}

pub fn whoami(token: &str) -> Result<String> {
    let v: Value = req(token, "GET", "/v2/user", None)
        .call()
        .map_err(|e| anyhow::anyhow!(err_text(e)))?
        .into_json()?;
    Ok(v["user"]["username"].as_str().unwrap_or("?").to_string())
}

/// Signs in with the Vercel CLI (browser), refreshing an expired session.
pub fn login() -> Result<String> {
    if !sh::exists("vercel") {
        bail!("the Vercel CLI is not installed: npm i -g vercel");
    }
    ui::step("Signing in to Vercel in your browser (one time; the Vercel CLI keeps the session)");
    sh::run_tty("vercel", &["login"])?;
    token().context("Vercel sign-in finished but no session was found")
}

impl Vercel {
    pub fn connect(g: &mut Global, zone: &str) -> Result<Vercel> {
        let mut tok = token();
        if let Some(t) = &tok {
            if whoami(t).is_err() {
                // Expired CLI session: `vercel whoami` refreshes it when it can.
                let _ = sh::run("vercel", &["whoami"]);
                tok = token().filter(|t| whoami(t).is_ok());
            }
        }
        let tok = match tok {
            Some(t) => t,
            None => {
                ui::info(&format!(
                    "{zone} uses Vercel DNS, and this computer is not signed in to Vercel."
                ));
                if !ui::confirm("Sign in to Vercel now?", true)? {
                    bail!("Vercel sign-in is needed to change {zone}'s DNS");
                }
                login()?
            }
        };
        let mut v = Vercel {
            token: tok,
            team: g.vercel_team_id.clone(),
        };
        v.team = v.find_owner(zone)?;
        if v.team != g.vercel_team_id {
            g.vercel_team_id = v.team.clone();
            g.save()?;
        }
        Ok(v)
    }

    /// Personal account or the team that holds the domain.
    fn find_owner(&self, zone: &str) -> Result<Option<String>> {
        let path = format!("/v5/domains/{zone}");
        let mut candidates: Vec<Option<String>> = vec![self.team.clone(), None];
        if let Ok(r) = req(&self.token, "GET", "/v2/teams", None).call() {
            let v: Value = r.into_json()?;
            for t in v["teams"].as_array().into_iter().flatten() {
                candidates.push(t["id"].as_str().map(String::from));
            }
        }
        candidates.dedup();
        for c in candidates {
            if req(&self.token, "GET", &path, c.as_deref()).call().is_ok() {
                return Ok(c);
            }
        }
        bail!(
            "{zone} is not in your Vercel account or its teams (signed in as {})",
            whoami(&self.token).unwrap_or_default()
        )
    }
}

impl Provider for Vercel {
    fn label(&self) -> String {
        "Vercel DNS".into()
    }

    fn list(&self, zone: &str) -> Result<Vec<Record>> {
        let mut out = vec![];
        let mut until: Option<i64> = None;
        loop {
            let mut path = format!("/v4/domains/{zone}/records?limit=100");
            if let Some(u) = until {
                path.push_str(&format!("&until={u}"));
            }
            let v: Value = req(&self.token, "GET", &path, self.team.as_deref())
                .call()
                .map_err(|e| anyhow::anyhow!("listing {zone} records: {}", err_text(e)))?
                .into_json()?;
            for r in v["records"].as_array().into_iter().flatten() {
                out.push(Record {
                    id: r["id"].as_str().map(String::from),
                    name: r["name"].as_str().unwrap_or("").to_string(),
                    rtype: r["type"].as_str().unwrap_or("").to_string(),
                    value: r["value"].as_str().unwrap_or("").to_string(),
                    priority: r["mxPriority"].as_u64().map(|p| p as u16),
                    system: r["creator"].as_str() == Some("system"),
                });
            }
            match v["pagination"]["next"].as_i64() {
                Some(n) => until = Some(n),
                None => break,
            }
        }
        Ok(out)
    }

    fn create(&self, zone: &str, r: &Record) -> Result<()> {
        let mut body = json!({ "name": r.name, "type": r.rtype, "value": r.value, "ttl": 60 });
        if let Some(p) = r.priority {
            body["mxPriority"] = json!(p);
        }
        req(
            &self.token,
            "POST",
            &format!("/v2/domains/{zone}/records"),
            self.team.as_deref(),
        )
        .send_json(body)
        .map_err(|e| anyhow::anyhow!("adding {}: {}", r.show(zone), err_text(e)))?;
        Ok(())
    }

    fn delete(&self, zone: &str, r: &Record) -> Result<()> {
        let id = r.id.as_deref().context("record has no id")?;
        req(
            &self.token,
            "DELETE",
            &format!("/v2/domains/{zone}/records/{id}"),
            self.team.as_deref(),
        )
        .call()
        .map_err(|e| anyhow::anyhow!("removing {}: {}", r.show(zone), err_text(e)))?;
        Ok(())
    }
}
