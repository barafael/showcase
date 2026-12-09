#!/usr/bin/env bash
# Agent step: let Claude Code write taglines, blurbs and tags for projects that have none.
#
#   scripts/annotate.sh                 # every listed project without a tagline
#   scripts/annotate.sh --only aces     # (re)write these
#   scripts/annotate.sh --all           # rewrite everything
#
# Briefs go to work/annotate/, the agent writes work/annotate/out/<name>.json, and
# `curator annotate` validates them (lengths, tag vocabulary) and stores them in the database.
# In GitHub Actions the CLI authenticates with the ANTHROPIC_API_KEY or CLAUDE_CODE_OAUTH_TOKEN
# secret; without either, the step is skipped and the projects stay without words.
# Env: SHOWCASE_MODEL (default sonnet), SHOWCASE_BATCH (projects per agent, default 8),
#      SHOWCASE_JOBS (agents in parallel, default 4).
set -euo pipefail
cd "$(dirname "$0")/.."

CURATOR=${CURATOR:-target/release/curator}
WORK=work/annotate
MODEL=${SHOWCASE_MODEL:-sonnet}
BATCH=${SHOWCASE_BATCH:-8}
JOBS=${SHOWCASE_JOBS:-4}

rm -rf "$WORK"
"$CURATOR" context "$WORK" "$@"
mapfile -t NAMES < "$WORK/pending.txt"
if [[ ${#NAMES[@]} -eq 0 ]]; then
  echo "Nothing to annotate."
  exit 0
fi

if [[ -n "${CI:-}" && -z "${ANTHROPIC_API_KEY:-}${CLAUDE_CODE_OAUTH_TOKEN:-}" ]]; then
  echo "::warning::No ANTHROPIC_API_KEY or CLAUDE_CODE_OAUTH_TOKEN secret: ${#NAMES[@]} projects left without words (${NAMES[*]})."
  exit 0
fi
command -v claude >/dev/null || { echo "claude (Claude Code CLI) is not on PATH" >&2; exit 1; }

run_batch() {
  local names="$1" list prompt
  list=$(tr ' ' '\n' <<<"$names" | sed 's/^/- /')
  prompt=$(NAMES="$list" python3 -c 'import os,sys; print(sys.stdin.read().replace("{{NAMES}}", os.environ["NAMES"]))' < prompts/annotate.md)
  (cd "$WORK" && claude -p "$prompt" --model "$MODEL" \
      --permission-mode acceptEdits --allowedTools "Read" "Write" "Glob" \
      --output-format text > "out/.log-$(echo "$names" | cut -d' ' -f1).txt" 2>&1) \
    || echo "agent batch failed: $names (see $WORK/out/.log-*)" >&2
}
export -f run_batch
export WORK MODEL

echo "Annotating ${#NAMES[@]} projects with $MODEL ($BATCH per agent, $JOBS at a time) …"
printf '%s\n' "${NAMES[@]}" | xargs -n "$BATCH" echo | xargs -P "$JOBS" -I{} bash -c 'run_batch "$@"' _ {}

shopt -s nullglob
OUT=("$WORK"/out/*.json)
if [[ ${#OUT[@]} -eq 0 ]]; then
  echo "The agent wrote no annotations." >&2
  exit 1
fi
"$CURATOR" annotate "${OUT[@]}"
