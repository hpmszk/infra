//! Server access over the system `ssh`, so your existing keys, agent and ~/.ssh/config are reused.
//! One multiplexed connection is shared by every command for 10 minutes.

use anyhow::{bail, Context, Result};
use std::io::Write;
use std::process::{Command, Stdio};

#[derive(Clone)]
pub struct Remote {
    pub target: String,
}

impl Remote {
    pub fn new(target: &str) -> Self {
        Remote {
            target: target.to_string(),
        }
    }

    fn cmd(&self) -> Command {
        let mut c = Command::new("ssh");
        let home = std::env::var("HOME").unwrap_or_default();
        c.args([
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=15",
            "-o",
            "ControlMaster=auto",
            "-o",
            &format!("ControlPath={home}/.ssh/cm-infra-%C"),
            "-o",
            "ControlPersist=10m",
            "-o",
            "ServerAliveInterval=30",
        ]);
        c
    }

    /// Runs a bash script on the server and returns its stdout.
    pub fn run(&self, script: &str) -> Result<String> {
        let mut child = self
            .cmd()
            .arg(&self.target)
            .arg("bash -s")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("could not start ssh")?;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(format!("set -euo pipefail\n{script}\n").as_bytes())?;
        let out = child.wait_with_output()?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            bail!("on the server: {}", err.trim());
        }
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    }

    /// True when the script exits 0.
    pub fn check(&self, script: &str) -> bool {
        self.run(script).is_ok()
    }

    /// Runs a script with its output streamed to the terminal.
    pub fn stream(&self, script: &str) -> Result<()> {
        let mut child = self
            .cmd()
            .arg(&self.target)
            .arg("bash -s")
            .stdin(Stdio::piped())
            .spawn()
            .context("could not start ssh")?;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(format!("set -euo pipefail\n{script}\n").as_bytes())?;
        if !child.wait()?.success() {
            bail!("the command failed on the server (output above)");
        }
        Ok(())
    }

    /// Interactive command with a terminal (logs -f, shells).
    pub fn tty(&self, command: &str) -> Result<()> {
        let st = self
            .cmd()
            .arg("-t")
            .arg(&self.target)
            .arg(command)
            .status()?;
        if !st.success() {
            bail!("remote command exited with {}", st.code().unwrap_or(-1));
        }
        Ok(())
    }

    /// Writes a file atomically on the server. Contents travel over stdin, never on a command line.
    pub fn write_file(&self, path: &str, contents: &[u8], mode: &str) -> Result<()> {
        let p = crate::sh::q(path);
        let tmp = crate::sh::q(&format!("{path}.infra-tmp"));
        let script = format!("umask 077 && cat > {tmp} && chmod {mode} {tmp} && mv -f {tmp} {p}");
        let mut child = self
            .cmd()
            .arg(&self.target)
            .arg(script)
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()?;
        child.stdin.take().unwrap().write_all(contents)?;
        let out = child.wait_with_output()?;
        if !out.status.success() {
            bail!(
                "could not write {path}: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(())
    }

    /// Streams a local program's stdout into a command on the server (e.g. docker save | docker load).
    pub fn pipe_from(&self, mut local: Command, remote_cmd: &str) -> Result<()> {
        let mut src = local
            .stdout(Stdio::piped())
            .spawn()
            .context("could not start local command")?;
        let st = self
            .cmd()
            .arg("-C")
            .arg(&self.target)
            .arg(remote_cmd)
            .stdin(Stdio::from(src.stdout.take().unwrap()))
            .status()?;
        let lst = src.wait()?;
        if !lst.success() || !st.success() {
            bail!("transfer to the server failed");
        }
        Ok(())
    }

    /// Closes the shared connection, so the next command logs in again (e.g. after a group change).
    pub fn reset(&self) {
        let _ = self
            .cmd()
            .args(["-O", "exit", &self.target])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    pub fn reachable(&self) -> bool {
        self.cmd()
            .arg(&self.target)
            .arg("true")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }
}
