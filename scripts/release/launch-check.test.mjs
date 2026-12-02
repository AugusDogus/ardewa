import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "../..");

function walk(dir) {
  if (!existsSync(dir)) return [];
  const files = [];
  for (const entry of readdirSync(dir)) {
    const full = join(dir, entry);
    const stat = statSync(full);
    if (stat.isDirectory()) files.push(...walk(full));
    else if (!entry.endsWith(".test.mjs")) files.push(full);
  }
  return files;
}

test("release scripts and workflows only invoke local scripts that exist", () => {
  const rootRefPattern = /(?:\$root|\$harness_root|\$REPO)\/((?:scripts|\.github|\.claude|packages|apps|crates|engine|infra)\/[\w./-]+)/g;
  const relRefPattern = /(\$(?:here|stages))\/([\w./-]+)/g;
  const optional = new Set(["scripts/.notary.env"]);
  const missing = [];
  for (const folder of ["scripts/release", ".github/release", ".github/workflows", ".claude/skills/release/scripts"]) {
    for (const file of walk(join(root, folder))) {
      const lines = readFileSync(file, "utf8").split("\n");
      lines.forEach((line, index) => {
        for (const match of line.matchAll(rootRefPattern)) {
          const rel = match[1];
          if (optional.has(rel)) continue;
          if (!existsSync(join(root, rel))) missing.push(`${file.slice(root.length + 1)}:${index + 1} -> ${rel}`);
        }
        for (const match of line.matchAll(relRefPattern)) {
          const [, baseVar, rel] = match;
          const baseDir = baseVar === "$stages" ? join(root, "scripts/release") : dirname(file);
          const resolved = join(baseDir, rel);
          if (!existsSync(resolved)) missing.push(`${file.slice(root.length + 1)}:${index + 1} -> ${baseVar}/${rel}`);
        }
      });
    }
  }
  assert.deepEqual(missing, []);
});

test("launch-check.sh launches, checks uBlock Origin, quits cleanly, and verifies codesign", () => {
  const fixture = mkdtempSync(join(tmpdir(), "ac-launch-check-"));
  mkdirSync(join(fixture, "scripts/release"), { recursive: true });
  mkdirSync(join(fixture, "scripts/lib"), { recursive: true });
  mkdirSync(join(fixture, "bin"), { recursive: true });
  mkdirSync(join(fixture, "Ardia.app"), { recursive: true });
  copyFileSync(join(root, "scripts/release/launch-check.sh"), join(fixture, "scripts/release/launch-check.sh"));
  copyFileSync(join(root, "scripts/release/lib.sh"), join(fixture, "scripts/release/lib.sh"));
  copyFileSync(join(root, "scripts/lib/releases.sh"), join(fixture, "scripts/lib/releases.sh"));

  const events = join(fixture, "events.log");
  writeFileSync(join(fixture, "scripts/lib/instance.mjs"), `
import { appendFileSync, existsSync, writeFileSync } from "node:fs";
import { join } from "node:path";
const events = ${JSON.stringify(events)};
export async function launch(app, opts) {
  appendFileSync(events, \`launch:\${app}:\${opts.js}:\${opts.ready}\\n\`);
  writeFileSync(join(opts.data, "instance.json"), JSON.stringify({ pid: 4242, port: 49152 }));
  return { pid: 4242, port: 49152, data: opts.data, log: join(opts.data, "app.out.log") };
}
export function attach(dir) {
  if (process.env.FAKE_APP_GONE === "1" || !existsSync(join(dir, "instance.json"))) {
    throw new Error("gone");
  }
  return {
    async quit({ graceful }) {
      appendFileSync(events, \`quit:\${graceful}\\n\`);
      return { how: graceful ? "quit" : "SIGKILL" };
    },
  };
}
`);
  writeFileSync(join(fixture, "scripts/lib/ubo-ready.mjs"), `
import { appendFileSync } from "node:fs";
appendFileSync(${JSON.stringify(events)}, \`ubo:\${process.argv[2]}:\${process.argv[3]}\\n\`);
process.exit(process.env.FAKE_UBO_FAIL === "1" ? 1 : 0);
`);
  const stub = (name, body) => {
    const file = join(fixture, "bin", name);
    writeFileSync(file, `#!/usr/bin/env bash\n${body}\n`);
    chmodSync(file, 0o755);
  };
  stub("codesign", `printf "codesign:%s\\n" "$*" >> ${JSON.stringify(events)}`);
  stub("sleep", `printf "sleep:%s\\n" "$*" >> ${JSON.stringify(events)}`);

  const runCheck = (extraEnv = {}) => spawnSync("bash", [join(fixture, "scripts/release/launch-check.sh"), join(fixture, "Ardia.app")], {
    encoding: "utf8",
    env: { ...process.env, PATH: `${join(fixture, "bin")}:${process.env.PATH}`, ...extraEnv },
  });

  const ok = runCheck();
  assert.equal(ok.status, 0, ok.stdout + ok.stderr);
  const log = readFileSync(events, "utf8").trim().split("\n");
  assert.deepEqual(log.slice(0, 5), [
    `launch:${join(fixture, "Ardia.app")}:none:false`,
    "ubo:49152:90",
    "sleep:5",
    "quit:true",
    `codesign:--verify --deep --strict ${join(fixture, "Ardia.app")}`,
  ]);

  const gone = runCheck({ FAKE_APP_GONE: "1" });
  assert.notEqual(gone.status, 0);
  assert.match(gone.stderr, /the app quit before the check ended/);

  const uboFail = runCheck({ FAKE_UBO_FAIL: "1" });
  assert.notEqual(uboFail.status, 0);
  assert.match(uboFail.stderr, /uBlock Origin wasn't ready and blocking/);
});
