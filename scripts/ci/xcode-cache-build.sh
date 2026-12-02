#!/usr/bin/env bash
set -euo pipefail
build=$(xcodebuild -version | awk '/Build version/ { print $3 }')
[[ "$build" =~ ^[0-9A-Za-z]+$ ]] || {
  printf "::error::couldn't read Xcode's build version (got '%s'), which keys the build cache\n" "$build" >&2
  exit 1
}
printf 'build=%s\n' "$build" >> "$GITHUB_OUTPUT"
