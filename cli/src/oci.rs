//! Oracle Cloud through the installed `oci` CLI, so its existing sign-in (~/.oci/config) is reused.

use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::process::{Command, Stdio};

pub fn profile() -> String {
    std::env::var("INFRA_OCI_PROFILE").unwrap_or_else(|_| "DEFAULT".into())
}

/// Reads a key of the active profile in ~/.oci/config.
pub fn conf(key: &str) -> Option<String> {
    let home = std::env::var("HOME").ok()?;
    let s = std::fs::read_to_string(format!("{home}/.oci/config")).ok()?;
    let want = format!("[{}]", profile());
    let mut inside = false;
    for line in s.lines() {
        let l = line.trim();
        if l.starts_with('[') {
            inside = l == want;
            continue;
        }
        if inside {
            if let Some((k, v)) = l.split_once('=') {
                if k.trim() == key {
                    return Some(v.trim().to_string());
                }
            }
        }
    }
    None
}

pub fn available() -> bool {
    crate::sh::exists("oci") && conf("tenancy").is_some()
}

pub fn tenancy() -> Result<String> {
    conf("tenancy").context("~/.oci/config has no tenancy: run 'oci session authenticate' or 'infra login oci'")
}

pub fn region() -> Option<String> {
    conf("region")
}

/// Calls `oci <args> --output json` and returns the parsed JSON (Null for empty output).
pub fn call(args: &[&str]) -> Result<Value> {
    let mut c = Command::new("oci");
    c.args(["--profile", &profile()]);
    if conf("security_token_file").is_some() {
        c.args(["--auth", "security_token"]);
    }
    c.args(args)
        .env("SUPPRESS_LABEL_WARNING", "True")
        .env("PYTHONWARNINGS", "ignore")
        .env("OCI_CLI_SUPPRESS_FILE_PERMISSIONS_WARNING", "True")
        .stdin(Stdio::null());
    let out = c.output().context("could not run the oci CLI")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let msg = serde_json::from_str::<Value>(err.trim().trim_start_matches("ServiceError:").trim())
            .ok()
            .and_then(|v| v["message"].as_str().map(String::from))
            .unwrap_or_else(|| err.lines().last().unwrap_or("").to_string());
        bail!("oci {}: {}", args[..2.min(args.len())].join(" "), msg.trim());
    }
    let s = String::from_utf8_lossy(&out.stdout);
    if s.trim().is_empty() {
        return Ok(Value::Null);
    }
    Ok(serde_json::from_str(&s)?)
}

pub struct Instance {
    pub id: String,
    pub name: String,
    pub shape: String,
    pub state: String,
    pub ocpus: f64,
    pub memory_gb: f64,
    pub public_ip: Option<String>,
}

/// Every compute instance in the tenancy (root compartment and below) with its public IP.
pub fn instances() -> Result<Vec<Instance>> {
    let t = tenancy()?;
    let mut comps = vec![t.clone()];
    if let Ok(v) = call(&["iam", "compartment", "list", "--compartment-id", &t, "--compartment-id-in-subtree", "true", "--all"]) {
        for c in v["data"].as_array().into_iter().flatten() {
            if c["lifecycle-state"] == "ACTIVE" {
                comps.extend(c["id"].as_str().map(String::from));
            }
        }
    }
    let mut out = vec![];
    for comp in comps {
        let v = call(&["compute", "instance", "list", "--compartment-id", &comp, "--all"])?;
        for i in v["data"].as_array().into_iter().flatten() {
            let state = i["lifecycle-state"].as_str().unwrap_or("").to_string();
            if state == "TERMINATED" {
                continue;
            }
            let id = i["id"].as_str().unwrap_or("").to_string();
            let ip = call(&["compute", "instance", "list-vnics", "--instance-id", &id])
                .ok()
                .and_then(|v| v["data"][0]["public-ip"].as_str().map(String::from));
            out.push(Instance {
                name: i["display-name"].as_str().unwrap_or("").into(),
                shape: i["shape"].as_str().unwrap_or("").into(),
                ocpus: i["shape-config"]["ocpus"].as_f64().unwrap_or(0.0),
                memory_gb: i["shape-config"]["memory-in-gbs"].as_f64().unwrap_or(0.0),
                public_ip: ip,
                state,
                id,
            });
        }
    }
    Ok(out)
}

/// OCI Email Delivery's SPF include for the tenancy's region.
pub fn spf_include(region: &str) -> &'static str {
    if region.starts_with("ap-") {
        "ap.rp.oracleemaildelivery.com"
    } else if region.starts_with("eu-") || region.starts_with("uk-") || region.starts_with("me-") || region.starts_with("af-") || region.starts_with("il-") {
        "eu.rp.oracleemaildelivery.com"
    } else {
        "rp.oracleemaildelivery.com"
    }
}
