#!/usr/bin/env bash
set -euo pipefail

usage="usage: scripts/release/launch-check.sh <exported Ardia.app>"
app="${1:?$usage}"
. "$(dirname "$0")/lib.sh"

echo "==> Launch check"
check_data="$(mktemp -d "${TMPDIR:-/tmp}/ac-release.XXXXXX")"
cleanup() {
  node --input-type=module -e '
import { pathToFileURL } from "node:url";
const { attach } = await import(pathToFileURL(process.argv[1]).href);
try { await attach(process.argv[2]).quit({ graceful: false }); } catch {}
' "$root/scripts/lib/instance.mjs" "$check_data" >/dev/null 2>&1 || true
  rm -rf "$check_data"
}
trap cleanup EXIT
launched="$(node --input-type=module -e '
import { pathToFileURL } from "node:url";
const { launch } = await import(pathToFileURL(process.argv[1]).href);
const instance = await launch(process.argv[2], { data: process.argv[3], js: "none", ready: false });
console.log(`pid ${instance.pid} port ${instance.port} data ${instance.data} log ${instance.log}`);
' "$root/scripts/lib/instance.mjs" "$app" "$check_data")" || die "the app didn't start"
check_port="$(sed -n 's/^pid [0-9]* port \([0-9]*\) .*/\1/p' <<<"$launched")"
ubo_ok=0
if node "$root/scripts/lib/ubo-ready.mjs" "$check_port" 90; then ubo_ok=1; fi
sleep 5
node --input-type=module -e '
import { pathToFileURL } from "node:url";
const { attach } = await import(pathToFileURL(process.argv[1]).href);
const instance = attach(process.argv[2]);
await instance.quit({ graceful: true });
' "$root/scripts/lib/instance.mjs" "$check_data" >/dev/null || die "the app quit before the check ended"
codesign --verify --deep --strict "$app" || die "running the app changed its bundle"
[ "$ubo_ok" = 1 ] || die "uBlock Origin wasn't ready and blocking in the exported app (90 s)"
