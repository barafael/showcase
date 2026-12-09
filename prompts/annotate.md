You are writing the catalogue entries for a showcase page that lists one developer's projects
published on GitHub Pages. Each card shows a screenshot, the repository name, a tagline, a short
blurb and 1–3 tags. Visitors click the card to open the live site.

The briefs are in this directory: one `<name>.md` per project (GitHub metadata and README), and
`tags.md`, the tag vocabulary. A brief may link a screenshot of the live site (look at it with
the Read tool) and include the site's visible text. Write your entries for exactly these projects:

{{NAMES}}

For each project, read `<name>.md` and write `out/<name>.json`:

    {"name": "<name>", "tagline": "…", "blurb": "…", "tags": ["…"]}

- `name`: exactly as given (case and punctuation).
- `tagline`: what it is, in at most 70 characters. A noun phrase or short sentence, no trailing
  period. Concrete over clever: "A theremin you play with your hands in front of a webcam".
- `blurb`: one or two sentences, 80–260 characters, saying what a visitor can do on the live site
  and what is interesting about how it is built (e.g. Rust + WASM, Bevy, Leptos, SurrealDB) when the
  README says so. Plain, factual, no hype words ("blazingly", "powerful", "seamless"), no emoji.
- `tags`: 1–3 ids from `tags.md`, most fitting first. Only ids from that list.

Use only what the brief and the screenshot show; do not invent features. If the README is missing
or thin, describe what the screenshot and page text show, and keep the entry modest. Never write
about the brief itself: no "the README is empty", "little detail is available", "the author". If a project looks like a test or
placeholder, say so plainly in the tagline ("Test page for GitHub Pages deployment").
Write in English even when the project is in another language. Write the JSON files and nothing else.
