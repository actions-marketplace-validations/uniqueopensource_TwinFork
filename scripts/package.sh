#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release --locked --workspace
npm run build
version=$(node -p "require('./package.json').version")
case "$(uname -m)" in
  x86_64) arch=x64 ;;
  arm64|aarch64) arch=arm64 ;;
  *) echo "Unsupported architecture" >&2; exit 2 ;;
esac
os=$(uname -s | tr '[:upper:]' '[:lower:]')
target="$os-$arch"
dir="TwinFork-$version-$target"
out="$PWD/artifacts"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"; rm -f packages/vscode-twinfork/bin/twinfork' EXIT
mkdir -p "$out" "$tmp/$dir/scripts"
cp target/release/twinfork README.md LICENSE CONTRIBUTING.md "$tmp/$dir/"
cp -r examples docs schemas assets "$tmp/$dir/"
cp scripts/demo.sh "$tmp/$dir/scripts/"
tar -C "$tmp" -czf "$out/$dir.tar.gz" "$dir"
mkdir -p packages/vscode-twinfork/bin
cp target/release/twinfork packages/vscode-twinfork/bin/twinfork
(cd packages/vscode-twinfork && ../../node_modules/.bin/vsce package --target "$target" --baseImagesUrl https://raw.githubusercontent.com/uniqueopensource/TwinFork/HEAD/packages/vscode-twinfork --no-dependencies -o "$out/$dir.vsix")

