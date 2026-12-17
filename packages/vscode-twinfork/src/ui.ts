import * as vscode from "vscode";

import { Adapter } from "./debug";
import { Fork, Result, source } from "./model";
import { inspector } from "./panel";

class Node extends vscode.TreeItem {
  constructor(
    readonly name: string,
    readonly type: string,
    readonly fork?: Fork,
    readonly children: Node[] = [],
  ) {
    super(
      name,
      children.length
        ? vscode.TreeItemCollapsibleState.Collapsed
        : vscode.TreeItemCollapsibleState.None,
    );
    this.contextValue = type;
    this.iconPath = new vscode.ThemeIcon(
      (
        {
          fork: "git-branch",
          base: "database",
          trace: "history",
          queue: "list-ordered",
          checkpoint: "bookmark",
          service: "server",
        } as Record<string, string>
      )[type] ?? "circle-small",
    );
    if (fork)
      this.description =
        (fork.tainted ? "Tainted · " : "") + fork.delta_bytes + " B changed";
    if (type === "trace")
      this.command = {
        title: "Inspect",
        command: "twinfork.replay",
        arguments: [this],
      };
  }
}
class Tree implements vscode.TreeDataProvider<Node> {
  emitter = new vscode.EventEmitter<Node | undefined>();
  onDidChangeTreeData = this.emitter.event;
  constructor(readonly load: () => Promise<Node[]>) {}
  getTreeItem(n: Node) {
    return n;
  }
  getChildren(n?: Node) {
    return n ? n.children : this.load();
  }
}
interface Backend {
  folder: vscode.WorkspaceFolder;
  read: () => Promise<Fork[]>;
  cli: (...args: string[]) => Promise<Result>;
  bundles: () => string[];
  resolve: (name: string) => string;
  valid: (file: string) => boolean;
  readonly: boolean;
}
export function register(context: vscode.ExtensionContext, backend: Backend) {
  const { folder, read, cli, bundles, resolve, valid, readonly } = backend;
  const root = folder.uri.path;
  const uri = (f: string) => folder.uri.with({ path: f });
  const published = new Map<string, number>();
  const forks = new Tree(async () =>
    (await read()).map(
      (f) =>
        new Node(f.name, f.name === "base" ? "base" : "fork", f, [
          ...Object.entries(f.services).map(
            ([k, v]) => new Node(k + " · " + (v ?? "offline"), "service"),
          ),
          ...Object.entries(f.checkpoints).map(
            ([k, v]) => new Node(k + " · " + v.slice(0, 9), "checkpoint"),
          ),
          ...Object.entries(f.queues).map(
            ([k, v]) => new Node(k + " · " + v + " messages", "queue"),
          ),
        ]),
    ),
  );
  const traces = new Tree(async () =>
    bundles().map((n) => new Node(n, "trace")),
  );
  const refresh = () => {
    forks.emitter.fire(undefined);
    traces.emitter.fire(undefined);
  };
  const reg = (id: string, handler: (n?: Node) => unknown) =>
    context.subscriptions.push(
      vscode.commands.registerCommand("twinfork." + id, async (node?: Node) => {
        try {
          if (
            readonly &&
            ["init", "up", "fork", "down", "reset", "discard"].includes(id)
          )
            throw Error(
              "Review mode is read-only. Open a local workspace to manage forks.",
            );
          return await handler(node);
        } catch (err) {
          void vscode.window.showErrorMessage("TwinFork · " + String(err));
        } finally {
          refresh();
        }
      }),
    );
  const diagnostics = vscode.languages.createDiagnosticCollection("TwinFork");
  const badges = new Map(
    ["+SQL", "+HTTP", "N+1", "Taint", "Invariant Fail"].map((t, i) => [
      t,
      vscode.window.createTextEditorDecorationType({
        gutterIconPath: vscode.Uri.joinPath(
          context.extensionUri,
          "media",
          "badge" + i + ".svg",
        ),
        gutterIconSize: "contain",
        after: {
          contentText: "  " + t,
          color: new vscode.ThemeColor(
            i > 1 ? "editorWarning.foreground" : "textLink.foreground",
          ),
          fontStyle: "italic",
        },
      }),
    ]),
  );
  const pick = async (node?: Node, child = false) =>
    node?.fork ??
    (
      await vscode.window.showQuickPick(
        (await read())
          .filter((f) => !child || f.parent)
          .map((f) => ({ label: f.name, f })),
        { title: "Choose a fork" },
      )
    )?.f;
  let last: Result | undefined,
    tainted = false;
  const decorate = () => {
    for (const editor of vscode.window.visibleTextEditors) {
      const ranges = new Map<string, vscode.Range[]>();
      const add = (file: string, line: number, key: string) => {
        if (source(root, file) !== editor.document.uri.path) return;
        const points = ranges.get(key) ?? [];
        points.push(
          editor.document.lineAt(
            Math.max(0, Math.min(editor.document.lineCount - 1, line - 1)),
          ).range,
        );
        ranges.set(key, points);
      };
      for (const { input: s } of last?.events ?? last?.after ?? []) {
        if (s.kind === "sql") add(s.file, s.line, "+SQL");
        if (s.kind === "http" || s.kind === "grpc")
          add(s.file, s.line, "+HTTP");
        if (tainted) add(s.file, s.line, "Taint");
      }
      for (const issue of last?.findings ?? [])
        add(
          issue.file,
          issue.line,
          issue.code === "n_plus_one" ? "N+1" : "Invariant Fail",
        );
      for (const [name, badge] of badges) {
        const entries = ranges.get(name) ?? [];
        editor.setDecorations(badge, entries);
        published.set(editor.document.uri.path + "|" + name, entries.length);
      }
    }
  };
  const show = (result: Result, fork?: Fork) => {
    last = result;
    tainted = !!fork?.tainted;
    diagnostics.clear();
    const issues = new Map<string, vscode.Diagnostic[]>();
    for (const i of result.findings ?? []) {
      const file = source(root, i.file);
      if (!file || !valid(file)) continue;
      const line = Math.max(0, i.line - 1);
      const diag = new vscode.Diagnostic(
        new vscode.Range(line, 0, line, 500),
        i.message + "\n" + JSON.stringify(i.counterexample).slice(0, 600),
        vscode.DiagnosticSeverity.Warning,
      );
      diag.code = i.code;
      diag.source = "TwinFork";
      const entries = issues.get(file) ?? [];
      entries.push(diag);
      issues.set(file, entries);
    }
    for (const [file, entries] of issues) diagnostics.set(uri(file), entries);
    decorate();
    return inspector(folder.uri, result, valid);
  };
  reg("refresh", refresh);
  reg("init", () => cli("init"));
  reg("up", async () => {
    await cli("init");
    return cli("up");
  });
  reg("down", () => cli("down"));
  reg("fork", async (n) => {
    const from = n?.fork?.name ?? "base";
    const name = await vscode.window.showInputBox({
      title: "Fork " + from,
      prompt: "Use letters, numbers, underscores or hyphens",
      validateInput: (v) =>
        /^[a-zA-Z0-9_-]{1,64}$/.test(v) ? null : "Invalid fork name",
    });
    if (name) {
      const mode = await vscode.window.showQuickPick(
        ["Current workspace", "Parent snapshot"],
        { title: "Choose source files" },
      );
      if (mode)
        return cli(
          "fork",
          name,
          "--from",
          from,
          ...(mode === "Current workspace" ? ["--worktree"] : []),
        );
    }
  });
  reg("reset", async (n) => {
    const fork = await pick(n);
    if (
      fork &&
      (await vscode.window.showWarningMessage(
        "Restore " + fork.name + " to its initial checkpoint?",
        { modal: true },
        "Reset",
      )) === "Reset"
    )
      return cli("reset", fork.name);
  });
  reg("discard", async (n) => {
    const fork = await pick(n, true);
    if (
      fork &&
      (await vscode.window.showWarningMessage(
        "Discard " + fork.name + "?",
        { modal: true },
        "Discard",
      )) === "Discard"
    )
      return cli("discard", fork.name);
  });
  reg("verify", async (n) => {
    const f = await pick(n);
    if (f) return show(await cli("verify", f.name), f);
  });
  reg("diff", async (n) => {
    const f = await pick(n, true);
    if (f?.parent) return show(await cli("diff", f.parent, f.name), f);
  });
  const choose = async (n?: Node) => {
    const id =
      n?.type === "trace"
        ? n.name
        : await vscode.window.showQuickPick(bundles(), {
            title: "Choose a recorded bundle",
          });
    if (id) return resolve(id);
  };
  reg("replay", async (n) => {
    const file = await choose(n);
    if (file) return show(await cli("replay", file));
  });
  reg("debug", async (n) => {
    const file = await choose(n);
    if (file)
      return vscode.debug.startDebugging(folder, {
        type: "twinfork",
        request: "launch",
        name: "TwinFork replay",
        bundle: file,
      });
  });
  const watcher = vscode.workspace.createFileSystemWatcher(
    new vscode.RelativePattern(
      folder,
      readonly
        ? "twinfork.review.json"
        : ".twinfork/{state/forks/*.json,bundles/*.twin,config.toml}",
    ),
  );
  context.subscriptions.push(
    diagnostics,
    ...badges.values(),
    forks.emitter,
    traces.emitter,
    watcher,
    watcher.onDidCreate(refresh),
    watcher.onDidChange(refresh),
    watcher.onDidDelete(refresh),
    vscode.window.onDidChangeVisibleTextEditors(decorate),
    vscode.window.registerTreeDataProvider("twinfork.forks", forks),
    vscode.window.registerTreeDataProvider("twinfork.bundles", traces),
    vscode.debug.registerDebugAdapterDescriptorFactory("twinfork", {
      createDebugAdapterDescriptor: () =>
        new vscode.DebugAdapterInlineImplementation(
          new Adapter(root, (file) => cli("replay", file), valid, folder.uri),
        ),
    }),
  );
  return { read, cli, show, forks, traces, published, resolve, readonly };
}
