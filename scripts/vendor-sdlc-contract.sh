#!/bin/sh
# Usage: scripts/vendor-sdlc-contract.sh --check | <contract-checkout> <commit>
scripts=$(dirname "$0")
exec cargo run --quiet --locked --manifest-path "$scripts/sdlc-vendor/Cargo.toml" -- "$scripts/../vendor" "$@"
