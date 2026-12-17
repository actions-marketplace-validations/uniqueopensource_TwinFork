import * as vscode from "vscode";
import { register } from "./ui";
import type { Fork, Result } from "./model";
type Review = {
  format: string;
  forks: Fork[];
  reports: Record<string, Result>;
  replays: Record<string, Result>;
};
export async function activate(context: vscode.ExtensionContext) {
  const folder = vscode.workspace.workspaceFolders?.[0];
  if (!folder) return;
  const path = vscode.Uri.joinPath(folder.uri, "twinfork.review.json");
  let data: Review;
  const reload = async () => {
    const fs = vscode.workspace.fs;
    const stat = await fs.stat(path);
    if (stat.size > 33554432) throw Error("Review is too large");
    const next: Review = JSON.parse(
      new TextDecoder().decode(await fs.readFile(path)),
    );
    if (next.format !== "twinfork/review/1" || !Array.isArray(next.forks))
      throw Error("Export a review with twinfork review --json");
    data = next;
    return data.forks;
  };
  await reload();
  const cli = async (...args: string[]) => {
    await reload();
    const [kind, name, head] = args;
    if (kind === "ls") return { ok: true, forks: data.forks };
    const lookup = kind === "replay" ? data.replays : data.reports;
    const key = kind === "diff" ? "diff-" + head : name;
    if (!Object.hasOwn(lookup, key))
      throw Error("Record that report in the CLI before exporting the review.");
    return lookup[key];
  };
  return register(context, {
    folder,
    read: reload,
    cli,
    bundles: () => Object.keys(data.replays),
    resolve: (file) => file,
    valid: (file) => file.startsWith(folder.uri.path.replace(/\/$/, "") + "/"),
    readonly: true,
  });
}
