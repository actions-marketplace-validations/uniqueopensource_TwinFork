import * as core from "@actions/core";
import * as github from "@actions/github";
import { DefaultArtifactClient } from "@actions/artifact";
import { execFileSync, spawnSync } from "node:child_process";
import {
  mkdtempSync,
  rmSync,
  existsSync,
  readFileSync,
  readdirSync,
  writeFileSync,
  copyFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import * as path from "node:path";
import { summarize, marker, Check } from "./report";

async function comment(body: string) {
  const { context } = github;
  const id = context.payload.pull_request?.number;
  const token = core.getInput("github-token");
  if (!token || !id) return;
  const api = github.getOctokit(token),
    repo = context.repo;
  const comments = await api.paginate(api.rest.issues.listComments, {
    ...repo,
    issue_number: id,
    per_page: 100,
  });
  const prior = comments.find(
    (c) =>
      c.user?.login === "github-actions[bot]" && c.body?.startsWith(marker),
  );
  if (prior)
    await api.rest.issues.updateComment({
      ...repo,
      comment_id: prior.id,
      body,
    });
  else await api.rest.issues.createComment({ ...repo, issue_number: id, body });
}
function revision(ref: string) {
  const sha = execFileSync(
    "git",
    ["rev-parse", "--verify", "--end-of-options", ref + "^{commit}"],
    { encoding: "utf8" },
  ).trim();
  if (!/^[a-f0-9]{40,64}$/.test(sha))
    throw Error("Fetch both commits with fetch-depth 0");
  return sha;
}
function cli() {
  const supplied = core.getInput("binary");
  if (supplied) {
    if (!path.isAbsolute(supplied)) throw Error("Use an absolute binary path");
    return supplied;
  }
  const root = path.resolve(__dirname, "../../..");
  execFileSync(
    "cargo",
    [
      "build",
      "--locked",
      "--release",
      "-p",
      "twinforkcli",
      "--target-dir",
      path.join(root, "target"),
    ],
    { cwd: root, stdio: "inherit" },
  );
  return path.join(root, "target", "release", "twinfork");
}
async function main() {
  const scratch = mkdtempSync(
    path.join(process.env.RUNNER_TEMP || tmpdir(), "twinfork-"),
  );
  const cwd = path.join(scratch, "check"),
    bundles = path.join(cwd, ".twinfork", "bundles");
  let failed = true;
  try {
    const base = revision(
      core.getInput("base-ref") ||
        github.context.payload.pull_request?.base.sha ||
        "HEAD~1",
    );
    const head = revision("HEAD");
    const bin = cli();
    // A new clone prevents checked-in state, hooks or symlinks from controlling the engine.
    execFileSync("git", [
      "clone",
      "--local",
      "--no-hardlinks",
      "--no-checkout",
      "--quiet",
      "--",
      process.cwd(),
      cwd,
    ]);
    const call = (...args: string[]): Check => {
      const r = spawnSync(bin, ["--json", ...args], {
        cwd,
        encoding: "utf8",
        maxBuffer: 64 * 1024 * 1024,
        timeout: 120000,
        env: { PATH: process.env.PATH, LANG: "C" },
      });
      if (r.error || r.status === null || r.status > 1)
        throw Error(
          "TwinFork " +
            args[0] +
            " failed. Check the Git refs, fixture syntax and file limits.",
        );
      return JSON.parse(r.stdout);
    };
    call("init");
    const configPath = path.join(cwd, ".twinfork", "config.toml");
    const config = spawnSync("git", ["show", head + ":.twinfork/config.toml"], {
      encoding: "utf8",
      maxBuffer: 131072,
    });
    if (config.status === 0) writeFileSync(configPath, config.stdout);
    else
      writeFileSync(
        configPath,
        readFileSync(configPath, "utf8").replace(
          /migrations = \[.*\]/,
          'migrations = ["migrations","db/migrations","prisma/migrations","drizzle","flyway/sql","db/migration","src/migrations","sql/migrations"]',
        ),
      );
    call("up", "--offline", "--ref", base);
    call("fork", "candidate", "--offline", "--ref", head);
    const diff = call("diff", "base", "candidate");
    copyFileSync(
      path.join(bundles, "candidate.twin"),
      path.join(bundles, "behavior.twin"),
    );
    const verify = call("verify", "candidate", "--base", "base");
    const result = summarize(diff, verify, {
      n_plus_one: core.getBooleanInput("fail-on-n-plus-one"),
      schema_break: core.getBooleanInput("fail-on-schema-break"),
      new_egress: core.getBooleanInput("fail-on-new-egress"),
    });
    core.setOutput("findings", result.findings.length);
    core.setOutput("blocked", result.blocked);
    if (process.env.GITHUB_STEP_SUMMARY)
      await core.summary.addRaw(result.markdown).write();
    else core.info(result.markdown);
    try {
      await comment(result.markdown);
    } catch {
      core.warning(
        "Unable to post the pull request comment. Check pull-requests write permission.",
      );
    }
    failed = result.blocked;
    if (failed)
      core.setFailed("TwinFork verification failed. See the step summary.");
  } finally {
    try {
      if (
        failed &&
        core.getBooleanInput("upload-replay-bundle") &&
        existsSync(bundles)
      ) {
        const files = readdirSync(bundles)
          .filter((f) => f.endsWith(".twin"))
          .map((f) => path.join(bundles, f));
        if (files.length)
          await new DefaultArtifactClient().uploadArtifact(
            "twinfork-replays-" +
              github.context.runId +
              "-" +
              (process.env.GITHUB_RUN_ATTEMPT || "1"),
            files,
            bundles,
            { retentionDays: 7 },
          );
      }
    } finally {
      rmSync(scratch, { recursive: true, force: true });
    }
  }
}
main().catch((error: Error) => core.setFailed(error.message));
