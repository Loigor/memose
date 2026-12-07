# GitHub setup for agents

Goal: agents (Kandev / Claude Code) create branches, commit, push and open PRs
**as the repository owner**, and the credentials can write **only** to
`Loigor/memose`.

Layers of protection:

| Layer | What it enforces | Bypassable by an agent? |
| --- | --- | --- |
| Fine-grained token scoped to `Loigor/memose` | No write access to any other repo | No |
| GitHub ruleset on `main` | No direct push, force-push or delete; PR required | No |
| `.githooks/pre-push` | Only `github.com/Loigor/memose`; no `main`/`master`/`v*` tags; branch naming | Yes (`--no-verify`); it's a guardrail |
| `.githooks/commit-msg` | Conventional Commits; owner's commit email | Yes (`--no-verify`); it's a guardrail |
| `AGENTS.md` | Workflow rules (no self-merge, no tags, ...) | Instructions only |

The commands below are run on the machine and as the OS user that runs the
agents (for Kandev, the `kandev` user, `HOME=/data/home`).

## 1. Protect `main` (once, with your current admin login)

Do this **before** switching to the fine-grained token; that token has no
Administration permission. Rulesets apply to your account too (no bypass), since
agents push as you: from now on you also merge through PRs.

```bash
gh api -X POST repos/Loigor/memose/rulesets --input - <<'JSON'
{
  "name": "protect-main",
  "target": "branch",
  "enforcement": "active",
  "bypass_actors": [],
  "conditions": { "ref_name": { "include": ["~DEFAULT_BRANCH"], "exclude": [] } },
  "rules": [
    { "type": "deletion" },
    { "type": "non_fast_forward" },
    {
      "type": "pull_request",
      "parameters": {
        "required_approving_review_count": 0,
        "dismiss_stale_reviews_on_push": false,
        "require_code_owner_review": false,
        "require_last_push_approval": false,
        "required_review_thread_resolution": false
      }
    }
  ]
}
JSON

# Squash-merge only, delete merged branches
gh repo edit Loigor/memose --delete-branch-on-merge \
  --enable-squash-merge --enable-merge-commit=false --enable-rebase-merge=false
```

Optional: require CI by adding a `required_status_checks` rule for the
`Check (ubuntu-22.04)`, `Check (macos-latest)` and `Check (windows-latest)` jobs.

## 2. Create a fine-grained personal access token

<https://github.com/settings/personal-access-tokens/new>

- **Token name**: `memose-agents`
- **Resource owner**: `Loigor`
- **Expiration**: 90 days (set a reminder to rotate)
- **Repository access**: _Only select repositories_ → `Loigor/memose`
- **Repository permissions**:
  - Contents: **Read and write** (push branches)
  - Pull requests: **Read and write** (`gh pr create/view/edit`)
  - Workflows: **Read and write** (only needed if agents may edit
    `.github/workflows/*`; leave it out to keep CI changes human-only)
  - Actions: Read-only, Commit statuses: Read-only (`gh pr checks`, `gh run view`)
  - Metadata: Read-only (mandatory)
- Everything else: **No access**. No account permissions.

## 3. Log the GitHub CLI in with that token

```bash
# Remove the current classic token (it can push to ALL your repositories)
gh auth logout --hostname github.com --user Loigor

# Paste the github_pat_... token, then press Enter and Ctrl-D
# (reading from stdin keeps it out of shell history)
gh auth login --hostname github.com --git-protocol https --with-token

# Make git use gh for github.com HTTPS credentials (already set on Kandev; harmless to re-run)
gh auth setup-git

gh auth status
```

Then revoke the old classic token at <https://github.com/settings/tokens> unless
something else still uses it.

## 4. Configure the clone (once per clone)

From the repository root of the clone the agents use:

```bash
scripts/setup-git.sh --name "Taaniel Teiss" --email loigor@gmail.com
```

This sets `core.hooksPath=.githooks`, pins `origin`, sets your commit identity
(repo-local `user.*` + `memose.expectedEmail`), and writes
`GIT_AUTHOR_*`/`GIT_COMMITTER_*` to `.claude/settings.local.json` (gitignored).
The env vars are needed because Kandev injects its own identity
(`user.name=Kandev`) through `GIT_CONFIG_*` variables, which override repo
config. Restart running agent sessions after this so they pick up the env.

The script ends with a token check; expect `OK: fine-grained token`.

## 5. Verify

```bash
# Can push to memose (dry run, no ref is created)
git push --dry-run origin HEAD:refs/heads/chore/auth-smoke-test

# Cannot push anywhere else: expect 403 "Permission ... denied" / "Write access to repository not granted".
# --no-verify skips the local hook so this tests the token itself.
git push --dry-run --no-verify https://github.com/Loigor/<another-repo>.git HEAD:refs/heads/x

# Local guardrails
git push --dry-run origin HEAD:main            # rejected by pre-push hook
git commit --allow-empty -m "bad message"      # rejected by commit-msg hook
```

## Residual risks

- The token's _Contents: write_ also allows creating tags and merging PRs.
  `v*` tags trigger a release. The hook and `AGENTS.md` forbid both, but only a
  ruleset could block them technically. A ruleset with no bypass would also block
  you, because agents act as your account.
- Agents can skip hooks with `--no-verify`. The token scope and the `main`
  ruleset are the hard limits.
- If Kandev's agent profile can set the git identity (instead of `Kandev`), set
  it there too. That is the cleanest fix but hasn't been verified.
