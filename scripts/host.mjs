import { runTests } from "@vscode/test-electron";
import { open } from "@vscode/test-web";
import { chromium } from "playwright";
import {
  mkdtempSync,
  cpSync,
  rmSync,
  readFileSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { spawnSync } from "node:child_process";
import net from "node:net";
import { once } from "node:events";
const web = process.argv.includes("--web");
const tmp = mkdtempSync(join(tmpdir(), "tfhost-"));
const folderPath = join(tmp, "shop");
const extensionDevelopmentPath = resolve("packages/vscode-twinfork");
const extensionTestsPath = join(extensionDevelopmentPath, "dist/host.js");
const bin = resolve("target/debug");
function cli(args, code = 0) {
  const p = spawnSync(join(bin, "twinfork"), ["--json", ...args], {
    cwd: folderPath,
    encoding: "utf8",
    timeout: 10000,
  });
  if (p.status !== code) throw Error(p.error?.message || p.stderr || p.stdout);
  return p.stdout;
}
async function serveTests() {
  const probe = net.createServer().listen(0, "127.0.0.1");
  await once(probe, "listening");
  const port = probe.address().port;
  await new Promise((r) => probe.close(r));
  const config = {
    extensionDevelopmentPath,
    extensionTestsPath,
    browserType: "none",
    quality: "stable",
    host: "127.0.0.1",
    port,
    folderPath,
    commit: process.env.VSCODE_WEB_COMMIT,
  };
  const server = await open(config);
  let browser, limit;
  try {
    browser = await chromium.launch({
      args: [
        "--host-resolver-rules=MAP *.localhost 127.0.0.1, MAP localhost 127.0.0.1",
      ],
      headless: true,
      executablePath: process.env.CHROMIUM_PATH,
    });
    const page = await browser.newPage();
    const {
      promise: complete,
      resolve: ok,
      reject: fail,
    } = Promise.withResolvers();
    await page.exposeFunction("codeAutomationExit", (code) => {
      clearTimeout(limit);
      if (code === 0) ok();
      else fail(Error("VS Code Web host tests failed"));
    });
    await page.exposeFunction("codeAutomationLog", (level, values) =>
      console.log(...values),
    );
    page.on("pageerror", (e) => console.error(e.message));
    page.on("console", (e) => {
      if (["error", "warning"].includes(e.type()) || process.env.TF_VERBOSE)
        console.log(e.text().slice(0, 600));
    });
    limit = setTimeout(
      () => fail(Error("Extension host did not report test completion")),
      65000,
    );
    await Promise.all([page.goto("http://localhost:" + port), complete]);
  } finally {
    clearTimeout(limit);
    await browser?.close();
    server.dispose();
  }
}
try {
  cpSync("examples/shop", folderPath, { recursive: true });
  cli(["init"]);
  cli(["up", "--offline"]);
  const scenario = join(folderPath, "twinfork.scenario.json");
  const data = JSON.parse(readFileSync(scenario, "utf8"));
  data.steps[3].sql = "UPDATE accounts SET balance = ? WHERE id=1";
  data.steps[3].params = [-999];
  // Keep the recorded line numbers aligned with the source shown in the debugger.
  const lines = readFileSync(scenario, "utf8").split("\n");
  const row = data.steps[3].line - 1;
  if (JSON.parse(lines[row].trim().replace(/,$/, "")).kind !== "sql")
    throw Error("The shop's SQL step must refer to its own source line");
  lines[row] = "    " + JSON.stringify(data.steps[3]) + ",";
  writeFileSync(scenario, lines.join("\n"));
  cli(["fork", "regression", "--worktree", "--offline"]);
  cli(["diff", "base", "regression"], 1);
  cli(["verify", "regression"], 1);
  writeFileSync(join(folderPath, "twinfork.review.json"), cli(["review"]));
  if (web) {
    rmSync(join(folderPath, ".twinfork"), { recursive: true });
    await serveTests();
  } else {
    if (process.platform !== "win32") {
      const ipc = net.createServer().listen(join(tmp, "preflight.sock"));
      try {
        await once(ipc, "listening");
      } catch (e) {
        throw Error(
          "Desktop host IPC unavailable before activation (" +
            e.code +
            "). This run failed. Use a desktop runner that permits local sockets.",
        );
      } finally {
        ipc.close();
      }
    }
    await runTests({
      extensionDevelopmentPath,
      extensionTestsPath,
      vscodeExecutablePath: process.env.VSCODE_EXECUTABLE_PATH,
      launchArgs: [
        folderPath,
        "--disable-extensions",
        "--disable-workspace-trust",
        "--disable-gpu",
        "--skip-welcome",
        "--skip-release-notes",
        "--user-data-dir=" + join(tmp, "profile"),
      ],
      extensionTestsEnv: { PATH: bin + ":" + process.env.PATH },
    });
  }
} finally {
  rmSync(tmp, { recursive: true, force: true });
}
