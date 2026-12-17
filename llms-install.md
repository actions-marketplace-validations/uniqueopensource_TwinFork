# Install TwinFork in Cline

This example runs a local checkout in a private folder with synthetic orders. It does not read your application directory, use production credentials or need Docker. It installs the published TwinFork CLI and registers one stdio server named `twinfork` in Cline.

Use Bash with Cline CLI 3.0.77, curl, tar and shasum on Linux with glibc 2.39 or newer and OpenSSL 3, or macOS with Homebrew OpenSSL 3. On Windows use the Linux CLI in WSL2. Run the block once. It refuses to reuse an existing sample folder. If Cline already has a server named `twinfork`, check its location before changing the configuration.

```bash
set -euo pipefail
umask 077
command -v cline >/dev/null
root="$HOME/.local/share/TwinFork/0.1.0"
case "$(uname -s)/$(uname -m)" in
  Linux/x86_64)       platform=linux-x64 ;;
  Linux/aarch64|Linux/arm64) platform=linux-arm64 ;;
  Darwin/x86_64)      platform=darwin-x64 ;;
  Darwin/arm64)       platform=darwin-arm64 ;;
  *) echo "Unsupported computer" >&2; exit 1 ;;
esac
case "$platform" in
  darwin-arm64) checksum=5bf885814fb5e738d8ceb362d4e6cd7fcd2c50533cbb10bd488d2442adec80a8 ;;
  darwin-x64) checksum=68e359927690533d130a36ff225a5626dda9dfc4c4da1f4fdd7308785e8f0251 ;;
  linux-arm64) checksum=0d2b9a5f2cb1ca865b14b786e6875cbf784ffb43ce04093a3427459b7ff5eeac ;;
  linux-x64) checksum=ba2b9ca97f89d4a80c768e59d80ec267e505ada2c90cb7e77a44c6ecae807f6f ;;
esac
archive="TwinFork-0.1.0-$platform"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
curl -fsSL --proto '=https' --proto-redir '=https' --max-time 180 --retry 2 \
  "https://github.com/uniqueopensource/TwinFork/releases/download/v0.1.0/$archive.tar.gz" -o "$work/cli.tar.gz"
(cd "$work" && printf '%s  cli.tar.gz\n' "$checksum" | shasum -a 256 -c -)
mkdir -p "$(dirname "$root")"
mkdir "$root"
tar -xzf "$work/cli.tar.gz" -C "$root" --strip-components=1 "$archive/twinfork" "$archive/examples/shop"
bin="$root/twinfork"
shop="$root/examples/shop"
"$bin" --version
"$bin" -C "$shop" init --quiet
"$bin" -C "$shop" up --offline --quiet
"$bin" -C "$shop" verify base
cline mcp install --yes --json twinfork -- "$bin" -C "$shop" mcp
```

Restart Cline and check that TwinFork exposes ten tools. Ask it to call `inspect_twin_state` with `name` set to `base`. For a separate test, create a fork called `cart` with `fork_stack`, then run `verify_invariants` on `cart`. Do not pass an application command or real credentials.

The desktop extension can also use the same executable and arguments in its MCP server settings. Select the absolute `twinfork` path under the folder above, followed by `-C`, the absolute path of `examples/shop`, and `mcp`. Leave automatic tool approvals off.

To unregister, run `cline mcp uninstall twinfork`. The sample data stays under `~/.local/share/TwinFork/0.1.0`. Keep any recordings you still need.
