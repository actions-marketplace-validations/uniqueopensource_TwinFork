import { describe, expect, it } from "vitest";
import { summarize, marker } from "../packages/github-action/src/report";
import {
  move,
  source,
  label,
  Trace,
} from "../packages/vscode-twinfork/src/model";
const issue = {
  code: "schema_break",
  message: "sensitive counterexample",
  file: "<script>@someone",
  line: 11,
};
describe("PR reports", () => {
  it("blocks missing coverage", () =>
    expect(summarize({ findings: [] }, { findings: [] }, {}).blocked).toBe(
      true,
    ));
  it("respects switches and deduplicates", () => {
    const r = summarize(
      { findings: [issue], coverage: { head_events: 2 } },
      { findings: [issue] },
      { schema_break: false },
    );
    expect(r.blocked).toBe(false);
    expect(r.findings).toHaveLength(1);
    expect(r.markdown).toContain(marker);
    expect(r.markdown).not.toContain("<script>");
    expect(r.markdown).not.toContain("@someone");
    expect(r.markdown).not.toContain("sensitive");
  });
  it("shares numeric counterexamples while keeping string values local", () => {
    const result = summarize(
      {
        findings: [
          {
            ...issue,
            code: "invariant",
            counterexample: { params: [-999, "private"] },
          },
        ],
      },
      { findings: [] },
      {},
    );
    expect(result.markdown).toContain("-999");
    expect(result.markdown).not.toContain("private");
  });
  it("keeps invariants blocking", () =>
    expect(
      summarize(
        {
          findings: [{ ...issue, code: "invariant" }],
          coverage: { head_events: 2 },
        },
        { findings: [] },
        { schema_break: false },
      ).blocked,
    ).toBe(true));
});
describe("Trace navigation", () => {
  const trace = [
    { input: { kind: "sql", sql: "SELECT id FROM data" } },
    {},
    { error: "regression" },
  ] as Trace[];
  it("bounds reverse step", () => {
    expect(move(0, 3, "stepBack", trace)).toBe(0);
    expect(move(2, 3, "stepBack", trace)).toBe(1);
  });
  it("stops on the next failure", () => {
    expect(move(0, 3, "continue", trace)).toBe(2);
    expect(move(2, 3, "reverseContinue", trace)).toBe(0);
  });
  it("limits source navigation to the workspace", () => {
    expect(source("/project", "../private")).toBeUndefined();
    expect(source("/project", "/root/file")).toBeUndefined();
    expect(source("/project", "src/a.ts")).toBe("/project/src/a.ts");
  });
  it("shows SQL labels", () =>
    expect(label(trace[0])).toBe("SELECT id FROM data"));
});
