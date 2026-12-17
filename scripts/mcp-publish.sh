#!/usr/bin/env bash
set -euo pipefail
version=v1.8.1
file=mcp-publisher_linux_amd64.tar.gz
base="https://github.com/modelcontextprotocol/registry/releases/download/$version"
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
curl -fsSL "$base/$file" -o "$dir/$file"
curl -fsSL "$base/$file.sigstore.json" -o "$dir/bundle"
cosign verify-blob --bundle "$dir/bundle" \
  --certificate-identity "https://github.com/modelcontextprotocol/registry/.github/workflows/release.yml@refs/tags/$version" \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com "$dir/$file"
tar xzf "$dir/$file" -C "$dir" mcp-publisher
"$dir/mcp-publisher" login github-oidc
"$dir/mcp-publisher" publish
