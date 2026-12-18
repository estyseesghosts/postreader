#!/bin/sh
#
# Package the Linux x64 portable build.
#
#   sh scripts/package-linux.sh [--skip-build]
#
# The script builds the release binary, stages the executable with notices,
# and writes dist/mbox-desktop-<version>-linux-x64.tar.gz.

set -eu

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT"

skip_build=0

main() {
  for arg in "$@"; do
    case "$arg" in
      --skip-build)
        skip_build=1
        ;;
      -h | --help)
        printf 'usage: %s [--skip-build]\n' "$0"
        return 0
        ;;
      *)
        printf 'unknown argument: %s\n' "$arg" >&2
        return 2
        ;;
    esac
  done

  if [ "$skip_build" -eq 0 ]; then
    cargo build --release -p mbox-desktop --locked
  fi

  binary="target/release/mbox-desktop"
  if [ ! -x "$binary" ]; then
    printf 'missing %s; run without --skip-build first\n' "$binary" >&2
    return 1
  fi

  # Same as package-windows.ps1: the first version line of Cargo.toml.
  version=$(awk -F'"' '/^version = "/{print $2; exit}' Cargo.toml)
  if [ -z "$version" ]; then
    printf 'could not read the workspace version from Cargo.toml\n' >&2
    return 1
  fi

  name="mbox-desktop-$version-linux-x64"
  stage="dist/$name"
  archive="dist/$name.tar.gz"

  rm -rf "$stage" "$archive"
  mkdir -p "$stage"
  cp "$binary" "$stage/mbox-desktop"
  cp packaging/README-LINUX.txt "$stage/"
  cp packaging/NOTICES.txt "$stage/"
  cp -R packaging/licenses "$stage/licenses"

  tar -czf "$archive" -C dist "$name"

  size=$(du -h "$archive" | cut -f1)
  printf 'packaged %s (%s)\n' "$archive" "$size"
}

main "$@"
