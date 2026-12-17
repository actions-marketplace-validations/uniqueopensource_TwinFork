"""Validate the actual client manifests and package their distributable folders."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import zipfile

from jsonschema import Draft202012Validator

out = Path("artifacts/clients").resolve()
out.mkdir(exist_ok=True, parents=True)
clients = Path("clients")
schemas = Path(os.environ["AGENT_SCHEMAS"])
native = Path(os.environ["TWINFORK_NATIVE"])
version = json.loads(Path("package.json").read_text())["version"]
files = {
    "Claude": (".claude-plugin/plugin.json", ".mcp.json"),
    "Cursor": (".cursor-plugin/plugin.json", "mcp.json"),
    "Agent": ("plugin.json", "mcp.json"),
    "Antigravity": ("plugin.json", "mcp_config.json"),
}
image = "ghcr.io/uniqueopensource/twinfork@sha256:79e0297f4cd8bec324ef74414448840da54f95dbd3feede2fd2f7e6e1c34e4b9"


def run(*args):
    subprocess.run(args, check=True, timeout=150)


def check(value, message):
    if not value:
        raise ValueError(message)


def read(path):
    return json.loads(Path(path).read_text())


run("claude", "plugin", "validate", "--strict", ".claude-plugin/marketplace.json")
run("claude", "plugin", "validate", "--strict", "--profile", "directory", "clients/Claude")
run("agy", "plugin", "validate", "--strict", "clients/Antigravity")
for kind in ("plugin", "mcp"):
    schema = read(schemas / (kind + ".schema.json"))
    Draft202012Validator(schema).validate(read(clients / "Agent" / (kind + ".json")))

for app, (meta, config) in files.items():
    root = clients / app
    manifest = read(root / meta)
    check(manifest["version"] == version and manifest["name"] == "twinfork", app)
    entry = read(root / config)["mcpServers"]["twinfork"]
    check(entry["command"] == "docker" and entry.get("type", "stdio") == "stdio", app)
    check(entry["args"] == ["run", "--rm", "-i", "--network", "none", image], app)
    with zipfile.ZipFile(out / ("TwinFork" + app + ".zip"), "w", zipfile.ZIP_DEFLATED) as archive:
        for file in (meta, config, "icon.png", "README.md"):
            archive.write(root / file, file)
        archive.write("LICENSE", "LICENSE")

with tempfile.TemporaryDirectory() as tmp:
    stage = Path(tmp) / "desktop"
    shutil.copytree(clients / "Desktop", stage)
    shutil.copytree("examples/shop", stage / "shop")
    shutil.copy("LICENSE", stage)
    desktop = read(stage / "manifest.json")
    check(desktop["version"] == version, "Wrong MCPB version")
    tools = read("crates/twinfork-mcp/tools.json")
    check([x["name"] for x in desktop["tools"]] == [x["name"] for x in tools], "Stale MCPB tool list")
    for target in ("linux-x64", "linux-arm64", "darwin-x64", "darwin-arm64"):
        destination = stage / "native" / target
        destination.mkdir(parents=True)
        shutil.copy2(native / target / "twinfork", destination)
    bundle = out / "TwinFork.mcpb"
    run("mcpb", "validate", stage / "manifest.json")
    run("mcpb", "pack", stage, bundle)
    unpacked = Path(tmp) / "unpacked"
    run("mcpb", "unpack", bundle, unpacked)
    run("node", "tests/client.mjs", "desktop", unpacked / "server.cjs")
    # Check an uninitialized user folder is rejected without changing its contents.
    empty = Path(tmp) / "empty"
    empty.mkdir()
    attempt = subprocess.run(["node", unpacked / "server.cjs"], input=b"", capture_output=True,
                             timeout=10, env={**os.environ, "TWINFORK_PROJECT": str(empty)})
    check(attempt.returncode != 0 and not any(empty.iterdir()) and not attempt.stdout,
          "Uninitialized project was not rejected")
