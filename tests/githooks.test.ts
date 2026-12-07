import { strict as assert } from "node:assert";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { after, before, describe, it } from "node:test";

const hooksDir = resolve(import.meta.dirname, "..", ".githooks");
const skip = process.platform === "win32" ? "bash hooks are exercised on POSIX runners" : false;
const ORIGIN = "https://github.com/Loigor/memose.git";
const ZERO = "0".repeat(40);
const SHA = "1".repeat(40);

let repo = "";

// Hermetic env: agent runners inject GIT_CONFIG_* / GIT_AUTHOR_* that would override the temp repo's config.
const baseEnv = Object.fromEntries(
  Object.entries(process.env).filter(([k]) => !/^GIT_(CONFIG_|AUTHOR_|COMMITTER_)/.test(k)),
);

function git(...args: string[]) {
  const r = spawnSync("git", args, { cwd: repo, encoding: "utf8", env: baseEnv });
  assert.equal(r.status, 0, r.stderr);
  return r.stdout.trim();
}

function commitMsg(message: string, env: Record<string, string> = {}) {
  const file = join(repo, "MSG");
  writeFileSync(file, message);
  return spawnSync("bash", [join(hooksDir, "commit-msg"), file], {
    cwd: repo,
    encoding: "utf8",
    env: { ...baseEnv, ...env },
  });
}

function prePush(url: string, remoteRef: string, opts: { localSha?: string; env?: Record<string, string> } = {}) {
  const input = `refs/heads/x ${opts.localSha ?? SHA} ${remoteRef} ${ZERO}\n`;
  return spawnSync("bash", [join(hooksDir, "pre-push"), "origin", url], {
    cwd: repo,
    input,
    encoding: "utf8",
    env: { ...baseEnv, MEMOSE_ALLOW_PROTECTED_PUSH: "", ...opts.env },
  });
}

describe("git hooks", { skip }, () => {
  before(() => {
    repo = mkdtempSync(join(tmpdir(), "memose-hooks-"));
    git("init", "-q");
    git("config", "user.name", "Owner");
    git("config", "user.email", "owner@example.com");
  });
  after(() => rmSync(repo, { recursive: true, force: true }));

  describe("commit-msg", () => {
    for (const ok of [
      "feat(editor): add pinned tabs",
      "fix: handle empty memo",
      "refactor(src-tauri/notes)!: split db module",
      "chore(deps): bump vite\n\nLonger body.\n",
      "# comment line\nci: add audit job",
      "Merge branch 'main' into feat/x",
      "fixup! feat: thing",
    ]) {
      it(`accepts ${JSON.stringify(ok.split("\n").find((l) => !l.startsWith("#")))}`, () => {
        const r = commitMsg(ok);
        assert.equal(r.status, 0, r.stderr);
      });
    }

    for (const bad of [
      "Add pinned tabs",
      "feature: add tabs",
      "feat(Editor): add tabs",
      "feat:add tabs",
      "feat: add tabs.",
      `feat: ${"x".repeat(80)}`,
      "",
    ]) {
      it(`rejects ${JSON.stringify(bad.slice(0, 30))}`, () => {
        assert.equal(commitMsg(bad).status, 1);
      });
    }

    it("enforces memose.expectedEmail for author and committer", () => {
      git("config", "memose.expectedEmail", "owner@example.com");
      try {
        assert.equal(commitMsg("feat: ok").status, 0);
        const bot = { GIT_AUTHOR_EMAIL: "bot@example.com" };
        const r = commitMsg("feat: ok", bot);
        assert.equal(r.status, 1);
        assert.match(r.stderr, /author email is <bot@example.com>/);
        assert.equal(commitMsg("feat: ok", { GIT_COMMITTER_EMAIL: "bot@example.com" }).status, 1);
      } finally {
        git("config", "--unset", "memose.expectedEmail");
      }
    });
  });

  describe("pre-push", () => {
    for (const url of [ORIGIN, "https://github.com/loigor/memose", "git@github.com:Loigor/memose.git"]) {
      it(`allows feature branch to ${url}`, () => {
        const r = prePush(url, "refs/heads/feat/pin-tabs");
        assert.equal(r.status, 0, r.stderr);
      });
    }

    for (const url of [
      "https://github.com/Loigor/other.git",
      "https://github.com/someone/memose.git",
      "https://github.com/Loigor/memose-fork.git",
      "http://10.42.0.10:333/Loigor/memose.git",
    ]) {
      it(`blocks other remote ${url}`, () => {
        const r = prePush(url, "refs/heads/feat/pin-tabs");
        assert.equal(r.status, 1);
        assert.match(r.stderr, /only github.com\/Loigor\/memose/);
      });
    }

    for (const ref of ["refs/heads/main", "refs/heads/master", "refs/tags/v1.2.0"]) {
      it(`blocks protected ref ${ref} unless the owner opts in`, () => {
        assert.equal(prePush(ORIGIN, ref).status, 1);
        assert.equal(prePush(ORIGIN, ref, { env: { MEMOSE_ALLOW_PROTECTED_PUSH: "1" } }).status, 0);
      });
    }

    it("enforces branch naming", () => {
      assert.equal(prePush(ORIGIN, "refs/heads/my-branch").status, 1);
      assert.equal(prePush(ORIGIN, "refs/heads/feat/Upper").status, 1);
      assert.equal(prePush(ORIGIN, "refs/heads/chore/github-agent-setup").status, 0);
      assert.equal(prePush(ORIGIN, "refs/heads/feat/llm_stt_step2").status, 0);
    });

    it("allows deleting a branch regardless of name", () => {
      assert.equal(prePush(ORIGIN, "refs/heads/old-name", { localSha: ZERO }).status, 0);
    });
  });
});
