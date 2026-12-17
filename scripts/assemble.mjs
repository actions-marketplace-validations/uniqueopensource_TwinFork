import {
  copyFileSync,
  mkdirSync,
  cpSync,
  chmodSync,
  readFileSync,
  existsSync,
} from "node:fs";
import { resolve, join } from "node:path";
import { execFileSync } from "node:child_process";
const json = (file) => JSON.parse(readFileSync(file, "utf8"));
const version = json("package.json").version;
const mcp = json("server.json");
const npm = json("npm/package.json");
if (
  [
    npm.version,
    mcp.version,
    mcp.packages[0].identifier.split(":").at(-1),
    json("packages/vscode-twinfork/package.json").version,
  ].some((v) => v !== version) ||
  npm.mcpName !== mcp.name ||
  npm.name !== "@uniqueoss/twinfork" ||
  mcp.packages[0].identifier !== "ghcr.io/uniqueopensource/twinfork:" + version
)
  throw Error("Distribution metadata mismatch");
for (const platform of ["linux", "darwin"])
  for (const arch of ["x64", "arm64"]) {
    const target = platform + "-" + arch;
    const name = "TwinFork-" + version + "-" + target;
    const out = join("npm", "native", target);
    mkdirSync(out, { recursive: true });
    const tar = resolve("artifacts", name + ".tar.gz");
    if (!existsSync(resolve("artifacts", name + ".vsix")))
      throw Error("Missing VSIX " + name);
    execFileSync("tar", [
      "-xzf",
      tar,
      "-C",
      out,
      "--strip-components=1",
      name + "/twinfork",
    ]);
    const bin = join(out, "twinfork");
    chmodSync(bin, 0o755);
    if (platform === "linux") {
      const dir = join("images", arch === "x64" ? "amd64" : "arm64");
      mkdirSync(dir, { recursive: true });
      copyFileSync(bin, join(dir, "twinfork"));
    }
  }
cpSync("assets", "npm/assets", { recursive: true });
copyFileSync("LICENSE", "npm/LICENSE");
execFileSync(process.execPath, ["npm/bin/cli.cjs", "--version"], {
  stdio: "inherit",
});
