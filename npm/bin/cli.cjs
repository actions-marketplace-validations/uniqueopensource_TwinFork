#!/usr/bin/env node
const { spawn } = require("node:child_process");
const { join } = require("node:path");
const executable = join(
  __dirname,
  "..",
  "native",
  process.platform + "-" + process.arch,
  "twinfork",
);
const child = spawn(executable, process.argv.slice(2), { stdio: "inherit" });
for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"])
  process.on(signal, () => child.kill(signal));
child.once("error", (err) => {
  console.error("TwinFork could not launch on this platform.", err.message);
  process.exitCode = 1;
});
child.once("exit", (code, signal) => {
  process.exitCode = code ?? (signal === "SIGINT" ? 130 : 1);
});
