#!/usr/bin/env bash
# Exercise each client's real plugin installer without touching a developer's profile.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d "$HOME/TwinForkTest.XXXXXXXX")"
trap 'rm -rf "$work"' EXIT
export HOME="$work/home" CODEX_HOME="$work/codex" CLAUDE_CONFIG_DIR="$work/claude"
export CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1
export XDG_DATA_HOME="$HOME/.local/share" XDG_CONFIG_HOME="$HOME/.config"
mkdir -p "$HOME" "$CODEX_HOME" "$work/project"
cd "$work/project"
version="$(jq -er '.version' "$root/package.json")"
plugin=twinfork@uniqueoss

codex plugin marketplace add "$root"
codex plugin list --marketplace uniqueoss --available --json |
  jq -e --arg id "$plugin" 'any(.available[]; .pluginId == $id and .installed == false and .installPolicy == "AVAILABLE")'
codex plugin add "$plugin" --json > codex.json
codex plugin list --marketplace uniqueoss --json |
  jq -e --arg id "$plugin" --arg v "$version" 'any(.installed[]; .pluginId == $id and .version == $v and .enabled)'
agent="$(jq -er '.installedPath' codex.json)"
cmp "$agent/plugin.json" "$root/clients/Agent/plugin.json"
cmp "$agent/mcp.json" "$root/clients/Agent/mcp.json"

claude plugin marketplace add "$root"
claude plugin install "$plugin"
claude plugin list --json > claude.json
installed="$(jq -er --arg id "$plugin" --arg v "$version" \
  '.[] | select(.id == $id and .version == $v and .enabled) | .installPath' claude.json)"
cmp "$installed/.claude-plugin/plugin.json" "$root/clients/Claude/.claude-plugin/plugin.json"
cmp "$installed/.mcp.json" "$root/clients/Claude/.mcp.json"
echo "Codex and Claude Code installed $plugin $version with matching MCP settings."
