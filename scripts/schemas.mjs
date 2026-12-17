import { writeFileSync } from "node:fs";
const schema = "https://json-schema.org/draft/2020-12/schema",
  id = { type: "string", pattern: "^[a-zA-Z0-9_-]{1,64}$" },
  bool = { type: "boolean" },
  str = { type: "string" },
  int = { type: "integer" },
  arr = (items) => ({ type: "array", items }),
  obj = (properties, required = []) => ({
    type: "object",
    properties,
    required,
    additionalProperties: false,
  });
const faults = obj({
  latency_ms: { ...int, minimum: 0, maximum: 60000 },
  db_deadlock: bool,
  drop_webhook: bool,
  skew_ms: int,
  fail_http: { type: ["string", "null"] },
});
const defs = {
  fork_stack: [
    "Create a shared snapshot of an existing fork.",
    { name: id, from: id, ephemeral: bool },
    ["name"],
  ],
  discard_fork: ["Discard a non-base branch.", { name: id }, ["name"]],
  run_in_twin: [
    "Run a local scenario, or a kernel-isolated command if explicitly enabled.",
    { name: id, argv: { ...arr(str), minItems: 1 }, deterministic: bool },
    ["name"],
  ],
  behavioral_diff: [
    "Compare observed behavior and query plans.",
    { base: id, head: id },
    ["base", "head"],
  ],
  verify_invariants: [
    "Evaluate assertions, SQL constraints and prior app queries.",
    { name: id, base: id },
    ["name"],
  ],
  check_schema_compat: [
    "Check prior statements against the current migration chain.",
    { name: id, base: id },
    ["name", "base"],
  ],
  rewind_and_replay: [
    "Recompute a local bundle. Optionally reset its fork first.",
    { name: id, checkpoint: id },
    ["name"],
  ],
  inject_fault: [
    "Replace active fault settings, or clear them with an empty object.",
    { name: id, faults },
    ["name", "faults"],
  ],
  inspect_twin_state: [
    "Read fork metadata and service status.",
    { name: id },
    [],
  ],
  shrink: [
    "Minimize a local failing scenario using ddmin.",
    { name: id },
    ["name"],
  ],
};
const tools = Object.entries(defs).map(([name, [description, p, req]]) => ({
  name,
  description,
  inputSchema: { $schema: schema, ...obj(p, req) },
  outputSchema: {
    $schema: schema,
    ...obj({ ok: bool, data: { type: "object" } }, ["ok", "data"]),
  },
}));
const save = (name, v) =>
  writeFileSync(
    "schemas/" + name + ".schema.json",
    JSON.stringify(
      { $schema: schema, $id: "urn:twinfork:" + name + ":1", ...v },
      null,
      2,
    ) + "\n",
  );
const step = obj(
  {
    kind: {
      enum: [
        "sql",
        "http",
        "grpc",
        "migration",
        "seed",
        "assert",
        "set",
        "get",
        "enqueue",
        "dequeue",
        "write",
        "clock",
        "schedule",
        "advance",
        "random",
        "webhook",
        "compat",
        "model_break",
      ],
    },
    sql: str,
    params: arr({}),
    file: str,
    line: { ...int, minimum: 0 },
    parent: { type: ["integer", "null"] },
    body: {},
    status: { type: ["integer", "null"] },
    expect: {},
    host: str,
    method: str,
    path: str,
    key: str,
    label: str,
  },
  ["kind"],
);
const config = obj({
  version: { const: 1 },
  scenario: str,
  detected: arr(str),
  queries: arr(str),
  migrations: arr(str),
  openapi: arr(str),
  n_plus_one: { ...int, minimum: 2, maximum: 1000 },
  seed: { ...int, minimum: 0 },
  epoch_ms: int,
  max_file_mb: { ...int, minimum: 1, maximum: 256 },
  rate_limit: { ...int, minimum: 1 },
  timeout_secs: { ...int, minimum: 1, maximum: 600 },
});
const sc = obj({
  steps: arr(step),
  setup: arr(step),
  checks: arr(step),
  routes: { type: "object" },
});
const event = obj(
  {
    index: int,
    at_ms: int,
    input: step,
    output: {},
    plan: arr(str),
    error: { type: ["string", "null"] },
  },
  ["input", "index", "at_ms", "output"],
);
const finding = obj(
  { code: str, message: str, file: str, line: int, counterexample: {} },
  ["code", "message"],
);
const b = {
  format: { const: "twinfork/1" },
  config,
  scenario: sc,
  events: arr(event),
  initial: { type: "object" },
  faults,
  findings: arr(finding),
  fingerprint: { type: "string", pattern: "^[a-f0-9]{64}$" },
};
const report = {
  ok: bool,
  head: id,
  base: id,
  files: arr({ type: "object" }),
  changes: arr({ type: "object" }),
  findings: arr(finding),
  baseline_findings: arr(finding),
  before: arr(event),
  after: arr(event),
  bundle: str,
  schema: { type: "object" },
  coverage: { type: "object" },
};
writeFileSync(
  "crates/twinfork-mcp/tools.json",
  JSON.stringify(tools, null, 2) + "\n",
);
writeFileSync("schemas/tools.json", JSON.stringify(tools, null, 2) + "\n");
save("mcp", {
  oneOf: tools.map((t) =>
    obj({ name: { const: t.name }, arguments: t.inputSchema }, [
      "name",
      "arguments",
    ]),
  ),
});
save("config", config);
save("bundle", obj(b, Object.keys(b)));
save("diff", obj(report, Object.keys(report)));
save("scenario", sc);
