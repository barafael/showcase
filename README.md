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
shots.toml              per-project browser settings (wait, URL suffix, viewport, WebGPU, ignored console messages)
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
   headless Chromium (driven over CDP, with software WebGL and WebGPU so Bevy/WASM apps render), waits
   (`shots.toml`), and writes an 800×500 WebP to `crates/site/public/thumbs/`. It also saves the
   page's visible text for the agent. A hand-made image at `thumbs/manual/<name>.png` wins. An error page (say, GitHub's 404 for a site
   that is not deployed yet) is never kept; the project waits for its next run.
   The showcase itself is not re-shot on every push (it would always be stale); it is refreshed
   every four weeks like everything else, and sync ignores its own push time so a commit here never
   counts as a change.
3. **`scripts/annotate.sh`** writes a brief per unannotated project (`curator context`: metadata,
   README, screenshot, page text) and runs `claude -p` over them in batches. The agent writes
   `{name, tagline, blurb, tags}` JSON; **`curator annotate`** checks lengths and the tag
   vocabulary and stores it.
4. **`curator export`** writes `data/showcase.surql` and `crates/site/data/showcase.json`, which the
   site compiles in.

Redo one project's words or picture: `scripts/annotate.sh --only aces`, `curator shoot --only aces`.

**Edit words in the database**, then export (the agent never overwrites existing words unless
asked with `--only`/`--all`):

```sh
curator sql "UPDATE project:aces SET tagline = 'Dogfights in your browser', tags = [tag:game, tag:graphics]"
curator sql "UPDATE project:\`chinese-checke.rs\` SET blurb = '…'"   # backticks for names with dots
curator export
```

## Weekly automation

`.github/workflows/weekly.yml` runs every Monday (and on demand from the Actions tab):

- **update** runs the pipeline above in Actions and proposes any change as a pull request
  (branch `auto/weekly-update`), so new projects arrive as a PR to read and merge. The agent step
  needs a repository secret, `CLAUDE_CODE_OAUTH_TOKEN` (from `claude setup-token`) or
  `ANTHROPIC_API_KEY`; without one, new projects come without words. It also needs, once,
  Settings → Actions → General → *Allow GitHub Actions to create and approve pull requests*;
  without it the branch is pushed but no PR opens. A week with no changes opens no PR.
- **health** runs `curator check --issues`: every listed site is opened in Chromium and checked
  for an HTTP error, uncaught exceptions, `console.error`, failed loads and a blank page; a failing
  site is tried twice before it counts. Each
  broken site gets one issue here, labelled `site-health`; it is updated when the errors change
  and closed when the site works again. Harmless known messages go in `ignore_console` in
  `shots.toml`. Locally, `curator check` writes the same report to `work/health.md`.

`curator status` shows what each project still lacks; `curator sql "SELECT VALUE name FROM project WHERE tag:game INSIDE tags"` queries the database directly.

Env knobs: `SHOWCASE_MODEL` (default `sonnet`), `SHOWCASE_BATCH`, `SHOWCASE_JOBS`,
`SHOWCASE_OWNER`, `SHOWCASE_CHROMIUM`.

## The page

Search matches name, tagline, blurb, description, language, tags and year; every word must match.
Tag chips combine with AND and show how many search results carry each tag. Press `/` to search,
`Esc` to clear. Filters live in the URL (`?q=bevy&tags=game&sort=oldest`), so a view can be linked.
