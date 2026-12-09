//! The shape of `crates/site/data/showcase.json`: written by `curator export`, read by the site.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Showcase {
    pub owner: String,
    /// RFC 3339 timestamp of the export.
    pub generated: String,
    pub tags: Vec<Tag>,
    /// Oldest first.
    pub projects: Vec<Project>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tag {
    pub id: String,
    pub label: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    /// Repository name, also the record key.
    pub name: String,
    /// The GitHub Pages URL.
    pub url: String,
    pub repo_url: String,
    pub description: Option<String>,
    pub language: Option<String>,
    pub stars: u32,
    /// RFC 3339; the repository's creation date orders the showcase.
    pub created_at: String,
    pub pushed_at: String,
    pub tagline: Option<String>,
    pub blurb: Option<String>,
    /// Tag ids, see [`Showcase::tags`].
    pub tags: Vec<String>,
    /// Path of the thumbnail relative to the site root, e.g. `thumbs/aces.webp`.
    pub thumb: Option<String>,
}
