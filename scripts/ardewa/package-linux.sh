#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'USAGE'
Usage: scripts/ardewa/package-linux.sh [--out DIR] [--release FILE]
Builds Ardewa for Linux x86-64: Ardia's last Linux release (0.2.50-nightly.1, with its
Chromium engine) carrying this checkout's interface, as Ardewa-<commit>-linux-x64.tar.xz.
Install it like Ardia's own package:
  tar -xJf Ardewa-<commit>-linux-x64.tar.xz && sudo ardia/install.sh
The AI companion lands beside it as PREFIX/lib/ardia/ardewa-ai (docs/ardewa.md).
Needs Node 24+ and the workspace installed (pnpm install --frozen-lockfile).
  --out DIR       where the package goes (default dist/ardewa)
  --release FILE  an already downloaded Ardia-0.2.50-nightly.1-linux-x64.tar.xz
                  (default: downloaded once into ~/.cache/ardewa and checked)
USAGE
}

release_name=Ardia-0.2.50-nightly.1-linux-x64.tar.xz
release_url="https://github.com/ardia-browser/ardia/releases/download/v0.2.50-nightly.1/$release_name"
release_sha256=576f23ff8d48029a360b5e3ce80e95480a12d9c48d7fa028728e47065075be33

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
out="$root/dist/ardewa"
release=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --out) out=$(realpath -m -- "${2:?--out needs a folder}"); shift 2 ;;
    --release) release=$(realpath -- "${2:?--release needs a file}"); shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) usage >&2; exit 2 ;;
  esac
done

if [[ -z "$release" ]]; then
  cache="${XDG_CACHE_HOME:-$HOME/.cache}/ardewa"
  mkdir -p "$cache"
  release="$cache/$release_name"
  if [[ ! -f "$release" ]]; then
    echo "Downloading $release_name"
    curl -fL --retry 3 -o "$release.part" "$release_url"
    mv "$release.part" "$release"
  fi
fi
echo "$release_sha256  $release" | sha256sum -c --quiet - || { echo "$release isn't the release Ardewa was built against" >&2; exit 1; }

vite="$root/node_modules/.bin/vite"
[[ -x "$vite" ]] || { echo "Install the workspace first: pnpm install --frozen-lockfile" >&2; exit 1; }
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
echo "Building the interface"
ui="$work/ui"
(cd "$root/apps/desktop" && "$vite" build --mode linux --logLevel warn --outDir "$ui" --emptyOutDir)
[[ -f "$ui/index.html" ]] || { echo "The interface build left no $ui/index.html" >&2; exit 1; }

commit=$(git -C "$root" rev-parse --short=10 HEAD)
dirty=$(git -C "$root" status --porcelain --untracked-files=no | head -c1)
label="$commit${dirty:+-dirty}"
tar -xJf "$release" -C "$work"
lib="$work/ardia/lib/ardia"
[[ -d "$lib/ardia-ui" ]] || { echo "$release_name has no lib/ardia/ardia-ui" >&2; exit 1; }
rm -rf "$lib/ardia-ui"
cp -R "$ui" "$lib/ardia-ui"
printf 'commit=%s\nbuilt=%s\nengine=%s\n' "$label" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$release_name" > "$lib/ARDEWA"
install -m 0755 "$root/scripts/ardewa/ardewa-ai" "$lib/ardewa-ai"
install -m 0644 "$root/scripts/ardewa/ardewa-ai.service" "$lib/ardewa-ai.service"

mkdir -p "$out"
package="$out/Ardewa-$label-linux-x64.tar.xz"
XZ_OPT="${XZ_OPT:--T0}" tar -cJf "$package" -C "$work" ardia
echo "$package"
sha256sum "$package" | cut -d' ' -f1
