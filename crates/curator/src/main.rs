//! `curator`: keeps the showcase database (embedded SurrealKV at ./showcase.db).
//!
//! ```text
//! curator sync                  GitHub → project facts (gh api), honours ignore.txt
//! curator status                what is missing: annotations, thumbnails
//! curator context <dir>         per-project briefs for the annotating agent (README, metadata)
//! curator annotate <file.json>… the agent's tagline, blurb and tags → database
//! curator shoot                 Chromium screenshots → crates/site/public/thumbs/*.webp
//! curator check [--issues]     visit every site: errors, failed loads, blank pages (→ issues)
//! curator export                database → data/showcase.surql (committed) + site JSON
//! curator import                rebuild ./showcase.db from data/showcase.surql
//! curator sql '<SurrealQL>'     ad-hoc query, e.g. "SELECT VALUE name FROM project WHERE tag:game INSIDE tags"
//! ```
//!
//! The database is a working copy: `data/showcase.surql` is what git keeps, and a missing
//! `showcase.db` is rebuilt from it on first use.

mod check;
mod db;
mod github;
mod shoot;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::db::{Db, q, rid};

#[derive(Parser)]
#[command(about = "Keeps the showcase database")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Fetch every repository of the owner with GitHub Pages and upsert its facts.
    Sync {
        /// GitHub user; defaults to the one `gh` is logged in as, then to the last sync's owner.
        #[arg(long)]
        owner: Option<String>,
    },
    /// List the projects and what each one still lacks.
    Status,
    /// Write one brief per project (metadata + README) for the annotating agent.
    Context {
        dir: PathBuf,
        /// Every listed project, not only those without a tagline.
        #[arg(long)]
        all: bool,
        /// Only these projects (implies re-annotating them).
        #[arg(long, num_args = 1..)]
        only: Vec<String>,
    },
    /// Store the agent's annotations: JSON files of {name, tagline, blurb, tags}.
    Annotate { files: Vec<PathBuf> },
    /// Take screenshots of projects without a thumbnail or pushed to since the last one.
    Shoot {
        #[arg(long)]
        all: bool,
        #[arg(long, num_args = 1..)]
        only: Vec<String>,
    },
    /// Visit every listed site and report errors, failed loads and blank pages (work/health.md).
    Check {
        #[arg(long, num_args = 1..)]
        only: Vec<String>,
        /// Open, update and close `site-health` issues in the showcase repository.
        #[arg(long)]
        issues: bool,
    },
    /// Write data/showcase.surql and crates/site/data/showcase.json.
    Export,
    /// Replace ./showcase.db with the contents of data/showcase.surql.
    Import,
    /// Run SurrealQL against the database and print the last result as JSON.
    Sql { query: String },
}

/// The workspace root (two levels above this crate).
pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("workspace root")
}

#[derive(Deserialize)]
struct TagFile {
    tag: Vec<model::Tag>,
}

fn vocabulary() -> Result<Vec<model::Tag>> {
    let path = root().join("tags.toml");
    let text = std::fs::read_to_string(&path).with_context(|| format!("{}", path.display()))?;
    Ok(toml::from_str::<TagFile>(&text)?.tag)
}

fn ignore_list() -> Result<BTreeSet<String>> {
    let path = root().join("ignore.txt");
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    Ok(text
        .lines()
        .map(|l| l.split('#').next().unwrap_or("").trim())
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect())
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    if let Cmd::Import = cli.cmd {
        return db::import_fresh().await;
    }
    let db = db::open().await?;
    db::apply_tags(&db, &vocabulary()?).await?;
    match cli.cmd {
        Cmd::Sync { owner } => sync(&db, owner).await,
        Cmd::Status => status(&db).await,
        Cmd::Context { dir, all, only } => context(&db, &dir, all, &only).await,
        Cmd::Annotate { files } => annotate(&db, &files).await,
        Cmd::Shoot { all, only } => shoot::run(&db, all, &only).await,
        Cmd::Check { only, issues } => check::run(&db, &only, issues).await,
        Cmd::Export => export(&db).await,
        Cmd::Sql { query } => {
            println!("{}", serde_json::to_string_pretty(&q(&db, &query).await?)?);
            Ok(())
        }
        Cmd::Import => unreachable!(),
    }
}

async fn owner(db: &Db, given: Option<String>) -> Result<String> {
    if let Some(o) = given.or_else(|| std::env::var("SHOWCASE_OWNER").ok()) {
        return Ok(o);
    }
    if let Ok(o) = github::login().await {
        return Ok(o);
    }
    let v = q(db, "RETURN meta:showcase.owner;").await?;
    v.as_str()
        .map(str::to_owned)
        .context("no owner: pass --owner")
}

async fn sync(db: &Db, given: Option<String>) -> Result<()> {
    let owner = owner(db, given).await?;
    let ignored = ignore_list()?;
    eprintln!("Fetching repositories of {owner} …");
    let repos = github::pages_repos(&owner).await?;
    let known: BTreeSet<String> =
        serde_json::from_value(q(db, "RETURN (SELECT VALUE name FROM project);").await?)?;
    let (mut new, mut hidden) = (vec![], vec![]);
    let own = own_repo();
    for r in &repos {
        let listed = !ignored.contains(&r.name);
        if !listed {
            hidden.push(r.name.clone());
        } else if !known.contains(&r.name) {
            new.push(r.name.clone());
        }
        let facts = json!({
            "name": r.name,
            "description": r.description.as_deref().filter(|d| !d.trim().is_empty()),
            "repo_url": r.html_url,
            "url": r.pages_url,
            "language": r.language,
            "topics": r.topics,
            "stars": r.stargazers_count,
            "listed": listed,
        });
        let mut set: Vec<String> = facts
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| {
                if v.is_null() {
                    format!("{k} = NONE")
                } else {
                    format!("{k} = {v}")
                }
            })
            .collect();
        set.push(format!(
            "created_at = d{}",
            serde_json::to_string(&r.created_at)?
        ));
        // The showcase's own push time moves with every commit to this repo, data commits
        // included; keep the first one so a sync alone never counts as a change.
        let pushed = format!("d{}", serde_json::to_string(&r.pushed_at)?);
        set.push(if r.name == own {
            format!("pushed_at = pushed_at ?? {pushed}")
        } else {
            format!("pushed_at = {pushed}")
        });
        q(
            db,
            &format!("UPSERT {} SET {};", rid("project", &r.name), set.join(", ")),
        )
        .await?;
    }
    // Projects that lost their Pages site (or were deleted) stay in the database, unlisted.
    let current: Vec<&str> = repos.iter().map(|r| r.name.as_str()).collect();
    let gone = q(
        db,
        &format!(
            "RETURN (UPDATE project SET listed = false WHERE listed AND name NOTINSIDE {} RETURN VALUE name);",
            serde_json::to_string(&current)?
        ),
    )
    .await?;
    q(
        db,
        &format!(
            "UPSERT meta:showcase MERGE {{ owner: {}, repo: {} }};",
            serde_json::to_string(&owner)?,
            serde_json::to_string(&own_repo())?
        ),
    )
    .await?;

    let listed = repos.len() - hidden.len();
    println!(
        "{} repositories with Pages, {listed} listed, {} ignored.",
        repos.len(),
        hidden.len()
    );
    if !new.is_empty() {
        println!("New: {}", new.join(", "));
    }
    if let Some(g) = gone.as_array().filter(|g| !g.is_empty()) {
        println!(
            "No longer on Pages (unlisted): {}",
            g.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    Ok(())
}

/// This repository's name: from GITHUB_REPOSITORY in Actions, else the `origin` remote.
fn own_repo() -> String {
    if let Ok(r) = std::env::var("GITHUB_REPOSITORY") {
        return r.rsplit('/').next().unwrap_or(&r).to_owned();
    }
    std::process::Command::new("git")
        .args([
            "-C",
            &root().to_string_lossy(),
            "remote",
            "get-url",
            "origin",
        ])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|u| {
            u.trim()
                .trim_end_matches(".git")
                .rsplit(['/', ':'])
                .next()
                .map(str::to_owned)
        })
        .filter(|r| !r.is_empty())
        .unwrap_or_else(|| "showcase".into())
}

async fn status(db: &Db) -> Result<()> {
    let rows = q(
        db,
        "RETURN (SELECT name, listed, tagline, tags, thumb,
                        (shot_at IS NONE
                         OR (shot_at < pushed_at AND name != meta:showcase.repo)
                         OR shot_at < time::now() - 4w) AS stale,
                        time::format(created_at, '%Y-%m-%d') AS created
           FROM project ORDER BY created_at ASC);",
    )
    .await?;
    let thumbs = root().join("crates/site/public");
    let (mut listed, mut need_words, mut need_shot) = (0, 0, 0);
    for r in rows.as_array().into_iter().flatten() {
        let name = r["name"].as_str().unwrap_or("?");
        let is_listed = r["listed"].as_bool().unwrap_or(false);
        let words = r["tagline"].is_string();
        let shot = r["thumb"].as_str().is_some_and(|t| thumbs.join(t).exists());
        let stale = shot && r["stale"].as_bool().unwrap_or(false);
        if is_listed {
            listed += 1;
            need_words += usize::from(!words);
            need_shot += usize::from(!shot || stale);
        }
        println!(
            "{created}  {mark} {name:<34} {w}  {s}  {tags}",
            created = r["created"].as_str().unwrap_or(""),
            mark = if is_listed { " " } else { "–" },
            w = if words { "words" } else { "-----" },
            s = if !shot {
                "-----"
            } else if stale {
                "stale"
            } else {
                "shot "
            },
            tags = r["tags"]
                .as_array()
                .map(|t| t
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" "))
                .unwrap_or_default(),
        );
    }
    println!(
        "\n{listed} listed; {need_words} need annotation, {need_shot} need a (new) screenshot. – = unlisted"
    );
    Ok(())
}

/// Listed projects selected by `--all` / `--only`, or by `default_filter` (a SurrealQL condition).
async fn select(db: &Db, all: bool, only: &[String], default_filter: &str) -> Result<Vec<Value>> {
    let filter = if !only.is_empty() {
        format!("name INSIDE {}", serde_json::to_string(only)?)
    } else if all {
        "true".into()
    } else {
        default_filter.into()
    };
    let rows = q(
        db,
        &format!(
            "RETURN (SELECT * FROM project WHERE listed AND ({filter}) ORDER BY created_at ASC);"
        ),
    )
    .await?;
    let rows: Vec<Value> = serde_json::from_value(rows)?;
    let found: BTreeSet<&str> = rows.iter().filter_map(|r| r["name"].as_str()).collect();
    for name in only {
        if !found.contains(name.as_str()) {
            bail!("no listed project named {name}");
        }
    }
    Ok(rows)
}

const README_LIMIT: usize = 6000;

async fn context(db: &Db, dir: &Path, all: bool, only: &[String]) -> Result<()> {
    let rows = select(db, all, only, "tagline IS NONE").await?;
    std::fs::create_dir_all(dir.join("out"))?;
    let owner = q(db, "RETURN meta:showcase.owner;").await?;
    let owner = owner.as_str().context("run `curator sync` first")?;

    let mut vocab = String::from("# Tag vocabulary\n\nPick 1–3 ids per project.\n\n");
    for t in vocabulary()? {
        vocab += &format!("- `{}` — {}: {}\n", t.id, t.label, t.description);
    }
    std::fs::write(dir.join("tags.md"), vocab)?;

    let names: Vec<String> = rows
        .iter()
        .filter_map(|r| r["name"].as_str().map(str::to_owned))
        .collect();
    let readmes = github::readmes(owner, &names).await;
    for (r, (name, readme)) in rows.iter().zip(names.iter().zip(readmes)) {
        let mut readme = readme.unwrap_or_else(|| "(no README)".into());
        if readme.len() > README_LIMIT {
            let cut = readme.floor_char_boundary(README_LIMIT);
            readme.truncate(cut);
            readme += "\n\n[… README truncated]";
        }
        let field = |k: &str| r[k].as_str().unwrap_or("—").to_owned();
        let shots = root().join("work/shots");
        let shot = shots.join(format!("{name}.png"));
        let shot = if shot.exists() {
            format!("\n- Screenshot of the live site: {}", shot.display())
        } else {
            String::new()
        };
        let page_text = std::fs::read_to_string(shots.join(format!("{name}.txt")))
            .ok()
            .filter(|t| !t.trim().is_empty())
            .map(|t| format!("\n## Visible text of the live site\n\n{}\n", t.trim()))
            .unwrap_or_default();
        let brief = format!(
            "# {name}\n\n- Live site: {url}\n- Repository: {repo}\n- GitHub description: {desc}\n- Language: {lang}\n- Topics: {topics}\n- Created: {created}\n- Last push: {pushed}{shot}\n\n## README\n\n{readme}\n{page_text}",
            url = field("url"),
            repo = field("repo_url"),
            desc = field("description"),
            lang = field("language"),
            topics = r["topics"]
                .as_array()
                .map(|t| t
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", "))
                .filter(|s| !s.is_empty())
                .unwrap_or("—".into()),
            created = &field("created_at")[..10.min(field("created_at").len())],
            pushed = &field("pushed_at")[..10.min(field("pushed_at").len())],
        );
        std::fs::write(dir.join(format!("{name}.md")), brief)?;
    }
    std::fs::write(
        dir.join("pending.txt"),
        names.join("\n") + if names.is_empty() { "" } else { "\n" },
    )?;
    println!("{} briefs in {}", names.len(), dir.display());
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Annotation {
    name: String,
    tagline: String,
    blurb: String,
    tags: Vec<String>,
}

fn check(a: &Annotation, vocab: &BTreeSet<String>) -> Result<()> {
    let tl = a.tagline.chars().count();
    let bl = a.blurb.chars().count();
    if !(8..=90).contains(&tl) {
        bail!("tagline has {tl} characters (8–90)");
    }
    if !(40..=320).contains(&bl) {
        bail!("blurb has {bl} characters (40–320)");
    }
    if !(1..=3).contains(&a.tags.len()) {
        bail!("{} tags (1–3)", a.tags.len());
    }
    if let Some(t) = a.tags.iter().find(|t| !vocab.contains(*t)) {
        bail!("unknown tag {t:?} (see tags.toml)");
    }
    Ok(())
}

async fn annotate(db: &Db, files: &[PathBuf]) -> Result<()> {
    let vocab: BTreeSet<String> = vocabulary()?.into_iter().map(|t| t.id).collect();
    let mut failed = 0;
    for f in files {
        let res: Result<String> = async {
            let a: Annotation = serde_json::from_str(&std::fs::read_to_string(f)?)?;
            check(&a, &vocab)?;
            let tags: Vec<String> = a.tags.iter().map(|t| rid("tag", t)).collect();
            let out = q(
                db,
                &format!(
                    "RETURN (UPDATE {id} SET tagline = {tl}, blurb = {bl}, tags = [{tags}], annotated_at = time::now() RETURN VALUE name);",
                    id = rid("project", &a.name),
                    tl = serde_json::to_string(a.tagline.trim())?,
                    bl = serde_json::to_string(a.blurb.trim())?,
                    tags = tags.join(", "),
                ),
            )
            .await?;
            if out.as_array().is_none_or(|a| a.is_empty()) {
                bail!("no project named {}", a.name);
            }
            Ok(a.name)
        }
        .await;
        match res {
            Ok(name) => println!("annotated {name}"),
            Err(e) => {
                failed += 1;
                eprintln!("{}: {e:#}", f.display());
            }
        }
    }
    if failed > 0 {
        bail!("{failed} of {} annotations rejected", files.len());
    }
    Ok(())
}

async fn export(db: &Db) -> Result<()> {
    let root = root();
    let dump = root.join("data/showcase.surql");
    db::export_dump(db, &dump).await?;

    let owner = q(db, "RETURN meta:showcase.owner;").await?;
    let tags: Vec<model::Tag> = serde_json::from_value(
        q(
            db,
            "RETURN (SELECT record::id(id) AS id, label, description, ord FROM tag ORDER BY ord);",
        )
        .await?,
    )?;
    let rows = q(
        db,
        "RETURN (SELECT name, url, repo_url, description, language, stars, thumb, tagline, blurb,
                        <string> created_at AS created_at, <string> pushed_at AS pushed_at,
                        tags.map(|$t| record::id($t)) AS tags
                 FROM project WHERE listed ORDER BY created_at ASC);",
    )
    .await?;
    let mut projects: Vec<model::Project> = serde_json::from_value(rows)?;
    let public = root.join("crates/site/public");
    for p in &mut projects {
        if p.thumb.as_ref().is_some_and(|t| !public.join(t).exists()) {
            p.thumb = None;
        }
    }
    let json_path = root.join("crates/site/data/showcase.json");
    let mut showcase = model::Showcase {
        owner: owner.as_str().unwrap_or_default().to_owned(),
        generated: String::new(),
        tags,
        projects,
    };
    // Keep the old date when nothing else changed, so a no-op update leaves no diff.
    let previous: Option<model::Showcase> = std::fs::read_to_string(&json_path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok());
    showcase.generated = match previous {
        Some(p)
            if p.tags == showcase.tags
                && p.projects == showcase.projects
                && p.owner == showcase.owner =>
        {
            p.generated
        }
        _ => q(db, "RETURN <string> time::now();")
            .await?
            .as_str()
            .unwrap_or_default()
            .to_owned(),
    };
    std::fs::write(&json_path, serde_json::to_string_pretty(&showcase)? + "\n")?;
    let missing: Vec<&str> = showcase
        .projects
        .iter()
        .filter(|p| p.tagline.is_none() || p.thumb.is_none())
        .map(|p| p.name.as_str())
        .collect();
    println!(
        "Exported {} projects → {} and {}",
        showcase.projects.len(),
        dump.strip_prefix(&root).unwrap_or(&dump).display(),
        json_path
            .strip_prefix(&root)
            .unwrap_or(&json_path)
            .display()
    );
    if !missing.is_empty() {
        println!(
            "Incomplete (no words or no thumbnail): {}",
            missing.join(", ")
        );
    }
    Ok(())
}
