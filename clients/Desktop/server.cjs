"use strict";
const fs = require("node:fs");
const path = require("node:path");
const os = require("node:os");
const { spawn, spawnSync } = require("node:child_process");

function start() {
  const platform = process.platform + "-" + process.arch;
  if (
    !["darwin-arm64", "darwin-x64", "linux-arm64", "linux-x64"].includes(
      platform,
    )
  ) {
    throw new Error("TwinFork supports Linux and macOS on ARM64 or x64.");
  }
  const source = path.join(__dirname, "native", platform, "twinfork");
  const folder = process.env.TWINFORK_PROJECT;
  const sample = !folder || folder === "${user_config.project}";
  if (
    !sample &&
    (!path.isAbsolute(folder) ||
      !fs
        .statSync(path.join(folder, ".twinfork", "config.toml"), {
          throwIfNoEntry: false,
        })
        ?.isFile())
  ) {
    throw new Error(
      "Choose an initialized TwinFork project or clear the project setting to run the sample.",
    );
  }
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), "TwinFork"));
  const clean = () => fs.rmSync(temp, { recursive: true, force: true });
  process.once("exit", clean);
  let executable = source;
  try {
    fs.accessSync(source, fs.constants.X_OK);
  } catch {
    // Some desktop ZIP readers strip the execute bit. Leave the installation unchanged.
    executable = path.join(temp, "twinfork");
    fs.copyFileSync(source, executable, fs.constants.COPYFILE_EXCL);
    fs.chmodSync(executable, 0o700);
  }
  const cwd = sample ? path.join(temp, "shop") : folder;
  const env = {};
  for (const key of ["PATH", "HOME", "TMPDIR", "LANG", "LC_ALL"])
    if (process.env[key]) env[key] = process.env[key];
  if (sample) {
    fs.cpSync(path.join(__dirname, "shop"), cwd, { recursive: true });
    for (const args of [
      ["init", "--quiet"],
      ["up", "--offline", "--quiet"],
    ]) {
      const result = spawnSync(executable, args, {
        cwd,
        env,
        timeout: 15000,
        stdio: ["ignore", "ignore", "inherit"],
      });
      if (result.error || result.status !== 0)
        throw result.error ?? new Error("Could not prepare the local shop.");
    }
  }
  const child = spawn(executable, ["mcp"], { cwd, env, stdio: "inherit" });
  const stop = () => {
    child.kill("SIGTERM");
    setTimeout(() => child.kill("SIGKILL"), 3000).unref();
  };
  for (const signal of ["SIGINT", "SIGHUP", "SIGTERM"])
    process.once(signal, stop);
  child.once("error", (e) => {
    console.error("TwinFork failed to start.", e.message);
    process.exitCode = 1;
  });
  child.once("close", (code, signal) => {
    process.exitCode = code ?? (signal === "SIGTERM" ? 0 : 1);
  });
}
try {
  start();
} catch (e) {
  console.error("TwinFork setup failed.", e.message);
  process.exitCode = 1;
}
