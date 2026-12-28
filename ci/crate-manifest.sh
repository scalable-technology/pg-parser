#!/usr/bin/env bash
# Prints the packaged pg-parser crate's files, one "sha256  path" line each,
# sorted by path. Run it after `cargo package -p pg-parser`.
#
# The .crate's own digest is not compared: its tar and gzip headers hold
# timestamps that differ between two checkouts of one commit. The files inside
# do not, so two jobs that package the same source print the same manifest.
set -euo pipefail

metadata="$(cargo metadata --no-deps --format-version 1)"
version="$(jq -r '.packages[] | select(.name == "pg-parser") | .version' <<<"$metadata")"
target="$(jq -r '.target_directory' <<<"$metadata")"
crate="$target/package/pg-parser-$version.crate"

dir="$(mktemp -d)"
trap 'rm -rf "$dir"' EXIT
tar -xzf "$crate" -C "$dir"
cd "$dir"
# An empty or misnamed archive would print an empty manifest, and two empty
# manifests compare equal.
test -f "pg-parser-$version/Cargo.toml"
find . -type f -print0 | LC_ALL=C sort -z | xargs -0 sha256sum
