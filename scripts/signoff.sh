#!/usr/bin/env bash
# Local CI Sign-Off: run the exact GitHub Actions Check tier locally and
# stamp a `local-signoff` GitHub commit status for the verified HEAD SHA.
#
# Inspired by basecamp/gh-signoff. CI (.github/workflows/ci.yml) remains
# the authoritative safety net; this script gives fast local verification
# and records the result on the exact pushed commit.
#
# Run from anywhere inside the repository, inside the dev shell:
#
#   ./scripts/signoff.sh              # run all checks and post GitHub status
#   ./scripts/signoff.sh --no-post    # run all checks locally without posting
#   ./scripts/signoff.sh --status     # check if current HEAD is signed off
set -euo pipefail

CONTEXT="local-signoff"

NO_POST=0
STATUS_ONLY=0
REPO_OVERRIDE=""
SHA_OVERRIDE=""
SQLX_TMPDIR=""

usage() {
  cat <<'EOF'
Usage: scripts/signoff.sh [OPTIONS]

Run the exact CI Check tier locally and post a GitHub commit status
("local-signoff") for the verified HEAD commit SHA.

Steps executed:
  1. cargo fmt --all -- --check
  2. cargo clippy --workspace --all-targets -- -D warnings
     (+ heiko-ui-rune/heiko-ui-state, no-default-features phone plugins,
        and cargo check --locked -p heiko-ui-state)
  3. cargo deny check
  4. cargo nextest run --cargo-profile ci-tests --workspace --no-fail-fast --profile ci
  5. sqlx offline metadata check (crates/heiko-store-sqlite)

Options:
  --no-post, --dry-run   Run all checks locally without posting to GitHub
  --status               Check whether HEAD (or --sha) is already signed off on GitHub
  --repo OWNER/REPO      Override the GitHub repository slug (default: from origin)
  --sha SHA              Commit SHA to inspect with --status
  -h, --help             Show this help message and exit

Examples:
  ./scripts/signoff.sh
  ./scripts/signoff.sh --no-post
  ./scripts/signoff.sh --status
  ./scripts/signoff.sh --status --sha 25a19de2043895a12f97c247bf0cbdd02527f615
EOF
}

cleanup() {
  if [[ -n "$SQLX_TMPDIR" && -d "$SQLX_TMPDIR" ]]; then
    rm -rf "$SQLX_TMPDIR"
  fi
}
trap cleanup EXIT

die() {
  printf 'error: %s\n' "$*" >&2
  exit 1
}

warn() {
  printf 'warning: %s\n' "$*" >&2
}

while (($# > 0)); do
  case "$1" in
    --no-post|--dry-run)
      NO_POST=1
      shift
      ;;
    --status)
      STATUS_ONLY=1
      shift
      ;;
    --repo)
      (($# >= 2)) || die "--repo requires an OWNER/REPO argument"
      REPO_OVERRIDE="$2"
      shift 2
      ;;
    --sha)
      (($# >= 2)) || die "--sha requires a commit SHA argument"
      SHA_OVERRIDE="$2"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      die "unknown option: $1 (try --help)"
      ;;
  esac
done

REPO_ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd "$REPO_ROOT"

is_jj_repo() {
  [[ -d "$REPO_ROOT/.jj" ]] && command -v jj >/dev/null 2>&1
}

# Sets WORKTREE_STATE ("clean" or "dirty") and HEAD_SHA (40-char git SHA).
inspect_vcs() {
  WORKTREE_STATE="dirty"
  HEAD_SHA=""

  if is_jj_repo; then
    local wc_info parent_lines parent_info parent_conflict
    # Intentionally allow jj to snapshot so unsaved edits on disk are detected.
    wc_info=$(jj --no-pager --color=never log --no-graph -r '@' \
      -T 'if(empty, "clean", "dirty") ++ " " ++ if(conflict, "conflict", "ok") ++ "\n"')
    if [[ "$wc_info" == "clean ok" ]]; then
      WORKTREE_STATE="clean"
    else
      WORKTREE_STATE="dirty"
    fi

    parent_lines=$(jj --no-pager --color=never log --no-graph -r '@-' \
      -T 'commit_id ++ " " ++ if(conflict, "conflict", "ok") ++ "\n"')
    if [[ $(printf '%s\n' "$parent_lines" | wc -l) -eq 1 ]]; then
      parent_info="$parent_lines"
      HEAD_SHA="${parent_info%% *}"
      parent_conflict="${parent_info#* }"
      if [[ "$parent_conflict" != "ok" ]]; then
        WORKTREE_STATE="dirty"
      fi
    else
      # Merge working copy parent: refuse to guess a single SHA.
      WORKTREE_STATE="dirty"
    fi
  elif command -v git >/dev/null 2>&1 && git -C "$REPO_ROOT" rev-parse --git-dir >/dev/null 2>&1; then
    if [[ -z "$(git -C "$REPO_ROOT" status --porcelain)" ]]; then
      WORKTREE_STATE="clean"
    else
      WORKTREE_STATE="dirty"
    fi
    HEAD_SHA=$(git -C "$REPO_ROOT" rev-parse HEAD)
  else
    die "neither jj nor git repository found at $REPO_ROOT"
  fi
}

parse_github_slug() {
  local url="$1"
  local slug=""
  case "$url" in
    git@github.com:*)
      slug="${url#git@github.com:}"
      ;;
    https://github.com/*)
      slug="${url#https://github.com/}"
      ;;
    http://github.com/*)
      slug="${url#http://github.com/}"
      ;;
    ssh://git@github.com/*)
      slug="${url#ssh://git@github.com/}"
      ;;
    *)
      return 1
      ;;
  esac
  slug="${slug%.git}"
  slug="${slug%/}"
  if [[ "$slug" == */* ]]; then
    printf '%s\n' "$slug"
    return 0
  fi
  return 1
}

detect_github_repo() {
  if [[ -n "$REPO_OVERRIDE" ]]; then
    printf '%s\n' "$REPO_OVERRIDE"
    return 0
  fi

  local remote_url=""
  if is_jj_repo; then
    remote_url=$(jj --no-pager --color=never git remote list 2>/dev/null \
      | awk '$1 == "origin" { print $2; exit }')
  fi
  if [[ -z "$remote_url" ]] && command -v git >/dev/null 2>&1; then
    remote_url=$(git -C "$REPO_ROOT" remote get-url origin 2>/dev/null || true)
  fi
  if [[ -n "$remote_url" ]]; then
    if parse_github_slug "$remote_url"; then
      return 0
    fi
  fi

  if command -v gh >/dev/null 2>&1; then
    gh repo view --json nameWithOwner --jq .nameWithOwner 2>/dev/null && return 0
  fi

  return 1
}

check_status_on_github() {
  command -v gh >/dev/null 2>&1 || die "gh CLI is required for --status"
  gh auth status >/dev/null 2>&1 || die "gh is not authenticated (run: gh auth login)"

  local repo sha
  repo=$(detect_github_repo) || die "could not determine GitHub repository (pass --repo OWNER/REPO)"

  if [[ -n "$SHA_OVERRIDE" ]]; then
    sha="$SHA_OVERRIDE"
  else
    inspect_vcs
    [[ -n "$HEAD_SHA" ]] || die "could not determine HEAD commit SHA"
    sha="$HEAD_SHA"
    if [[ "$WORKTREE_STATE" != "clean" ]]; then
      warn "working tree has uncommitted changes; checking parent commit ${sha:0:12}"
    fi
  fi

  local result state description updated_at
  if ! result=$(gh api "repos/${repo}/commits/${sha}/status" \
    --jq "[.statuses[] | select(.context == \"${CONTEXT}\")][0] | if . == null then \"\" else \"\(.state)\t\(.description)\t\(.updated_at)\" end" 2>&1); then
    die "failed to query GitHub status for ${repo}@${sha:0:12}: ${result}"
  fi

  if [[ -z "$result" ]]; then
    printf 'not signed off: %s@%s has no "%s" status\n' "$repo" "${sha:0:12}" "$CONTEXT"
    return 1
  fi

  IFS=$'\t' read -r state description updated_at <<<"$result"
  printf '%s: %s@%s (%s) — %s [%s]\n' \
    "$CONTEXT" "$repo" "${sha:0:12}" "$state" "$description" "$updated_at"
  [[ "$state" == "success" ]]
}

if ((STATUS_ONLY)); then
  check_status_on_github
  exit $?
fi

require_tools() {
  local missing=()
  local tool
  for tool in cargo sqlx cargo-nextest cargo-deny; do
    if ! command -v "$tool" >/dev/null 2>&1; then
      missing+=("$tool")
    fi
  done
  if ((${#missing[@]} > 0)); then
    die "missing required tools: ${missing[*]} (run inside 'nix develop')"
  fi
}

require_tools
inspect_vcs

INITIAL_SHA="$HEAD_SHA"
if ((!NO_POST)); then
  if [[ "$WORKTREE_STATE" != "clean" ]]; then
    die "working tree is dirty or conflicted; commit your changes first or pass --no-post"
  fi
  if [[ -z "$INITIAL_SHA" ]]; then
    die "could not resolve a single HEAD commit SHA; pass --no-post for local-only checks"
  fi
fi

# Match .github/workflows/ci.yml environment defaults.
export CARGO_TERM_COLOR="${CARGO_TERM_COLOR:-always}"
export CARGO_INCREMENTAL="${CARGO_INCREMENTAL:-0}"
export CARGO_PROFILE_DEV_DEBUG="${CARGO_PROFILE_DEV_DEBUG:-0}"

STEP_NAMES=()
STEP_DURATIONS=()
TOTAL_START=$SECONDS

run_step() {
  local index="$1"
  local total="$2"
  local name="$3"
  shift 3

  printf '\n==> [%s/%s] %s\n' "$index" "$total" "$name"
  local step_start=$SECONDS
  "$@"
  local elapsed=$((SECONDS - step_start))
  STEP_NAMES+=("$name")
  STEP_DURATIONS+=("$elapsed")
  printf '<== [%s/%s] %s passed in %ds\n' "$index" "$total" "$name" "$elapsed"
}

step_fmt() {
  cargo fmt --all -- --check
}

step_clippy() {
  cargo clippy --workspace --all-targets -- -D warnings
  cargo clippy -p heiko-ui-rune -p heiko-ui-state --all-targets -- -D warnings
  local plugin
  for plugin in heiko-agents heiko-chatgpt heiko-decide heiko-direnv heiko-mcp heiko-phones heiko-vcs; do
    cargo clippy -p "$plugin" --no-default-features --lib -- -D warnings
  done
  cargo check --locked -p heiko-ui-state
}

step_deny() {
  cargo deny check
}

step_nextest() {
  cargo nextest run \
    --cargo-profile ci-tests \
    --workspace \
    --no-fail-fast \
    --profile ci
}

step_sqlx() {
  SQLX_TMPDIR=$(mktemp -d "${TMPDIR:-/tmp}/heiko-signoff-sqlx.XXXXXX")
  (
    cd "$REPO_ROOT/crates/heiko-store-sqlite"
    export DATABASE_URL="sqlite://${SQLX_TMPDIR}/heiko-store-ci.db"
    sqlx database setup
    cargo sqlx prepare --check -- -p heiko-store-sqlite
  )
}

run_step 1 5 "Format (cargo fmt)" step_fmt
run_step 2 5 "Clippy (workspace + phone plugins + ui-state)" step_clippy
run_step 3 5 "Dependencies (cargo deny)" step_deny
run_step 4 5 "Fast tests (cargo nextest ci-tests)" step_nextest
run_step 5 5 "sqlx offline metadata (heiko-store-sqlite)" step_sqlx

TOTAL_ELAPSED=$((SECONDS - TOTAL_START))

printf '\n==> Local CI summary (%ds total)\n' "$TOTAL_ELAPSED"
for i in "${!STEP_NAMES[@]}"; do
  printf '  [ok] %-46s %4ds\n' "${STEP_NAMES[$i]}" "${STEP_DURATIONS[$i]}"
done

if ((NO_POST)); then
  printf '\nSkipping GitHub status post (--no-post).\n'
  exit 0
fi

# Re-verify the working tree stayed clean and HEAD did not move during the run.
inspect_vcs
if [[ "$WORKTREE_STATE" != "clean" || "$HEAD_SHA" != "$INITIAL_SHA" ]]; then
  die "working tree changed during sign-off (expected clean ${INITIAL_SHA:0:12}); refusing to post GitHub status"
fi

if ! command -v gh >/dev/null 2>&1; then
  warn "gh CLI not found; skipping GitHub commit status post"
  exit 0
fi

if ! gh auth status >/dev/null 2>&1; then
  warn "gh is not authenticated; skipping GitHub commit status post (run: gh auth login)"
  exit 0
fi

GITHUB_REPO=$(detect_github_repo) || {
  warn "could not determine GitHub repository; skipping status post (pass --repo OWNER/REPO)"
  exit 0
}

HOST_NAME=$(hostname -s 2>/dev/null || hostname 2>/dev/null || printf 'local')
DESCRIPTION="Verified locally in ${TOTAL_ELAPSED}s on ${HOST_NAME}"

if api_err=$(gh api "repos/${GITHUB_REPO}/statuses/${HEAD_SHA}" \
  -f state=success \
  -f context="$CONTEXT" \
  -f description="$DESCRIPTION" 2>&1 >/dev/null); then
  printf '\nSigned off %s@%s (%s): %s\n' \
    "$GITHUB_REPO" "${HEAD_SHA:0:12}" "$CONTEXT" "$DESCRIPTION"
else
  if [[ "$api_err" == *"No commit found for SHA"* || "$api_err" == *"422"* ]]; then
    die "commit ${HEAD_SHA:0:12} is not pushed to ${GITHUB_REPO} yet; push it first and re-run"
  fi
  die "failed to post GitHub status to ${GITHUB_REPO}@${HEAD_SHA:0:12}: ${api_err}"
fi
