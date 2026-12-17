export interface Fork {
  name: string;
  parent?: string;
  services: Record<string, string | null>;
  queues: Record<string, number>;
  checkpoints: Record<string, string>;
  delta_bytes: number;
  tainted: boolean;
}
export interface Trace {
  index: number;
  at_ms: number;
  input: {
    kind: string;
    sql: string;
    host: string;
    method: string;
    path: string;
    key: string;
    file: string;
    line: number;
    parent?: number;
    body: unknown;
    label: string;
  };
  output: unknown;
  error?: string;
  plan: string[];
}
export type Issue = {
  code: string;
  message: string;
  file: string;
  line: number;
  counterexample: unknown;
};
export interface Result {
  ok: boolean;
  error?: string;
  forks?: Fork[];
  findings?: Issue[];
  events?: Trace[];
  before?: Trace[];
  after?: Trace[];
  changes?: unknown[];
  base?: string;
  head?: string;
  fork?: string;
  matched?: boolean;
}
export function source(root: string, file: string) {
  if (
    !file ||
    typeof file !== "string" ||
    /[\0\\:]/.test(file) ||
    file.split("/").some((p) => !p || p === "." || p === "..")
  )
    return;
  return root.replace(/\/$/, "") + "/" + file;
}
export function move(
  current: number,
  n: number,
  command: string,
  events: Trace[],
) {
  const next =
    command === "continue"
      ? events.findIndex((e, i) => i > current && !!e.error)
      : command === "reverseContinue"
        ? 0
        : current + (command === "stepBack" ? -1 : 1);
  return Math.max(
    0,
    Math.min(n - 1, next < 0 && command === "continue" ? n - 1 : next),
  );
}
export function label(e: Trace) {
  return (
    e.input.label ||
    e.input.sql ||
    (e.input.method + " " + e.input.host + e.input.path).trim() ||
    e.input.key ||
    e.input.kind
  );
}
