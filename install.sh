#!/bin/sh
# Run from a release you trust. Requires cosign, curl and tar.
set -eu
version=0.1.0
repo=uniqueopensource/TwinFork
case "$(uname -s)" in
  Linux) os=linux ;;
  Darwin) os=darwin ;;
  *) echo "TwinFork needs Linux or macOS" >&2; exit 2 ;;
esac
case "$(uname -m)" in
  x86_64) arch=x64 ;;
  arm64|aarch64) arch=arm64 ;;
  *) echo "Unsupported architecture" >&2; exit 2 ;;
esac
for tool in cosign curl tar install; do
  command -v "$tool" >/dev/null || { echo "Install $tool first" >&2; exit 2; }
done
dir=${TWINFORK_BIN_DIR:-"$HOME/.local/bin"}
stem=TwinFork-$version-$os-$arch
url=https://github.com/$repo/releases/download/v$version
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
trap 'exit 1' HUP INT TERM
for suffix in tar.gz tar.gz.sigstore.json; do
  curl --proto '=https' --proto-redir '=https' -fsSL --retry 3 "$url/$stem.$suffix" -o "$tmp/$stem.$suffix"
done
cosign verify-blob --bundle "$tmp/$stem.tar.gz.sigstore.json" \
  --certificate-identity "https://github.com/$repo/.github/workflows/release.yml@refs/tags/v$version" \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com "$tmp/$stem.tar.gz"
tar -xzf "$tmp/$stem.tar.gz" -C "$tmp" "$stem/twinfork"
test "$("$tmp/$stem/twinfork" --version)" = "twinfork $version"
mkdir -p "$dir"
install -m 0755 "$tmp/$stem/twinfork" "$dir/twinfork"
echo "Installed TwinFork $version in $dir"
