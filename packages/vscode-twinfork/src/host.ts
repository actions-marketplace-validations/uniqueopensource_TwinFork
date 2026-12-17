import * as vscode from "vscode";
import type { Fork, Result } from "./model";
function check(v: unknown, message: string): asserts v {
  if (!v) throw Error(message);
}
async function wait<T>(
  operation: () => T | undefined | Promise<T | undefined>,
  why: string,
) {
  const deadline = Date.now() + 18000;
  do {
    const v = await operation();
    if (v) return v;
    await new Promise((r) => setTimeout(r, 100));
  } while (Date.now() < deadline);
  throw Error("Timeout waiting for " + why);
}
export async function run() {
  const ext = vscode.extensions.getExtension("uniqueoss.twinfork");
  check(ext, "Missing TwinFork");
  const api = await ext.activate();
  check(api, "Activation failed");
  const folder = vscode.workspace.workspaceFolders![0];
  const uri = vscode.Uri.joinPath(folder.uri, "twinfork.scenario.json");
  const document = await vscode.workspace.openTextDocument(uri);
  await vscode.window.showTextDocument(document);
  const tree = await api.forks.getChildren();
  const child = tree.find((x: { fork: Fork }) => x.fork.name === "regression");
  check(child instanceof vscode.TreeItem, "Missing actual fork item");
  check(
    (await api.forks.getChildren(child)).some(
      (n: vscode.TreeItem) => n.contextValue === "checkpoint",
    ),
    "Missing checkpoint",
  );
  check(
    (await api.traces.getChildren()).some(
      (n: vscode.TreeItem) => n.label === "regression.twin",
    ),
    "Missing replay item",
  );
  await vscode.commands.executeCommand("twinfork.forks.focus");
  console.log("TreeView passed");
  const result: Result = await api.cli("verify", "regression");
  check(
    !result.ok && result.findings?.length,
    "Expected real failed SQL check",
  );
  const opened = await api.show(
    result,
    (child as vscode.TreeItem & { fork: Fork }).fork,
  );
  try {
    const diag = await wait(
      () =>
        vscode.languages
          .getDiagnostics(uri)
          .find((d) => d.source === "TwinFork" && d.code === "invariant"),
      "a constraint diagnostic",
    );
    check(diag.message.includes("-999"), "Counterexample lost");
    check(
      document.lineAt(diag.range.start.line).text.includes("-999"),
      "Diagnostic must point to the failing SQL write",
    );
    check(
      api.published.get(uri.path + "|+SQL") > 0 &&
        api.published.get(uri.path + "|+HTTP") > 0 &&
        api.published.get(uri.path + "|Invariant Fail") > 0,
      "Decoration ranges missing",
    );
    console.log("Gutters and DiagnosticCollection passed");
    let rows: number | undefined;
    opened.rendered.then((count: number) => {
      rows = count;
    });
    await wait(() => rows, "webview timeline handshake");
    check(rows === result.events?.length, "Timeline dropped events");
    console.log("Webview rendered", rows, "rows");
  } finally {
    opened.panel.dispose();
  }
  const listener = vscode.debug.registerDebugAdapterTrackerFactory("twinfork", {
    createDebugAdapterTracker() {
      return {
        onDidSendMessage(m) {
          if (m.type === "event" && m.event === "stopped") stops++;
        },
      };
    },
  });
  let stops = 0;
  try {
    const launch = await vscode.debug.startDebugging(folder, {
      name: "TwinFork test",
      type: "twinfork",
      request: "launch",
      bundle: api.resolve("regression.twin"),
    });
    check(launch, "DAP launch failed");
    const session = await wait(
      () => vscode.debug.activeDebugSession,
      "debug session",
    );
    await wait(() => stops >= 1, "initial stop");
    const getFrame = async () =>
      (await session.customRequest("stackTrace", { threadId: 1 }))
        .stackFrames[0];
    check((await getFrame()).id === 1, "Wrong start frame");
    if (vscode.env.uiKind === vscode.UIKind.Web)
      await wait(
        () =>
          vscode.window.visibleTextEditors.some(
            (e) =>
              e.document.uri.scheme === folder.uri.scheme &&
              e.document.uri.path.endsWith("001.sql"),
          ),
        "virtual source editor",
      );
    await session.customRequest("next", { threadId: 1 });
    await wait(() => stops >= 2, "next");
    check((await getFrame()).id === 2, "No forward progress");
    if (vscode.env.uiKind === vscode.UIKind.Web) {
      const path = (await getFrame()).source.path;
      check(path === uri.toString(), "Wrong virtual source URI");
    }
    const vars = await session.customRequest("variables", {
      variablesReference: 2,
    });
    check(
      vars.variables.some((v: { name: string }) => v.name === "output"),
      "Missing captured rows",
    );
    await session.customRequest("stepBack", { threadId: 1 });
    await wait(() => stops >= 3, "stepBack");
    check((await getFrame()).id === 1, "Reverse step failed");
    const stepTo = async (request: string, line: number, token: string) => {
      const before = stops;
      await session.customRequest(request, { threadId: 1 });
      await wait(() => stops > before, request + " to " + token);
      const frame = await getFrame();
      check(
        frame.line === line &&
          frame.name.includes(token) &&
          document.lineAt(line - 1).text.includes(token),
        "Unexpected replay frame after " + request + " to " + token,
      );
    };
    await stepTo("continue", 6, "UPDATE accounts");
    await stepTo("stepBack", 5, "/v1/charges");
    await stepTo("next", 6, "UPDATE accounts");
    console.log("Checkout replay stopped on the payment and failed SQL write");
    console.log("DAP launch, variables, forward and reverse passed");
  } finally {
    listener.dispose();
    await vscode.debug.stopDebugging();
  }
}
