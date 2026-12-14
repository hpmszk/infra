//! Works out what a project is and how to build it.

use anyhow::Result;
use serde_json::Value;
use std::path::Path;

pub struct Detected {
    pub kind: &'static str,
    pub port: u16,
    pub summary: String,
    /// Rust binary / static output dir / python command
    pub extra: String,
    pub notes: Vec<String>,
    pub standalone: bool,
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

fn dockerfile_port(s: &str) -> Option<u16> {
    s.lines()
        .find_map(|l| l.trim().strip_prefix("EXPOSE "))
        .and_then(|p| p.split_whitespace().next())
        .and_then(|p| p.split('/').next())
        .and_then(|p| p.parse().ok())
}

pub fn detect(dir: &Path) -> Detected {
    let has = |f: &str| dir.join(f).exists();
    let mut d = Detected { kind: "static", port: 8080, summary: String::new() , extra: String::new(), notes: vec![], standalone: false };

    if has("Dockerfile") {
        d.kind = "docker";
        d.port = dockerfile_port(&read(&dir.join("Dockerfile"))).unwrap_or(8080);
        d.summary = format!("Dockerfile (listens on {})", d.port);
        if dockerfile_port(&read(&dir.join("Dockerfile"))).is_none() {
            d.notes.push("The Dockerfile has no EXPOSE line; check the port.".into());
        }
        return d;
    }

    if has("package.json") {
        let pkg: Value = serde_json::from_str(&read(&dir.join("package.json"))).unwrap_or(Value::Null);
        let dep = |n: &str| pkg["dependencies"].get(n).is_some() || pkg["devDependencies"].get(n).is_some();
        let script = |n: &str| pkg["scripts"].get(n).and_then(|s| s.as_str()).unwrap_or("").to_string();
        if dep("next") {
            let cfg: String = ["next.config.js", "next.config.mjs", "next.config.ts", "next.config.cjs"].iter().map(|f| read(&dir.join(f))).collect();
            d.kind = "next";
            d.port = 3000;
            d.standalone = cfg.contains("standalone");
            d.summary = format!("Next.js{}", if d.standalone { " (standalone output)" } else { "" });
            if !d.standalone {
                d.notes.push("Tip: add output: \"standalone\" to next.config for a much smaller image (less RAM/disk).".into());
            }
            return d;
        }
        let start = script("start");
        let is_server = !start.is_empty() && !start.contains("vite") && !start.contains("react-scripts");
        if !is_server && (dep("vite") || dep("react-scripts") || dep("@vue/cli-service") || dep("astro") || dep("@sveltejs/kit")) {
            d.kind = "spa";
            d.port = 8080;
            d.extra = if dep("react-scripts") { "build" } else { "dist" }.into();
            let fw = ["astro", "vite", "react-scripts", "@vue/cli-service", "@sveltejs/kit"].into_iter().find(|f| dep(f)).unwrap_or("");
            d.summary = format!("static web app built with {fw} (served from /{})", d.extra);
            if dep("@sveltejs/kit") || dep("astro") {
                d.notes.push("SvelteKit/Astro with server rendering need a Node adapter; set kind = \"node\" in infra.toml if so.".into());
            }
            return d;
        }
        d.kind = "node";
        d.port = 3000;
        let fw = ["express", "fastify", "hono", "@nestjs/core", "koa"].into_iter().find(|f| dep(f)).unwrap_or("node");
        d.summary = format!("Node.js server ({fw})");
        if start.is_empty() {
            d.notes.push("package.json has no \"start\" script; the container runs `npm start`.".into());
        }
        return d;
    }

    if has("Cargo.toml") {
        let cargo = read(&dir.join("Cargo.toml"));
        let v: toml::Value = toml::from_str(&cargo).unwrap_or(toml::Value::Table(Default::default()));
        let bin = v.get("bin").and_then(|b| b.get(0)).and_then(|b| b.get("name")).and_then(|n| n.as_str())
            .or_else(|| v.get("package").and_then(|p| p.get("name")).and_then(|n| n.as_str()))
            .unwrap_or("app");
        d.kind = "rust";
        d.port = 8080;
        d.extra = bin.to_string();
        d.summary = format!("Rust (binary `{bin}`)");
        if v.get("workspace").is_some() && v.get("package").is_none() {
            d.notes.push("Cargo workspace: set the binary in the generated Dockerfile.".into());
        }
        return d;
    }

    if has("go.mod") {
        d.kind = "go";
        d.port = 8080;
        d.summary = "Go".into();
        return d;
    }

    if has("pyproject.toml") || has("requirements.txt") || has("main.py") || has("app.py") || has("manage.py") {
        let deps = format!("{}{}", read(&dir.join("pyproject.toml")), read(&dir.join("requirements.txt"))).to_lowercase();
        d.kind = "python";
        d.port = 8000;
        let module = ["main.py", "app.py", "server.py", "src/main.py"].iter().find(|f| has(f)).map(|f| f.trim_end_matches(".py").replace('/', ".")).unwrap_or_else(|| "main".into());
        let (fw, cmd) = if has("manage.py") {
            let proj = std::fs::read_dir(dir).ok().into_iter().flatten().flatten()
                .find(|e| e.path().join("wsgi.py").exists())
                .map(|e| e.file_name().to_string_lossy().to_string()).unwrap_or_else(|| "mysite".into());
            ("Django", format!("gunicorn {proj}.wsgi -b 0.0.0.0:${{PORT:-8000}}"))
        } else if deps.contains("fastapi") || deps.contains("starlette") {
            ("FastAPI", format!("uvicorn {module}:app --host 0.0.0.0 --port ${{PORT:-8000}}"))
        } else if deps.contains("flask") {
            ("Flask", format!("gunicorn {module}:app -b 0.0.0.0:${{PORT:-8000}}"))
        } else {
            ("Python", format!("python {}.py", module.replace('.', "/")))
        };
        d.summary = format!("{fw} app");
        d.extra = cmd;
        if (fw == "Flask" || fw == "Django") && !deps.contains("gunicorn") {
            d.notes.push("Add gunicorn to your dependencies (it runs the app in production).".into());
        }
        return d;
    }

    if has("index.html") {
        d.summary = "static website (index.html)".into();
        return d;
    }
    d.kind = "unknown";
    d.summary = "nothing recognisable (no package.json, Cargo.toml, go.mod, Python files, index.html or Dockerfile)".into();
    d
}

/// Writes Dockerfile and .dockerignore when the project has none. Returns the files written.
pub fn scaffold(dir: &Path, d: &Detected, port: u16) -> Result<Vec<String>> {
    let tpl = match (d.kind, d.standalone) {
        ("next", true) => include_str!("templates/next-standalone.Dockerfile"),
        ("next", false) => include_str!("templates/next.Dockerfile"),
        ("node", _) => include_str!("templates/node.Dockerfile"),
        ("spa", _) => include_str!("templates/spa.Dockerfile"),
        ("rust", _) => include_str!("templates/rust.Dockerfile"),
        ("go", _) => include_str!("templates/go.Dockerfile"),
        ("python", _) => include_str!("templates/python.Dockerfile"),
        ("static", _) => include_str!("templates/static.Dockerfile"),
        _ => return Ok(vec![]),
    };
    let mut written = vec![];
    if !dir.join("Dockerfile").exists() {
        let body = tpl
            .replace("__PORT__", &port.to_string())
            .replace("__BIN__", &d.extra)
            .replace("__OUT__", &d.extra)
            .replace("__CMD__", &d.extra);
        std::fs::write(dir.join("Dockerfile"), body)?;
        written.push("Dockerfile".to_string());
    }
    if !dir.join(".dockerignore").exists() {
        let mut ig = include_str!("templates/dockerignore").to_string();
        if d.kind == "next" || d.kind == "spa" {
            // NEXT_PUBLIC_* / VITE_* values are read at build time.
            ig.push_str("!.env.production\n");
        }
        std::fs::write(dir.join(".dockerignore"), ig)?;
        written.push(".dockerignore".to_string());
    }
    Ok(written)
}

/// Makes sure local secret files never get committed.
pub fn protect_env(dir: &Path, env_file: &str) -> Result<bool> {
    let gi = dir.join(".gitignore");
    let cur = read(&gi);
    if cur.lines().any(|l| l.trim() == env_file || l.trim() == ".env*" || l.trim() == ".env.*") {
        return Ok(false);
    }
    let mut s = cur;
    if !s.is_empty() && !s.ends_with('\n') {
        s.push('\n');
    }
    s.push_str(&format!("{env_file}\n"));
    std::fs::write(gi, s)?;
    Ok(true)
}
