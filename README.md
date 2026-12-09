# showcase

Everything I have published on GitHub Pages, on one page, in order of creation: a screenshot, a
tagline, a short blurb and tags per project, with a search bar and tag filters. Click a card to
open the project in a new tab.

**https://barafael.github.io/showcase/**

```
schema.surql            the SurrealDB schema (project, tag)
data/showcase.surql     the database, one record per line (committed; `curator import` restores it)
ignore.txt              repositories to leave out — edit freely
tags.toml               the tag vocabulary (broad categories) the agent picks from
shots.toml              per-project screenshot settings (wait time, URL suffix, viewport)
prompts/annotate.md     the instructions for the annotating agent
scripts/update.sh       the whole pipeline; scripts/annotate.sh is its agent step
crates/curator          CLI over the embedded SurrealKV store (./showcase.db, gitignored)
crates/site             the Leptos (client-side) page, built with Trunk
crates/model            the exported data types shared by both
```

## Updating

```sh
scripts/update.sh             # sync → screenshots → agent annotations → export
(cd crates/site && trunk serve --open)
scripts/update.sh --publish   # same, then commit + push; the Pages workflow deploys
```

Needs `gh` (logged in), `chromium`, ImageMagick (`magick`) and the Claude Code CLI (`claude`).
Every step only does what is missing, so re-running is cheap:

1. **`curator sync`** lists the owner's repositories with Pages enabled (`gh api`), skips forks and
   anything in `ignore.txt`, and upserts the GitHub facts (description, language, dates, Pages URL).
   Ignored or vanished projects stay in the database as `listed = false`, words and all.
2. **`curator shoot`** opens each project without a thumbnail, or pushed to since its last one, in
   headless Chromium (driven over CDP, with software WebGL so Bevy/WASM apps render), waits
   (`shots.toml`), and writes an 800×500 WebP to `crates/site/public/thumbs/`. It also saves the
   page's visible text for the agent. A hand-made image at `thumbs/manual/<name>.png` wins.
3. **`scripts/annotate.sh`** writes a brief per unannotated project (`curator context`: metadata,
   README, screenshot, page text) and runs `claude -p` over them in batches. The agent writes
   `{name, tagline, blurb, tags}` JSON; **`curator annotate`** checks lengths and the tag
   vocabulary and stores it.
4. **`curator export`** writes `data/showcase.surql` and `crates/site/data/showcase.json`, which the
   site compiles in.

Redo one project's words or picture: `scripts/annotate.sh --only aces`, `curator shoot --only aces`.
Edit a blurb by hand: change its line in `data/showcase.surql`, then `curator import && curator export`.
`curator status` shows what each project still lacks; `curator sql "SELECT VALUE name FROM project WHERE tag:game INSIDE tags"` queries the database directly.

Env knobs: `SHOWCASE_MODEL` (default `sonnet`), `SHOWCASE_BATCH`, `SHOWCASE_JOBS`,
`SHOWCASE_OWNER`, `SHOWCASE_CHROMIUM`.

## The page

Search matches name, tagline, blurb, description, language, tags and year; every word must match.
Tag chips combine with AND and show how many search results carry each tag. Press `/` to search,
`Esc` to clear. Filters live in the URL (`?q=bevy&tags=game&sort=oldest`), so a view can be linked.
