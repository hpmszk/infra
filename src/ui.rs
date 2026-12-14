//! Terminal output and prompts. Every command explains what it does with these helpers.

use anyhow::{bail, Result};
use console::{style, Term};
use dialoguer::{theme::ColorfulTheme, Confirm, Input, Password, Select};
use std::sync::atomic::{AtomicBool, Ordering};

static ASSUME_YES: AtomicBool = AtomicBool::new(false);

pub fn set_assume_yes(v: bool) {
    ASSUME_YES.store(v, Ordering::Relaxed);
}

fn interactive() -> bool {
    Term::stdout().is_term() && Term::stderr().is_term()
}

pub fn header(msg: &str) {
    eprintln!("\n{}", style(msg).bold());
}
pub fn step(msg: &str) {
    eprintln!("{} {}", style("→").cyan().bold(), msg);
}
pub fn ok(msg: &str) {
    eprintln!("{} {}", style("✓").green().bold(), msg);
}
pub fn warn(msg: &str) {
    eprintln!("{} {}", style("!").yellow().bold(), style(msg).yellow());
}
pub fn fail(msg: &str) {
    eprintln!("{} {}", style("✗").red().bold(), style(msg).red());
}
pub fn info(msg: &str) {
    eprintln!("  {}", style(msg).dim());
}
pub fn kv(k: &str, v: &str) {
    eprintln!("  {:<16} {}", style(k).dim(), v);
}

/// Yes/no question. `--yes` answers yes; without a terminal the default is used.
pub fn confirm(prompt: &str, default: bool) -> Result<bool> {
    if ASSUME_YES.load(Ordering::Relaxed) {
        return Ok(true);
    }
    if !interactive() {
        return Ok(default);
    }
    Ok(Confirm::with_theme(&ColorfulTheme::default())
        .with_prompt(prompt)
        .default(default)
        .interact()?)
}

/// A choice with a sensible default: `--yes` takes the default (unlike `confirm`, which says yes).
pub fn ask(prompt: &str, default: bool) -> Result<bool> {
    if ASSUME_YES.load(Ordering::Relaxed) || !interactive() {
        return Ok(default);
    }
    confirm(prompt, default)
}

/// Confirmation for destructive actions: never answered by `--yes`, the user types the name.
pub fn type_to_confirm(what: &str, name: &str) -> Result<()> {
    if !interactive() {
        bail!("{what} needs confirmation in an interactive terminal");
    }
    let typed: String = Input::with_theme(&ColorfulTheme::default())
        .with_prompt(format!("{what}. Type '{name}' to confirm"))
        .allow_empty(true)
        .interact_text()?;
    if typed.trim() != name {
        bail!("not confirmed, nothing was changed");
    }
    Ok(())
}

pub fn input(prompt: &str, default: Option<&str>) -> Result<String> {
    if !interactive() || ASSUME_YES.load(Ordering::Relaxed) {
        if let Some(d) = default {
            return Ok(d.to_string());
        }
        bail!("'{prompt}' needs an answer: run in an interactive terminal");
    }
    let theme = ColorfulTheme::default();
    let mut i = Input::<String>::with_theme(&theme).with_prompt(prompt);
    if let Some(d) = default {
        i = i.default(d.to_string());
    }
    Ok(i.interact_text()?.trim().to_string())
}

pub fn secret(prompt: &str) -> Result<String> {
    if !interactive() {
        bail!("'{prompt}' needs an interactive terminal");
    }
    Ok(Password::with_theme(&ColorfulTheme::default())
        .with_prompt(prompt)
        .interact()?
        .trim()
        .to_string())
}

pub fn select(prompt: &str, items: &[String], default: usize) -> Result<usize> {
    if !interactive() || ASSUME_YES.load(Ordering::Relaxed) {
        return Ok(default);
    }
    Ok(Select::with_theme(&ColorfulTheme::default())
        .with_prompt(prompt)
        .items(items)
        .default(default)
        .interact()?)
}

pub fn bytes(n: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < units.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", units[i])
    }
}

/// A plain table: column widths fit the content.
pub fn table(headers: &[&str], rows: &[Vec<String>]) {
    let mut w: Vec<usize> = headers.iter().map(|h| h.len()).collect();
    for r in rows {
        for (i, c) in r.iter().enumerate() {
            if i < w.len() {
                w[i] = w[i].max(console::measure_text_width(c));
            }
        }
    }
    let line = |cells: Vec<String>| {
        let mut s = String::from("  ");
        for (i, c) in cells.iter().enumerate() {
            let pad = w[i].saturating_sub(console::measure_text_width(c));
            s.push_str(c);
            if i + 1 < cells.len() {
                s.push_str(&" ".repeat(pad + 2));
            }
        }
        println!("{}", s.trim_end());
    };
    line(headers.iter().map(|h| style(h).dim().to_string()).collect());
    for r in rows {
        line(r.clone());
    }
}
