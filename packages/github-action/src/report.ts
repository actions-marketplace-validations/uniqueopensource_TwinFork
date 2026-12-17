export type Finding = {
  code: string;
  file: string;
  line: number;
  message: string;
  counterexample?: { params?: unknown[]; observed?: unknown };
};
export type Check = {
  findings: Finding[];
  baseline_findings?: Finding[];
  changes?: unknown[];
  compatibility_checks?: number;
  coverage?: { base_events?: number; head_events?: number };
};
export const marker = "<!-- twinfork:behavior:v1 -->";
export function summarize(
  diff: Check,
  verify: Check,
  policies: Record<string, boolean>,
) {
  const all = [
    ...diff.findings,
    ...verify.findings,
    ...(diff.baseline_findings ?? []),
  ];
  const findings = [
    ...new Map(
      all.map((i) => [JSON.stringify([i.code, i.file, i.line, i.message]), i]),
    ).values(),
  ];
  const blocking = findings.filter((f) => policies[f.code] !== false);
  const empty = !diff.coverage?.head_events && !verify.compatibility_checks;
  const blocked = blocking.length > 0 || empty;
  // Omit database strings, arbitrary identifiers, large integers and raw SQL from PRs.
  function witness(f: Finding) {
    if (f.code !== "invariant") return "";
    const c = f.counterexample;
    const values: unknown[] = [];
    if (Array.isArray(c?.observed))
      for (const row of c.observed.slice(0, 3)) {
        if (row && typeof row === "object")
          for (const [key, v] of Object.entries(row)) {
            if (
              ["balance", "count", "amount", "quantity", "total"].includes(key)
            )
              values.push(v);
          }
      }
    if (!values.length && Array.isArray(c?.params)) values.push(...c.params);
    return values
      .filter(
        (x) =>
          typeof x === "boolean" ||
          (typeof x === "number" && Math.abs(x) < 1e8),
      )
      .slice(0, 4)
      .join(", ");
  }
  const clean = (value: string) =>
    value.replace(/[^a-zA-Z0-9_./ -]/g, "_").slice(0, 150);
  const lines = [
    marker,
    "## TwinFork · Behavioral Diff & Invariant Report",
    "",
    "**" +
      (blocked ? "Changes required" : "Checks passed") +
      "**  ·  " +
      blocking.length +
      " blocking  ·  " +
      findings.length +
      " total",
    "",
    "| Baseline events | Current events | Behavior changes | Compatibility checks |",
    "|---:|---:|---:|---:|",
    "| " +
      (diff.coverage?.base_events ?? 0) +
      " | " +
      (diff.coverage?.head_events ?? 0) +
      " | " +
      (diff.changes?.length ?? 0) +
      " | " +
      (verify.compatibility_checks ?? 0) +
      " |",
    "",
  ];
  if (empty)
    lines.push(
      "No runnable scenario, migration or previous query found. Add a fixture to enable this check.",
      "",
    );
  if (findings.length)
    lines.push(
      "| Result | Rule | Location | Counterexample |",
      "|---|---|---|---|",
      ...findings
        .slice(0, 30)
        .map(
          (f) =>
            "| " +
            (blocking.includes(f) ? "Block" : "Review") +
            " | " +
            clean(f.code) +
            " | " +
            clean(f.file) +
            ":" +
            Number(f.line) +
            " | " +
            witness(f) +
            " |",
        ),
    );
  if (findings.length > 30) lines.push("Showing the first 30 findings.");
  if (findings.some((f) => f.code === "schema_break"))
    lines.push(
      "",
      "Add the replacement first, backfill it, then retire the old field after all clients have migrated.",
    );
  return { blocked, findings, markdown: lines.join("\n") };
}
