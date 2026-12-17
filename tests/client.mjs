import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";

const [mode, config] = process.argv.slice(2);
const branch = "test" + randomBytes(5).toString("hex");
const call = (name, args) => ["tools/call", { name, arguments: args }];
const requests = [
  [
    "initialize",
    {
      protocolVersion: "2025-11-25",
      clientInfo: { name: "TwinFork integration", version: "0.1.0" },
      capabilities: {},
    },
  ],
  ["notifications/initialized", {}],
  ["tools/list", {}],
  call("inspect_twin_state", { name: "base" }),
  call("fork_stack", { name: branch, from: "base" }),
  call("verify_invariants", { name: branch }),
  call("behavioral_diff", { base: "base", head: branch }),
  call("discard_fork", { name: branch }),
];
let server;
if (mode === "desktop") server = { command: process.execPath, args: [config] };
else {
  const settings = JSON.parse(readFileSync(config, "utf8"));
  const entry = settings.mcpServers.twinfork;
  if (mode === "cline") server = entry.transport;
  else {
    assert.equal(mode, "docker");
    assert.equal(entry.command, "docker");
    assert.deepEqual(entry.args.slice(0, -1), [
      "run",
      "--rm",
      "-i",
      "--network",
      "none",
    ]);
    assert.match(
      entry.args.at(-1),
      /^ghcr\.io\/uniqueopensource\/twinfork@sha256:[a-f0-9]{64}$/,
    );
    server = entry;
  }
}
const input =
  requests
    .map(([method, params], id) =>
      JSON.stringify({
        jsonrpc: "2.0",
        id: id === 1 ? undefined : id,
        method,
        params,
      }),
    )
    .join("\n") + "\n";
const run = spawnSync(server.command, server.args, {
  input,
  encoding: "utf8",
  timeout: 90000,
  maxBuffer: 4 * 1024 * 1024,
});
assert.equal(run.status, 0, run.error?.message || run.stderr);
const replies = run.stdout
  .trim()
  .split("\n")
  .map((s) => JSON.parse(s));
assert.deepEqual(
  replies.map((r) => r.id),
  [0, 2, 3, 4, 5, 6, 7],
);
assert.equal(replies[0].result.serverInfo.version, "0.1.0");
assert.equal(replies[1].result.tools.length, 10);
for (const reply of replies.slice(2)) {
  assert.ok(
    reply.result && !reply.result.isError,
    JSON.stringify(reply).slice(0, 420),
  );
  const value =
    reply.result.structuredContent ?? JSON.parse(reply.result.content[0].text);
  assert.equal(value.ok, true, JSON.stringify(value).slice(0, 450));
}
console.log(
  mode,
  "passed discovery of 10 tools, inspect, fork, verify, diff and discard",
);
