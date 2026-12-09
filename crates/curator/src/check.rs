//! `curator check`: visit every listed project in headless Chromium and report what is broken:
//! an HTTP error for the page, uncaught exceptions, `console.error` calls, failed resource loads
//! (from the browser log), and a canvas that stays blank. With `--issues`, keep one GitHub issue
//! per broken project in the showcase repository (label `site-health`): opened when a project
//! breaks, updated when its errors change, closed when it works again.
//!
//! Software rendering (SwiftShader) is stricter and slower than a real GPU, so a GPU error here
//! may not reproduce everywhere; silence a known message with `ignore_console` in shots.toml.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, bail};
use futures::{StreamExt, stream};
use headless_chrome::protocol::cdp::Log::LogEntryLevel;
use headless_chrome::protocol::cdp::Page::CaptureScreenshotFormatOption;
use headless_chrome::protocol::cdp::Runtime::ConsoleAPICalledEventTypeOption;
use headless_chrome::protocol::cdp::types::Event;
use serde::Deserialize;
use serde_json::Value;
use tokio::process::Command;

use crate::db::{Db, q};
use crate::root;
use crate::shoot::{Shots, Visit, launch, looks_blank};

const PARALLEL: usize = 3;
const LABEL: &str = "site-health";
const MAX_ERRORS: usize = 15;

#[derive(Debug, Clone)]
pub struct Health {
    pub name: String,
    pub url: String,
    pub status: Option<u16>,
    pub errors: Vec<String>,
    pub blank: bool,
}

impl Health {
    fn ok(&self) -> bool {
        self.status.is_none_or(|s| s < 400) && self.errors.is_empty() && !self.blank
    }

    /// Identifies the set of problems, ignoring numbers (timings, addresses, ids change per run).
    fn fingerprint(&self) -> String {
        let norm = |s: &str| {
            s.chars()
                .map(|c| if c.is_ascii_digit() { '#' } else { c })
                .collect::<String>()
        };
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.status.filter(|s| *s >= 400).hash(&mut h);
        self.blank.hash(&mut h);
        for e in &self.errors {
            norm(e).hash(&mut h);
        }
        format!("{:016x}", h.finish())
    }

    fn report(&self) -> String {
        let mut out = format!("**[{0}]({1})** — {1}\n\n", self.name, self.url);
        if let Some(s) = self.status.filter(|s| *s >= 400) {
            out += &format!("- The page answered **HTTP {s}**.\n");
        }
        if self.blank {
            out += "- The page still looked **blank** after its wait time.\n";
        }
        if !self.errors.is_empty() {
            out += &format!(
                "- **{} error(s)** in the console or while loading:\n\n```text\n",
                self.errors.len()
            );
            for e in &self.errors {
                out += e;
                out += "\n";
            }
            out += "```\n";
        }
        out
    }
}

pub async fn run(db: &Db, only: &[String], issues: bool) -> Result<()> {
    let rows = crate::select(db, false, only, "true").await?;
    let shots = Shots::load()?;
    let visits: Vec<(String, String, Visit)> = rows
        .iter()
        .map(|r| {
            let name = r["name"].as_str().unwrap_or_default().to_owned();
            let url = r["url"].as_str().unwrap_or_default().to_owned();
            let v = shots.get(&name);
            (name, url, v)
        })
        .collect();
    eprintln!("Checking {} sites …", visits.len());
    let mut results = check_all(visits).await;

    // A failure might be a network hiccup: look once more before calling it broken.
    let retry: Vec<(String, String, Visit)> = results
        .iter()
        .filter(|h| !h.ok())
        .map(|h| (h.name.clone(), h.url.clone(), shots.get(&h.name)))
        .collect();
    if !retry.is_empty() {
        eprintln!(
            "Rechecking {} …",
            retry
                .iter()
                .map(|r| r.0.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
        for again in check_all(retry).await {
            if let Some(h) = results.iter_mut().find(|h| h.name == again.name) {
                *h = again;
            }
        }
    }
    results.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));

    let broken: Vec<&Health> = results.iter().filter(|h| !h.ok()).collect();
    let mut md = format!(
        "# Site health\n\n{} of {} sites OK.\n\n",
        results.len() - broken.len(),
        results.len()
    );
    for h in &broken {
        md += &h.report();
        md += "\n";
    }
    let path = root().join("work/health.md");
    std::fs::create_dir_all(path.parent().unwrap())?;
    std::fs::write(&path, &md)?;
    for h in &results {
        let mark = if h.ok() { "ok  " } else { "FAIL" };
        let detail = if h.ok() {
            String::new()
        } else {
            let mut d = vec![];
            if let Some(s) = h.status.filter(|s| *s >= 400) {
                d.push(format!("HTTP {s}"));
            }
            if h.blank {
                d.push("blank".into());
            }
            if !h.errors.is_empty() {
                d.push(format!("{} errors", h.errors.len()));
            }
            d.join(", ")
        };
        println!("{mark} {:<34} {detail}", h.name);
    }
    println!(
        "\n{} of {} OK; report in work/health.md",
        results.len() - broken.len(),
        results.len()
    );

    if issues {
        let repo = issue_repo(db).await?;
        // Only projects that were checked can have their issue closed.
        sync_issues(&repo, &results).await?;
    }
    Ok(())
}

async fn check_all(visits: Vec<(String, String, Visit)>) -> Vec<Health> {
    stream::iter(visits.into_iter().map(|(name, url, v)| async move {
        let n = name.clone();
        let u = url.clone();
        tokio::task::spawn_blocking(move || visit(&n, &u, &v))
            .await
            .map_err(anyhow::Error::from)
            .and_then(|r| r)
            .unwrap_or_else(|e| Health {
                name,
                url,
                status: None,
                errors: vec![format!("could not load the page: {e:#}")],
                blank: false,
            })
    }))
    .buffer_unordered(PARALLEL)
    .collect()
    .await
}

fn visit(name: &str, url: &str, v: &Visit) -> Result<Health> {
    let (_browser, tab) = launch(v.size, v.wait, v.webgpu)?;
    let errors: Arc<Mutex<Vec<String>>> = Arc::default();
    let sink = errors.clone();
    tab.enable_runtime()?;
    tab.enable_log()?;
    tab.add_event_listener(Arc::new(move |event: &Event| {
        let msg = match event {
            Event::RuntimeExceptionThrown(e) => {
                let d = &e.params.exception_details;
                let desc = d
                    .exception
                    .as_ref()
                    .and_then(|x| x.description.clone())
                    .unwrap_or_default();
                Some(format!("uncaught: {} {}", d.text, first_line(&desc)))
            }
            Event::RuntimeConsoleAPICalled(e)
                if e.params.Type == ConsoleAPICalledEventTypeOption::Error =>
            {
                let text: Vec<String> = e
                    .params
                    .args
                    .iter()
                    .map(|a| match &a.value {
                        Some(Value::String(s)) => s.clone(),
                        Some(v) => v.to_string(),
                        None => a.description.clone().unwrap_or_default(),
                    })
                    // Rust/tracing logs style their console output with %c CSS arguments.
                    .filter(|s| {
                        !s.starts_with("color:")
                            && !s.starts_with("font-")
                            && !s.starts_with("background:")
                    })
                    .collect();
                Some(format!(
                    "console.error: {}",
                    text.join(" ").replace("%c", "")
                ))
            }
            Event::LogEntryAdded(e) if e.params.entry.level == LogEntryLevel::Error => {
                let en = &e.params.entry;
                let at = en
                    .url
                    .as_deref()
                    .map(|u| format!(" ({u})"))
                    .unwrap_or_default();
                Some(format!(
                    "{}: {}{at}",
                    format!("{:?}", en.source).to_lowercase(),
                    en.text
                ))
            }
            _ => None,
        };
        if let Some(m) = msg {
            sink.lock().unwrap().push(squash(&m));
        }
    }))?;

    let full = format!("{url}{}", v.path);
    tab.navigate_to(&full)?.wait_until_navigated()?;
    std::thread::sleep(v.wait);

    let status = tab
        .evaluate(
            "(performance.getEntriesByType('navigation')[0] || {}).responseStatus || 0",
            false,
        )
        .ok()
        .and_then(|r| r.value)
        .and_then(|v| v.as_u64())
        .filter(|s| *s > 0)
        .map(|s| s as u16);
    let png = tab.capture_screenshot(CaptureScreenshotFormatOption::Png, None, None, true)?;
    let shot = root().join(format!("work/health/{name}.png"));
    std::fs::create_dir_all(shot.parent().unwrap())?;
    std::fs::write(&shot, png)?;
    // Uniform pixels alone also match a minimal page (white, one button): blank means no text too.
    let text_len = tab
        .evaluate(
            "(document.body ? document.body.innerText.trim().length : 0)",
            false,
        )
        .ok()
        .and_then(|r| r.value)
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let blank = text_len == 0 && looks_blank(&shot);

    let mut seen = BTreeSet::new();
    let errors: Vec<String> = errors
        .lock()
        .unwrap()
        .iter()
        .filter(|e| !v.ignore_console.iter().any(|pat| e.contains(pat.as_str())))
        .filter(|e| seen.insert((*e).clone()))
        .take(MAX_ERRORS)
        .cloned()
        .collect();
    Ok(Health {
        name: name.to_owned(),
        url: full,
        status,
        errors,
        blank,
    })
}

fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or_default()
}

/// One line, at most 400 characters.
fn squash(s: &str) -> String {
    let one: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > 400 {
        one.chars().take(399).collect::<String>() + "…"
    } else {
        one
    }
}

// ---------------------------------------------------------------------------------------------
// GitHub issues

async fn issue_repo(db: &Db) -> Result<String> {
    if let Ok(r) = std::env::var("GITHUB_REPOSITORY") {
        return Ok(r);
    }
    let v = q(db, "RETURN [meta:showcase.owner, meta:showcase.repo];").await?;
    match (v[0].as_str(), v[1].as_str()) {
        (Some(o), Some(r)) => Ok(format!("{o}/{r}")),
        _ => bail!("run `curator sync` first (owner and repository unknown)"),
    }
}

async fn gh(args: &[&str]) -> Result<String> {
    let out = Command::new("gh")
        .args(args)
        .output()
        .await
        .context("running gh")?;
    if !out.status.success() {
        bail!(
            "gh {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8(out.stdout)?)
}

#[derive(Deserialize)]
struct Issue {
    number: u64,
    title: String,
    body: String,
}

fn title(name: &str) -> String {
    format!("Site health: {name}")
}

fn marker(fp: &str) -> String {
    format!("<!-- site-health fingerprint: {fp} -->")
}

async fn sync_issues(repo: &str, results: &[Health]) -> Result<()> {
    gh(&[
        "label",
        "create",
        LABEL,
        "-R",
        repo,
        "--force",
        "--color",
        "c2410c",
        "--description",
        "A showcased site is broken (opened and closed by curator check)",
    ])
    .await?;
    let open: Vec<Issue> = serde_json::from_str(
        &gh(&[
            "issue",
            "list",
            "-R",
            repo,
            "--label",
            LABEL,
            "--state",
            "open",
            "--limit",
            "200",
            "--json",
            "number,title,body",
        ])
        .await?,
    )?;
    let open: BTreeMap<String, Issue> = open.into_iter().map(|i| (i.title.clone(), i)).collect();
    let today = q_today();

    for h in results {
        let existing = open.get(&title(&h.name));
        let fp = h.fingerprint();
        match (h.ok(), existing) {
            (true, Some(issue)) => {
                gh(&[
                    "issue",
                    "close",
                    &issue.number.to_string(),
                    "-R",
                    repo,
                    "--comment",
                    &format!("Healthy again in the check of {today}. Closing."),
                ])
                .await?;
                println!("closed #{} ({})", issue.number, h.name);
            }
            (false, None) => {
                let body = issue_body(h, &today, &fp);
                let url = gh(&[
                    "issue",
                    "create",
                    "-R",
                    repo,
                    "--title",
                    &title(&h.name),
                    "--label",
                    LABEL,
                    "--body",
                    &body,
                ])
                .await?;
                println!("opened {} ({})", url.trim(), h.name);
            }
            (false, Some(issue)) if !issue.body.contains(&marker(&fp)) => {
                let body = issue_body(h, &today, &fp);
                let n = issue.number.to_string();
                gh(&["issue", "edit", &n, "-R", repo, "--body", &body]).await?;
                gh(&["issue", "comment", &n, "-R", repo, "--body", &format!("The errors changed in the check of {today}; the description above is current.")]).await?;
                println!("updated #{} ({})", issue.number, h.name);
            }
            _ => {}
        }
    }
    Ok(())
}

fn issue_body(h: &Health, today: &str, fp: &str) -> String {
    format!(
        "The weekly site check of {today} found a problem.\n\n{}\n\
         Checked in headless Chromium with software rendering (SwiftShader WebGL/WebGPU), so a \
         GPU-specific error may not reproduce on real hardware. To silence a known, harmless \
         message, add a substring of it to `ignore_console` under `[project.{}]` in `shots.toml`.\n\n\
         This issue closes itself once the site checks out again.\n\n{}",
        h.report(),
        h.name,
        marker(fp)
    )
}

fn q_today() -> String {
    std::process::Command::new("date")
        .arg("+%F")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_owned())
        .unwrap_or_default()
}
