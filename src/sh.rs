//! Running local programs (docker, oci, dig, whois, vercel, security, git).

use anyhow::{bail, Context, Result};
use std::process::{Command, Stdio};

pub fn exists(bin: &str) -> bool {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join(bin).is_file()))
        .unwrap_or(false)
}

/// Runs a program and returns stdout. stderr is included in the error.
pub fn run(bin: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("could not start {bin}"))?;
    if !out.status.success() {
        bail!(
            "{bin} {} failed: {}",
            args.first().copied().unwrap_or(""),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

/// Same as `run`, but a failure is an empty result.
pub fn try_run(bin: &str, args: &[&str]) -> Option<String> {
    run(bin, args).ok()
}

/// Runs with the terminal attached (for builds, logins and anything interactive).
pub fn run_tty(bin: &str, args: &[&str]) -> Result<()> {
    let st = Command::new(bin)
        .args(args)
        .status()
        .with_context(|| format!("could not start {bin}"))?;
    if !st.success() {
        bail!("{bin} {} failed", args.first().copied().unwrap_or(""));
    }
    Ok(())
}

pub fn run_tty_in(dir: &std::path::Path, bin: &str, args: &[&str]) -> Result<()> {
    let st = Command::new(bin)
        .args(args)
        .current_dir(dir)
        .status()
        .with_context(|| format!("could not start {bin}"))?;
    if !st.success() {
        bail!(
            "{bin} {} failed (output above)",
            args.first().copied().unwrap_or("")
        );
    }
    Ok(())
}

/// Single-quotes a string for a POSIX shell.
pub fn q(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// `dig +short` answers, without trailing dots and quotes.
pub fn dig(rtype: &str, name: &str, server: Option<&str>) -> Vec<String> {
    let at;
    let mut args = vec!["+short", "+time=3", "+tries=2"];
    if let Some(s) = server {
        at = format!("@{s}");
        args.push(&at);
    }
    args.push(rtype);
    args.push(name);
    try_run("dig", &args)
        .unwrap_or_default()
        .lines()
        .map(|l| l.trim().trim_end_matches('.').to_string())
        .filter(|l| !l.is_empty() && !l.starts_with(';'))
        .map(|l| {
            if rtype == "TXT" {
                // "a" "b" → ab (long TXT records come split)
                l.split("\" \"")
                    .collect::<String>()
                    .trim_matches('"')
                    .to_string()
            } else {
                l
            }
        })
        .collect()
}

pub fn git_short_sha(dir: &std::path::Path) -> Option<String> {
    let out = Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .current_dir(dir)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub fn now_stamp() -> String {
    run("date", &["-u", "+%Y%m%d%H%M%S"])
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "0".into())
}
