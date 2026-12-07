# Contributing to Memose

These rules apply to humans and AI agents alike. The git hooks in `.githooks/`
enforce the mechanical parts; run `scripts/setup-git.sh` once per clone to
enable them (see [docs/github-setup.md](docs/github-setup.md)).

## Branches

- `main` is always releasable. **Never push to `main` directly** — every change
  lands through a pull request.
- One branch per task, created from an up-to-date `origin/main`:

  ```bash
  git fetch origin
  git switch -c feat/pin-tabs origin/main
  ```

- Name: `<type>/<short-kebab-name>`, lowercase, e.g. `feat/pin-tabs`,
  `fix/sync-retry-502`, `chore/github-agent-setup`.
  Allowed types: `feat`, `fix`, `refactor`, `perf`, `test`, `docs`, `style`,
  `build`, `ci`, `chore`, `release`, `review`, `hotfix`.
- Keep branches short-lived. Rebase on `origin/main` when needed and push with
  `git push --force-with-lease` — only to your own branch, never plain `--force`.
- Release tags (`v*`) trigger the release workflow and are created by the owner
  only.

## Commit messages

[Conventional Commits](https://www.conventionalcommits.org/en/v1.0.0/):

```text
<type>(<optional scope>): <summary>

<optional body: what and why, wrapped at ~72 chars>

<optional footer: BREAKING CHANGE: ..., Refs: KAN-11>
```

- **type**: `feat` (user-visible feature), `fix` (bug fix), `refactor`, `perf`,
  `test`, `docs`, `style` (formatting only), `build`, `ci`, `chore`, `revert`.
- **scope** (optional, lowercase): the area touched, e.g. `editor`, `sync`,
  `ai`, `tauri`, `settings`, `deps`, `release`.
- **summary**: imperative mood ("add", not "added"), lowercase start, no
  trailing period, header ≤ 72 characters.
- Breaking change: `feat(sync)!: drop v0 API` plus a `BREAKING CHANGE:` footer.
- Reference the task id in the footer when there is one (`Refs: KAN-11`).
- One logical change per commit. Don't mix formatting with behaviour changes.

Examples from history: `feat(ai): enhance AI editing capabilities with selection support`,
`fix(styles): adjust line-height for heading elements in preview`,
`ci: add non-blocking npm and cargo dependency audit`.

## Pull requests

- Target `main`. Title follows the commit format (it becomes the squash commit):
  `feat(editor): add pinned tabs`.
- Fill in the PR template: what/why, how it was tested, risks.
- `npm run check` must pass locally; CI must be green before merge.
- Keep PRs focused; split unrelated changes into separate PRs.
- Prefer **squash merge**. The branch is deleted after merge.

## AI agents

See [AGENTS.md](AGENTS.md). In short: agents commit and push **as the
repository owner** using a token that can only write to `Loigor/memose`, follow
everything above, and never merge their own PRs.
