#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
src=clients/JetBrains
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/sdk" "$work/classes" "$work/TwinFork/lib" "$work/test" artifacts/clients
sdk="$work/sdk"
export sdk
download_jar() {
  local digest="$1" file="$2" url="$3"
  if [[ -n "${TWINFORK_SDK:-}" ]]; then
    cp "$TWINFORK_SDK/$file" "$sdk/$file"
  else
    curl --proto '=https' --proto-redir '=https' --fail --silent --show-error --location --retry 3 --max-time 180 "$url" -o "$sdk/$file"
  fi
  echo "$digest  $sdk/$file" | sha256sum -c -
}
export -f download_jar
xargs -P 5 -n 3 bash -c 'download_jar "$@"' _ < "$src/sdk.lock"
javac --release 21 -proc:none -encoding UTF-8 -cp "$sdk/*" -d "$work/classes" "$src"/src/*.java
jar --create --file "$work/TwinFork/lib/TwinFork.jar" -C "$work/classes" . -C "$src/resources" . LICENSE
javac --release 21 -proc:none -cp "$work/TwinFork/lib/*" -d "$work/test" tests/JetBrains.java
cp -R examples/shop "$work/Test Shop"
java -cp "$work/test:$work/TwinFork/lib/*" com.uniqueoss.twinfork.JetBrains "${TWINFORK_CLI:?Set TWINFORK_CLI to the released CLI}" "$work/Test Shop"
out="$PWD/artifacts/clients/TwinForkJetBrains.zip"
(cd "$work" && zip -q -r "$out" TwinFork)
