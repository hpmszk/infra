//! The few things that differ between macOS and Linux: the secret store, opening a browser,
//! and the clipboard.

use anyhow::{bail, Context, Result};
use std::io::Write;
use std::process::{Command, Stdio};

/// Name of the secret store, for messages.
pub const KEYCHAIN: &str = if cfg!(target_os = "macos") {
    "OS secret store"
} else {
    "system keyring"
};

/// Opens a URL in the default browser; failure is harmless (the URL is always printed too).
pub fn open_url(url: &str) {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = Command::new(opener)
        .arg(url)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Copies text to the clipboard without printing it.
pub fn copy(text: &str) -> Result<()> {
    let candidates: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
        &[("pbcopy", &[])]
    } else {
        &[
            ("wl-copy", &[]),
            ("xclip", &["-selection", "clipboard"]),
            ("xsel", &["--clipboard", "--input"]),
        ]
    };
    for (bin, args) in candidates {
        if !crate::sh::exists(bin) {
            continue;
        }
        let mut c = Command::new(bin)
            .args(*args)
            .stdin(Stdio::piped())
            .spawn()?;
        c.stdin
            .take()
            .context("clipboard stdin")?
            .write_all(text.as_bytes())?;
        if c.wait()?.success() {
            return Ok(());
        }
    }
    bail!("no clipboard tool found (install wl-clipboard or xclip)")
}

/// Secrets in the OS secret store: the OS secret store (`security`) or the freedesktop
/// Secret Service on Linux (`secret-tool`, from libsecret-tools). Values travel over stdin.
pub mod secrets {
    use anyhow::{bail, Result};
    use std::io::Write;
    use std::process::{Command, Stdio};

    const SERVICE: &str = "infra-cli";

    pub fn get(account: &str) -> Option<String> {
        let out = if cfg!(target_os = "macos") {
            Command::new("security")
                .args(["find-generic-password", "-s", SERVICE, "-a", account, "-w"])
                .stderr(Stdio::null())
                .output()
                .ok()?
        } else {
            Command::new("secret-tool")
                .args(["lookup", "service", SERVICE, "account", account])
                .stderr(Stdio::null())
                .output()
                .ok()?
        };
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
    }

    pub fn set(account: &str, value: &str) -> Result<()> {
        let out = if cfg!(target_os = "macos") {
            // `security -i` reads the command on stdin, so the secret never appears in `ps`.
            let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
            let mut child = Command::new("security")
                .arg("-i")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()?;
            writeln!(
                child.stdin.take().unwrap(),
                "add-generic-password -U -s \"{}\" -a \"{}\" -w \"{}\"",
                SERVICE,
                esc(account),
                esc(value)
            )?;
            child.wait_with_output()?
        } else {
            if !crate::sh::exists("secret-tool") {
                bail!("no secret store found: install libsecret-tools (secret-tool), or set the provider's environment variable instead");
            }
            let mut child = Command::new("secret-tool")
                .args([
                    "store",
                    "--label",
                    &format!("{SERVICE} {account}"),
                    "service",
                    SERVICE,
                    "account",
                    account,
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()?;
            child.stdin.take().unwrap().write_all(value.as_bytes())?;
            child.wait_with_output()?
        };
        if !out.status.success() || !out.stderr.is_empty() {
            bail!(
                "could not save to the {}: {}",
                super::KEYCHAIN,
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(())
    }
}
