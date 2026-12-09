#!/usr/bin/env bash
# Rebuild the showcase data end to end. Safe to re-run: each step only does what is missing.
#
#   scripts/update.sh            sync → screenshots → agent annotations → export
#   scripts/update.sh --publish  … then commit the data and thumbnails and push (deploys Pages)
#
# Needs: gh (logged in), chromium, ImageMagick (magick), claude (Claude Code CLI).
set -euo pipefail
cd "$(dirname "$0")/.."

PUBLISH=false
[[ "${1:-}" == "--publish" ]] && PUBLISH=true

echo "==> Building curator"
cargo build --release -q -p curator
C=target/release/curator

echo "==> Sync from GitHub (ignore.txt applies)"
$C sync

echo "==> Screenshots (new projects and those pushed to since their last shot)"
$C shoot || echo "Some screenshots failed; see above. Continuing." >&2

echo "==> Agent annotations (projects without a tagline)"
scripts/annotate.sh

echo "==> Export"
$C export
$C status | tail -1

if $PUBLISH; then
  git add data/showcase.surql crates/site/data/showcase.json crates/site/public/thumbs ignore.txt tags.toml shots.toml
  if git diff --cached --quiet; then
    echo "Nothing changed."
  else
    git commit -m "Update showcase data ($(date +%F))"
    git push
  fi
else
  echo
  echo "Review with: (cd crates/site && trunk serve --open)   then: scripts/update.sh --publish"
fi
