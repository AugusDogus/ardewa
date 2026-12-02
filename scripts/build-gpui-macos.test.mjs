import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const bundler = join(root, "scripts/build-gpui-macos.sh");
const onMac = { skip: process.platform !== "darwin" && "the bundler packages a macOS app and runs only on a Mac" };

function dryRun(t, ...extra) {
  const out = mkdtempSync(join(tmpdir(), "gpui-bundle-"));
  t.after(() => rmSync(out, { recursive: true, force: true }));
  const result = spawnSync("bash", [bundler, "--dry-run", "--no-framework", "--skip-build", "--out", out, ...extra], {
    cwd: root,
    encoding: "utf8",
    env: { ...process.env, CARGO_TARGET_DIR: join(out, "target") },
  });
  assert.equal(result.status, 0, result.stderr);
  return result.stdout;
}

function makeFakeTools(binDir, { failActool = false } = {}) {
  const writeTool = (name, body) => {
    const file = join(binDir, name);
    writeFileSync(file, `#!/usr/bin/env bash\nset -euo pipefail\n${body}\n`);
    chmodSync(file, 0o755);
  };
  writeTool(
    "xcrun",
    `if [[ "\${1:-}" == actool ]]; then
  shift
  ${failActool ? "exit 1" : ""}
  out_dir=""
  app_icon=""
  while [[ $# -gt 0 ]]; do
    case "$1" in
      --compile) out_dir="$2"; shift 2 ;;
      --app-icon) app_icon="$2"; shift 2 ;;
      *) shift ;;
    esac
  done
  printf fake-car-%s "$app_icon" > "$out_dir/Assets.car"
  printf fake-icns-%s "$app_icon" > "$out_dir/$app_icon.icns"
  exit 0
fi
exit 1`,
  );
  writeTool("iconutil", `out=""\nwhile [[ $# -gt 0 ]]; do [[ "$1" == -o ]] && { out="$2"; shift 2; } || shift; done\nprintf flat-icns > "$out"`);
  writeTool("otool", `echo "@executable_path/../Frameworks"`);
  writeTool("install_name_tool", `exit 0`);
  writeTool("codesign", `exit 0`);
  writeTool("curl", `exit 1`);
}

function realPackage(t, extra, opts = {}) {
  const work = mkdtempSync(join(tmpdir(), "gpui-real-"));
  t.after(() => rmSync(work, { recursive: true, force: true }));
  const target = join(work, "target");
  const debugDir = join(target, "debug");
  const binDir = join(work, "bin");
  const out = join(work, "out");
  mkdirSync(debugDir, { recursive: true });
  mkdirSync(binDir, { recursive: true });
  writeFileSync(join(debugDir, "ardia"), "stub-ardia");
  writeFileSync(join(debugDir, "ardia-plugin-host"), "stub-host");
  chmodSync(join(debugDir, "ardia"), 0o755);
  chmodSync(join(debugDir, "ardia-plugin-host"), 0o755);
  makeFakeTools(binDir, opts);
  const result = spawnSync("bash", [bundler, "--no-framework", "--skip-build", "--out", out, ...extra], {
    cwd: root,
    encoding: "utf8",
    env: { ...process.env, CARGO_TARGET_DIR: target, PATH: `${binDir}:${process.env.PATH}` },
  });
  assert.equal(result.status, 0, result.stderr);
  return { app: join(out, "Ardia.app"), stderr: result.stderr };
}

function plistValue(app, key) {
  const result = spawnSync("/usr/libexec/PlistBuddy", ["-c", `Print :${key}`, join(app, "Contents/Info.plist")], {
    encoding: "utf8",
  });
  return result.status === 0 ? result.stdout.trim() : null;
}

test("a release bundle compiles AppIcon.icon into its asset catalog, so the icon follows the Dark, Clear and Tinted styles", onMac, (t) => {
  const steps = dryRun(t, "--brand", "release");
  assert.match(steps, /actool --compile .* --app-icon AppIcon .*crates\/ardia-app\/resources\/AppIcon\.icon/);
  assert.doesNotMatch(steps, /Ardia\\? Dev/);
});

test("a dev bundle compiles the Debug icon instead and is named Ardia Dev", onMac, (t) => {
  const steps = dryRun(t);
  assert.match(steps, /actool --compile .* --app-icon AppIcon-Dev .*crates\/ardia-app\/resources\/AppIcon-Dev\.icon/);
  assert.match(steps, /CFBundleDisplayName -string Ardia\\ Dev/);
});

test("real release packaging copies Assets.car and AppIcon.icns and sets both icon keys in Info.plist", onMac, (t) => {
  const { app } = realPackage(t, ["--brand", "release"]);
  const resources = join(app, "Contents/Resources");
  assert.equal(readFileSync(join(resources, "Assets.car"), "utf8"), "fake-car-AppIcon");
  assert.equal(readFileSync(join(resources, "AppIcon.icns"), "utf8"), "fake-icns-AppIcon");
  assert.equal(plistValue(app, "CFBundleDisplayName"), "Ardia");
  assert.equal(plistValue(app, "CFBundleIconFile"), "AppIcon");
  assert.equal(plistValue(app, "CFBundleIconName"), "AppIcon");
});

test("real dev packaging copies Assets.car and AppIcon-Dev.icns and sets both icon keys in Info.plist", onMac, (t) => {
  const { app } = realPackage(t, []);
  const resources = join(app, "Contents/Resources");
  assert.equal(readFileSync(join(resources, "Assets.car"), "utf8"), "fake-car-AppIcon-Dev");
  assert.equal(readFileSync(join(resources, "AppIcon-Dev.icns"), "utf8"), "fake-icns-AppIcon-Dev");
  assert.equal(plistValue(app, "CFBundleDisplayName"), "Ardia Dev");
  assert.equal(plistValue(app, "CFBundleIconFile"), "AppIcon-Dev");
  assert.equal(plistValue(app, "CFBundleIconName"), "AppIcon-Dev");
});

test("when actool fails, release packaging keeps the flat AppIcon.icns and drops Assets.car", onMac, (t) => {
  const { app, stderr } = realPackage(t, ["--brand", "release"], { failActool: true });
  const resources = join(app, "Contents/Resources");
  assert.equal(existsSync(join(resources, "Assets.car")), false);
  assert.equal(readFileSync(join(resources, "AppIcon.icns"), "utf8"), "flat-icns");
  assert.equal(plistValue(app, "CFBundleIconFile"), "AppIcon");
  assert.equal(plistValue(app, "CFBundleIconName"), null);
  assert.match(stderr, /AppIcon\.icon could not be compiled/);
});
