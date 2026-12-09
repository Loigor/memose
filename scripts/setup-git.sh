#!/usr/bin/env bash
# One-time (idempotent) git setup for a Memose clone. Safe to re-run.
#
#   scripts/setup-git.sh --name "Your Name" --email you@example.com
#
# - enables the versioned hooks in .githooks/
# - pins origin to github.com/Loigor/memose
# - sets the commit identity (repo-local git config + Claude Code env, because
#   agent runners may force their own identity through GIT_CONFIG_* variables)
# - checks that the GitHub CLI uses a repo-scoped (fine-grained) token
set -euo pipefail

name=""
email=""
while [ $# -gt 0 ]; do
  case "$1" in
    --name) name="${2:-}"; shift 2 ;;
    --email) email="${2:-}"; shift 2 ;;
    -h | --help) sed -n '2,12p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

root="$(git rev-parse --show-toplevel)"
cd "$root"

echo "== git config (repo-local)"
git config core.hooksPath .githooks
git config push.autoSetupRemote true
git config fetch.prune true
git config remote.origin.url https://github.com/Loigor/memose.git
echo "   hooksPath=.githooks, push.autoSetupRemote=true, fetch.prune=true, origin=Loigor/memose"

if [ -n "$name" ] || [ -n "$email" ]; then
  if [ -z "$name" ] || [ -z "$email" ]; then
    echo "--name and --email must be given together" >&2
    exit 2
  fi
  git config user.name "$name"
  git config user.email "$email"
  git config memose.expectedEmail "$email"
  echo "   identity: $name <$email> (commit-msg hook rejects any other email)"

  # Claude Code agents: GIT_AUTHOR_*/GIT_COMMITTER_* beat any injected user.name/email.
  settings=".claude/settings.local.json"
  python3 - "$settings" "$name" "$email" <<'PY'
import json, os, sys
path, name, email = sys.argv[1:4]
data = {}
if os.path.exists(path):
    with open(path, encoding="utf-8") as f:
        data = json.load(f)
env = data.setdefault("env", {})
env.update({
    "GIT_AUTHOR_NAME": name,
    "GIT_AUTHOR_EMAIL": email,
    "GIT_COMMITTER_NAME": name,
    "GIT_COMMITTER_EMAIL": email,
})
os.makedirs(os.path.dirname(path), exist_ok=True)
with open(path, "w", encoding="utf-8") as f:
    json.dump(data, f, indent=2)
    f.write("\n")
PY
  echo "   wrote GIT_AUTHOR_*/GIT_COMMITTER_* to $settings (gitignored)"
fi

echo "== GitHub CLI"
if ! command -v gh >/dev/null 2>&1; then
  echo "   gh not installed - see docs/github-setup.md" >&2
  exit 0
fi
if ! token="$(gh auth token --hostname github.com 2>/dev/null)"; then
  echo "   WARN: gh is not authenticated - see docs/github-setup.md step 3" >&2
  exit 0
fi
case "$token" in
  github_pat_*) echo "   OK: fine-grained token" ;;
  ghp_* | gho_*) echo "   WARN: gh uses a classic/OAuth token that can push to ALL your repos." \
    "Replace it with a fine-grained token scoped to Loigor/memose (docs/github-setup.md step 2-3)." >&2 ;;
  *) echo "   WARN: unrecognised token type" >&2 ;;
esac
unset token
if push="$(gh api repos/Loigor/memose --jq .permissions.push 2>/dev/null)" && [ "$push" = "true" ]; then
  echo "   OK: Loigor/memose is reachable and the account has push access"
else
  echo "   WARN: Loigor/memose is not reachable with push access through this token" >&2
fi
