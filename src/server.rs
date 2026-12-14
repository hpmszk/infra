//! The server: one-time setup of the shared HTTPS proxy, status, cleanup.
//!
//! Layout on the server (owned by the SSH user, secrets mode 600):
//!   /opt/infra/proxy/        Caddy (host network): Caddyfile + sites/<project>.caddy, certificates in a volume
//!   /opt/infra/projects/<p>/ compose.yaml, .env, db.env, project.json
//!   /opt/infra/backups/      volume archives taken before anything is deleted

use crate::config::{Global, Server};
use crate::ssh::Remote;
use crate::{sh, ui};
use anyhow::{bail, Context, Result};
use serde_json::Value;

pub const ROOT: &str = "/opt/infra";
pub const PROXY: &str = "infra-proxy";

pub fn remote(g: &Global) -> Result<(Server, Remote)> {
    let s = g.server()?.clone();
    let r = Remote::new(&s.ssh);
    Ok((s, r))
}

pub fn proxy_installed(r: &Remote) -> bool {
    r.check(&format!(
        "docker inspect -f '{{{{.State.Running}}}}' {PROXY} 2>/dev/null | grep -q true"
    ))
}

fn proxy_compose() -> String {
    format!(
        r#"# Shared HTTPS proxy for every project. Managed by `infra`; routes live in sites/.
name: infra-proxy
services:
  caddy:
    image: caddy:2-alpine
    container_name: {PROXY}
    restart: unless-stopped
    network_mode: host        # binds :80/:443 and reaches apps on 127.0.0.1:<port>
    mem_limit: 160m
    volumes:
      - ./Caddyfile:/etc/caddy/Caddyfile:ro
      - ./sites:/etc/caddy/sites:ro
      - data:/data            # certificates
      - config:/config
    logging:
      driver: json-file
      options: {{ max-size: "10m", max-file: "3" }}
volumes:
  data:
  config:
"#
    )
}

fn caddyfile(acme: Option<&str>) -> String {
    let email = acme.map(|e| format!("\temail {e}\n")).unwrap_or_default();
    format!("# Managed by `infra`. One file per project in sites/.\n{{\n{email}\tadmin localhost:2019\n}}\n\nimport /etc/caddy/sites/*.caddy\n")
}

/// Another reverse proxy already holding :443 that we know how to take over.
struct Foreign {
    container: String,
    host: String,
    upstream: String,
    data_volume: Option<String>,
    project: String,
}

fn find_foreign(r: &Remote) -> Result<Vec<Foreign>> {
    let names = r.run(&format!(
        "docker ps --filter publish=443 --format '{{{{.Names}}}}' | grep -vx {PROXY} || true"
    ))?;
    let mut out = vec![];
    for c in names.lines().filter(|l| !l.is_empty()) {
        let v: Value = serde_json::from_str(&r.run(&format!("docker inspect {}", sh::q(c)))?)?;
        let v = &v[0];
        let cmd: Vec<String> = v["Config"]["Cmd"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str().map(String::from))
            .collect();
        let arg = |flag: &str| {
            cmd.iter()
                .position(|x| x == flag)
                .and_then(|i| cmd.get(i + 1))
                .cloned()
        };
        let image = v["Config"]["Image"].as_str().unwrap_or("");
        let (Some(from), Some(to)) = (arg("--from"), arg("--to")) else {
            bail!("{c} ({image}) is serving ports 80/443 with a configuration infra can't read. Stop it or move its sites into infra, then re-run.");
        };
        if !image.starts_with("caddy") || !cmd.iter().any(|x| x == "reverse-proxy") {
            bail!("{c} ({image}) is serving ports 80/443 and is not a simple Caddy reverse proxy");
        }
        // --to service:port → that service's port published on the host.
        let (svc, port) = to
            .rsplit_once(':')
            .context("could not read the proxy's upstream")?;
        let project = v["Config"]["Labels"]["com.docker.compose.project"]
            .as_str()
            .unwrap_or("")
            .to_string();
        let target = r.run(&format!(
            "docker ps -q --filter label=com.docker.compose.project={} --filter label=com.docker.compose.service={} | head -1",
            sh::q(&project), sh::q(svc)
        ))?;
        let published = r
            .run(&format!("docker port {} {} | head -1", target.trim(), port))
            .unwrap_or_default();
        let hostport = published
            .trim()
            .rsplit(':')
            .next()
            .unwrap_or("")
            .to_string();
        if hostport.is_empty() {
            bail!("{c} proxies to {to}, which isn't published on the server's localhost; can't adopt it safely");
        }
        let data_volume = v["Mounts"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|m| m["Destination"] == "/data" && m["Type"] == "volume")
            .and_then(|m| m["Name"].as_str().map(String::from));
        out.push(Foreign {
            container: c.to_string(),
            host: from.trim_start_matches("https://").to_string(),
            upstream: format!("127.0.0.1:{hostport}"),
            data_volume,
            project: if project.is_empty() {
                c.to_string()
            } else {
                project
            },
        });
    }
    Ok(out)
}

pub fn site_block(hosts: &[String], upstream: &str, note: &str) -> String {
    format!(
        "# {note}\n{} {{\n\tencode zstd gzip\n\treverse_proxy {upstream}\n}}\n",
        hosts.join(", ")
    )
}

/// Installs or updates the shared proxy. Safe to re-run.
pub fn setup(g: &Global) -> Result<()> {
    let (s, r) = remote(g)?;
    ui::header(&format!("Preparing {} ({}) for infra", s.name, s.ip));
    ensure_docker(&r)?;

    let installed = proxy_installed(&r);
    let foreign = if installed { vec![] } else { find_foreign(&r)? };
    if !foreign.is_empty() {
        ui::warn("Another proxy is serving ports 80/443:");
        for f in &foreign {
            ui::kv(
                &f.container,
                &format!("https://{} → {}", f.host, f.upstream),
            );
        }
        ui::info("infra will take over 80/443 with one shared proxy and keep these sites working:");
        ui::info("  • their routes and existing certificates are copied over");
        ui::info("  • the old proxy is stopped (not deleted) and comes back automatically if anything fails");
        ui::info("  • expect a few seconds of interruption");
        if !ui::confirm("Take over ports 80/443?", false)? {
            bail!("setup stopped; nothing on the old proxy was changed");
        }
    }

    ui::step("Directories and permissions");
    r.run(&format!(
        "sudo install -d -o \"$USER\" -g \"$USER\" {ROOT} {ROOT}/proxy {ROOT}/proxy/sites {ROOT}/projects && sudo install -d -m 700 -o \"$USER\" -g \"$USER\" {ROOT}/backups"
    ))?;

    ui::step("Firewall: allow 80/443 (Oracle images block them in iptables)");
    r.run(
        r#"for spec in "-p tcp --dport 80" "-p tcp --dport 443" "-p udp --dport 443"; do
  sudo iptables -C INPUT $spec -m comment --comment infra-web -j ACCEPT 2>/dev/null || sudo iptables -I INPUT 1 $spec -m comment --comment infra-web -j ACCEPT
done
R=/etc/iptables/rules.v4
if [ -f $R ] && ! sudo grep -q infra-web $R; then
  sudo cp $R $R.infra-backup
  sudo sed -i '/^-A INPUT -j REJECT/i -A INPUT -p tcp -m tcp --dport 80 -m comment --comment infra-web -j ACCEPT\n-A INPUT -p tcp -m tcp --dport 443 -m comment --comment infra-web -j ACCEPT\n-A INPUT -p udp -m udp --dport 443 -m comment --comment infra-web -j ACCEPT' $R
fi"#,
    )?;

    r.write_file(
        &format!("{ROOT}/proxy/compose.yaml"),
        proxy_compose().as_bytes(),
        "644",
    )?;
    r.write_file(
        &format!("{ROOT}/proxy/Caddyfile"),
        caddyfile(g.acme_email.as_deref()).as_bytes(),
        "644",
    )?;

    if installed {
        ui::step("Updating the proxy");
        r.stream(&format!("cd {ROOT}/proxy && docker compose pull -q && docker compose up -d --quiet-pull 2>&1 | grep -v '^$' || true"))?;
        reload(&r)?;
        ui::ok("Proxy is up to date");
        return Ok(());
    }

    ui::step("Creating the proxy (Caddy, automatic HTTPS)");
    r.stream(&format!("cd {ROOT}/proxy && docker compose pull -q && docker compose create --quiet-pull 2>&1 | grep -v '^$' || true"))?;

    for f in &foreign {
        let site = site_block(
            std::slice::from_ref(&f.host),
            &f.upstream,
            &format!(
                "adopted from container {} (compose project {})",
                f.container, f.project
            ),
        );
        r.write_file(
            &format!(
                "{ROOT}/proxy/sites/ext-{}.caddy",
                crate::config::slug(&f.project)
            ),
            site.as_bytes(),
            "644",
        )?;
        if let Some(vol) = &f.data_volume {
            ui::step(&format!("Copying certificates from {}", f.container));
            r.run(&format!("docker run --rm -v {}:/from:ro -v infra-proxy_data:/to alpine sh -c 'cp -an /from/. /to/'", sh::q(vol)))?;
        }
    }

    let stop_old: String = foreign
        .iter()
        .map(|f| {
            format!(
                "docker update --restart=no {c} >/dev/null && docker stop {c} >/dev/null\n",
                c = sh::q(&f.container)
            )
        })
        .collect();
    let restore_old: String = foreign.iter().map(|f| format!("docker start {c} >/dev/null; docker update --restart=unless-stopped {c} >/dev/null\n", c = sh::q(&f.container))).collect();
    let checks: String = foreign.iter().map(|f| format!(
        "for i in $(seq 1 30); do c=$(curl -sk -o /dev/null -w '%{{http_code}}' --resolve {h}:443:127.0.0.1 https://{h}/ || true); [ \"$c\" != 000 ] && [ \"$c\" -lt 500 ] && break; sleep 1; done; [ \"$c\" != 000 ] && [ \"$c\" -lt 500 ] || {{ echo \"{h} answered $c\" >&2; exit 1; }}\n",
        h = f.host
    )).collect();

    ui::step("Starting the proxy");
    let res = r.run(&format!(
        "{stop_old}cd {ROOT}/proxy && docker compose up -d >/dev/null 2>&1\nsleep 2\ndocker inspect -f '{{{{.State.Running}}}}' {PROXY} | grep -q true\n{checks}"
    ));
    if let Err(e) = res {
        ui::fail(&format!("The new proxy didn't come up: {e}"));
        ui::step("Rolling back to the previous proxy");
        let logs = r
            .run(&format!("docker logs --tail 20 {PROXY} 2>&1 || true"))
            .unwrap_or_default();
        r.run(&format!(
            "cd {ROOT}/proxy && docker compose down >/dev/null 2>&1 || true\n{restore_old}"
        ))?;
        eprintln!("{logs}");
        bail!("setup rolled back; the old proxy is serving again");
    }
    for f in &foreign {
        ui::ok(&format!(
            "https://{} now served by the shared proxy",
            f.host
        ));
    }
    ui::ok("Shared proxy running: every project gets HTTPS automatically");
    Ok(())
}

/// Installs Docker Engine + Compose on a fresh server (Docker's official script), after asking.
fn ensure_docker(r: &Remote) -> Result<()> {
    if r.check("docker compose version >/dev/null 2>&1 && docker info >/dev/null 2>&1") {
        return Ok(());
    }
    if !r.check("command -v docker >/dev/null") {
        ui::warn("Docker isn't installed on the server.");
        if !ui::confirm(
            "Install Docker Engine and Compose now (official get.docker.com script)?",
            true,
        )? {
            bail!("infra needs Docker on the server");
        }
        ui::step("Installing Docker (a minute or two)");
        r.stream("curl -fsSL https://get.docker.com | sudo sh >/dev/null && sudo systemctl enable --now docker >/dev/null")?;
    }
    if !r.check("id -nG | grep -qw docker") {
        ui::step("Letting your SSH user run Docker");
        r.run("sudo usermod -aG docker \"$USER\"")?;
    }
    r.reset();
    if !r.check("docker compose version >/dev/null 2>&1 && docker info >/dev/null 2>&1") {
        bail!("Docker is installed but not usable by your SSH user yet; log out and back in, or check 'sudo systemctl status docker'");
    }
    ui::ok("Docker is ready");
    Ok(())
}

/// Validates the Caddy config and reloads it without dropping connections.
pub fn reload(r: &Remote) -> Result<()> {
    r.run(&format!(
        "docker exec {PROXY} caddy validate --config /etc/caddy/Caddyfile --adapter caddyfile >/dev/null 2>&1 || {{ docker exec {PROXY} caddy validate --config /etc/caddy/Caddyfile --adapter caddyfile 2>&1 | tail -3 >&2; exit 1; }}\ndocker exec {PROXY} caddy reload --config /etc/caddy/Caddyfile --adapter caddyfile 2>&1 | grep -iv 'using adjacent\\|info' >&2 || true"
    ))
    .context("proxy configuration was rejected")?;
    Ok(())
}

/// Writes one project's route; restores the old one if Caddy rejects it.
pub fn set_route(r: &Remote, project: &str, block: Option<&str>) -> Result<()> {
    let path = format!("{ROOT}/proxy/sites/{project}.caddy");
    let backup = r.run(&format!("cat {} 2>/dev/null || true", sh::q(&path)))?;
    match block {
        Some(b) => r.write_file(&path, b.as_bytes(), "644")?,
        None => r.run(&format!("rm -f {}", sh::q(&path))).map(|_| ())?,
    }
    if let Err(e) = reload(r) {
        if backup.is_empty() {
            r.run(&format!("rm -f {}", sh::q(&path)))?;
        } else {
            r.write_file(&path, backup.as_bytes(), "644")?;
        }
        let _ = reload(r);
        return Err(e);
    }
    Ok(())
}

// ------------------------------------------------------------------ status

pub struct Snapshot {
    pub mem_total: u64,
    pub mem_avail: u64,
    pub swap_total: u64,
    pub swap_free: u64,
    pub cpus: u32,
    pub load: String,
    pub cpu_pct: f64,
    pub disk_size: u64,
    pub disk_used: u64,
    pub disk_avail: u64,
    pub rx_rate: u64,
    pub tx_rate: u64,
    pub rx_total: u64,
    pub tx_total: u64,
    pub uptime_s: u64,
    pub containers: Vec<Value>,
    pub stats: Vec<Value>,
    pub df: Vec<Value>,
}

const SNAPSHOT: &str = r#"
cpu() { awk '/^cpu /{print $2+$3+$4+$5+$6+$7+$8, $5+$6}' /proc/stat; }
dev=$(ip route get 1.1.1.1 2>/dev/null | awk '{for(i=1;i<=NF;i++) if($i=="dev") print $(i+1)}')
net() { awk -v d="$dev:" '$1==d{print $2, $10}' /proc/net/dev; }
c1=$(cpu); n1=$(net); sleep 1; c2=$(cpu); n2=$(net)
echo "cpu $c1 $c2"
echo "net $n1 $n2"
awk '/MemTotal|MemAvailable|SwapTotal|SwapFree/{printf "%s %s\n", $1, $2*1024}' /proc/meminfo
echo "nproc $(nproc)"
echo "load $(cut -d' ' -f1-3 /proc/loadavg)"
echo "disk $(df -B1 --output=size,used,avail / | tail -1)"
echo "uptime $(cut -d. -f1 /proc/uptime)"
docker ps -a --format 'ps {{json .}}'
docker stats --no-stream --format 'st {{json .}}'
docker system df --format 'df {{json .}}'
"#;

pub fn snapshot(r: &Remote) -> Result<Snapshot> {
    let out = r.run(SNAPSHOT)?;
    let mut s = Snapshot {
        mem_total: 0,
        mem_avail: 0,
        swap_total: 0,
        swap_free: 0,
        cpus: 1,
        load: String::new(),
        cpu_pct: 0.0,
        disk_size: 0,
        disk_used: 0,
        disk_avail: 0,
        rx_rate: 0,
        tx_rate: 0,
        rx_total: 0,
        tx_total: 0,
        uptime_s: 0,
        containers: vec![],
        stats: vec![],
        df: vec![],
    };
    for line in out.lines() {
        let (k, rest) = line.split_once(' ').unwrap_or((line, ""));
        let nums: Vec<f64> = rest
            .split_whitespace()
            .filter_map(|x| x.parse().ok())
            .collect();
        match k {
            "cpu" if nums.len() == 4 => {
                let (t, i) = (nums[2] - nums[0], nums[3] - nums[1]);
                s.cpu_pct = if t > 0.0 { 100.0 * (t - i) / t } else { 0.0 };
            }
            "net" if nums.len() == 4 => {
                s.rx_rate = (nums[2] - nums[0]) as u64;
                s.tx_rate = (nums[3] - nums[1]) as u64;
                s.rx_total = nums[2] as u64;
                s.tx_total = nums[3] as u64;
            }
            "MemTotal:" => s.mem_total = nums[0] as u64,
            "MemAvailable:" => s.mem_avail = nums[0] as u64,
            "SwapTotal:" => s.swap_total = nums[0] as u64,
            "SwapFree:" => s.swap_free = nums[0] as u64,
            "nproc" => s.cpus = nums.first().copied().unwrap_or(1.0) as u32,
            "load" => s.load = rest.to_string(),
            "disk" if nums.len() == 3 => {
                s.disk_size = nums[0] as u64;
                s.disk_used = nums[1] as u64;
                s.disk_avail = nums[2] as u64;
            }
            "uptime" => s.uptime_s = nums.first().copied().unwrap_or(0.0) as u64,
            "ps" => s
                .containers
                .extend(serde_json::from_str::<Value>(rest).ok()),
            "st" => s.stats.extend(serde_json::from_str::<Value>(rest).ok()),
            "df" => s.df.extend(serde_json::from_str::<Value>(rest).ok()),
            _ => {}
        }
    }
    Ok(s)
}

/// "25.3MiB / 192MiB" → bytes of the first figure.
pub fn parse_size(s: &str) -> u64 {
    let s = s.split('/').next().unwrap_or("").trim();
    let idx = s.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(s.len());
    let (n, unit) = s.split_at(idx);
    let n: f64 = n.trim().parse().unwrap_or(0.0);
    let m = match unit.trim() {
        "KiB" | "kB" | "KB" => 1024.0,
        "MiB" | "MB" => 1024.0 * 1024.0,
        "GiB" | "GB" => 1024.0 * 1024.0 * 1024.0,
        "TiB" | "TB" => 1024f64.powi(4),
        _ => 1.0,
    };
    (n * m) as u64
}

fn pct(a: u64, b: u64) -> f64 {
    if b == 0 {
        0.0
    } else {
        100.0 * a as f64 / b as f64
    }
}

fn bar(p: f64) -> String {
    let n = ((p / 100.0) * 20.0).round().clamp(0.0, 20.0) as usize;
    let s = format!("{}{}", "█".repeat(n), "░".repeat(20 - n));
    if p >= 85.0 {
        console::style(s).red().to_string()
    } else if p >= 65.0 {
        console::style(s).yellow().to_string()
    } else {
        console::style(s).green().to_string()
    }
}

pub fn status(g: &Global) -> Result<()> {
    let (s, r) = remote(g)?;
    ui::step(&format!("Reading {} ({})", s.name, s.ip));
    let snap = snapshot(&r)?;
    let used = snap.mem_total - snap.mem_avail;
    let mp = pct(used, snap.mem_total);
    let dp = pct(snap.disk_used, snap.disk_size);
    let swap_used = snap.swap_total - snap.swap_free;

    ui::header(&format!(
        "{}  ·  {}  ·  {}  ·  up {}d",
        s.name,
        s.ip,
        s.arch,
        snap.uptime_s / 86400
    ));
    println!(
        "  {:<8} {} {:>5.1}%  {} of {} used, {} available",
        "Memory",
        bar(mp),
        mp,
        ui::bytes(used),
        ui::bytes(snap.mem_total),
        ui::bytes(snap.mem_avail)
    );
    if snap.swap_total > 0 {
        let sp = pct(swap_used, snap.swap_total);
        println!(
            "  {:<8} {} {:>5.1}%  {} of {}",
            "Swap",
            bar(sp),
            sp,
            ui::bytes(swap_used),
            ui::bytes(snap.swap_total)
        );
    }
    println!(
        "  {:<8} {} {:>5.1}%  {} CPU(s), load {}",
        "CPU",
        bar(snap.cpu_pct),
        snap.cpu_pct,
        snap.cpus,
        snap.load
    );
    println!(
        "  {:<8} {} {:>5.1}%  {} of {} used, {} free",
        "Disk",
        bar(dp),
        dp,
        ui::bytes(snap.disk_used),
        ui::bytes(snap.disk_size),
        ui::bytes(snap.disk_avail)
    );
    println!(
        "  {:<8} ↓ {}/s  ↑ {}/s   (since boot ↓ {}  ↑ {})",
        "Network",
        ui::bytes(snap.rx_rate),
        ui::bytes(snap.tx_rate),
        ui::bytes(snap.rx_total),
        ui::bytes(snap.tx_total)
    );

    ui::header("Containers");
    let mut rows = vec![];
    let mut by_mem: Vec<(u64, String)> = vec![];
    for c in &snap.containers {
        let name = c["Names"].as_str().unwrap_or("");
        let st = snap.stats.iter().find(|x| x["Name"] == name);
        let mem = st
            .map(|x| parse_size(x["MemUsage"].as_str().unwrap_or("")))
            .unwrap_or(0);
        by_mem.push((mem, name.to_string()));
        rows.push(vec![
            name.to_string(),
            c["State"].as_str().unwrap_or("").to_string(),
            c["Status"].as_str().unwrap_or("").to_string(),
            st.map(|x| x["CPUPerc"].as_str().unwrap_or("").to_string())
                .unwrap_or_default(),
            st.map(|x| x["MemUsage"].as_str().unwrap_or("").to_string())
                .unwrap_or_default(),
        ]);
    }
    ui::table(&["NAME", "STATE", "STATUS", "CPU", "MEMORY"], &rows);

    ui::header("Storage (Docker)");
    let rows: Vec<Vec<String>> = snap
        .df
        .iter()
        .map(|d| {
            vec![
                d["Type"].as_str().unwrap_or("").to_string(),
                d["TotalCount"]
                    .as_str()
                    .map(String::from)
                    .unwrap_or_else(|| d["TotalCount"].to_string()),
                d["Size"].as_str().unwrap_or("").to_string(),
                d["Reclaimable"].as_str().unwrap_or("").to_string(),
            ]
        })
        .collect();
    ui::table(&["TYPE", "COUNT", "SIZE", "RECLAIMABLE"], &rows);

    // Advice when resources run short.
    let mut advice = vec![];
    if mp > 85.0 || snap.mem_avail < 150 * 1024 * 1024 {
        by_mem.sort_by_key(|b| std::cmp::Reverse(b.0));
        let top: Vec<String> = by_mem
            .iter()
            .take(3)
            .filter(|x| x.0 > 0)
            .map(|(m, n)| format!("{n} ({})", ui::bytes(*m)))
            .collect();
        advice.push(format!(
            "Memory is tight. Biggest users: {}. Stop what you don't need: infra stop <project>",
            top.join(", ")
        ));
    }
    if pct(swap_used, snap.swap_total) > 50.0 {
        advice
            .push("Heavy swap use slows everything down; consider stopping idle projects.".into());
    }
    if dp > 80.0 {
        advice.push(
            "Disk is over 80%: run 'infra clean' to remove unused images and build cache.".into(),
        );
    }
    if snap.df.iter().any(|d| {
        d["Type"] == "Build Cache"
            && parse_size(d["Size"].as_str().unwrap_or("")) > 2 * 1024 * 1024 * 1024
    }) {
        advice.push("Docker build cache is over 2 GB: 'infra clean' frees it.".into());
    }
    if !advice.is_empty() {
        ui::header("Recommendations");
        for a in advice {
            ui::warn(&a);
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ clean

pub fn clean(g: &Global) -> Result<()> {
    let (_, r) = remote(g)?;
    ui::step("Looking for things that can be removed safely");
    // Images still referenced by a project (current + previous release) are kept for rollback.
    let keep = r.run(&format!("cat {ROOT}/projects/*/project.json 2>/dev/null | grep -o '\"\\(image\\|previous_image\\)\": *\"[^\"]*\"' | cut -d'\"' -f4 || true"))?;
    let keep: Vec<&str> = keep.lines().filter(|l| !l.is_empty()).collect();
    let images = r.run("docker images --format '{{.Repository}}:{{.Tag}} {{.ID}} {{.Size}}' | grep '^infra/' || true")?;
    let in_use = r.run("docker ps -a --format '{{.Image}}'")?;
    let mut old_images = vec![];
    for l in images.lines() {
        let mut p = l.split_whitespace();
        let (Some(tag), Some(_id), Some(size)) = (p.next(), p.next(), p.next()) else {
            continue;
        };
        if !keep.contains(&tag) && !in_use.lines().any(|u| u == tag) {
            old_images.push((tag.to_string(), size.to_string()));
        }
    }
    let stopped = r.run("docker ps -a --filter status=exited --filter label=infra.project --format '{{.Names}}' || true")?;
    let dangling = r
        .run("docker images -f dangling=true -q | wc -l")?
        .trim()
        .parse::<u32>()
        .unwrap_or(0);
    let cache = r
        .run("docker system df --format '{{.Type}} {{.Size}}' | awk '/Build Cache/{print $3}'")?
        .trim()
        .to_string();
    let orphans = r.run("docker volume ls -qf dangling=true || true")?;

    let mut rows = vec![];
    for (t, s) in &old_images {
        rows.push(vec!["old release image".into(), t.clone(), s.clone()]);
    }
    for c in stopped.lines().filter(|l| !l.is_empty()) {
        rows.push(vec![
            "stopped container".into(),
            c.to_string(),
            String::new(),
        ]);
    }
    if dangling > 0 {
        rows.push(vec![
            "untagged images".into(),
            format!("{dangling} image(s)"),
            String::new(),
        ]);
    }
    if !cache.is_empty() && cache != "0B" {
        rows.push(vec![
            "build cache".into(),
            "docker builder cache".into(),
            cache.clone(),
        ]);
    }
    if rows.is_empty() {
        ui::ok("Nothing to clean");
    } else {
        ui::table(&["WHAT", "NAME", "SIZE"], &rows);
    }
    if !orphans.trim().is_empty() {
        ui::info("Volumes not attached to any container are KEPT (they may hold data):");
        for v in orphans.lines() {
            ui::info(&format!("  {v}"));
        }
        ui::info("Delete a project's data only with: infra destroy <project> --purge");
    }
    if rows.is_empty()
        || !ui::confirm(
            "Remove the items above? Databases and volumes are not touched.",
            true,
        )?
    {
        return Ok(());
    }
    let before = r
        .run("df -B1 --output=avail / | tail -1")?
        .trim()
        .parse::<u64>()
        .unwrap_or(0);
    let mut script = String::new();
    for (t, _) in &old_images {
        script.push_str(&format!("docker rmi {} >/dev/null || true\n", sh::q(t)));
    }
    script.push_str("docker container prune -f --filter label=infra.project >/dev/null\ndocker image prune -f >/dev/null\ndocker builder prune -af >/dev/null\n");
    r.run(&script)?;
    let after = r
        .run("df -B1 --output=avail / | tail -1")?
        .trim()
        .parse::<u64>()
        .unwrap_or(0);
    ui::ok(&format!(
        "Freed {}",
        ui::bytes(after.saturating_sub(before))
    ));
    Ok(())
}

// ------------------------------------------------------------------ discovery

/// Finds the server: OCI instances matched against hosts in ~/.ssh/config.
pub fn discover() -> Result<Option<Server>> {
    let mut candidates: Vec<(String, String, Option<String>, Option<String>)> = vec![]; // name, ip, ocid, desc
    if crate::oci::available() {
        ui::step("Looking for servers in Oracle Cloud (reusing your OCI CLI sign-in)");
        match crate::oci::instances() {
            Ok(list) => {
                for i in list {
                    ui::kv(
                        &i.name,
                        &format!(
                            "{} · {} OCPU · {} GB · {} · {}",
                            i.shape,
                            i.ocpus,
                            i.memory_gb,
                            i.state,
                            i.public_ip.clone().unwrap_or_else(|| "no public IP".into())
                        ),
                    );
                    if let Some(ip) = i.public_ip {
                        candidates.push((i.name, ip, Some(i.id), None));
                    }
                }
            }
            Err(e) => ui::warn(&format!("Could not list OCI instances: {e}")),
        }
    } else {
        ui::warn("OCI CLI not signed in; skipping Oracle Cloud discovery");
    }
    let hosts = ssh_hosts();
    let mut chosen = None;
    for (name, ip, ocid, _) in &candidates {
        let alias = hosts.iter().find(|(_, h)| h == ip).map(|(a, _)| a.clone());
        let target = alias.clone().unwrap_or_else(|| format!("ubuntu@{ip}"));
        let r = Remote::new(&target);
        if r.reachable() {
            ui::ok(&format!(
                "SSH works for {name} via '{target}' (your existing key)"
            ));
            chosen = Some((name.clone(), ip.clone(), target, ocid.clone()));
            break;
        } else {
            ui::warn(&format!("{name}: SSH as '{target}' failed"));
        }
    }
    let Some((name, ip, target, ocid)) = chosen else {
        return Ok(None);
    };
    let r = Remote::new(&target);
    let m = r.run("uname -m")?;
    let arch = if m.trim() == "aarch64" {
        "arm64"
    } else {
        "amd64"
    }
    .to_string();
    Ok(Some(Server {
        name,
        ip,
        ssh: target,
        arch,
        oci_instance_id: ocid,
        region: crate::oci::region(),
    }))
}

/// (alias, HostName) pairs from ~/.ssh/config, following Include lines one level.
pub fn ssh_hosts() -> Vec<(String, String)> {
    let home = std::env::var("HOME").unwrap_or_default();
    let mut files = vec![format!("{home}/.ssh/config")];
    let mut out = vec![];
    let mut i = 0;
    while i < files.len() {
        let s = std::fs::read_to_string(&files[i]).unwrap_or_default();
        let mut cur: Vec<String> = vec![];
        for line in s.lines() {
            let l = line.trim();
            let (k, v) = l.split_once(char::is_whitespace).unwrap_or((l, ""));
            match k.to_lowercase().as_str() {
                "include" if i == 0 => files.push(v.trim().trim_matches('"').replace('~', &home)),
                "host" => {
                    cur = v
                        .split_whitespace()
                        .filter(|h| !h.contains('*'))
                        .map(String::from)
                        .collect()
                }
                "hostname" => {
                    for a in &cur {
                        out.push((a.clone(), v.trim().to_string()));
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    out
}
