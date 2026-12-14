//! infra: one CLI for every project — deploy, domains, DNS, HTTPS, email and the server itself.

mod config;
mod detect;
mod dns;
mod domain;
mod email;
mod oci;
mod platform;
mod project;
mod resend;
mod server;
mod sh;
mod ssh;
mod ui;

use anyhow::{bail, Context, Result};
use clap::{CommandFactory, Parser, Subcommand};
use config::Global;

#[derive(Parser)]
#[command(
    name = "infra",
    version,
    about = "Deploy any project to your own server with its domain, HTTPS and email.",
    after_help = "Start with `infra setup`, then in a project folder: `infra init` and `infra deploy`.\nDocs: https://github.com/hpmszk/infra"
)]
struct Cli {
    /// Answer yes to confirmations (never to deletions)
    #[arg(short, long, global = true)]
    yes: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// First run: find your server, reuse your sign-ins, install the shared HTTPS proxy
    Setup,
    /// Check tools, sign-ins and the server
    Doctor,
    /// Print shell completions: infra completions zsh > ~/.zfunc/_infra
    Completions { shell: clap_complete::Shell },
    /// One-time sign-in to a provider: vercel | cloudflare | resend | oci
    Login {
        /// vercel, cloudflare, resend or oci
        provider: String,
    },
    /// Connect the project in this folder (detects its type, picks a domain)
    Init {
        /// Project folder (default: the current folder)
        dir: Option<std::path::PathBuf>,
    },
    /// Build and deploy this project: DNS, HTTPS, health check, rollback on failure
    Deploy {
        /// Where to build: local (Docker on this computer) or server
        #[arg(long)]
        build: Option<String>,
        /// Don't touch DNS
        #[arg(long)]
        skip_dns: bool,
    },
    /// Server resources and every project at a glance
    Status,
    /// List projects on the server
    Projects,
    /// Show a project's logs (default: the project in this folder)
    Logs {
        /// Project name (default: the project in this folder)
        project: Option<String>,
        /// Keep streaming new lines
        #[arg(short, long)]
        follow: bool,
        /// How many recent lines to show
        #[arg(short = 'n', long, default_value_t = 200)]
        lines: u32,
    },
    /// Restart a project
    Restart {
        /// Project name (default: the project in this folder)
        project: Option<String>,
    },
    /// Stop a project (keeps everything; 'infra start' brings it back)
    Stop {
        /// Project name (default: the project in this folder)
        project: Option<String>,
    },
    /// Start a stopped project
    Start {
        /// Project name (default: the project in this folder)
        project: Option<String>,
    },
    /// Upload .env.production for this project and restart it
    Env,
    /// Remove a project (data volumes kept unless --purge)
    Destroy {
        /// Project name
        project: String,
        /// Also delete its volumes and database (backed up first; asks you to type the name)
        #[arg(long)]
        purge: bool,
    },
    /// Free disk space: old releases, stopped containers, build cache (never data)
    Clean,
    /// Server management
    #[command(subcommand)]
    Server(ServerCmd),
    /// Domains and DNS
    #[command(subcommand)]
    Domain(DomainCmd),
    /// Business email: mailboxes/forwarding, SPF, DKIM, DMARC, sending
    #[command(subcommand)]
    Email(EmailCmd),
}

#[derive(Subcommand)]
enum ServerCmd {
    /// CPU, memory, disk, network, containers, storage, with advice
    Status,
    /// Install or update the shared HTTPS proxy (safe to re-run)
    Setup,
    /// Open a shell on the server, or run a command
    Ssh {
        /// Command to run instead of an interactive shell
        command: Vec<String>,
    },
    /// Start the VM through Oracle Cloud
    Start,
    /// Stop the VM through Oracle Cloud
    Stop,
    /// Reboot the VM through Oracle Cloud
    Reboot,
}

#[derive(Subcommand)]
enum DomainCmd {
    /// Add a domain you own (detects registrar and DNS host, reuses sign-ins)
    Add {
        /// A domain you own, e.g. example.com
        domain: String,
    },
    /// Domains, where they point, and their email
    List,
    /// Full DNS, HTTPS and email check
    Check {
        /// Domain or hostname to check
        domain: String,
    },
    /// Point a hostname at the server (A record)
    Point {
        /// Hostname, e.g. app.example.com
        host: String,
    },
}

#[derive(Subcommand)]
enum EmailCmd {
    /// Set up admin@ / support@ / hello@ for a domain
    Setup {
        /// The domain, e.g. example.com
        domain: String,
    },
    /// Check MX, SPF, DKIM, DMARC and Resend verification
    Status {
        /// The domain, e.g. example.com
        domain: String,
    },
    /// The domain's Resend sending key: --copy to the clipboard, --env into this project's .env.production
    Key {
        /// The domain, e.g. example.com
        domain: String,
        /// Copy the key to the clipboard
        #[arg(long)]
        copy: bool,
        /// Write RESEND_API_KEY and SMTP_* into this project's env file
        #[arg(long)]
        env: bool,
    },
}

fn main() {
    let cli = Cli::parse();
    ui::set_assume_yes(cli.yes);
    if let Err(e) = run(cli.cmd) {
        ui::fail(&format!("{e:#}"));
        std::process::exit(1);
    }
}

fn run(cmd: Cmd) -> Result<()> {
    let mut g = Global::load()?;
    match cmd {
        Cmd::Setup => setup(&mut g),
        Cmd::Doctor => doctor(&g),
        Cmd::Completions { shell } => {
            clap_complete::generate(shell, &mut Cli::command(), "infra", &mut std::io::stdout());
            Ok(())
        }
        Cmd::Login { provider } => match provider.as_str() {
            "vercel" => {
                let t = dns::vercel::login()?;
                ui::ok(&format!(
                    "Signed in to Vercel as {}",
                    dns::vercel::whoami(&t)?
                ));
                Ok(())
            }
            "cloudflare" => dns::cloudflare::login().map(|_| ()),
            "resend" => resend::login().map(|_| ()),
            "oci" => {
                sh::run_tty("oci", &["session", "authenticate"])?;
                ui::info("For a permanent key instead of a 1-hour session, the legacy script's 'infra login' flow still works.");
                Ok(())
            }
            other => bail!("unknown provider '{other}' (vercel, cloudflare, resend, oci)"),
        },
        Cmd::Init { dir } => {
            need_server(&mut g)?;
            let d = dir.unwrap_or(std::env::current_dir()?);
            project::init(&mut g, &d)?;
            Ok(())
        }
        Cmd::Deploy { build, skip_dns } => {
            need_server(&mut g)?;
            let root = match config::Project::find(&std::env::current_dir()?) {
                Some(r) => r,
                None => {
                    ui::info("This folder isn't connected yet; let's do that first.");
                    project::init(&mut g, &std::env::current_dir()?)?
                }
            };
            if let Some(b) = &build {
                if !["local", "server"].contains(&b.as_str()) {
                    bail!("--build is local or server");
                }
            }
            project::deploy(&mut g, &root, project::DeployOpts { build, skip_dns })
        }
        Cmd::Status => {
            server::status(&g)?;
            ui::header("Projects");
            project::list(&g)
        }
        Cmd::Projects => project::list(&g),
        Cmd::Logs {
            project,
            follow,
            lines,
        } => project::logs(&g, &project::resolve_name(project)?, follow, lines),
        Cmd::Restart { project } => {
            project::lifecycle(&g, &project::resolve_name(project)?, "restart")
        }
        Cmd::Stop { project } => project::lifecycle(&g, &project::resolve_name(project)?, "stop"),
        Cmd::Start { project } => project::lifecycle(&g, &project::resolve_name(project)?, "start"),
        Cmd::Env => project::push_env(&g, &project::current_root()?),
        Cmd::Destroy { project, purge } => project::destroy(&mut g, &project, purge),
        Cmd::Clean => server::clean(&g),
        Cmd::Server(s) => match s {
            ServerCmd::Status => server::status(&g),
            ServerCmd::Setup => {
                need_server(&mut g)?;
                server::setup(&g)
            }
            ServerCmd::Ssh { command } => {
                let (_, r) = server::remote(&g)?;
                if command.is_empty() {
                    sh::run_tty("ssh", &[&r.target])
                } else {
                    r.tty(&command.join(" "))
                }
            }
            ServerCmd::Start => instance_action(&g, "START", "RUNNING"),
            ServerCmd::Stop => {
                if !ui::confirm(
                    "Stop the server? Every project goes offline until 'infra server start'.",
                    false,
                )? {
                    return Ok(());
                }
                instance_action(&g, "SOFTSTOP", "STOPPED")
            }
            ServerCmd::Reboot => instance_action(&g, "SOFTRESET", "RUNNING"),
        },
        Cmd::Domain(d) => match d {
            DomainCmd::Add { domain } => domain::add(&mut g, &domain),
            DomainCmd::List => domain::list(&g),
            DomainCmd::Check { domain } => domain::check(&g, &domain),
            DomainCmd::Point { host } => {
                let host = config::validate_host(&host)?;
                let ip = g.server()?.ip.clone();
                dns::point_host(&mut g, &host, &ip).map(|_| ())
            }
        },
        Cmd::Email(e) => match e {
            EmailCmd::Setup { domain } => email::setup(&mut g, &domain),
            EmailCmd::Status { domain } => {
                email::report(&config::apex(&config::validate_host(&domain)?));
                Ok(())
            }
            EmailCmd::Key { domain, copy, env } => email::key(&domain, copy, env),
        },
    }
}

fn need_server(g: &mut Global) -> Result<()> {
    if g.server.is_none() {
        ui::info("No server connected yet; running setup first.");
        setup(g)?;
    }
    Ok(())
}

fn setup(g: &mut Global) -> Result<()> {
    ui::header("infra setup");
    if g.server.is_none()
        || ui::confirm(
            "A server is already connected. Look for servers again?",
            false,
        )?
    {
        match server::discover()? {
            Some(s) => {
                ui::ok(&format!(
                    "Using {} ({}, {}) over SSH '{}'",
                    s.name, s.ip, s.arch, s.ssh
                ));
                g.server = Some(s);
            }
            None => {
                ui::warn("No reachable server found.");
                let target = ui::input(
                    "SSH target for your server (an ~/.ssh/config alias or user@host)",
                    None,
                )?;
                let r = ssh::Remote::new(&target);
                if !r.reachable() {
                    bail!("ssh {target} failed: check the key and address");
                }
                let ip = r
                    .run(
                        "curl -s --max-time 5 https://api.ipify.org || hostname -I | cut -d' ' -f1",
                    )?
                    .trim()
                    .to_string();
                let arch = if r.run("uname -m")?.trim() == "aarch64" {
                    "arm64"
                } else {
                    "amd64"
                };
                let name = r.run("hostname")?.trim().to_string();
                g.server = Some(config::Server {
                    name,
                    ip,
                    ssh: target,
                    arch: arch.into(),
                    oci_instance_id: None,
                    region: oci::region(),
                });
            }
        }
    }
    if g.acme_email.is_none() {
        let e = ui::input(
            "Email for certificate expiry notices from Let's Encrypt (optional, Enter to skip)",
            Some(""),
        )?;
        if !e.is_empty() {
            g.acme_email = Some(e);
        }
    }
    g.save()?;
    ui::ok(&format!("Saved {}", Global::path().display()));
    server::setup(g)?;
    ui::header("Ready. In any project folder: infra init, then infra deploy");
    Ok(())
}

fn doctor(g: &Global) -> Result<()> {
    ui::header("Tools and sign-ins (reused, never copied)");
    let mark = |ok: bool| {
        if ok {
            console::style("✓").green().to_string()
        } else {
            console::style("✗").red().to_string()
        }
    };
    let oci_ok = oci::available() && oci::call(&["os", "ns", "get"]).is_ok();
    ui::kv(
        "Oracle Cloud",
        &format!(
            "{} {}",
            mark(oci_ok),
            if oci_ok {
                format!(
                    "OCI CLI profile {} ({})",
                    oci::profile(),
                    oci::region().unwrap_or_default()
                )
            } else {
                "OCI CLI not signed in: infra login oci".into()
            }
        ),
    );
    let gh = sh::try_run("gh", &["auth", "status"]).is_some()
        || std::process::Command::new("gh")
            .args(["auth", "status"])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
    ui::kv(
        "GitHub",
        &format!(
            "{} {}",
            mark(gh),
            if gh {
                "gh CLI signed in"
            } else {
                "gh CLI not signed in (optional): gh auth login"
            }
        ),
    );
    let docker_cli = sh::exists("docker");
    let docker_up = sh::try_run("docker", &["info", "--format", "{{.ServerVersion}}"]).is_some();
    ui::kv(
        "Docker",
        &format!(
            "{} {}",
            mark(docker_cli),
            if docker_up {
                "CLI + local engine running (fast local builds)"
            } else if docker_cli {
                "CLI present; Docker Desktop not running (builds go to the server or start it on demand)"
            } else {
                "not installed"
            }
        ),
    );
    let vt = dns::vercel::token();
    let vercel = vt.as_deref().and_then(|t| dns::vercel::whoami(t).ok());
    ui::kv(
        "Vercel DNS",
        &format!(
            "{} {}",
            mark(vercel.is_some()),
            match &vercel {
                Some(u) => format!("signed in as {u}"),
                None =>
                    "not signed in: run 'infra login vercel' (needed to change Vercel-hosted DNS)"
                        .into(),
            }
        ),
    );
    let cf = dns::cloudflare::token().is_some();
    let rs = resend::key().is_some();
    ui::kv(
        "Resend (email)",
        &format!(
            "{} {}",
            mark(rs),
            if rs {
                "API key in the secret store"
            } else {
                "not configured: infra login resend (needed to send email)"
            }
        ),
    );
    ui::kv(
        "Cloudflare DNS",
        &format!(
            "{} {}",
            mark(cf),
            if cf {
                "token in the secret store"
            } else {
                "not configured (only needed for Cloudflare-hosted domains)"
            }
        ),
    );

    ui::header("Server");
    match &g.server {
        None => ui::kv(
            "server",
            &format!("{} none: run 'infra setup'", mark(false)),
        ),
        Some(s) => {
            let r = ssh::Remote::new(&s.ssh);
            let reach = r.reachable();
            ui::kv(
                &s.name,
                &format!("{} {} via ssh '{}' ({})", mark(reach), s.ip, s.ssh, s.arch),
            );
            if reach {
                let proxy = server::proxy_installed(&r);
                ui::kv(
                    "HTTPS proxy",
                    &format!(
                        "{} {}",
                        mark(proxy),
                        if proxy {
                            "running"
                        } else {
                            "not installed: infra server setup"
                        }
                    ),
                );
                let dv = r
                    .run("docker compose version --short 2>/dev/null || echo none")
                    .unwrap_or_default();
                ui::kv("docker compose", dv.trim());
            }
        }
    }
    if !g.domains.is_empty() {
        ui::header("Domains");
        for d in &g.domains {
            ui::kv(
                &d.name,
                &format!(
                    "DNS: {}  registrar: {}",
                    d.dns,
                    d.registrar.clone().unwrap_or_default()
                ),
            );
        }
    }
    Ok(())
}

fn instance_action(g: &Global, action: &str, state: &str) -> Result<()> {
    let s = g.server()?;
    let id = s
        .oci_instance_id
        .as_deref()
        .context("this server isn't linked to an OCI instance (run 'infra setup' again)")?;
    ui::step(&format!("{action} {} (waiting until {state})", s.name));
    oci::call(&[
        "compute",
        "instance",
        "action",
        "--instance-id",
        id,
        "--action",
        action,
        "--wait-for-state",
        state,
    ])?;
    ui::ok(&format!("{} is {state}", s.name));
    Ok(())
}
