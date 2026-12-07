#!/usr/bin/env bash
# Build core's embed worker (search by meaning, D115) into src-tauri/binaries/ under the
# sidecar name that tauri's externalBin expects.
#   scripts/build-embed-worker.sh
#
# The worker comes from upstream silverstein/minutes at the commit that
# vendor/minutes-core/Cargo.toml names, so it speaks the same protocol as the vendored core.
# Its build.rs downloads and builds a pinned llama.cpp with cmake, so the first build needs
# the network, cmake and about three minutes.
#
# tauri.conf.json does not list the worker yet: that needs the maintainer's approval (D115).
# Until then, run Margin with MINUTES_EMBED_WORKER=<path printed below>.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
commit="$(sed -nE 's/^commit = "([0-9a-f]{40})"$/\1/p' "$root/vendor/minutes-core/Cargo.toml")"
if [[ -z "$commit" ]]; then
  echo "No upstream commit in vendor/minutes-core/Cargo.toml" >&2
  exit 1
fi
triple="$(rustc -vV | sed -n 's/^host: //p')"
work="$(mktemp -d)"
git -C "$work" init -q
git -C "$work" remote add origin https://github.com/silverstein/minutes
git -C "$work" fetch -q --depth 1 origin "$commit"
git -C "$work" checkout -q FETCH_HEAD
# The worker's own lock file pins its dependencies. --locked refuses to change it.
cargo build --release --locked --manifest-path "$work/crates/embed-worker/Cargo.toml" --target-dir "$work/target"
mkdir -p "$root/src-tauri/binaries"
out="$root/src-tauri/binaries/minutes-embed-worker-$triple"
cp "$work/target/release/minutes-embed-worker" "$out"
echo "$out"
