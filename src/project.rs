//! Projects: init, deploy (with health check and rollback), list, logs, start/stop/restart, destroy.
//! Each project is its own compose project `infra-<name>`, bound to 127.0.0.1:<port>, with a memory
//! cap, its own volumes and (optionally) its own Postgres, so one project cannot break another.

use crate::config::{self, sslip, Global, Project};
use crate::server::{self, ROOT};
use crate::ssh::Remote;
use crate::{detect, dns, sh, ui};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;

fn pdir(name: &str) -> String {
    format!("{ROOT}/projects/{name}")
}

pub fn current_root() -> Result<PathBuf> {
    let cwd = std::env::current_dir()?;
    Project::find(&cwd).context("this folder isn't connected to infra yet: run 'infra init'")
}

/// Project name from the argument, else from infra.toml in this folder.
pub fn resolve_name(arg: Option<String>) -> Result<String> {
    match arg {
        Some(a) => Ok(a),
        None => Ok(Project::load(&current_root()?)?.name),
    }
}

// ------------------------------------------------------------------ init

pub fn init(g: &mut Global, dir: &Path) -> Result<PathBuf> {
    let dir = dir.canonicalize()?;
    if dir.join(config::PROJECT_FILE).exists() {
        let p = Project::load(&dir)?;
        ui::ok(&format!(
            "{} is already connected as '{}'",
            dir.display(),
            p.name
        ));
        if !ui::confirm("Reconfigure it?", false)? {
            return Ok(dir);
        }
    }
    ui::header(&format!("Connecting {} to infra", dir.display()));
    let d = detect::detect(&dir);
    if d.kind == "unknown" {
        bail!(
            "Found {}. Add a Dockerfile (any language works) and run 'infra init' again.",
            d.summary
        );
    }
    ui::ok(&format!("Detected: {}", d.summary));
    for n in &d.notes {
        ui::info(n);
    }

    let default_name = config::slug(
        dir.file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default()
            .as_str(),
    );
    let name = loop {
        let n = config::slug(&ui::input("Project name", Some(&default_name))?);
        if config::validate_name(&n).is_ok() {
            break n;
        }
        ui::warn("Use lowercase letters, digits and dashes");
    };

    let web = d.kind != "unknown" && ui::ask("Does it serve web traffic (needs a URL)?", true)?;
    let port: u16 = if web {
        ui::input("Port the app listens on", Some(&d.port.to_string()))?
            .parse()
            .context("not a port number")?
    } else {
        d.port
    };

    let mut domains = vec![];
    if web {
        domains = choose_domains(g, &name)?;
    }
    let postgres = ui::ask(
        "Does it need a Postgres database? (private to this project)",
        false,
    )?;
    let volume = ui::ask(
        "Does it store files that must survive deploys? (mounts /data)",
        false,
    )?;

    let p = Project {
        name: name.clone(),
        kind: d.kind.to_string(),
        port,
        domains,
        health: "/".into(),
        memory: match d.kind {
            "next" | "node" => "384m",
            "python" => "320m",
            "spa" | "static" => "64m",
            _ => "256m",
        }
        .into(),
        env_file: ".env.production".into(),
        dockerfile: "Dockerfile".into(),
        build: "auto".into(),
        volume,
        postgres,
        web,
    };
    p.save(&dir)?;
    ui::ok("Wrote infra.toml");
    for f in detect::scaffold(&dir, &d, port)? {
        ui::ok(&format!("Wrote {f} (edit it freely)"));
    }
    if detect::protect_env(&dir, &p.env_file)? {
        ui::ok(&format!("Added {} to .gitignore", p.env_file));
    }
    ui::info(&format!(
        "Secrets and settings go in {} (never committed; sent straight to the server).",
        p.env_file
    ));
    if postgres {
        ui::info("DATABASE_URL is created on the server and injected automatically.");
    }
    ui::header("Next: infra deploy");
    Ok(dir)
}

fn choose_domains(g: &mut Global, name: &str) -> Result<Vec<String>> {
    let ip = g
        .server
        .as_ref()
        .map(|s| s.ip.clone())
        .unwrap_or_else(|| "0.0.0.0".into());
    let mut items = vec![];
    let mut values: Vec<Option<String>> = vec![];
    for d in &g.domains {
        items.push(format!("{} (the domain itself)", d.name));
        values.push(Some(d.name.clone()));
        items.push(format!("{name}.{}", d.name));
        values.push(Some(format!("{name}.{}", d.name)));
    }
    items.push("Another domain or subdomain I own…".into());
    values.push(None);
    items.push(format!("No domain yet: free test URL {}", sslip(name, &ip)));
    values.push(Some(String::new()));
    let default = items.len() - 1;
    let i = ui::select("Which address should it use?", &items, default)?;
    let host = match &values[i] {
        Some(h) if h.is_empty() => return Ok(vec![]),
        Some(h) => h.clone(),
        None => config::validate_host(&ui::input(
            "Domain (e.g. example.com or app.example.com)",
            None,
        )?)?,
    };
    let mut out = vec![host.clone()];
    if host == config::apex(&host) && ui::ask(&format!("Also serve www.{host}?"), true)? {
        out.push(format!("www.{host}"));
    }
    if g.domain_for(&host).is_none() {
        ui::info(&format!(
            "{} isn't registered with infra yet; 'infra deploy' will set up its DNS.",
            config::apex(&host)
        ));
    }
    Ok(out)
}

// ------------------------------------------------------------------ deploy

fn docker_local_running() -> bool {
    Command::new("docker")
        .args(["info", "--format", "{{.ServerVersion}}"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Docker Desktop can be started on demand on macOS; on Linux the engine is a system service.
fn docker_desktop_installed() -> bool {
    cfg!(target_os = "macos") && Path::new("/Applications/Docker.app").exists()
}

fn start_docker_desktop() -> bool {
    if !docker_desktop_installed() {
        return false;
    }
    ui::step("Starting Docker Desktop");
    let _ = Command::new("open").args(["-ga", "Docker"]).status();
    for _ in 0..60 {
        if docker_local_running() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
    false
}

fn compose_file(p: &Project, image: &str, host_port: u16) -> String {
    let mut s = format!(
        "# Managed by `infra deploy` for project '{n}'. Regenerated on every deploy.\nname: infra-{n}\nservices:\n  app:\n    image: {image}\n    restart: unless-stopped\n    init: true\n    env_file:\n      - path: db.env\n        required: false\n      - path: .env\n        required: false\n    environment:\n      PORT: \"{port}\"\n    mem_limit: {mem}\n    labels:\n      infra.project: \"{n}\"\n    logging:\n      driver: json-file\n      options: {{ max-size: \"10m\", max-file: \"3\" }}\n",
        n = p.name, port = p.port, mem = p.memory
    );
    if p.web {
        s.push_str(&format!(
            "    ports:\n      - \"127.0.0.1:{host_port}:{}\"\n",
            p.port
        ));
    }
    if p.volume {
        s.push_str("    volumes:\n      - data:/data\n");
    }
    if p.postgres {
        s.push_str(&format!(
            "    depends_on:\n      db:\n        condition: service_healthy\n  db:\n    image: postgres:17-alpine\n    restart: unless-stopped\n    env_file: [db.env]\n    command: postgres -c shared_buffers=32MB -c max_connections=40\n    mem_limit: 192m\n    volumes:\n      - pgdata:/var/lib/postgresql/data\n    labels:\n      infra.project: \"{n}\"\n    healthcheck:\n      test: [\"CMD-SHELL\", \"pg_isready -U app -d app\"]\n      interval: 5s\n      timeout: 5s\n      retries: 20\n    logging:\n      driver: json-file\n      options: {{ max-size: \"10m\", max-file: \"3\" }}\n",
            n = p.name
        ));
    }
    if p.volume || p.postgres {
        s.push_str("volumes:\n");
        if p.volume {
            s.push_str(&format!(
                "  data:\n    labels: {{ infra.backup: \"true\", infra.project: \"{}\" }}\n",
                p.name
            ));
        }
        if p.postgres {
            s.push_str(&format!(
                "  pgdata:\n    labels: {{ infra.backup: \"true\", infra.project: \"{}\" }}\n",
                p.name
            ));
        }
    }
    s
}

fn read_meta(r: &Remote, name: &str) -> Value {
    r.run(&format!(
        "cat {}/project.json 2>/dev/null || true",
        pdir(name)
    ))
    .ok()
    .and_then(|s| serde_json::from_str(&s).ok())
    .unwrap_or(Value::Null)
}

fn allocate_port(r: &Remote) -> Result<u16> {
    let used = r.run(&format!(
        "cat {ROOT}/projects/*/project.json 2>/dev/null | grep -o '\"host_port\": *[0-9]*' | grep -o '[0-9]*$' || true; ss -Htln | awk '{{print $4}}' | grep -o '[0-9]*$' || true"
    ))?;
    let used: Vec<u16> = used.lines().filter_map(|l| l.trim().parse().ok()).collect();
    (10001..11000)
        .find(|p| !used.contains(p))
        .context("no free port between 10001 and 11000")
}

pub struct DeployOpts {
    pub build: Option<String>,
    pub skip_dns: bool,
}

pub fn deploy(g: &mut Global, root: &Path, opts: DeployOpts) -> Result<()> {
    let mut p = Project::load(root)?;
    let (s, r) = server::remote(g)?;
    ui::header(&format!("Deploying {} → {} ({})", p.name, s.name, s.ip));

    if !server::proxy_installed(&r) {
        ui::warn("The server doesn't have the shared HTTPS proxy yet.");
        if !ui::confirm("Set it up now?", true)? {
            bail!("run 'infra server setup' first");
        }
        server::setup(g)?;
    }

    let hosts: Vec<String> = if !p.web {
        vec![]
    } else if p.domains.is_empty() {
        vec![sslip(&p.name, &s.ip)]
    } else {
        p.domains.clone()
    };

    // 1. DNS first, so the certificate can be issued as soon as the app is up.
    if !opts.skip_dns {
        for h in hosts.iter().filter(|h| !h.ends_with(".sslip.io")) {
            ui::step(&format!("DNS for {h}"));
            if !dns::point_host(g, h, &s.ip)? {
                ui::warn(&format!("{h} isn't pointing to the server; HTTPS for it will start working once it does"));
            }
        }
    }

    // 2. Build.
    let tag = format!(
        "infra/{}:{}{}",
        p.name,
        sh::now_stamp(),
        sh::git_short_sha(root)
            .map(|x| format!("-{x}"))
            .unwrap_or_default()
    );
    let mut mode = opts.build.clone().unwrap_or_else(|| p.build.clone());
    if !root.join(&p.dockerfile).exists() {
        bail!(
            "{} not found: run 'infra init' to generate one",
            p.dockerfile
        );
    }
    if mode == "auto" {
        mode = if docker_local_running() {
            "local".into()
        } else {
            let heavy = matches!(p.kind.as_str(), "next" | "rust" | "spa" | "node");
            let small = r
                .run("awk '/MemTotal/{print $2}' /proc/meminfo")
                .ok()
                .and_then(|x| x.trim().parse::<u64>().ok())
                .unwrap_or(0)
                < 3_000_000;
            if heavy && small && docker_desktop_installed() {
                ui::info("The server has little RAM, so building there is slow. Building on this computer with Docker is faster.");
                if ui::confirm("Start Docker Desktop and build locally?", true)?
                    && start_docker_desktop()
                {
                    "local".into()
                } else {
                    "server".into()
                }
            } else {
                "server".into()
            }
        };
    }
    if mode == "local" {
        if !docker_local_running() && !start_docker_desktop() {
            bail!("local Docker isn't running; start it (Docker Desktop, or the docker service) or use --build server");
        }
        ui::step(&format!(
            "Building {tag} on this computer for linux/{}",
            s.arch
        ));
        sh::run_tty_in(
            root,
            "docker",
            &[
                "buildx",
                "build",
                "--platform",
                &format!("linux/{}", s.arch),
                "-f",
                &p.dockerfile,
                "-t",
                &tag,
                "--load",
                ".",
            ],
        )?;
        ui::step("Uploading the image to the server");
        let mut save = Command::new("docker");
        save.args(["save", &tag]);
        r.pipe_from(save, "docker load -q")?;
        let _ = sh::run("docker", &["rmi", &tag]);
    } else {
        ui::step(&format!(
            "Building {tag} on the server (sending the source; .dockerignore applies)"
        ));
        let st = Command::new("docker")
            .args(["build", "-f", &p.dockerfile, "-t", &tag, "."])
            .current_dir(root)
            .env("DOCKER_HOST", format!("ssh://{}", s.ssh))
            .env("DOCKER_BUILDKIT", "1")
            .status()
            .context("the docker CLI is needed to send the build to the server")?;
        if !st.success() {
            bail!("build failed (output above)");
        }
    }
    ui::ok("Image ready on the server");

    // 3. Configuration: compose, env, database credentials.
    let dir = pdir(&p.name);
    r.run(&format!("install -d -m 700 {dir}"))?;
    let meta = read_meta(&r, &p.name);
    let host_port = match meta["host_port"].as_u64() {
        Some(x) => x as u16,
        None => allocate_port(&r)?,
    };
    let env_path = root.join(&p.env_file);
    if env_path.exists() {
        r.write_file(&format!("{dir}/.env"), &std::fs::read(&env_path)?, "600")?;
        ui::ok(&format!(
            "Uploaded {} (kept private on the server)",
            p.env_file
        ));
    } else {
        r.run(&format!("touch {dir}/.env && chmod 600 {dir}/.env"))?;
    }
    if p.postgres {
        r.run(&format!(
            "f={dir}/db.env; [ -s $f ] || {{ umask 077; pw=$(openssl rand -hex 24); printf 'POSTGRES_USER=app\\nPOSTGRES_DB=app\\nPOSTGRES_PASSWORD=%s\\nDATABASE_URL=postgres://app:%s@db:5432/app\\n' $pw $pw > $f; }}"
        ))?;
    }
    let previous = meta["image"].as_str().map(String::from);
    r.write_file(
        &format!("{dir}/compose.yaml"),
        compose_file(&p, &tag, host_port).as_bytes(),
        "600",
    )?;

    // 4. Start and check health; roll back on failure.
    ui::step("Starting");
    r.run(&format!(
        "cd {dir} && docker compose up -d --remove-orphans --quiet-pull 2>&1 | tail -5 >&2"
    ))?;
    if let Err(e) = health(&r, &p, host_port) {
        ui::fail(&format!("Health check failed: {e}"));
        let logs = r
            .run(&format!(
                "cd {dir} && docker compose logs --tail 40 app 2>&1 || true"
            ))
            .unwrap_or_default();
        eprintln!("{}", console::style(logs).dim());
        if let Some(prev) = &previous {
            ui::step(&format!("Rolling back to {prev}"));
            r.write_file(
                &format!("{dir}/compose.yaml"),
                compose_file(&p, prev, host_port).as_bytes(),
                "600",
            )?;
            r.run(&format!(
                "cd {dir} && docker compose up -d --remove-orphans 2>&1 | tail -3 >&2"
            ))?;
            ui::ok("Previous version restored");
            let _ = r.run(&format!(
                "docker rmi {} >/dev/null 2>&1 || true",
                sh::q(&tag)
            ));
        } else {
            r.run(&format!(
                "cd {dir} && docker compose stop 2>&1 >/dev/null || true"
            ))?;
        }
        bail!(
            "deploy failed; see the logs above (the app must listen on 0.0.0.0:$PORT = {})",
            p.port
        );
    }
    ui::ok("App is healthy");

    // 5. Routing + HTTPS.
    if p.web {
        server::set_route(
            &r,
            &p.name,
            Some(&server::site_block(
                &hosts,
                &format!("127.0.0.1:{host_port}"),
                &format!("project {}", p.name),
            )),
        )?;
        ui::ok(&format!("Routed {}", hosts.join(", ")));
    }

    let new_meta = json!({
        "name": p.name, "kind": p.kind, "web": p.web, "host_port": host_port, "domains": hosts,
        "image": tag, "previous_image": previous.filter(|x| x != &tag),
        "deployed_at": sh::run("date", &["-u", "+%Y-%m-%dT%H:%M:%SZ"]).unwrap_or_default().trim(),
        "source": root.display().to_string(),
    });
    r.write_file(
        &format!("{dir}/project.json"),
        serde_json::to_string_pretty(&new_meta)?.as_bytes(),
        "600",
    )?;
    // Keep this release and the previous one for rollback.
    let keep = [
        new_meta["image"].as_str().unwrap_or(""),
        new_meta["previous_image"].as_str().unwrap_or(""),
    ];
    let old = r
        .run(&format!(
            "docker images --format '{{{{.Repository}}}}:{{{{.Tag}}}}' infra/{}",
            p.name
        ))
        .unwrap_or_default();
    for img in old.lines().filter(|i| !keep.contains(i)) {
        let _ = r.run(&format!(
            "docker rmi {} >/dev/null 2>&1 || true",
            sh::q(img)
        ));
    }

    // 6. Verify from the outside.
    let mut all_ok = true;
    for h in &hosts {
        ui::step(&format!(
            "Checking https://{h} (first certificate can take a minute)"
        ));
        match https_check(h, 120) {
            Ok(code) => ui::ok(&format!("https://{h} → HTTP {code}")),
            Err(e) => {
                all_ok = false;
                ui::warn(&format!("https://{h}: {e}"));
            }
        }
    }
    if !p.domains.is_empty() && p.domains.iter().all(|d| d.ends_with(".sslip.io")) {
        p.domains.clear();
        p.save(root)?;
    }
    if all_ok {
        ui::header(&format!(
            "Live: {}",
            hosts
                .iter()
                .map(|h| format!("https://{h}"))
                .collect::<Vec<_>>()
                .join("  ")
        ));
    } else {
        ui::header("Deployed. HTTPS will come up once DNS points at the server; check with 'infra status'.");
    }
    if !p.web {
        ui::header(&format!(
            "Running (background worker). Logs: infra logs {}",
            p.name
        ));
    }
    // Business email for real domains.
    for zone in hosts
        .iter()
        .filter(|h| !h.ends_with(".sslip.io"))
        .map(|h| {
            g.domain_for(h)
                .map(|d| d.name.clone())
                .unwrap_or_else(|| config::apex(h))
        })
        .collect::<std::collections::BTreeSet<_>>()
    {
        if crate::email::mx_lookup(&zone).is_empty() {
            ui::info(&format!("{zone} has no email yet."));
            if ui::confirm(&format!("Set up admin@/support@/hello@{zone} now?"), false)? {
                crate::email::setup(g, &zone)?;
            } else {
                ui::info(&format!("Later: infra email setup {zone}"));
            }
        }
    }
    Ok(())
}

fn health(r: &Remote, p: &Project, host_port: u16) -> Result<()> {
    let dir = pdir(&p.name);
    if !p.web {
        r.run(&format!("sleep 8; cd {dir}; [ \"$(docker compose ps app --format '{{{{.State}}}}')\" = running ] || {{ echo 'container is not running' >&2; exit 1; }}; [ \"$(docker inspect -f '{{{{.RestartCount}}}}' $(docker compose ps -q app))\" = 0 ] || {{ echo 'container keeps restarting' >&2; exit 1; }}"))?;
        return Ok(());
    }
    r.run(&format!(
        r#"cd {dir}
for i in $(seq 1 60); do
  code=$(curl -s -o /dev/null -w '%{{http_code}}' --max-time 3 http://127.0.0.1:{host_port}{path} || true)
  if [ "$code" != 000 ] && [ "$code" -lt 500 ]; then exit 0; fi
  st=$(docker compose ps app --format '{{{{.State}}}}' 2>/dev/null || true)
  if [ "$st" = exited ] || [ "$st" = dead ]; then echo "the app exited" >&2; exit 1; fi
  sleep 2
done
echo "no healthy answer on port {port} after 2 minutes (last: HTTP $code)" >&2
exit 1"#,
        path = p.health, port = p.port
    ))?;
    Ok(())
}

pub fn https_check(host: &str, secs: u64) -> Result<String> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(secs);
    loop {
        let out = Command::new("curl")
            .args([
                "-s",
                "-o",
                "/dev/null",
                "-w",
                "%{http_code}",
                "--max-time",
                "10",
                &format!("https://{host}/"),
            ])
            .output()?;
        let code = String::from_utf8_lossy(&out.stdout).to_string();
        if code != "000" && code.parse::<u16>().map(|c| c < 500).unwrap_or(false) {
            return Ok(code);
        }
        let last = if code == "000" {
            "no HTTPS answer yet (DNS or certificate pending)".into()
        } else {
            format!("HTTP {code}")
        };
        if std::time::Instant::now() > deadline {
            bail!("{last}");
        }
        std::thread::sleep(std::time::Duration::from_secs(5));
    }
}

// ------------------------------------------------------------------ list / operate

pub fn list(g: &Global) -> Result<()> {
    let (_, r) = server::remote(g)?;
    let out = r.run(&format!(
        r#"for f in {ROOT}/projects/*/project.json; do [ -f "$f" ] && echo "meta $(tr -d '\n' < $f)"; done
for f in {ROOT}/proxy/sites/ext-*.caddy; do [ -f "$f" ] && echo "ext $(basename $f .caddy) $(grep -v '^#' $f | head -1 | sed 's/ {{//') $(grep -o 'reverse_proxy .*' $f | cut -d' ' -f2)"; done
docker ps -a --format 'ps {{{{.Label "com.docker.compose.project"}}}} {{{{.Label "com.docker.compose.service"}}}} {{{{.State}}}} {{{{.Names}}}}'
docker stats --no-stream --format 'st {{{{.Name}}}} {{{{.MemUsage}}}}'"#
    ))?;
    let mut rows = vec![];
    let ps: Vec<Vec<&str>> = out
        .lines()
        .filter_map(|l| l.strip_prefix("ps "))
        .map(|l| l.split(' ').collect())
        .collect();
    let mem_of = |cname: &str| -> u64 {
        out.lines()
            .filter_map(|l| l.strip_prefix("st "))
            .find(|l| l.starts_with(&format!("{cname} ")))
            .map(|l| server::parse_size(l.split_once(' ').unwrap().1))
            .unwrap_or(0)
    };
    let project_state = |cp: &str| -> (String, u64) {
        let cs: Vec<&Vec<&str>> = ps.iter().filter(|x| x.first() == Some(&cp)).collect();
        if cs.is_empty() {
            return ("not running".into(), 0);
        }
        let running = cs.iter().filter(|x| x.get(2) == Some(&"running")).count();
        let mem: u64 = cs.iter().map(|x| mem_of(x.get(3).unwrap_or(&""))).sum();
        let st = if running == cs.len() {
            "running".to_string()
        } else if running == 0 {
            "stopped".to_string()
        } else {
            format!("{running}/{} running", cs.len())
        };
        (st, mem)
    };
    for l in out.lines() {
        if let Some(m) = l.strip_prefix("meta ") {
            let v: Value = serde_json::from_str(m).unwrap_or(Value::Null);
            let name = v["name"].as_str().unwrap_or("?");
            let (st, mem) = project_state(&format!("infra-{name}"));
            let urls: Vec<String> = v["domains"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|d| d.as_str())
                .map(|d| format!("https://{d}"))
                .collect();
            rows.push(vec![
                name.to_string(),
                v["kind"].as_str().unwrap_or("").to_string(),
                color_state(&st),
                if urls.is_empty() {
                    "(worker)".into()
                } else {
                    urls.join(" ")
                },
                ui::bytes(mem),
                v["deployed_at"]
                    .as_str()
                    .unwrap_or("")
                    .replace('T', " ")
                    .trim_end_matches('Z')
                    .to_string(),
            ]);
        } else if let Some(e) = l.strip_prefix("ext ") {
            let parts: Vec<&str> = e.split(' ').collect();
            let name = parts
                .first()
                .unwrap_or(&"")
                .trim_start_matches("ext-")
                .to_string();
            let (st, mem) = project_state(&name);
            let st = if st.contains("running") {
                "running".to_string()
            } else {
                st
            };
            rows.push(vec![
                name,
                "external".into(),
                color_state(&st),
                format!("https://{}", parts.get(1).unwrap_or(&"")),
                ui::bytes(mem),
                "adopted".into(),
            ]);
        }
    }
    if rows.is_empty() {
        ui::info("No projects yet. In a project folder: infra init && infra deploy");
        return Ok(());
    }
    ui::table(
        &[
            "PROJECT",
            "TYPE",
            "STATE",
            "URL",
            "MEMORY",
            "DEPLOYED (UTC)",
        ],
        &rows,
    );
    Ok(())
}

fn color_state(s: &str) -> String {
    if s == "running" {
        console::style(s).green().to_string()
    } else {
        console::style(s).yellow().to_string()
    }
}

/// Compose project for a name: infra-<name> for infra projects, the original one for adopted apps.
fn compose_project(r: &Remote, name: &str) -> Result<String> {
    if r.check(&format!("test -f {}/compose.yaml", pdir(name))) {
        return Ok(format!("infra-{name}"));
    }
    if r.check(&format!("test -f {ROOT}/proxy/sites/ext-{name}.caddy")) {
        return Ok(name.to_string());
    }
    bail!("no project called '{name}' on the server (see 'infra projects')")
}

pub fn logs(g: &Global, name: &str, follow: bool, lines: u32) -> Result<()> {
    let (_, r) = server::remote(g)?;
    let cp = compose_project(&r, name)?;
    let f = if follow { " -f" } else { "" };
    r.tty(&format!(
        "docker compose -p {} logs --tail {lines}{f} --timestamps",
        sh::q(&cp)
    ))
}

pub fn lifecycle(g: &Global, name: &str, action: &str) -> Result<()> {
    let (_, r) = server::remote(g)?;
    let cp = compose_project(&r, name)?;
    if cp.starts_with("infra-") && action == "start" {
        r.run(&format!(
            "cd {} && docker compose up -d 2>&1 | tail -3 >&2",
            pdir(name)
        ))?;
    } else {
        r.run(&format!(
            "docker compose -p {} {action} 2>&1 | tail -3 >&2",
            sh::q(&cp)
        ))?;
    }
    let past = match action {
        "stop" => "stopped",
        "start" => "started",
        _ => "restarted",
    };
    ui::ok(&format!("{name} {past}"));
    Ok(())
}

pub fn push_env(g: &Global, root: &Path) -> Result<()> {
    let p = Project::load(root)?;
    let (_, r) = server::remote(g)?;
    let env_path = root.join(&p.env_file);
    if !env_path.exists() {
        bail!("{} not found in {}", p.env_file, root.display());
    }
    let dir = pdir(&p.name);
    if !r.check(&format!("test -f {dir}/compose.yaml")) {
        bail!("{} hasn't been deployed yet: run 'infra deploy'", p.name);
    }
    r.write_file(&format!("{dir}/.env"), &std::fs::read(&env_path)?, "600")?;
    r.run(&format!(
        "cd {dir} && docker compose up -d --force-recreate app 2>&1 | tail -2 >&2"
    ))?;
    ui::ok(&format!("Uploaded {} and restarted {}", p.env_file, p.name));
    if p.kind == "next" || p.kind == "spa" {
        ui::info("Build-time values (NEXT_PUBLIC_*, VITE_*) need a full 'infra deploy'.");
    }
    Ok(())
}

pub fn destroy(g: &mut Global, name: &str, purge: bool) -> Result<()> {
    config::validate_name(name)?;
    let (s, r) = server::remote(g)?;
    let dir = pdir(name);
    if !r.check(&format!("test -d {dir}")) {
        bail!("no project called '{name}' on the server");
    }
    let meta = read_meta(&r, name);
    let vols = r.run(&format!(
        "docker volume ls -q --filter label=com.docker.compose.project=infra-{name} || true"
    ))?;
    let vols: Vec<&str> = vols.lines().filter(|l| !l.is_empty()).collect();
    ui::header(&format!("Destroying {name} on {}", s.name));
    ui::info("This stops and removes its containers, images and HTTPS route.");
    if !vols.is_empty() {
        if purge {
            ui::warn(&format!("--purge: its data volumes will be DELETED (a backup is kept in {ROOT}/backups): {}", vols.join(", ")));
        } else {
            ui::info(&format!(
                "Its data volumes are kept: {} (add --purge to delete them)",
                vols.join(", ")
            ));
        }
    }
    ui::type_to_confirm(&format!("Destroy project {name}"), name)?;
    if purge && !vols.is_empty() {
        ui::type_to_confirm(
            "Permanently delete its data volumes (databases, files)",
            &format!("delete {name} data"),
        )?;
    }

    let stamp = sh::now_stamp();
    let bdir = format!("{ROOT}/backups/{name}-{stamp}");
    r.run(&format!(
        "install -d -m 700 {bdir} && cp -a {dir}/. {bdir}/"
    ))?;
    r.run(&format!(
        "cd {dir} && docker compose down --remove-orphans 2>&1 | tail -3 >&2 || true"
    ))?;
    server::set_route(&r, name, None)?;
    if purge {
        for v in &vols {
            ui::step(&format!("Backing up volume {v}"));
            r.run(&format!("docker run --rm -v {v}:/v:ro alpine tar czf - -C /v . > {bdir}/vol-{v}.tar.gz && docker volume rm {v} >/dev/null"))?;
        }
    }
    r.run(&format!("docker images -q infra/{name} | sort -u | xargs -r docker rmi -f >/dev/null 2>&1 || true; rm -rf {dir}"))?;
    ui::ok(&format!(
        "{name} removed. Its settings{} are in {bdir}",
        if purge { " and data" } else { "" }
    ));

    // DNS that pointed at the project.
    let domains: Vec<String> = meta["domains"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|d| d.as_str().map(String::from))
        .filter(|d| !d.ends_with(".sslip.io"))
        .collect();
    for h in domains {
        if ui::confirm(&format!("Remove the DNS record for {h}?"), false)? {
            let zone = g
                .domain_for(&h)
                .map(|d| d.name.clone())
                .unwrap_or_else(|| config::apex(&h));
            let p = dns::provider(g, &zone)?;
            let rel = config::relative(&h, &zone);
            for rec in p
                .list(&zone)?
                .into_iter()
                .filter(|x| x.name == rel && x.rtype == "A" && x.value == s.ip)
            {
                p.delete(&zone, &rec)?;
                ui::ok(&format!("Removed {}", rec.show(&zone)));
            }
        }
    }
    Ok(())
}
