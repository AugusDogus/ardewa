#!/usr/bin/env bash
set -euo pipefail

usage="usage: scripts/release/sparkle.sh
  Prints a folder holding Sparkle's pinned release (bin/ with its command line tools, and
  Sparkle.framework), downloading and checking it once. SPARKLE_HOME picks the folder (default
  ~/.cache/ardia/sparkle-<version>); SPARKLE_TARBALL names a local copy of the tarball to unpack instead."
case "${1:-}" in -h | --help) echo "$usage"; exit 0 ;; '') ;; *) echo "$usage" >&2; exit 64 ;; esac

sparkle_version=2.9.6
sparkle_sha=52bf9e88cdd972fc0c81501377a880e90d47031bd8ca5462488f843e2609e192
home="${SPARKLE_HOME:-${XDG_CACHE_HOME:-$HOME/.cache}/ardia/sparkle-$sparkle_version}"
die() { echo "error: $*" >&2; exit 1; }

complete() { [ -d "$home/bin" ] && [ -d "$home/Sparkle.framework/Modules" ] && [ -f "$home/.complete" ]; }
if complete; then
  printf '%s\n' "$home"
  exit 0
fi
mkdir -p "$(dirname "$home")"
if [ -z "${ARDIA_SPARKLE_LOCK_HELD:-}" ]; then
  if command -v lockf >/dev/null; then
    exec env ARDIA_SPARKLE_LOCK_HELD=1 lockf -k -t 600 "$home.lock" "${BASH_SOURCE[0]}" "$@"
  elif command -v flock >/dev/null; then
    exec env ARDIA_SPARKLE_LOCK_HELD=1 flock -w 600 "$home.lock" "${BASH_SOURCE[0]}" "$@"
  fi
  die "no lockf or flock to keep two first fetches of Sparkle apart"
fi
if complete; then
  printf '%s\n' "$home"
  exit 0
fi
work="$(mktemp -d "${TMPDIR:-/tmp}/ac-sparkle.XXXXXX")"
trap 'rm -rf "$work"' EXIT
tarball="${SPARKLE_TARBALL:-$work/Sparkle-$sparkle_version.tar.xz}"
if [ -z "${SPARKLE_TARBALL:-}" ]; then
  curl -fsSL --retry 3 -o "$tarball" "https://github.com/sparkle-project/Sparkle/releases/download/$sparkle_version/Sparkle-$sparkle_version.tar.xz" \
    || die "couldn't download Sparkle $sparkle_version"
fi
[ "$(shasum -a 256 "$tarball" | awk '{ print $1 }')" = "$sparkle_sha" ] || die "$(basename "$tarball") doesn't match Sparkle $sparkle_version's pinned SHA-256"
mkdir -p "$work/unpacked"
tar -xJf "$tarball" -C "$work/unpacked" bin Sparkle.framework || die "couldn't unpack $(basename "$tarball")"
[ -d "$work/unpacked/bin" ] && [ -d "$work/unpacked/Sparkle.framework/Modules" ] \
  || die "the Sparkle tarball holds no bin/ or Sparkle.framework"
touch "$work/unpacked/.complete"
rm -rf "$home.partial"
mv "$work/unpacked" "$home.partial"
rm -rf "$home"
mv "$home.partial" "$home"
printf '%s\n' "$home"
