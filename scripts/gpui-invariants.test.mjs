import assert from "node:assert/strict";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { dirname, join, posix } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const read = (path) => readFileSync(join(root, path), "utf8");
const matches = (text, pattern) => [...text.matchAll(pattern)].map((match) => match[1]);
const quoted = (text) => matches(text, /"([^"\n]+)"/g);
const withoutComments = (text) => text.replace(/"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\\n])*'|`(?:\\.|[^`\\])*`|\/\/[^\n]*|\/\*[\s\S]*?\*\//g,
  (token) => token.startsWith("/") ? token.replace(/[^\n]/g, " ") : token);

function files(dir, filter) {
  return readdirSync(join(root, dir), { withFileTypes: true }).flatMap((entry) => {
    const path = `${dir}/${entry.name}`;
    if (entry.isDirectory() && !["node_modules", "tests", "race_lab", "fixtures"].includes(entry.name)) return files(path, filter);
    return entry.isFile() && filter(path) ? [path] : [];
  }).sort();
}

function block(text, pattern, name) {
  const match = pattern.exec(text);
  assert.ok(match?.[1]?.trim(), `cannot read ${name}`);
  return match[1];
}

function requireParity(wanted, actual, exceptions = {}) {
  assert.ok(wanted.length, "the source declares at least one item");
  const missing = new Set(wanted.filter((key) => !actual.has(key)));
  assert.deepEqual([...missing].filter((key) => !exceptions[key]).sort(), [], "missing GPUI equivalents");
  assert.deepEqual(Object.keys(exceptions).filter((key) => !missing.has(key)), [], "remove unused parity exemptions");
}

const rust = (dir) => files(dir, (path) => /\.rs$/.test(path) && !/(?:^|\/)[^/]*tests?\.rs$/.test(path));
const app = "crates/ardia-app/src";
const ui = "crates/ardia-ui/src";
const state = "crates/ardia-state/src";
const browser = "apps/browser/src";
const production = (text) => withoutComments(text.split(/^#\[cfg\((?:test|all\([^)]*\btest\b[^)]*\))\)\]\s*\nmod tests\b/m)[0]);

const settingsTargets = () => {
  const rows = read(`${ui}/settings/rows.rs`);
  const detail = read(`${ui}/settings/destination.rs`);
  return new Set([
    ...matches(block(rows, /pub const fn title[\s\S]*?match self \{([\s\S]*?)\n        \}/, "GPUI pane titles"), /=> "([^"]+)"/g),
    ...matches(block(rows, /const SECTION_ALIASES[^=]+=[^\[]*\[([\s\S]*?)\];/, "GPUI pane aliases"), /\("([^"]+)", Pane::/g),
    ...matches(block(detail, /pub fn from_section[\s\S]*?match lower\.as_str\(\) \{([\s\S]*?)\n            _ =>/, "GPUI Settings destinations"), /"([a-z]+)"(?=[ |])/g),
  ].map((name) => name.toLowerCase()));
};

const tsSources = (dir) => files(dir, (path) => /\.tsx?$/.test(path) && !/\.(?:test|spec|d)\.tsx?$/.test(path));
const explicitRoutes = (source) => matches(source, /(?:["'`])ardia:\/\/([a-z][a-z\d-]*(?:\/[a-z][a-z\d-]*)?)(?=[/?#"'\x60\\])/gi);
const isDestination = (route, native, sections) => {
  const [host, section] = route.toLowerCase().split("/");
  return native.has(host) && (host !== "settings" || !section || sections.has(section));
};

test("desktop internal URLs are routed and native routes render through the GPUI page dispatcher", () => {
  const core = read("packages/core/src/appUrls.ts");
  const rnPages = quoted(block(read(`${browser}/state/pages/urls.ts`), /INTERNAL_PAGES[^=]+=(\s*\{[\s\S]*?\n\});/, "desktop page catalog"));
  const appPages = quoted(block(core, /APP_PAGE_HOSTS\s*=\s*\[([^\]]+)\]/, "desktop app URL hosts"));
  assert.equal(rnPages.length, appPages.length, "every typed desktop page has a catalog entry");
  const router = read(`${state}/omnibox/url.rs`);
  const appHosts = quoted(block(router, /const APP_PAGES[^=]+=[^\[]*\[([^\]]+)\]/, "GPUI app URL hosts"));
  const renderHosts = matches(block(read(`${ui}/pages/mod.rs`), /pub fn of\([\s\S]*?match host\.as_str\(\) \{([\s\S]*?)\n        \}/, "GPUI page dispatcher"), /"([a-z-]+)"\s*=>/g);
  const destinations = settingsTargets();
  const native = new Set([...appHosts.filter((host) => renderHosts.includes(host)), ...renderHosts.filter((host) => host === "newtab"), "settings"]);
  const desktopRouter = block(core, /export function appUrlRoute[\s\S]*?\{\n([\s\S]*?)^\}/m, "desktop app URL router");
  const gpuiRouter = block(router, /pub fn app_url_route[\s\S]*?\{\n([\s\S]*?)^\}/m, "GPUI app URL router");
  const builtin = matches(desktopRouter, /parts\.host === "([^"]+)"/g);
  for (const host of builtin) assert.match(gpuiRouter, new RegExp(`"${host}"\\s*=>`));
  requireParity([...appPages, ...builtin], native);
  const exceptions = {
    "crates/ardia-ui/src/pages/history_model.rs#flags": "Chromium diagnostic WebUI",
    "apps/browser/src/lib/legacy.ts#game": "Legacy game URL retained for data migration",
    "crates/ardia-app/src/sync_engine/adapters/mod.rs#game": "Legacy game URL retained for data migration",
    "crates/ardia-app/src/control_ops.rs#ardia-fixture-unknown": "Negative route fixture under cfg(test)",
  };
  const unrouted = [];
  for (const path of [...tsSources(browser), ...rust(ui), ...rust(app)]) {
    for (const url of explicitRoutes(production(read(path)))) {
      if (exceptions[`${path}#${url}`] || isDestination(url, native, destinations)) continue;
      unrouted.push(`${path} → ardia://${url}`);
    }
  }
  assert.deepEqual([...new Set(unrouted)], []);
});

test("desktop settings panes, sections and deep-link targets have a native counterpart", () => {
  const rows = read(`${ui}/settings/rows.rs`);
  const sections = new Set(matches(rows, /\brow\(\s*"([a-z]+)\.[^"]+"\s*,\s*\w+\s*,\s*"[^"]+"/g));
  requireParity(matches(read(`${browser}/components/settings/settingsIndex.ts`), /^  ([a-z]+): \{ title:/gm), sections);
  const nativeSections = new Set([...rows.matchAll(/\brow\(\s*"([a-z]+)\.[^"]+"\s*,\s*\w+\s*,\s*"([^"]+)"/g)].map(([, pane, title]) => `${pane}/${title}`));
  const rnSections = tsSources(`${browser}/components/settings/rows`).flatMap((path) => {
    const text = read(path);
    const pane = matches(text, /^  ([a-z]+): \[/gm)[0];
    return matches(text, /\bsection:\s*"([^"]+)"/g).map((title) => `${pane}/${title}`);
  });
  requireParity(rnSections, nativeSections, {
    "appearance/Window buttons": "Desktop compositor-specific title bar controls",
    "profiles/For all profiles": "GPUI places the shared profile controls in their feature sections",
  });
  const sectionLinks = [...tsSources(browser)].flatMap((path) =>
    matches(withoutComments(read(path)), /\b(?:openSettings|showSettings)\(\s*"([a-zA-Z]+)"\s*(?=[,)])/g));
  for (const section of sectionLinks) assert.ok(settingsTargets().has(section.toLowerCase()), `Settings destination ${section}`);
});

test("desktop default shortcuts and native menu actions are registered in GPUI", () => {
  const catalog = read(`${browser}/state/commands/commandCatalog.ts`);
  const tsSpecs = [...catalog.matchAll(/^  (\w+): \{([\s\S]*?)(?=^  \w+: \{|^\} as const)/gm)];
  const rustCatalog = read(`${state}/commands.rs`);
  const ids = new Map([...rustCatalog.matchAll(/^    (\w+) = "([^"]+)",/gm)].map(([, variant, id]) => [variant, id]));
  const rustSpecs = [...rustCatalog.matchAll(/\bspec\(\s*Command::(\w+),([\s\S]*?)(?=\bspec\(\s*Command::|^\];)/gm)];
  const nativeKeys = new Set(rustSpecs.flatMap(([, id, spec]) => matches(spec, /\.keys\(\s*&\[([^\]]+)\]/g).flatMap(quoted).map((key) => `${ids.get(id)} ${key}`)));
  const nativeMenus = production(read("crates/ardia-engine/src/macos/menu.rs"));
  const actions = new Set(matches(nativeMenus, /\bcommand\(\s*(?:&?format!\([^\n]+?\)|&entry\.title|"[^"]+")\s*,\s*"([^"]+)"/g));
  for (const id of matches(nativeMenus, /\bentries\(\s*&context\.\w+\s*,\s*"([^"]+)"/g)) actions.add(id);
  const menuBridge = production(read(`${app}/menu_bridge.rs`));
  const appMenuActions = matches(menuBridge, /^\s*"([^"]+)"(?:\s*\|\s*"[^"]+")*\s*=>/gm);
  requireParity([...actions], new Set([...ids.values(), ...appMenuActions]));
  const expected = tsSpecs.flatMap(([, id, spec]) => matches(spec.split("variants:")[0], /\bkeys:\s*\[([^\]]+)\]/g).flatMap(quoted).map((key) => `${id} ${key}`));
  const macSwitcher = block(rustCatalog, /const SWITCHER: [^=]+=[^\[]*\[([\s\S]*?)\];/, "GPUI tab switcher variants");
  for (const [, variant, keys] of macSwitcher.matchAll(/variant\("([^"]+)", [^\n]+?\.keys\(&\[([^\]]+)\]/g)) {
    for (const key of quoted(keys)) nativeKeys.add(`tabSwitcher:${variant} ${key}`);
  }
  const rnSwitcher = tsSpecs.find(([, id]) => id === "tabSwitcher")?.[2] ?? "";
  for (const [, variant, keys] of rnSwitcher.matchAll(/^(?: +)([a-z]+): \{ title: [^\n]+?keys: \[([^\]]+)\]/gm)) {
    expected.push(...quoted(keys).map((key) => `tabSwitcher:${variant} ${key}`));
  }
  assert.ok(expected.some((key) => key.startsWith("tabSwitcher:")), "the desktop declares tab switcher keys");
  requireParity(expected, nativeKeys);
});

function expressionAt(source, start) {
  let depth = 0;
  for (let at = start; at < source.length; at++) {
    const c = source[at];
    if (c === "(") depth++;
    if (c === ")" && --depth === 0) return source.slice(start, at + 1);
  }
  return "";
}

function splitUseBranches(text) {
  const out = [];
  let depth = 0;
  let start = 0;
  for (let i = 0; i < text.length; i++) {
    if (text[i] === "{") depth++;
    else if (text[i] === "}") depth--;
    else if (text[i] === "," && depth === 0) {
      const part = text.slice(start, i).trim();
      if (part) out.push(part);
      start = i + 1;
    }
  }
  const tail = text.slice(start).trim();
  if (tail) out.push(tail);
  return out;
}

function walkUseTree(tree, prefix, out) {
  const trimmed = tree.trim();
  if (!trimmed) return;
  const open = trimmed.indexOf("{");
  const close = trimmed.lastIndexOf("}");
  if (open !== -1 && close > open) {
    const head = trimmed.slice(0, open).trim().replace(/::\s*$/, "");
    const nextPrefix = [...prefix, ...head.split("::").map((s) => s.trim()).filter(Boolean)];
    for (const branch of splitUseBranches(trimmed.slice(open + 1, close))) {
      walkUseTree(branch, nextPrefix, out);
    }
    return;
  }
  const asMatch = trimmed.match(/^([\s\S]+?)\s+as\s+([A-Za-z_]\w*)$/);
  const pathPart = (asMatch ? asMatch[1] : trimmed).trim();
  const alias = asMatch ? asMatch[2] : null;
  if (alias === "_") return;
  const full = [...prefix];
  for (const rawSeg of pathPart.split("::")) {
    const seg = rawSeg.trim();
    if (!seg) continue;
    if (seg === "self" && full.length > 0) continue;
    full.push(seg);
  }
  if (full.length === 2 && full[0] === "std" && full[1] === "thread" && alias) {
    out.threadModules.add(alias);
  } else if (full.length === 3 && full[0] === "std" && full[1] === "thread") {
    if (full[2] === "spawn") out.spawnNames.add(alias ?? "spawn");
    else if (full[2] === "Builder") out.builderNames.add(alias ?? "Builder");
    else if (full[2] === "sleep") out.sleepNames.add(alias ?? "sleep");
    else if (full[2] === "*") {
      out.spawnNames.add("spawn");
      out.builderNames.add("Builder");
      out.sleepNames.add("sleep");
    }
  }
}

function threadImports(code) {
  const out = {
    threadModules: new Set(["thread"]),
    spawnNames: new Set(),
    builderNames: new Set(),
    sleepNames: new Set(),
  };
  for (const [, stmt] of code.matchAll(/\buse\b([\s\S]*?);/g)) {
    walkUseTree(stmt, [], out);
  }
  return {
    threadModules: [...out.threadModules],
    spawnNames: [...out.spawnNames],
    builderNames: [...out.builderNames],
    sleepNames: [...out.sleepNames],
  };
}

function threadTimers(source) {
  const code = production(source).replace(/"(?:\\.|[^"\\])*"/g, '""');
  const { threadModules, spawnNames, builderNames, sleepNames } = threadImports(code);
  const mods = threadModules.join("|");
  const builders = ["Builder", ...builderNames].join("|");
  const spawnAlts = [
    String.raw`(?:${mods})\s*::\s*spawn`,
    String.raw`(?:(?:${builders})::new\(\)[^;]*?|\bthread_builder)\s*\.\s*spawn`,
    ...spawnNames.map((name) => String.raw`(?<![.:])\b${name}`),
  ];
  const spawnRe = new RegExp(String.raw`\b(?:${spawnAlts.join("|")})\s*\(`, "g");
  const sleepAlts = ["sleep", "park_timeout", "recv_timeout", ...sleepNames];
  const bodyRe = new RegExp(String.raw`\b(?:${sleepAlts.join("|")})\s*\(|\b(?:loop\s*\{|while\b)`);
  return [...code.matchAll(spawnRe)].flatMap((m) => {
    const body = expressionAt(code, m.index + m[0].length - 1);
    if (!bodyRe.test(body)) return [];
    const before = code.slice(0, m.index);
    const owner = matches(before, /\bfn\s+(\w+)\s*(?=[(<])/g).at(-1) ?? "<module>";
    return [{ owner, line: before.split("\n").length }];
  });
}

test("app and UI timers and loops never add a dedicated worker thread", () => {
  const approved = {
    "calendar.rs#start": 1,
    "context_menu_share.rs#sweep_when_due": 1,
    "control_decide.rs#request": 1,
    "control_events.rs#note_url_change": 1,
    "control_events.rs#queue_for": 1,
    "control_events.rs#start_idle_thread": 1,
    "control_holds.rs#keep_refreshing_cli_holds": 1,
    "control_signals.rs#watch_user_idle": 1,
    "counted.rs#start": 1,
    "intro_music.rs#play": 1,
    "native_messaging.rs#resync_after_activation": 1,
    "plugins/official.rs#download": 1,
    "plugins/service.rs#call_plugin_from": 1,
    "plugins/service.rs#process_exited": 1,
    "plugins/service.rs#query_omnibox_provider": 1,
    "plugins/service.rs#schedule_flush": 1,
    "plugins/service.rs#stop_process_if": 1,
    "plugins/service/hooks.rs#poll_ready": 1,
    "plugins/service/official_updates.rs#retry_later": 1,
    "plugins/service/program_links.rs#settle_adoption": 1,
    "report.rs#save_draft": 1,
    "report.rs#send": 1,
    "scripting.rs#ticks": 1,
    "shutdown_watchdog.rs#arm": 1,
    "symbols.rs#warm_from_last_launch": 1,
    "tab_lifecycle.rs#start_tab_lifecycle": 1,
    "webkit/notifications.rs#show_web_notification": 1,
  };
  const found = new Map();
  for (const path of [...rust(app), ...rust(ui)]) {
    for (const { owner, line } of threadTimers(read(path))) {
      const key = `${path.replace(/^crates\/ardia-app\/src\//, "")}#${owner}`;
      found.set(key, [...(found.get(key) ?? []), line]);
    }
  }
  const extra = [...found].filter(([key, lines]) => (approved[key] ?? 0) !== lines.length);
  assert.deepEqual(extra.flatMap(([key, lines]) => [`${key} at line(s) ${lines.join(", ")}`]), [],
    "use TimerWheel, the runtime or an approved worker pool");
  assert.deepEqual(Object.keys(approved).filter((key) => !found.has(key)), [], "remove unused worker exemptions");
});

function unbudgetedRows(source, horizontalByDefault = false) {
  const code = production(source).replace(/"(?:\\.|[^"\\])*"/g, '""');
  return [...code.matchAll(/\bdiv\(\)/g)].flatMap((match) => {
    let end = match.index + match[0].length;
    const methods = new Set();
    for (;;) {
      const method = /\s*\.(\w+)\(/y;
      method.lastIndex = end;
      const call = method.exec(code);
      if (!call) break;
      const args = expressionAt(code, method.lastIndex - 1);
      if (!args) break;
      methods.add(call[1]);
      end = method.lastIndex + args.length - 1;
    }
    const horizontal = methods.has("flex_row") ||
      (horizontalByDefault && methods.has("flex") && methods.has("children") && !methods.has("flex_col"));
    const bounded = ["w", "w_full", "max_w", "overflow_hidden", "overflow_x_hidden", "overflow_x_scroll"].some((name) => methods.has(name));
    return methods.has("flex_none") && horizontal && !bounded ? [code.slice(0, match.index).split("\n").length] : [];
  });
}

test("sidebar and toolbar rows reserve width or clip horizontal overflow", () => {
  const filesToCheck = [...rust(`${ui}/sidebar`), ...rust(`${ui}/content`)];
  const violations = filesToCheck.flatMap((path) => {
    const header = /\/(?:header|toolbar)\.rs$/.test(path);
    return unbudgetedRows(read(path), header).map((line) => `${path}:${line}`);
  });
  assert.deepEqual(violations, []);
});

const releaseSmoke = ".claude/skills/release/scripts";
const shell = (line) => line.replace(/(?:^|\s)#.*$/, "");
const scriptFiles = () => [
  ...files(".github/workflows", (path) => /\.ya?ml$/.test(path)),
  ...files(releaseSmoke, (path) => /(?:smoke|check)\.(?:mjs|sh)$/.test(path)),
  ...files("scripts", (path) => /(?:smoke|ux-invariants)(?:\.[^.]+)*\.(?:sh|mjs|py)$/.test(path) && !path.includes(".test.")),
];

function hiddenOpen(args) {
  const end = args.findIndex((arg) => arg === "--args" || arg === "--");
  const options = end === -1 ? args : args.slice(0, end);
  const background = options.filter((arg, i) => options[i - 1] === "--env" && arg.startsWith("ARDIA_BACKGROUND=")).at(-1);
  return background === "ARDIA_BACKGROUND=1" && options.some((arg) => /^-[a-z]*g[a-z]*$/.test(arg));
}

function unsafeLaunches(source) {
  const code = source.split("\n").map(shell).join("\n");
  const violations = new Set();
  const lineAt = (index) => code.slice(0, index).split("\n").length;
  for (const command of code.matchAll(/(?:[^;&|\n"'\\]|\\(?:\r?\n|.)|'[^']*'|"(?:\\[\s\S]|[^"\\])*")+/g)) {
    const joined = command[0].replace(/\\\r?\n/g, " ");
    const launch = /^\s*(?:run:\s+)?(?:env\s+)?(?:\/usr\/bin\/)?open(?=\s|$)/.exec(joined);
    if (!launch) continue;
    const args = [...joined.slice(launch[0].length).matchAll(/'([^']*)'|"((?:\\.|[^"\\])*)"|([^\s"']+)/g)]
      .map(([, single, double, plain]) => single ?? double ?? plain);
    if (!hiddenOpen(args)) violations.add(lineAt(command.index));
  }
  const scripted = withoutComments(code);
  const calls = /\b(?:execFile(?:Sync)?|spawn(?:Sync)?)\s*\(\s*(["'])(?:\/usr\/bin\/)?open\1\s*,/g;
  for (const call of scripted.matchAll(calls)) {
    const argv = /^\s*\[((?:[^[\]"']|"(?:(?:\\.)|[^"\\])*"|'(?:(?:\\.)|[^'\\])*')*)\]/.exec(scripted.slice(call.index + call[0].length))?.[1];
    const args = argv === undefined ? [] : [...argv.matchAll(/\s*(?:"((?:\\.|[^"\\])*)"|'((?:\\.|[^'\\])*)'|([^,"']+?))\s*(?:,|$)/g)]
      .map(([, double, single, plain]) => double ?? single ?? plain);
    if (!hiddenOpen(args)) violations.add(lineAt(call.index));
  }
  for (const [i, line] of code.split("\n").entries()) {
    const clipboard = /(?:^|[\s"'])(?:pbpaste|pbcopy|NSPasteboard\.general|kAXPasteboard)(?=$|[\s"'.])/.test(line);
    const profile = /(?:~|\$HOME|\$\{HOME\})\/Library\/(?:Application Support|Documents)\/(?:Ardia|Netnyahoo)(?=[/"'\s]|$)/.test(line);
    if (clipboard || profile) violations.add(i + 1);
  }
  return [...violations].sort((a, b) => a - b);
}

test("smoke scripts never launch in the foreground or touch live profiles or the pasteboard", () => {
  const violations = scriptFiles().flatMap((path) => unsafeLaunches(read(path)).map((line) => `${path}:${line}`));
  assert.deepEqual(violations, []);
});

function localPaths(source, path) {
  const repo = /(?:^|[\s"'=`(])((?:\.\/)?(?:scripts|\.github\/(?:workflows|release|actions)|\.claude\/skills)\/[\w./-]+\.(?:mjs|cjs|js|sh|ps1|py|swift|ya?ml|json|plist|html|png|svg|icns))(?=[\s"'\x60;),:|]|$)/gm;
  const paths = matches(source, repo);
  for (const action of matches(source, /\buses:\s*\.\/([^\s#"']+)/g)) {
    if (!action.endsWith(".yml") && !action.endsWith(".yaml")) {
      paths.push(existsSync(join(root, action, "action.yaml")) ? `${action}/action.yaml` : `${action}/action.yml`);
    } else {
      paths.push(action);
    }
  }
  if (!path.startsWith(".github/workflows/")) {
    paths.push(...matches(source, /(?:\bfrom\s+|\bnew URL\()"((?:\.\.\/|\.\/)[^"\n]+\.(?:mjs|js|swift|json|html|png|svg))"/g)
      .map((name) => posix.join(dirname(path), name)));
    paths.push(...matches(source, /\$\{?here\}?\/([\w./-]+\.(?:mjs|sh|py|swift|json|html|png|svg))(?=[\s"';)|]|$)/gm)
      .map((name) => posix.join(dirname(path), name)));
  }
  return paths;
}

test("workflow and smoke commands reference existing repository files", () => {
  const missing = scriptFiles().flatMap((path) => {
    const source = read(path).split("\n").map(shell).join("\n");
    return localPaths(source, path).filter((target) => !existsSync(join(root, target))).map((target) => `${path} → ${target}`);
  });
  assert.deepEqual([...new Set(missing)], []);
});

test("the lint rules reject the nightly regressions they target", () => {
  assert.deepEqual(threadTimers("std::thread::spawn(move || loop { std::thread::sleep(t); });"), [{ owner: "<module>", line: 1 }]);
  assert.deepEqual(threadTimers("thread::Builder::new().name(name).spawn(move || dispatch_once());"), []);
  assert.equal(unbudgetedRows("div().flex().flex_row().flex_none().child(action),").length, 1);
  assert.equal(unbudgetedRows("div().flex_row().child(action).flex_none(),").length, 1);
  assert.equal(unbudgetedRows("div().flex().flex_none().children(actions),", true).length, 1);
  assert.equal(unbudgetedRows("div().flex_row().flex_none().max_w(width).child(action),").length, 0);
  assert.deepEqual(unsafeLaunches('open "$bundle"\npbpaste\nopen -ng --env ARDIA_BACKGROUND=1 "$bundle"'), [1, 2]);
  assert.deepEqual(localPaths('node scripts/missing.mjs\n"$here/gone.sh"', "scripts/release/smoke.sh"), ["scripts/missing.mjs", "scripts/release/gone.sh"]);
});

test("a worker with an ordinary while condition is detected", () => {
  assert.deepEqual(threadTimers("thread::spawn(move || { while running.load(Ordering::Relaxed) { poll_once(); } });"),
    [{ owner: "<module>", line: 1 }]);
  assert.deepEqual(threadTimers("thread::spawn(move || dispatch_once());"), []);
  assert.deepEqual(
    threadTimers("use std::{thread::sleep as pause, thread::spawn as start};\nfn f() { start(move || { pause(t); }); }"),
    [{ owner: "f", line: 2 }],
  );
  assert.deepEqual(
    threadTimers("use {crate::Settings, std::thread::{sleep as pause, spawn as start}};\nfn f() { start(move || { pause(t); }); }"),
    [{ owner: "f", line: 2 }],
  );
  assert.deepEqual(
    threadTimers("use {std::time::Duration, crate::thread::{sleep as pause, spawn as start}};\nfn f() { start(move || { pause(Duration::from_millis(1)); }); }"),
    [],
  );
  assert.deepEqual(
    threadTimers("use self::std::thread::{sleep as pause, spawn as start};\nfn f() { start(move || { pause(t); }); }"),
    [],
  );
  assert.deepEqual(
    threadTimers("use std::thread::{self as worker};\nfn f() { worker::spawn(move || { worker::sleep(t); }); }"),
    [{ owner: "f", line: 2 }],
  );
});

test("JavaScript open calls are checked across line boundaries", () => {
  assert.deepEqual(unsafeLaunches('const bundle = getBundle();\nspawn(\n  "open",\n  [bundle]\n);'), [2]);
  assert.deepEqual(unsafeLaunches('execFile(\n  "/usr/bin/open",\n  ["-g", "--env", "ARDIA_BACKGROUND=1", bundle]\n);'), []);
  assert.deepEqual(unsafeLaunches('spawn("open", ["-g", bundle]); spawn("other", ["--env", "ARDIA_BACKGROUND=1"]);'), [1]);
});

test("background mode belongs to the shell open command", () => {
  assert.deepEqual(unsafeLaunches('open -g "$bundle"\nARDIA_BACKGROUND=1'), [1]);
  assert.deepEqual(unsafeLaunches('open -g "$bundle"; ARDIA_BACKGROUND=1'), [1]);
  assert.deepEqual(unsafeLaunches('open -g "$bundle" --args --env ARDIA_BACKGROUND=1'), [1]);
  assert.deepEqual(unsafeLaunches('open -g -n \\\n  --env "ARDIA_BACKGROUND=1" "$bundle"'), []);
});
