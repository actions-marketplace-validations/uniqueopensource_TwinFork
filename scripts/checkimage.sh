#!/usr/bin/env bash
set -euo pipefail
image=${1:?specify the local Docker image}
docker run --rm "$image" --version | grep -Fx "twinfork 0.1.0"
docker run --rm -i --network none "$image" <<'JSON' | jq -es 'length == 2 and .[0].result.serverInfo.version == "0.1.0" and (.[1].result.tools|length>0)'
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"smoke","version":"1"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}
JSON
