"""Validate real wire messages against the published July 2026 MCP JSON Schema."""

from pathlib import Path
import hashlib
import json
import os
import shutil
import subprocess
import tempfile
import jsonschema

ROOT = Path(__file__).resolve().parents[1]
CLI = Path(os.environ.get("TWINFORK_CLI", ROOT / "target/debug/twinfork")).resolve()
SOURCE = "https://raw.githubusercontent.com/modelcontextprotocol/modelcontextprotocol/main/schema/2026-07-28/schema.json"
DIGEST = "2e3a8972df2154523045cd33e388f8856b3505cbcd7d38d048f3cd3cf6c5d937"
path = os.environ.get("MCP_SCHEMA_FILE")
schema = (
    Path(path).read_bytes()
    if path
    else subprocess.check_output(
        ["curl", "--retry", "3", "-fsSL", "--max-time", "30", SOURCE]
    )
)
assert (
    hashlib.sha256(schema).hexdigest() == DIGEST
), "Review upstream MCP schema changes before updating the pinned hash"
document = json.loads(schema)


def validate(kind, data):
    jsonschema.Draft202012Validator(
        {"$defs": document["$defs"], "$ref": "#/$defs/" + kind}
    ).validate(data)


with tempfile.TemporaryDirectory() as tmp:
    cwd = Path(tmp) / "shop"
    shutil.copytree(ROOT / "examples/shop", cwd)
    for args in [["init"], ["up", "--offline"]]:
        subprocess.run([CLI, *args], cwd=cwd, check=True, stdout=subprocess.DEVNULL)
    meta = {
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {},
    }
    cases = [
        ("server/discover", "Discover", {}),
        ("tools/list", "ListTools", {}),
        (
            "tools/call",
            "CallTool",
            {"name": "inspect_twin_state", "arguments": {"name": "base"}},
        ),
        ("resources/list", "ListResources", {}),
        ("resources/templates/list", "ListResourceTemplates", {}),
        ("resources/read", "ReadResource", {"uri": "twin://forks/base/state"}),
    ]
    lines = []
    for index, (method, kind, params) in enumerate(cases):
        req = {
            "jsonrpc": "2.0",
            "method": method,
            "params": {"_meta": meta, **params},
            "id": index,
        }
        validate(kind + "Request", req)
        lines.append(json.dumps(req))
    raw = subprocess.check_output(
        [CLI, "mcp"], input="\n".join(lines) + "\n", cwd=cwd, text=True, timeout=15
    ).splitlines()
    assert len(raw) == len(cases)
    for index, (line, (method, kind, _)) in enumerate(zip(raw, cases)):
        v = json.loads(line)
        assert v["id"] == index and v["jsonrpc"] == "2.0"
        validate(kind + "Result", v["result"])
        print(method, "request and result valid")
