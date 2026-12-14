//! Two kinds of settings, neither holding secrets:
//!   ~/.config/infra/config.toml   shared: the server, known domains, DNS accounts
//!   <project>/infra.toml          per project: name, type, port, domains
//! Secrets live in the OS secret store (see `platform::secrets`) or on the server with mode 600.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Global {
    /// Let's Encrypt expiry notices (optional).
    pub acme_email: Option<String>,
    pub server: Option<Server>,
    #[serde(default)]
    pub domains: Vec<Domain>,
    /// Vercel team that owns domains, when they aren't in the personal account.
    pub vercel_team_id: Option<String>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Server {
    pub name: String,
    pub ip: String,
    /// What we pass to ssh: an alias from ~/.ssh/config or user@host.
    pub ssh: String,
    /// docker platform architecture: amd64 or arm64
    pub arch: String,
    pub oci_instance_id: Option<String>,
    pub region: Option<String>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Domain {
    pub name: String,
    /// vercel | cloudflare | manual
    pub dns: String,
    pub registrar: Option<String>,
    pub expires: Option<String>,
}

pub fn config_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".config/infra")
}

impl Global {
    pub fn path() -> PathBuf {
        config_dir().join("config.toml")
    }
    pub fn load() -> Result<Global> {
        let p = Self::path();
        if !p.exists() {
            return Ok(Global::default());
        }
        let s = std::fs::read_to_string(&p)?;
        toml::from_str(&s).with_context(|| format!("could not read {}", p.display()))
    }
    pub fn save(&self) -> Result<()> {
        std::fs::create_dir_all(config_dir())?;
        let body = format!(
            "# infra shared settings. No secrets here: they live in the {}.\n{}",
            crate::platform::KEYCHAIN,
            toml::to_string_pretty(self)?
        );
        std::fs::write(Self::path(), body)?;
        Ok(())
    }
    pub fn server(&self) -> Result<&Server> {
        self.server
            .as_ref()
            .context("no server connected yet: run 'infra setup'")
    }
    pub fn domain_for(&self, host: &str) -> Option<&Domain> {
        self.domains
            .iter()
            .filter(|d| host == d.name || host.ends_with(&format!(".{}", d.name)))
            .max_by_key(|d| d.name.len())
    }
    pub fn upsert_domain(&mut self, d: Domain) {
        self.domains.retain(|x| x.name != d.name);
        self.domains.push(d);
        self.domains.sort_by(|a, b| a.name.cmp(&b.name));
    }
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Project {
    pub name: String,
    /// next | vite | node | python | rust | go | static | docker
    pub kind: String,
    /// Port the app listens on inside its container (also passed as $PORT).
    pub port: u16,
    /// Public hostnames. Empty = a free <name>.<ip>.sslip.io address.
    #[serde(default)]
    pub domains: Vec<String>,
    /// Path checked after each deploy; any answer below 500 counts as healthy.
    #[serde(default = "default_health")]
    pub health: String,
    #[serde(default = "default_memory")]
    pub memory: String,
    #[serde(default = "default_env_file")]
    pub env_file: String,
    #[serde(default = "default_dockerfile")]
    pub dockerfile: String,
    /// auto (local Docker if running, else on the server) | local | server
    #[serde(default = "default_build")]
    pub build: String,
    /// Mount a persistent volume at /data.
    #[serde(default)]
    pub volume: bool,
    /// Run a private Postgres next to the app (DATABASE_URL is injected).
    #[serde(default)]
    pub postgres: bool,
    /// false = background worker with no public URL.
    #[serde(default = "yes")]
    pub web: bool,
}

fn default_health() -> String {
    "/".into()
}
fn default_memory() -> String {
    "256m".into()
}
fn default_env_file() -> String {
    ".env.production".into()
}
fn default_dockerfile() -> String {
    "Dockerfile".into()
}
fn default_build() -> String {
    "auto".into()
}
fn yes() -> bool {
    true
}

pub const PROJECT_FILE: &str = "infra.toml";

impl Project {
    /// Finds infra.toml in `dir` or a parent directory.
    pub fn find(dir: &Path) -> Option<PathBuf> {
        let mut d = Some(dir);
        while let Some(p) = d {
            let f = p.join(PROJECT_FILE);
            if f.is_file() {
                return Some(p.to_path_buf());
            }
            d = p.parent();
        }
        None
    }
    pub fn load(root: &Path) -> Result<Project> {
        let s = std::fs::read_to_string(root.join(PROJECT_FILE))?;
        let p: Project = toml::from_str(&s).context("infra.toml is not valid")?;
        validate_name(&p.name)?;
        Ok(p)
    }
    pub fn save(&self, root: &Path) -> Result<()> {
        let body = format!(
            "# Deployment settings for `infra deploy`. Safe to commit: secrets go in {}.\n{}",
            self.env_file,
            toml::to_string_pretty(self)?
        );
        std::fs::write(root.join(PROJECT_FILE), body)?;
        Ok(())
    }
}

pub fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-')
        .chars()
        .take(40)
        .collect::<String>()
        .trim_end_matches('-')
        .to_string()
}

pub fn validate_name(n: &str) -> Result<()> {
    if n.is_empty() || n != slug(n) {
        bail!("'{n}' is not a valid project name (lowercase letters, digits and dashes)");
    }
    Ok(())
}

pub fn validate_host(h: &str) -> Result<String> {
    let h = h.trim().trim_end_matches('.').to_lowercase();
    let ok = h.contains('.')
        && h.split('.').all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        });
    if !ok {
        bail!("'{h}' is not a valid domain name");
    }
    Ok(h)
}

/// Registrable domain (zone) for a hostname: api.example.co.uk → example.co.uk.
pub fn apex(host: &str) -> String {
    const TWO_PART: &[&str] = &[
        "co.uk", "org.uk", "ac.uk", "com.au", "net.au", "co.in", "net.in", "org.in", "co.nz",
        "com.br", "co.jp", "com.sg", "com.lk", "lk", "co.za", "com.mx",
    ];
    let labels: Vec<&str> = host.split('.').collect();
    let n = labels.len();
    if n >= 3 && TWO_PART.contains(&format!("{}.{}", labels[n - 2], labels[n - 1]).as_str()) {
        return labels[n - 3..].join(".");
    }
    labels[n.saturating_sub(2)..].join(".")
}

/// The record name relative to its zone: "" for the apex (also written "@").
pub fn relative(host: &str, zone: &str) -> String {
    if host == zone || host == "@" || host.is_empty() {
        String::new()
    } else {
        host.trim_end_matches(&format!(".{zone}")).to_string()
    }
}

pub fn sslip(name: &str, ip: &str) -> String {
    format!("{name}.{}.sslip.io", ip.replace('.', "-"))
}

pub use crate::platform::secrets;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_are_safe_project_names() {
        assert_eq!(slug("My New Business!"), "my-new-business");
        assert_eq!(slug("--api__v2--"), "api-v2");
        assert!(validate_name("my-app").is_ok());
        assert!(validate_name("My App").is_err());
    }

    #[test]
    fn hosts_are_validated_and_normalised() {
        assert_eq!(
            validate_host("App.Example.COM.").unwrap(),
            "app.example.com"
        );
        assert!(validate_host("localhost").is_err());
        assert!(validate_host("-bad.example.com").is_err());
        assert!(validate_host("a b.com").is_err());
    }

    #[test]
    fn apex_and_relative_names() {
        assert_eq!(apex("api.example.com"), "example.com");
        assert_eq!(apex("example.com"), "example.com");
        assert_eq!(apex("shop.example.co.uk"), "example.co.uk");
        assert_eq!(relative("example.com", "example.com"), "");
        assert_eq!(relative("@", "example.com"), "");
        assert_eq!(relative("a.b.example.com", "example.com"), "a.b");
        assert_eq!(sslip("app", "1.2.3.4"), "app.1-2-3-4.sslip.io");
    }

    #[test]
    fn project_file_round_trips_with_defaults() {
        let p: Project = toml::from_str("name = \"x\"\nkind = \"node\"\nport = 3000\n").unwrap();
        assert_eq!(p.memory, "256m");
        assert_eq!(p.env_file, ".env.production");
        assert!(p.web && !p.postgres && p.domains.is_empty());
        let again: Project = toml::from_str(&toml::to_string(&p).unwrap()).unwrap();
        assert_eq!(again.port, 3000);
    }

    #[test]
    fn longest_matching_domain_wins() {
        let mut g = Global::default();
        for n in ["example.com", "shop.example.com"] {
            g.upsert_domain(Domain {
                name: n.into(),
                dns: "vercel".into(),
                registrar: None,
                expires: None,
            });
        }
        assert_eq!(
            g.domain_for("a.shop.example.com").unwrap().name,
            "shop.example.com"
        );
        assert_eq!(g.domain_for("www.example.com").unwrap().name, "example.com");
        assert!(g.domain_for("other.org").is_none());
    }
}
