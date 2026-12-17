#!/usr/bin/env bash
set -eu
here=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
bin="$here/twinfork"
if [ ! -x "$bin" ]; then bin="$here/target/release/twinfork"; fi
if [ ! -x "$bin" ]; then bin="$here/target/debug/twinfork"; fi
if [ ! -x "$bin" ]; then bin=$(command -v twinfork); fi
example=$(mktemp -d)
cp -r "$here/examples/shop/." "$example/"
cd "$example"
printf 'Demo workspace  %s\n' "$example"
"$bin" init --quiet
"$bin" up --offline --quiet
"$bin" fork checkout --offline --quiet
"$bin" verify checkout
"$bin" inject checkout --fail-http api.stripe.com:502 --quiet
if "$bin" diff base checkout; then echo "Expected an injected failure"; exit 1; else test "$?" = 1; fi
"$bin" shrink .twinfork/bundles/checkout.twin
"$bin" replay .twinfork/bundles/checkout.min.twin
"$bin" reset checkout --quiet
"$bin" verify checkout

