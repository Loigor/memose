# Agent instructions

Follow [CONTRIBUTING.md](CONTRIBUTING.md) for branches, commit messages and PRs.
Agent-specific rules:

## Git and GitHub

- Work on a `<type>/<short-kebab-name>` branch created from `origin/main`;
  never commit on or push to `main`/`master`, never push `v*` tags.
- Commit with Conventional Commits; add `Refs: <task id>` in the footer.
- Commit identity is the repository owner's (set by `scripts/setup-git.sh`).
  Do not override it with `--author`, `-c user.*` or `GIT_AUTHOR_*`.
- Push only to `origin` (`https://github.com/Loigor/memose.git`):
  `git push -u origin HEAD`. Never add other remotes or push elsewhere.
- Never use `--no-verify`, plain `--force`, or `MEMOSE_ALLOW_PROTECTED_PUSH`.
  `--force-with-lease` is allowed on your own branch only.
- Open PRs with `gh pr create --base main --fill` (or an explicit
  `--title`/`--body` that follows `.github/pull_request_template.md`).
  Do not merge PRs, approve them, or change repository settings.
- Never print, log, commit or copy GitHub tokens (`gh auth token`, `~/.config/gh`).

## Before opening a PR

- Run `npm run check` (or the relevant subset if the toolchain is missing, and
  say so in the PR body).
- Don't commit generated or local files (`test-results/`, `release/*/`,
  `.claude/settings.local.json`, `.env*`).
