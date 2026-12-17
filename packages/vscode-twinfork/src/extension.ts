import * as vscode from "vscode";
import { execFile } from "node:child_process";
import { existsSync, readdirSync, realpathSync } from "node:fs";
import path from "node:path";
import { Result } from "./model";
import { register } from "./ui";
export function activate(context: vscode.ExtensionContext) {
  const folder = vscode.workspace.workspaceFolders?.[0];
  if (!folder || !vscode.workspace.isTrusted) return;
  const root = folder.uri.fsPath;
  const built = context.asAbsolutePath("bin/twinfork");
  const config = () =>
    vscode.workspace.getConfiguration("twinfork").get<string>("binary") ||
    (existsSync(built) ? built : "twinfork");
  const bundleDir = path.join(root, ".twinfork", "bundles");
  const bundles = () =>
    existsSync(bundleDir)
      ? readdirSync(bundleDir)
          .filter((f) => f.endsWith(".twin"))
          .sort()
      : [];
  const cli = (...args: string[]): Promise<Result> =>
    new Promise((resolve, reject) => {
      if (!vscode.workspace.isTrusted)
        return reject(Error("Trust this workspace first"));
      const bin = config();
      if (bin !== "twinfork" && !path.isAbsolute(bin))
        return reject(Error("Set an absolute TwinFork binary path"));
      execFile(
        bin,
        ["--json", ...args],
        {
          cwd: root,
          timeout: 120000,
          maxBuffer: 64 * 1024 * 1024,
          encoding: "utf8",
        },
        (err, out, stderr) => {
          try {
            const x = JSON.parse(out) as Result;
            if (x.error || (err && err.code !== 1))
              reject(Error(x.error || stderr || String(err)));
            else resolve(x);
          } catch {
            reject(Error(stderr || err?.message || "No JSON from TwinFork"));
          }
        },
      );
    });
  const read = async () => {
    if (!existsSync(path.join(root, ".twinfork/config.toml"))) return [];
    return (await cli("ls")).forks ?? [];
  };

  return register(context, {
    folder,
    read,
    cli,
    bundles,
    resolve: (name: string) => path.join(bundleDir, name),
    valid: (filename: string) => {
      try {
        return realpathSync(filename) === filename;
      } catch {
        return false;
      }
    },
    readonly: false,
  });
}
