import { build } from "esbuild";
const options = {
  bundle: true,
  platform: "node",
  target: "node20",
  format: "cjs",
  logLevel: "info",
  legalComments: "linked",
};
await Promise.all([
  build({
    ...options,
    entryPoints: ["packages/github-action/src/main.ts"],
    outfile: "packages/github-action/dist/index.js",
    minify: true,
  }),
  ...["extension", "host", "browser"].map((k) =>
    build({
      ...options,
      platform: k === "extension" ? "node" : "browser",
      entryPoints: ["packages/vscode-twinfork/src/" + k + ".ts"],
      outfile: "packages/vscode-twinfork/dist/" + k + ".js",
      loader: { ".webp": "dataurl" },
      external: ["vscode"],
    }),
  ),
]);
