//! The showcase page: every project on GitHub Pages, grouped by the year it was created, with a
//! search bar and tag filters. The data is compiled in from data/showcase.json (`curator export`).
//! Filters live in the query string (`?q=bevy&tags=game,music&sort=oldest`), so views can be linked.

use std::collections::BTreeSet;

use leptos::ev;
use leptos::html;
use leptos::prelude::*;
use model::{Project, Showcase, Tag};

static DATA: &str = include_str!("../data/showcase.json");

fn main() {
    console_error_panic_hook::set_once();
    let data: Showcase = serde_json::from_str(DATA).expect("data/showcase.json");
    leptos::mount::mount_to_body(move || view! { <App data/> });
}

// ---------------------------------------------------------------------------------------------
// URL state

struct UrlState {
    q: String,
    tags: BTreeSet<String>,
    oldest: bool,
}

fn decode(s: &str) -> String {
    js_sys::decode_uri_component(&s.replace('+', " "))
        .map(String::from)
        .unwrap_or_else(|_| s.to_owned())
}

fn encode(s: &str) -> String {
    String::from(js_sys::encode_uri_component(s))
}

impl UrlState {
    fn read() -> Self {
        let search = window().location().search().unwrap_or_default();
        let mut st = UrlState {
            q: String::new(),
            tags: BTreeSet::new(),
            oldest: false,
        };
        for pair in search
            .trim_start_matches('?')
            .split('&')
            .filter(|p| !p.is_empty())
        {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            match k {
                "q" => st.q = decode(v),
                "tags" => {
                    st.tags = decode(v)
                        .split(',')
                        .filter(|t| !t.is_empty())
                        .map(str::to_owned)
                        .collect()
                }
                "sort" => st.oldest = v == "oldest",
                _ => {}
            }
        }
        st
    }

    fn write(&self) {
        let mut parts = vec![];
        if !self.q.trim().is_empty() {
            parts.push(format!("q={}", encode(self.q.trim())));
        }
        if !self.tags.is_empty() {
            parts.push(format!(
                "tags={}",
                self.tags.iter().cloned().collect::<Vec<_>>().join(",")
            ));
        }
        if self.oldest {
            parts.push("sort=oldest".into());
        }
        let loc = window().location();
        let path = loc.pathname().unwrap_or_default();
        let url = if parts.is_empty() {
            path
        } else {
            format!("{path}?{}", parts.join("&"))
        };
        let _ = window()
            .history()
            .and_then(|h| h.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(&url)));
    }
}

// ---------------------------------------------------------------------------------------------
// Filtering

fn haystack(p: &Project, tags: &[Tag]) -> String {
    let labels = p
        .tags
        .iter()
        .filter_map(|id| tags.iter().find(|t| &t.id == id))
        .map(|t| format!("{} {}", t.id, t.label));
    [
        p.name.clone(),
        p.tagline.clone().unwrap_or_default(),
        p.blurb.clone().unwrap_or_default(),
        p.description.clone().unwrap_or_default(),
        p.language.clone().unwrap_or_default(),
        p.created_at[..4].to_owned(),
    ]
    .into_iter()
    .chain(labels)
    .collect::<Vec<_>>()
    .join(" ")
    .to_lowercase()
}

fn matches_query(hay: &str, q: &str) -> bool {
    q.to_lowercase()
        .split_whitespace()
        .all(|tok| hay.contains(tok))
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// "2026-09-27T…" → "Sep 2026"
fn month_year(iso: &str) -> String {
    let month: usize = iso.get(5..7).and_then(|m| m.parse().ok()).unwrap_or(1);
    format!("{} {}", MONTHS[month.clamp(1, 12) - 1], &iso[..4])
}

// ---------------------------------------------------------------------------------------------
// Components

#[component]
fn App(data: Showcase) -> impl IntoView {
    let init = UrlState::read();
    let (query, set_query) = signal(init.q);
    let (selected, set_selected) = signal(init.tags);
    let (oldest, set_oldest) = signal(init.oldest);

    let tags = StoredValue::new(data.tags.clone());
    let projects = StoredValue::new(data.projects.clone());
    let hay = StoredValue::new(
        data.projects
            .iter()
            .map(|p| haystack(p, &data.tags))
            .collect::<Vec<_>>(),
    );
    let total = data.projects.len();
    let owner = data.owner.clone();
    let source_url = format!("https://github.com/{owner}/showcase");
    let first_year = data
        .projects
        .first()
        .map(|p| p.created_at[..4].to_owned())
        .unwrap_or_default();
    let last_year = data
        .projects
        .last()
        .map(|p| p.created_at[..4].to_owned())
        .unwrap_or_default();
    let generated = data.generated.get(..10).unwrap_or_default().to_owned();

    Effect::new(move |_| {
        UrlState {
            q: query.get(),
            tags: selected.get(),
            oldest: oldest.get(),
        }
        .write();
    });

    // Projects matching the search text, before the tag filter (the chips count these).
    let by_query = Memo::new(move |_| {
        let q = query.get();
        hay.with_value(|h| {
            (0..h.len())
                .filter(|&i| matches_query(&h[i], &q))
                .collect::<Vec<_>>()
        })
    });
    let visible = Memo::new(move |_| {
        let sel = selected.get();
        projects.with_value(|ps| {
            by_query
                .get()
                .into_iter()
                .filter(|&i| sel.iter().all(|t| ps[i].tags.contains(t)))
                .collect::<Vec<_>>()
        })
    });
    // (year, project indices) in display order.
    let groups = Memo::new(move |_| {
        let mut idx = visible.get();
        if !oldest.get() {
            idx.reverse();
        }
        let mut out: Vec<(String, Vec<usize>)> = vec![];
        projects.with_value(|ps| {
            for i in idx {
                let year = ps[i].created_at[..4].to_owned();
                match out.last_mut() {
                    Some((y, v)) if *y == year => v.push(i),
                    _ => out.push((year, vec![i])),
                }
            }
        });
        out
    });

    let toggle_tag = Callback::new(move |id: String| {
        set_selected.update(|s| {
            if !s.remove(&id) {
                s.insert(id);
            }
        });
    });

    // "/" focuses the search, Escape clears it.
    let search_ref = NodeRef::<html::Input>::new();
    let handle = window_event_listener(ev::keydown, move |e: web_sys::KeyboardEvent| {
        let typing = document()
            .active_element()
            .is_some_and(|el| matches!(el.tag_name().as_str(), "INPUT" | "TEXTAREA"));
        if e.key() == "/" && !typing {
            e.prevent_default();
            if let Some(input) = search_ref.get() {
                let _ = input.focus();
            }
        } else if e.key() == "Escape" && typing {
            set_query.set(String::new());
        }
    });
    on_cleanup(move || handle.remove());

    let filtering = move || !query.get().trim().is_empty() || !selected.get().is_empty();

    view! {
            <header class="masthead">
                <p class="eyebrow">
                    <a href=format!("https://github.com/{owner}") target="_blank" rel="noopener">{owner.clone()}</a>
                    " · GitHub Pages"
                </p>
                <h1>"Showcase"</h1>
                <p class="lede">
                    {total} " projects published on the web, " {first_year} "–" {last_year}
                    ". Games, music tools, visualizations and Rust experiments — most of them run right in your browser."
                </p>
            </header>

            <section class="controls" aria-label="Search and filter">
                <div class="searchrow">
                    <label class="search">
                        <svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="11" cy="11" r="7" /><path d="m20 20-3.5-3.5" /></svg>
                        <input
                            type="search"
                            placeholder="Search projects, tags, languages…"
                            aria-label="Search projects"
                            autocomplete="off"
                            spellcheck="false"
                            node_ref=search_ref
                            prop:value=move || query.get()
                            on:input=move |ev| set_query.set(event_target_value(&ev))
                        />
                        <kbd>"/"</kbd>
                    </label>
                    <div class="sort" role="group" aria-label="Order">
                        <button class:on=move || !oldest.get() on:click=move |_| set_oldest.set(false)>"Newest first"</button>
                        <button class:on=move || oldest.get() on:click=move |_| set_oldest.set(true)>"Oldest first"</button>
                    </div>
                </div>
                <div class="chips">
                    {move || tags.get_value().into_iter().map(|t| {
                        let id = t.id.clone();
                        let id2 = t.id.clone();
                        let id3 = t.id.clone();
                        let count = Memo::new(move |_| projects.with_value(|ps| by_query.get().iter().filter(|&&i| ps[i].tags.contains(&id3)).count()));
                        view! {
                            <button
                                class="chip"
                                class:on=move || selected.get().contains(&id)
                                class:zero=move || count.get() == 0
                                title=t.description.clone()
                                aria-pressed=move || selected.get().contains(&id2).to_string()
                                on:click=move |_| toggle_tag.run(t.id.clone())
                            >
                                {t.label.clone()} <span class="n">{count}</span>
                            </button>
                        }
                    }).collect_view()}
                    <Show when=filtering>
                        <button class="clear" on:click=move |_| { set_query.set(String::new()); set_selected.set(BTreeSet::new()); }>
                            "Clear filters"
                        </button>
                    </Show>
                </div>
                <p class="status" aria-live="polite">
                    {move || {
                        let n = visible.get().len();
                        if filtering() { format!("{n} of {total} projects") } else { format!("All {total} projects") }
                    }}
                </p>
            </section>

            <main>
                <Show
                    when=move || !visible.get().is_empty()
                    fallback=move || view! {
                        <p class="empty">"Nothing matches. Try fewer words or tags."</p>
                    }
                >
                    <For
                        each=move || groups.get()
                        key=|(year, idx)| (year.clone(), idx.clone())
                        children=move |(year, idx)| {
                            view! {
                                <section class="year">
                                    <h2>{year}</h2>
                                    <div class="grid">
                                        {idx.into_iter().map(|i| {
                                            let p = projects.with_value(|ps| ps[i].clone());
                                            view! { <Card p tags selected toggle_tag/> }
                                        }).collect_view()}
                                    </div>
                                </section>
                            }
                        }
                    />
                </Show>
            </main>

            <footer>
                <p>
                    "Built with Leptos from a SurrealDB catalogue · updated " {generated} " · "
    <a href=source_url target="_blank" rel="noopener">"source"</a> " · "
                    <a href=format!("https://{}.github.io/", data.owner) target="_blank" rel="noopener">"blog"</a> " · "
                    <a href=format!("https://{}.github.io/ledger/", data.owner) target="_blank" rel="noopener">"ledger"</a>
                </p>
            </footer>
        }
}

#[component]
fn Card(
    p: Project,
    tags: StoredValue<Vec<Tag>>,
    selected: ReadSignal<BTreeSet<String>>,
    toggle_tag: Callback<String>,
) -> impl IntoView {
    let initials: String = p
        .name
        .split(['-', '_', '.'])
        .filter_map(|w| w.chars().next())
        .take(2)
        .collect::<String>()
        .to_uppercase();
    let thumb = match p.thumb.clone() {
        Some(src) => view! {
            <img src=src alt="" loading="lazy" decoding="async" width="800" height="500" />
        }
        .into_any(),
        None => view! { <div class="placeholder" aria-hidden="true">{initials}</div> }.into_any(),
    };
    let tag_buttons = p
        .tags
        .iter()
        .map(|id| {
            let label = tags.with_value(|ts| {
                ts.iter()
                    .find(|t| &t.id == id)
                    .map(|t| t.label.clone())
                    .unwrap_or(id.clone())
            });
            let id = id.clone();
            let id2 = id.clone();
            view! {
                <button
                    class="tag"
                    class:on=move || selected.get().contains(&id)
                    title=format!("Filter by {label}")
                    on:click=move |_| toggle_tag.run(id2.clone())
                >
                    {label.clone()}
                </button>
            }
        })
        .collect_view();

    view! {
        <article class="card">
            <div class="thumb">{thumb}</div>
            <div class="body">
                <div class="meta">
                    <time datetime=p.created_at.clone()>{month_year(&p.created_at)}</time>
                    {p.language.clone().map(|l| view! { <span class="lang">{l}</span> })}
                </div>
                <h3>
                    <a class="open" href=p.url.clone() target="_blank" rel="noopener">
                        {p.name.clone()}
                        <span class="arrow" aria-hidden="true">"↗"</span>
                    </a>
                </h3>
                <p class="tagline">{p.tagline.clone().or(p.description.clone()).unwrap_or_default()}</p>
                {p.blurb.clone().map(|b| view! { <p class="blurb">{b}</p> })}
                <div class="foot">
                    <div class="tags">{tag_buttons}</div>
                    <a class="source" href=p.repo_url.clone() target="_blank" rel="noopener" title="Source on GitHub">
                        "source"
                    </a>
                </div>
            </div>
        </article>
    }
}
