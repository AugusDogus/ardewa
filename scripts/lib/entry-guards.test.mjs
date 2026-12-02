import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..");

const GUARDED = [
  "apps/browser/scripts/consentReach.mjs",
  "apps/browser/scripts/perf/js-bench.mjs",
  "apps/browser/scripts/perf/ratchet.mjs",
  "apps/browser/scripts/perf/seed.mjs",
  "apps/phone/scripts/android-version.ts",
  "apps/phone/scripts/bundle-export.ts",
  "apps/phone/scripts/bundle-guard.ts",
  "apps/phone/scripts/phone-sync-relay.mjs",
  "engine/ardiacore-linux/tests/sync_reference.mjs",
  "scripts/lib/release-note.mjs",
];

const guardLine = (file) => readFileSync(join(root, file), "utf8").split("\n").find((line) => /^if \(.*process\.argv\[1\]/.test(line)) ?? "";

test("every main-module guard checks that argv[1] exists before resolving it, and resolves it before comparing", () => {
  for (const file of GUARDED) {
    const line = guardLine(file);
    const exists = line.search(/existsSync\(process\.argv\[1\]\)/);
    const resolves = line.search(/realpathSync\(process\.argv\[1\]\)/);
    assert.ok(exists > 0 && resolves > exists, `${file}: ${line}`);
  }
});

test("importing a script while the process's first argument is a path that doesn't exist neither throws nor runs its main", () => {
  const missing = join(root, "no-such-dir-for-entry-guards");
  for (const file of GUARDED) {
    const run = spawnSync(process.execPath, ["--no-warnings", "--input-type=module", "-e", `await import(${JSON.stringify(join(root, file))}); console.log("imported");`, missing], { encoding: "utf8", timeout: 30_000 });
    assert.doesNotMatch(run.stderr, /ENOENT[^\n]*no-such-dir-for-entry-guards/, `${file}: ${run.stderr.slice(0, 400)}`);
    if (run.status === 0) assert.match(run.stdout, /imported\s*$/, file);
  }
});
