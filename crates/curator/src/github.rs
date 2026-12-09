//! The GitHub side, through the `gh` CLI (so its login is the only credential).

use anyhow::{Context, Result, bail};
use futures::{StreamExt, stream};
use serde::Deserialize;
use tokio::process::Command;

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

pub async fn login() -> Result<String> {
    Ok(gh(&["api", "user", "--jq", ".login"])
        .await?
        .trim()
        .to_owned())
}

#[derive(Debug, Deserialize)]
pub struct Repo {
    pub name: String,
    pub description: Option<String>,
    pub html_url: String,
    pub language: Option<String>,
    #[serde(default)]
    pub topics: Vec<String>,
    pub stargazers_count: u32,
    pub created_at: String,
    pub pushed_at: String,
    #[serde(skip)]
    pub pages_url: String,
}

/// The owner's own repositories (no forks) that have GitHub Pages, with their Pages URL.
pub async fn pages_repos(owner: &str) -> Result<Vec<Repo>> {
    let lines = gh(&[
        "api",
        "--paginate",
        &format!("users/{owner}/repos?per_page=100&type=owner"),
        "--jq",
        ".[] | select(.has_pages and (.fork | not))",
    ])
    .await?;
    let mut repos = lines
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(serde_json::from_str::<Repo>)
        .collect::<Result<Vec<_>, _>>()?;
    let urls: Vec<Result<String>> = stream::iter(repos.iter().map(|r| {
        let path = format!("repos/{owner}/{}/pages", r.name);
        async move {
            Ok(gh(&["api", &path, "--jq", ".html_url"])
                .await?
                .trim()
                .to_owned())
        }
    }))
    .buffered(8)
    .collect()
    .await;
    for (r, url) in repos.iter_mut().zip(urls) {
        r.pages_url = url.with_context(|| format!("Pages URL of {}", r.name))?;
    }
    Ok(repos)
}

/// Raw README text per repository (None when there is none).
pub async fn readmes(owner: &str, names: &[String]) -> Vec<Option<String>> {
    stream::iter(names.iter().map(|n| {
        let path = format!("repos/{owner}/{n}/readme");
        async move {
            gh(&["api", &path, "-H", "Accept: application/vnd.github.raw"])
                .await
                .ok()
        }
    }))
    .buffered(8)
    .collect()
    .await
}
