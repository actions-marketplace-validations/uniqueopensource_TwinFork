import { spawnSync } from "node:child_process";
import { mkdtempSync, cpSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve, join } from "node:path";
import { strict as assert } from "node:assert";
import * as mcp from "@modelcontextprotocol/core";
const cli = resolve(process.env.TWINFORK_CLI || "target/debug/twinfork");
const cwd = mkdtempSync(join(tmpdir(), "tf-protocol-"));
const ver = "2026-07-28";
const meta = {
  "io.modelcontextprotocol/protocolVersion": ver,
  "io.modelcontextprotocol/clientCapabilities": {},
};
try {
  cpSync("examples/shop", cwd, { recursive: true });
  function run(args, input = "") {
    const result = spawnSync(cli, args, {
      encoding: "utf8",
      cwd,
      input,
      timeout: 20000,
    });
    assert.equal(result.status, 0, result.error?.message || result.stderr);
    return result.stdout;
  }
  run(["init"]);
  run(["up", "--offline"]);
  const calls = [
    ["server/discover", {}, mcp.DiscoverResultSchema],
    ["tools/list", {}, mcp.ListToolsResultSchema],
    [
      "tools/call",
      { name: "inspect_twin_state", arguments: { name: "base" } },
      mcp.CallToolResultSchema,
    ],
    ["resources/list", {}, mcp.ListResourcesResultSchema],
    ["resources/templates/list", {}, mcp.ListResourceTemplatesResultSchema],
    [
      "resources/read",
      { uri: "twin://forks/base/state" },
      mcp.ReadResourceResultSchema,
    ],
    ["ping", {}, mcp.ResultSchema],
  ];
  const batch =
    calls
      .map(([method, params], id) =>
        JSON.stringify({
          jsonrpc: "2.0",
          id,
          method,
          params: { _meta: meta, ...params },
        }),
      )
      .join("\n") + "\n";
  const results = run(["mcp"], batch)
    .trim()
    .split("\n")
    .map((line) => JSON.parse(line));
  assert.equal(results.length, calls.length);
  for (const [i, [method, , schema]] of calls.entries()) {
    const msg = results[i];
    assert.equal(msg.id, i);
    assert.equal(msg.jsonrpc, "2.0");
    assert.equal(msg.result.resultType, "complete");
    assert.equal(
      msg.result._meta["io.modelcontextprotocol/serverInfo"].name,
      "twinfork",
    );
    if (
      method === "server/discover" ||
      method === "tools/list" ||
      method.startsWith("resources/")
    ) {
      assert.equal(msg.result.cacheScope, "private");
      assert.equal(msg.result.ttlMs, 0);
    }
    schema.parse(msg.result);
    console.log(method, "passed");
  }
  const bad = JSON.stringify({
    jsonrpc: "2.0",
    id: 1,
    method: "server/discover",
    params: {},
  });
  assert.equal(JSON.parse(run(["mcp"], bad + "\n")).error.code, -32602);
  const legacy = run(
    ["mcp"],
    '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"legacy","version":"1"}}}\n',
  );
  assert.equal(JSON.parse(legacy).result.protocolVersion, "2025-11-25");
} finally {
  rmSync(cwd, { recursive: true, force: true });
}
