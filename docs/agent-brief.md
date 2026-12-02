# Agent brief (read first)

You are one of several engineers working **in parallel on the same repository**, some in the shared root
checkout and some in their own worktrees or clones, on Ardia, a macOS browser that must reach **full feature
and visual parity with Dia** (The Browser Company). The feature checklist is `docs/dia-feature-parity.md`; the
visual spec (colors, sizes, animations recovered from Dia's binary) is `docs/dia-spec.md`.
The user is demanding: no sloppy work, every hover state/animation/detail matters.
How the code is laid out and named (folders, import direction, tokens, state, the translation layer, environment
variables) is in `docs/conventions.md`, enforced by `apps/browser/src/conventions.test.mjs`.

## Stack
- The Mac app is GPUI, in `crates/` (Cargo, root `Cargo.toml`, `rust-toolchain.toml`, Zed's GPUI vendored in
  `third_party/gpui` with our changes kept by `scripts/gpui-patch.sh`):
  - `ardia-app`: the `ardia` binary and the app layer: boot, windows, the control socket (`control_protocol.rs`,
    `docs/control-socket.md`), plugins, sync, import, updates (Sparkle), WebKit tabs (`src/webkit`) and the page
    scripts (`assets/`).
  - `ardia-ui` the views, `ardia-state` the store and its files, `ardia-theme` the tokens and layout,
    `ardia-telemetry` the events, `ardia-profile` the timing probes.
  - `ardia-engine` the bridge to ArdiaCore: `build.rs` compiles `src/macos/bridge.mm` against
    `engine/ardiacore/src/ardia/core/public/ArdiaCore.h`, `commands.rs` is the call table, `events.rs` the events, and
    `src/page_script.js` the Chromium page script. `--mock-engine` (`ARDIA_MOCK_ENGINE=1`) runs the UI without Chromium.
- **ArdiaCore** is the web engine: Chrome's own framework (`Chromium Framework.framework`, Chromium 158.0.8127.88 +
  Helium 0.22.4 + our patch series, `docs/engine-build.md`) with our layer linked in. Chromium runs the process
  (`NSApp` is Chrome's `BrowserCrApplication`) and the app runs inside its run loop. Passwords, autofill, extensions,
  zoom and search engines call Chrome's services through our own Chromium code, `//chrome/browser/ardia`
  (`engine/chromium`), exported as plain C (`ac_*`); ArdiaCore's own layer is `//ardia/core` (`engine/ardiacore`). No
  chrome:// page is scripted.
- The shared web UI, which Linux and Windows run until their GPUI port (#5077): `apps/browser/src` and
  `packages/*/src`, zustand store, inline styles, built by `apps/desktop` (Vite, react-native-web). Its engine API is
  `packages/ardiacore/src` (`engine.call("domain.verb", args)` and `on("domain.event", …)`, generated from
  `packages/hostapi`).
- `packages/core`: pure TS (omnibox parsing, suggestions) with tests, shared with the phone. `packages/core-rs`: the
  Rust cores (sync, import, update, migration) GPUI and the phone link.
- Turborepo + pnpm (hoisted `node_modules` at the repo root) for the shared UI, the phone, the site and the scripts.
  **Patched dependencies** live in `patches/` and are listed under `patchedDependencies` in `pnpm-workspace.yaml`;
  every `pnpm install` applies them. To change one: `pnpm patch <pkg>@<version> --edit-dir <scratch dir>`, edit there,
  then `scripts/agent/locked pod -- pnpm patch-commit <scratch dir>`, and read the new `.patch`: pnpm can add bogus
  `deleted file` entries (drop them and run `pnpm install` again under the same lock).

## The engine
- **Which tree.** `mbp2:~/chromium-build-158-88` (Chromium 158.0.8127.88) was retired with `mbp2` (2026-12-01);
  fresh Mac Chromium builds run on **`mbp1`** (and sync to `mini`), and Mac engine changes also build on CI
  ([engine-ci.md](engine-ci.md)). Check `engine/patches/build/env.sh` against a local tree's `chrome/VERSION` before
  building in it (older `~/chromium-build` trees on the Macs may still be 158.0.8127.36). When building in a named tree,
  pass it on each engine command rather than exporting it, since `AC_LOCK_ROOT` moves every lock
  `scripts/agent/locked` takes, cargo's and xcodebuild's included:
  `T=~/chromium-build-158-88; AC_CHROMIUM_BUILD=$T CHROMIUM_SRC=$T/chromium_git/chromium/src AC_SERIES_BASE=$T/series-base AC_LOCK_ROOT=$T/lock scripts/agent/engine-build --as <you>`.
  Build the app against what it made from a copy taken under that tree's lock, so a rebuild can't change it mid-copy:
  `C=$(mktemp -d); AC_LOCK_ROOT=$T/lock scripts/agent/locked chromium --as <you> -- ditto "$T/chromium_git/chromium/src/out/Release_GN_arm64/Chromium Framework.framework" "$C/Chromium Framework.framework"`,
  then `scripts/agent/run -- scripts/build-gpui-macos.sh --framework "$C/Chromium Framework.framework" --out <your dir>` (its
  cargo slot stays in the shared root). Without it the GPUI build takes the published engine for the tree's key. Before building, run `series.py check` with the same
  variables: it compares only the paths the series touches and lists the ones that differ. Check `env.sh` against the
  tree's `chrome/VERSION` before trusting this line.
  Linux x64 and Windows x64 engines, and an engine change you can push, build on CI ([engine-ci.md](engine-ci.md): a
  dispatch of Engine CI on your branch), except a change to what a tree is seeded from, which Engine CI leaves out until
  the tree is reseeded. Windows arm64 is seeded on CI; until main publishes it there (#5616), it's built on `mini`.
- ArdiaCore is built outside the repo in that tree (the tree and its patches: `engine/patches`,
  `docs/engine-build.md` › "Rebuilding"; `engine/chromium/apply.sh` and `engine/ardiacore/apply.sh` copy our code in).
  Fresh Mac Chromium builds (full rebuilds and version bumps) run on `mbp1` (MacBook M5 Pro, when plugged in) and are
  synced to `mini`; incremental builds run on whichever Mac (`mbp1` or `mini`) has resources free, prioritizing plugged-in
  machines (`pmset -g batt`; if `mbp1` is on battery, use `mini`).
  The GPUI build (`scripts/build-gpui-macos.sh`) bundles the published prebuilt engine for the tree's engine key
  (`packages/ardiacore/prebuilt-engines.tsv`, cached in `ARDIA_ENGINE_CACHE`), or the one you built with
  `--local-engine`, or any framework with `--framework <path>`.
- One agent at a time edits or builds a tree: hold its chromium lock for the whole edit → build cycle
  (`AC_LOCK_ROOT=$T/lock scripts/agent/locked chromium --take <you>`, then each command as
  `AC_LOCK_ROOT=$T/lock scripts/agent/locked chromium --as <you> -- …`, and `--release <you>` with the same
  `AC_LOCK_ROOT` at the end: every agent on a tree uses that tree's lock root, on every command; an unreleased take expires after 60 min, so renew it by running commands
  with `--as`). Builds are incremental only: `scripts/agent/engine-build [--as <you>] [target…]` (default
  `chrome_framework`; `--help`) runs both `apply.sh` and their checks, then autoninja, under the chromium lock; run it
  with `run_in_background`. By hand, after both `apply.sh`:
  `T=~/chromium-build-158-88; cd "$T/chromium_git/chromium/src" && PATH=$T/depot_tools:$PATH DEPOT_TOOLS_UPDATE=0 AC_LOCK_ROOT=$T/lock ~/Documents/ardia/scripts/agent/locked chromium [--as <you>] -- autoninja -C out/Release_GN_arm64 chrome_framework`
  (the tree named on the command, as above).
  `apply.sh` copies the whole working tree, so other agents' uncommitted engine files get compiled too.
  A new framework is what `--local-engine` builds pick up, so say so in your report. To try one privately, build the
  app with `scripts/build-gpui-macos.sh --framework <framework> --out <your dir>`.
- New engine code goes in `//chrome/browser/ardia` (`engine/chromium/src`) or `//ardia/core`
  (`engine/ardiacore/src`), never straight into the tree (`docs/engine-build.md` › "Our own code in the tree").
  `engine/patches/series` is the apply order of our patches to Chromium; `engine/patches/series.py check` proves the
  series reproduces the tree. Hooks in Chrome's code are `g_ardia_*` pointers ArdiaCore sets (`ac_seams.mm`). CEF
  left the tree on 2026-10-09: the few of its patches we keep are `chromium-cef-carryover.patch`, and the seams of its
  that ArdiaCore used are our hooks H1–H6 in `engine/ardiacore/apply.sh` (`docs/engine-build.md` › "Our hooks in Chrome's
  code"). Whether a Browser is ArdiaCore's is `WindowHost::ForBrowser`.

### ArdiaCore code map
Engine files are in `engine/ardiacore/src/ardia/core`; the Mac app reaches them through `crates/ardia-engine`, and the
shared UI (Linux and Windows) through its JS in `apps/browser/src`. The React Native Mac app's side of each row is in
git history.

| Concern | Engine | JS |
| --- | --- | --- |
| Windows, tab ownership | `ac_browser.h` (`WindowHost` in `ac_window_host*.mm`, `ACWebContentsDelegate` in `ac_web_contents_delegate.mm`, `TabBridge` in `ac_tab_bridge*.mm`), `ac_browser_window*.mm` | `state/tabs/chromeTabs.ts`, `state/tabs/liveTabs.ts` |
| Tab activation | `ardiacore_window.mm` `-activateTab:`, `ac_window_host_tabs.mm` `ActiveTabChanged` | same |
| Focus guard (test instances) | `ac_window_host.mm` (`WindowHost` activation) | the GPUI app's background mode (`crates/ardia-app/src/cli.rs`, `boot.rs`) |
| Fullscreen | `ac_browser_window_exclusive_access.mm` (`ExclusiveAccessContext`), `ac_window_host_tabs.mm` `FullscreenChanged` | `components/window/ContentCard.tsx`, `state/tabs/pageState.ts` |
| Picture in Picture | `ac_picture_in_picture.mm`; Dia's window and controls in `engine/chromium/…/ardia/pip/`; the auto-PiP hook in `engine/ardiacore/apply.sh` | `state/media/pip.ts` |
| Password and autofill bubbles | `ac_password_prompt.mm`, `ac_browser_window.h` (`ACAutofillBubbleHandler`), `ac_autofill_trigger.mm` (dropdown) | `components/site/Prompts.tsx`, `site/Autofill.tsx` |
| Share tab, screen share | `ardiacore_tab_media.mm` (`TabSharingDelegateFor`), `ac_desktop_capture.mm` | `components/media/ShareBar.tsx`, `SharePicker.tsx` |
| Restore, discard | `engine/chromium/…/ac_tab_restore.cc` (closed tabs), `ac_tab_restore_history.cc` (each tab's history) | `state/tabs/tabLifecycle.ts`, `state/windows/windows.ts` |
| Permissions | `ac_permissions.mm` | `state/site/permissions.ts`, `Prompts.tsx` |
| Page script | `ac_page_channel.mm` (+`ac_page_channel_held.mm`, messages held for a page not shown yet), `renderer/ac_content_renderer_client.cc` | `onPageMessage` (`packages/ardiacore/src/WebView.tsx`) |

- **Call path:** the Mac: `crates/ardia-engine` (`commands.rs`) → `src/macos/bridge.mm` → `public/ArdiaCore.h` →
  `ardiacore_<class>.mm` or an `ac_*` export → `ac_*.mm`; events come back through `events.rs`. Linux and Windows: JS
  `call("domain.verb", args)` (`packages/ardiacore/src/engine/call.ts`) → the desktop host's routes → the same `ac_*`
  exports. Replies cross as JSON.
- **Engine layout** (`//ardia/core`, `//chrome/browser/ardia`): one class, or one category or concern, per file, named after
  it. `ArdiaCore.h`'s classes live in `ardiacore_engine.mm` (+`ardiacore_engine_tracing.mm`), `ardiacore_profile.mm`,
  `ardiacore_window.mm` and `ardiacore_tab.mm`, whose categories (`Navigation`, `Page`, `Commands`, `Media`,
  `Extensions`) are `ardiacore_tab_<category>.mm`; the engine's calls into the app delegate are `ardiacore_hooks.mm`. A
  split class or file shares its ivars and helpers through one internal header (`ardiacore_api_internal.h`,
  `ardiacore_tab_internal.h`, `ac_browser_internal.h`, `ac_video_upscaler_internal.h`; in `chrome/browser/ardia`,
  `ac_<domain>_internal.h` in namespace `ardia::<domain>_internal`).
- **Adding to `ArdiaCore.h`:** one form per call. Implement it in its class's file, or a category's (a new file goes in
  `BUILD.gn` `sources`); a member implemented in a category file is declared in that category in `ArdiaCore.h`. A new class
  must be named `ArdiaCore*` to be exported (the `ardiacore.exports` wildcard). `ardia-engine`'s bridge reads `ArdiaCore.h` from
  the repo and the app and the engine ship together, so the app calls new selectors directly (no `respondsToSelector:`).
- **Adding an engine call** (Chrome's services are `ac_*` C calls in `engine/chromium`, which the app finds with
  dlsym): (1) write `AC_PROFILE_CALL(ac_<domain>_<verb>) { … }` in
  `engine/chromium/src/chrome/browser/ardia/ac_<domain>.cc` (`AC_ARGS_CALL` for a call that needs no profile; conventions
  in `public/ac_engine.h` and `ac_engine.h`; a new file goes in that `BUILD.gn`; `ac_engine.exports` exports every
  `ac_*`). A private window's calls arrive with `offTheRecord: true` and are refused unless the call says
  `ardia::OffTheRecord::kAllow`: the engine alone decides which calls serve a private session; (2) `scripts/agent/engine-build`; (3) call it from `crates/ardia-engine` for the Mac,
  and for the shared UI add the call to its domain's host API schema (below), which generates the TS types and the
  desktop route.
  **Host API schema:** every engine domain lives in `packages/hostapi/schema`, and `api.ts` merges only the generated
  domains; add a new call to its domain's schema file with its `service`, its
  explicit `desktop` binding (`route`, `custom` or `absent`) and any `mac`/`windows` override (`custom` when that host
  serves it with its own code; a call no host passes straight through may leave out `service`). A desktop route that
  answers with one field of the engine's reply, or with null, says so in `routeField` (`kRoutes`' third column), and a
  non-default bootstrap timeout says so in `deadline`. Each
  event names its `payload` and its explicit `desktop` binding (`forward`, `custom` or `absent`), with `mac`/`windows`
  overrides (default `forward`) and a `topic` when the engine topic isn't the event's own name (`engine.cliControl`
  comes from `cliControl`). Payload types come from paths relative to the generated folder or from a package
  `packages/ardiacore` depends on (`@ardia/core`). Then run `node packages/hostapi/generate.mjs --write`. It writes the domain's TS types and
  manifest in `packages/ardiacore/src/engine/generated/`, the shared desktop route table in
  `engine/ardiacore-desktop/src/ardia/desktop/generated/ac_desktop_routes.h`, and the bootstrap deadline map. Never edit generated files by hand. `pnpm -C packages/hostapi test`
  checks they're current and that Linux's `EventName` and Windows' `forwarded.json` agree with the schema. The schema's
  `mac` bindings describe what the old React Native host served; nothing generates Mac code from them any more.
  A domain Windows has no module for (`webKit`) is absent there call by call and never named in `forwarded.json`.
  **Module domains** (positional Expo functions: `shaders`, `shell`, `sync`, `import`) are listed in the schema's `moduleDomains`
  through `defineModuleDomain`: the package, then per Expo module (`ArdiaWindowBackdrop`) its functions, each with
  positional `args` (`[name, type]`, plus a Swift type when the TS one isn't a primitive), `result`, `async`, optional
  `promise`/`queue`, `optional`, `swiftAsync`/`throws`, `instance` (`strong`, or `weak` with a `fallback`) and `debug`, and
  explicit `mac` (`custom`/`absent`), `desktop` (`custom`, `adapted` when the UI answers in front of the host's own
  dispatch, `host` or `absent`) and `windows` (`custom`/`absent`) bindings, plus its `constants` and module events. The generator writes `<package>/src/generated/native.ts`
  (`<Name>Native` per module, `<Domain>Modules` for all of them; the package calls `requireNativeModule` through
  them) and the domain's entry under the manifest's `modules`. The manifest keeps each written file's SHA-256, and
  `--write` never overwrites or deletes one that no longer matches it. The tests check that the package never types a module
  past the generated map (both TypeScript scans use the compiler's syntax tree), that the desktop UI answers exactly the `custom` functions (a Promise when `async`), and
  that the Linux host (`if (method == …)` dispatch outside `bool` helpers, `SendEvent`) and Windows (`REACT_METHOD`, the `writtenInJs` object's
  members, `moduleDefaults` keys, `EmitEvent`/`emitNativeEvent`) serve exactly the functions and events bound to them.
- **The page scripts**: the Mac's Chromium page script is `crates/ardia-engine/src/page_script.js`, and its WebKit
  scripts are `crates/ardia-app/assets/webkit/*.js`. Linux's engine copies `packages/ardiacore/ios/page_script.js`
  (`engine/ardiacore-linux/copies.tsv`, an engine-key input), so a change there needs a new Linux engine. The renderer
  runs it in every http(s) and file frame; its `post(kind, json)` crosses the page channel (`ac_page_channel.mm`).
- **CEF-era code** (removed in 6bdf66ce): `git show 6bdf66ce^:packages/cef/ios/<file>`. Comments citing
  `packages/cef/…` mean: `ACBrowserView.mm`, `ACClient.mm` → `ArdiaWebView*.mm`; `ACChromeWindow.mm`,
  `ACPopupWindow.mm` → `ArdiaWindowController.mm`, `ArdiaPopupWindow.mm`; `ACActivation`, `ACTabStrip`, `ACPictureInPicture`,
  `ACContentBlocker`, `ACEngineBridge` → `Ardia<same>*.mm`; `ACPasswords`, `ACAutofill`, `ACZoom` →
  `ArdiaServices.mm`; `ACExtensions.mm` → `ExtensionsModule.swift`; `ACCef.mm` → `ArdiaHost*.mm`,
  `ArdiaStartup.mm`; `ACEngine.mm` → `ardiacore_*.mm`; `helper/page_script.js` → `packages/ardiacore/ios/`;
  `packages/cef/src` → `packages/ardiacore/src`.

## Rules
- **Stay inside the files you own** (listed in your task). If you need a change elsewhere,
  make the smallest possible change, or describe it in your report instead. Other agents
  are editing other files right now; never revert or reformat code you don't own. In the shared root checkout,
  never run `git checkout -- <file>`, `git restore`, `git stash`, `git reset --hard` or `git clean`: they wipe other
  agents' uncommitted work in the same file. Undo your own hunks by editing. A git worktree or a scratch clone is
  yours alone, so all of those are fine there (`scripts/agent/guard-git` lets them through); `~/chromium-build` is
  still shared, under `scripts/agent/locked chromium`.
- **Before pushing GPUI port changes, run `scripts/gpui-checks.sh`** (`--help`): the format, clippy, full test and
  bundle steps of the `GPUI crates` check, the same commands CI runs. A filtered `cargo test` misses crate-wide
  guards such as `counted::guard` (every continuation keeps its consent), and a format pass before the last edit
  misses that edit. A run with fmt and clippy records, in `$(git rev-parse --git-dir)/gpui-checks-ok`, the Rust
  changes it checked (`scripts/gpui-checks.sh --inputs`, diffed against the merge base with origin/main, uncommitted
  edits included) and the crates it tested. `scripts/agent/guard-git` blocks a `git push` whose commits carry Rust
  changes against that same merge base until the record holds exactly those changes and covers the touched crates'
  tests (every crate's when `Cargo.toml`, `Cargo.lock` or `third_party/gpui` changed). Changes that arrive by merging
  or rebasing on origin/main are CI's and need no new run; an edit that was checked but not pushed voids the record. `--touched` tests only those crates.
  CI also runs its `check`, `clippy` and `test` steps on Linux x64 and Windows x64; catch their compile and lint
  errors from a Mac first with `scripts/gpui-cross-check.sh linux|windows [check|clippy]` (`--help`). Platform code
  Linux or Windows can't serve yet goes behind a `cfg` seam that says so, never a silent no-op.
  **Opening a stacked PR** (one whose base is another branch, not main), run once in its checkout:
  `git config branch.<your branch>.ardiaBase <base branch>`. The guard and `gpui-checks.sh` then measure against the
  merge base with `origin/<base branch>`, so the base's commits (and a merge of its new tip) need no new run, provided
  that merge base is on origin/main, carries no Rust change of its own, is covered by this checkout's record or a CI
  run already confirmed in the run caches, or is a commit the guard let through on this Mac before. Each commit the
  guard lets through (never one the owner's skip passed) is listed in `gpui-checks-verified` in the git common dir, so
  pushing the base from any worktree here makes it count for every other worktree. Otherwise both fall back to
  origin/main and say why: the base missing from origin, or its commit with no run recorded here. No GitHub call.
  Merge main into the base branch first, then the base into the stack: main's changes merged straight into a stacked
  branch count as its own, since nothing else has checked them on top of the base. A record counts only for a commit
  that contains the base it was made on, and a verified line only for the same `--inputs` list. These records are
  local files the guard trusts: they catch a forgotten run, not someone who writes them by hand. The guard and the
  script ignore git replacement refs and grafts, so what they judge is what the push sends.
  On a Mac it runs through `scripts/agent/run`: a free cargo slot (`scripts/agent/locked cargo --who`), else the Agent
  check workflow on CI, whose passing run (recorded in `gpui-checks-ci`, verified against GitHub) the guard accepts too;
  `GPUI_CHECKS_CI=1` sends it to CI on purpose, for a test that fails only because of this Mac (FSEvents under load).
  Only the owner can skip it, by starting the session with `ARDIA_SKIP_PUSH_CHECKS=1`; each skip is logged in
  `ardia-skipped-push-checks.log` in the git common dir. `.claude/settings.json` runs the guards through
  `scripts/agent/guard-launch <guard>`, which execs origin/main's copy (cached by blob in `<git common dir>/ardia-guard/`)
  and keeps `<git common dir>/hooks/pre-push` installed, so a push from an old worktree, a script or a non-Claude
  tool is judged by `guard-git --pre-push` with the same rules (`scripts/agent/worktree-setup` installs it too;
  a foreign pre-push hook or a `core.hooksPath` is left alone). `git push --no-verify` skips only that hook, and
  `agent-check/*` snapshot refs are never judged.
- **Wait on CI gently.** The GitHub API allows 5,000 calls an hour for the whole account, shared by every agent and
  tool. When you wait on a run, look up its id once, then ask one `gh run view <id> --json jobs` every 5 minutes or
  more (`scripts/agent/await --every 300`). A 60-second, two-call poll emptied the quota on 2026-11-30 and paused
  every agent's GitHub work for 20 minutes. At a 403 rate-limit, read `gh api rate_limit` and wait for its reset.
- **A push that leaves a generated copy stale is refused.** `GENERATED_COPIES` in `scripts/agent/guard-git` lists each
  checked-in copy CI rebuilds with `--check`: the meadow in `packages/shaders/assets/meadow` and
  `packages/shaders/windows/meadow/page.ts` (`packages/shaders/scripts/meadow.mjs`), the iPhone app's shared bundles
  (`apps/phone/scripts/bundle-shared.mjs`). When the pushed commits change an entry's inputs against the merge base
  with origin/main, the guard runs its check on the pushed commit (a scratch copy when the working tree differs) and
  refuses with the command that regenerates it. The checks need `node_modules`: `scripts/agent/worktree-setup <dir>`.
  A new generator whose output is checked in gets a row there. `scripts/telemetry/old-app-fields.mjs` stays out (a
  10 s TypeScript pass over all of `apps/browser/src`); `scripts/gpui-checks.sh schema` and CI cover it.
- **A push that breaks the house conventions is refused.** The guard runs
  `node apps/browser/src/conventions.test.mjs --report --commit <pushed> --only <the files it changes>` (under a
  second; a push that changes the checker, `conventions-baseline.json`, the generated manifest or a `LICENSE`/`COPYING`
  marker gets the full scan, up to a minute on a loaded host) with the pushed commit's own checker against its own
  baseline (origin/main's only when the commit's predates `--only`, and the refusal says so), and refuses with the rule
  and the file (`--show <file>` lists stray comments; a violation that went away needs `--write-baseline`). Run
  `node apps/browser/src/conventions.test.mjs` yourself before pushing to see them all.
- **The push guard fails closed.** A check that cannot start, a diff git cannot compute, a checkout git cannot resolve,
  or a push that deletes a check's own generator, checker or baseline while changing its inputs is refused with one
  line saying what could not be judged; a repository that never had the check is not judged by it.
- **Set up a worktree's dependencies with `scripts/agent/worktree-setup <worktree>`** (`--help`), never by
  copying or APFS-cloning `node_modules`: a `cp -Rc` of the JS dependencies writes about 93k inodes and
  keeps fseventsd above 100% CPU for its length, and its deletion costs the same again. The script links each
  `node_modules` folder entry by entry, in about 0.1 s, into one read-only pnpm install per set of install inputs
  (lockfile, `.npmrc`, workspace manifests, patches, platform and Node major) under `~/ardia-scratch/deps.noindex/<key>`.
  The first worktree on new inputs builds that install under `locked pod`: about 6 s, plus any wait for running app
  builds. `@ardia/*` links point at the worktree's own packages.
  - `apps/phone` has its own workspace and lockfile (with `packages/phone`), so the setup gives it a real install of its
    own, `pnpm install --frozen-lockfile --prefer-offline` under `locked pod` (about 2 s from pnpm's store), and skips it
    while its installed lockfile matches. Links can't serve it: React Native's and Expo's `pod install` resolve
    packages by real path, so links put the shared tree's paths into `Podfile.lock` and the Xcode project, and pod
    install writes into expo-sqlite, expo-modules-jsi and React Native's headers. In a worktree set up before #4751,
    run the setup again. Then the phone's checks run from `apps/phone` (`node_modules/.bin/tsrs -p .`, `node --test …`)
    and `apps/phone/scripts/build-sim-app` works (checked on a fresh worktree: 212 s, no tracked file changed).
  - In a linked worktree, never `pnpm install`: its `.pnpmfile.cjs` refuses, and the read-only tree stops a bypass.
    `pnpm run` and `pnpm exec` print the refusal and still run, but calling tools directly is quieter:
    `node_modules/.bin/tsrs -p .` or `node --import ./src/test-loader.mjs --test …` in `apps/browser`.
  - Changing dependencies (a lockfile, a patch, `pnpm patch`) needs a real install: `--undo` first, then
    `pnpm install` under `scripts/agent/locked pod`; to link again afterwards, run the setup with `--replace`, which
    swaps that real install for links. After pulling a new lockfile, run the setup again;
    `--status` says when a worktree no longer matches. `--prune` deletes cached installs no worktree uses. A git
    worktree's cache stays claimed while git still has the worktree (`git worktree move` included); `git worktree
    remove` clears that, while a worktree deleted by hand keeps its cache until `git worktree prune` runs. A scratch
    export that moves must run the setup again.
  - The script drops `.metadata_never_index` into the worktree, the cache, `~/ardia-scratch` and `~/ardia-wt`. On
    `mini`, run it there the same way, or `touch ~/ardia-scratch/.metadata_never_index` once.
- **Commit your own work to `main`** from the shared checkout, or push a branch from your worktree (`git add -p`
  or explicit paths, only your hunks). Never commit another agent's work in progress. The index and the working
  tree are shared, and `git commit -- <paths>` (`--only`) takes the whole working-tree file, other agents' hunks included: check `git diff --cached --stat` lists only your
  files, then commit the index with a bare `git commit -m …`. For a file that also holds someone else's uncommitted
  hunks, stage a blob (HEAD's copy plus your edits, `git hash-object -w`, `git update-index --cacheinfo
  100644,<blob>,<path>`) and check `git diff --cached`.
- **Never steal focus from the user.** They are working in other apps.
  - Launch the app only with `open -g` (never plain `open`, never `activate`) **and** with
    `ARDIA_BACKGROUND=1`: `open -g` alone does not stop LaunchServices from making the app
    frontmost once its windows appear (this stole the user's keystrokes). With it the process is
    BackgroundOnly and every activation path is guarded (the GPUI app's background mode, `crates/ardia-app/src/boot.rs`,
    and the engine's `WindowHost` activation). `lsappinfo front` must never show
    your pid. Its windows never come up over the owner's: every window (Chrome's bubbles and popups, panels, PiP,
    Little Ardia, sheets) has its level set a band below normal (normal at layer -1000000, floating at -999997), so
    it sits behind every other app's window, above the desktop, in production's order among its own and out of Mission
    Control (same file, "Behind the owner's windows"; `-level` still answers the level asked for).
  - Any standalone test program or prototype window you create must be unable to take focus
    (NSApplicationActivationPolicyProhibited/accessory, non-activating panels).
  - Never give an extension shortcut Global scope in a test instance. Chrome registers it as a system-wide hotkey,
    so it swallows that key in the owner's other apps for as long as the instance runs.
  - Don't use computer-use / screen-control tools on the user's apps. Never click or type in
    Dia (it's a read-only reference). Don't read Dia's user data
    (`~/Library/Application Support/Dia`), nor any other browser's real profile data;
    use fixtures you create. Dia's app bundle (binary, assets) may be read.
- **Isolated builds/instances** (several agents build and run at once). Use your agent name `<you>`:
  - Build (with `run_in_background`): `CARGO_TARGET_DIR=<your own target dir> scripts/build-gpui-macos.sh --out <your
    dir>` (`--release`, `--local-engine`, `--framework <path>`, `--no-framework`; `--help`). Never share a target dir
    between trees: the first build of a fresh one compiles `third_party/gpui`. Before a push, `scripts/gpui-checks.sh`
    runs CI's format, clippy, test and bundle steps; `scripts/check-fast.sh` is the one-minute subset
    (`docs/gpui-checks.md`). To choose where a heavy build or test run goes, `scripts/agent/pick-host [min_free_gb]`
    prints the least loaded Mac on AC power with enough disk and reserves it for 5 minutes, so parallel agents spread
    out. `/tmp/ac-<name>.holder` says who holds a lock. Every `scripts/agent` script takes `--help`.
  - Run hidden: `open -g -n --env ARDIA_BACKGROUND=1 --env ARDIA_DATA_DIR=<scratch>/data
    [--env ARDIA_REMOTE_DEBUGGING_PORT=<port>] [--env ARDIA_TEST_INPUT=1] <your dir>/Ardia.app`, or run
    `<your dir>/Ardia.app/Contents/MacOS/ardia --background --data-dir <scratch>/data` (`--help` lists the options;
    `--mock-engine` runs the UI without Chromium). Quit only your own instance, never `pkill Ardia`.
  - Drive it through its control socket, `<scratch>/data/ArdiaControl.sock`: newline-delimited JSON, and `methods`
    lists every method (`docs/control-socket.md`); `input` sends real mouse and keys when the instance has
    `ARDIA_TEST_INPUT=1`. Pages: CDP on the DevTools port (`http://localhost:<port>/json`, `Runtime.evaluate`,
    `Page.captureScreenshot`, `Target.createTarget` to open a URL; `open -a` routes to whichever instance macOS picks).
  - The shared UI (Linux and Windows) is checked with `pnpm -C apps/desktop typecheck`, `test:graph` and `test:host`,
    its node tests (`apps/browser`), and on CI's Linux and Windows runners; it never runs on the Mac.
- **Shared files** several agents must touch: `crates/ardia-app/src/app_commands.rs`,
  `crates/ardia-app/src/control_protocol.rs`, `crates/ardia-state/src/settings.rs`,
  `apps/browser/src/state/commands/commands.ts`, `apps/browser/src/App.tsx`, `apps/browser/src/state/settings/settings.ts`,
  `apps/browser/src/components/ui/theme.ts`, ArdiaCore's `public/ArdiaCore.h`, `ardiacore_*.mm` and `ac_browser*.mm`:
  re-read right before each edit, keep edits small and additive (add your case/item/field; don't restructure), and
  never undo someone else's lines.
- **Scratch files** go in a subdirectory of the session scratchpad named for your task; clean up only that
  subdirectory, never with globs in the shared root (other agents' files live there).
- The store API is documented in `docs/store-api.md` (read it before touching app state).
- Tests, test-instance variables and what background mode changes: `docs/testing.md`. Benchmarks and the perf gate:
  `docs/perf/README.md`.
- The Bash tool runs zsh: quote globs (`--include='*.mm'`, `'/tmp/ac-*.holder'`) or use `git grep -n PAT -- '*.mm'`.
- **Verify before reporting done.** At minimum: what you touched typechecks and builds (`scripts/check-fast.sh` and a
  cargo build for `crates/`, `pnpm exec tsrs -p <pkg>` for the shared UI), and you exercised the feature in a running
  instance through its control socket or CDP.
  - Camera and microphone: a hidden instance captures only from Chrome's fake devices (`docs/testing.md`). Run capture
    tests on a copy without the device entitlements (ad hoc, hardened runtime), so macOS refuses a real device without
    asking: on 2026-10-01 a Debug build's microphone stream raised macOS's consent dialog on the owner's screen.
  - Keyboard shortcuts: the Mac's menu and default keys live in `crates/ardia-app/src/app_commands.rs`, the shared UI's
    in `state/commands/commandCatalog.ts`; after editing the catalog, run `node apps/browser/scripts/command-tables.mjs`
    to regenerate `BrowserCommand`.
  - CDP (`ARDIA_REMOTE_DEBUGGING_PORT`) and engine switches reach Chrome only on a scratch `ARDIA_DATA_DIR`: on the real
    data dir the browser process removes every switch that opens the profile to outside control (remote debugging,
    unpacked extensions, automation, proxies, certificate overrides, net-log), also after chrome://flags have been
    applied, and unsets `SSLKEYLOGFILE` (`ac_main_delegate.cc`), so nothing drives or records the real profile.
  - Native UI: `screencapture -l <windowID> -o` (find the id with CGWindowList by owner PID). It captures the window's
    own content even while the owner's windows cover it. Wrap every capture in `timeout 20`: with the screen locked
    they can hang instead of failing.
  - The user's screen may be locked: screen captures then fail or deliver no frames. Render the views without a window
    with `ARDIA_SHOTS=<dir> cargo test -p ardia-ui --test shots`, read state through the control socket, and list
    "needs visual check" items in your report.
  - Trackpad scrolling in a hidden instance: `scripts/agent/trackpad <pid> <window-number> <x> <y> <dy> <steps>
    [end|hold|momentum]` posts a phased two-finger scroll through the system event path, with no pointer move or
    activation (`--help`).
- Code style: read the surrounding code first and match its naming and idioms. No comments (AGENTS.md).
  Keep files cohesive; new features go in new files where sensible.
- Dia fidelity: when you build UI, match Dia, and check it with numbers against a Dia capture
  (same crop, same state) before calling it a match (`docs/dia-spec.md`, `docs/dia-feature-parity.md`).

## Driving a hidden GPUI build

Drive and capture a hidden instance of the GPUI app (`scripts/build-gpui-macos.sh`) this way:

- **Keep it drawing.** A covered window stops drawing, so `screencapture -l <windowID> -o` returns its last frame
  (old chrome over moved pages). Launch with `ARDIA_FRAME_TAP=<scratch dir>` beside `ARDIA_BACKGROUND=1` (the tap is
  ignored without it) and the window keeps drawing while covered; `screencapture -l` against it then shows the
  current frame. A locked screen still blocks the capture: say what needs a visual check.
- **Seed state before launch.** Write the data dir's `session.json` (settings, windows, tabs) before the app starts,
  as `scripts/agent/config_matrix/live.py`'s `seed` does. A background instance refuses `eval_command` (use the
  dedicated socket methods: `apply`, `tabs.*`, `peek.*`, `settings.set`, …), and a shortcut sent through the input
  socket may not reach the browser, so set layout and settings by seeding rather than by keys where you can.
- **Real input.** Launch with `ARDIA_TEST_INPUT=1` and send `{"method": "input", "params": {"actions": [...]}}` on
  the control socket: `move`, `click` and `key` (`"key": "cmd-s"`), in window points from the top left. `"native":
  true` on a click or key makes it an AppKit event sent to the window; nothing moves the real pointer.
- **Keep the data dir short and under `~`.** The control socket is refused when `<data dir>/ArdiaControl.sock` is
  over 100 bytes (`MAX_SOCKET_PATH`, `crates/ardia-app/src/ipc.rs`), which leaves about 82 bytes for
  `ARDIA_DATA_DIR`; the app then starts without a socket, with only a warning in the log. A data folder writable by
  others, such as one made straight in `/tmp`, is refused too, so use a short private dir under `~`.
- **Metal Toolchain.** A Mac without it fails every GPUI build with `cannot execute tool 'metal' due to missing Metal
  Toolchain`. Run `xcodebuild -downloadComponent MetalToolchain` once per Mac.

## Launch variables

The GPUI app reads `ARDIA_DATA_DIR`, `ARDIA_BACKGROUND`, `ARDIA_REMOTE_DEBUGGING_PORT`, `ARDIA_MOCK_ENGINE`,
`ARDIA_TEST_INPUT` and `ARDIACORE_FRAMEWORK` (`crates/ardia-app/src/cli.rs`, each with a command-line twin), plus the
`ARDIA_TEST` and `ARDIA_TRACE` keys its tests name. The table is the launch contract the engine and the desktop hosts
share (the engine gets `--ardia-*` switches, `ac_launch_switches.cc`; JS: `platform/launchConfig.ts`); scripts set it
with `launch(app, { instance, test, trace })` in `scripts/lib/instance.mjs`. A list splits at a comma unless the entry before it takes commas (paths, URLs,
`chromiumSwitches`); a bare key means `1`; an unknown key is logged and ignored.

| Variable | Key / value | What it does |
| --- | --- | --- |
| `ARDIA_DATA_DIR` | path | Scratch data dir: Chrome's data in `<dir>/Chromium`, the app's documents, defaults, keychain items and Sparkle state; Chrome gets `--use-mock-keychain`. A Debug build refuses to start without one |
| `ARDIA_BACKGROUND` | `1` (anything but empty or `0`) | Hidden test instance (Rules › never steal focus; `docs/testing.md`) |
| `ARDIA_REMOTE_DEBUGGING_PORT` | port | CDP on that port, only on the mock keychain. CDP doesn't go through Settings › Advanced › Let programs control Ardia, so that switch can't be judged on an instance with a port: test it on one launched without |
| `ARDIA_INSTANCE` | `chromiumSwitches=--a --b=x,y` | Extra Chrome switches, space-separated, only on the mock keychain; background mode drops the auto-accept capture ones, and `--ardia-*` never passes |
| | `downloadsDir=<dir>` | Chrome's default download folder for this launch, never written to the profile |
| | `updateFeed=<url>` | Sparkle's feed; a scratch instance checks for updates only with one |
| | `allowAudio` · `allowOcclusion` | Background mode keeps sound · keeps Chrome's occlusion |
| | `releaseNotes` | Opens the release notes as after an update (works on a Developer ID build: the release smoke) |
| | `cliHome=<dir>` · `cliBinDir=<dir>` · `cliUrl=<url>` | Where the `ardia` command installs, links and downloads from (`docs/cli.md`); a test instance installs only with the first two, and links plugins' programs only into `cliBinDir` (`docs/plugins.md` › programs) |
| | `syncFolder=<dir>` | The sync folder |
| | `sharedFolders=<dir>` | Where Share Folder… creates shared folders and where Add Shared Folder… starts (`iCloud Drive › Ardia Shared` otherwise; a scratch data dir uses `<data dir>/Ardia Shared`), `docs/shared-folders.md` |
| | `importSourceDir=<dir>` · `importSafariHome=<dir>` | Where import looks for other browsers and Safari's home, so a scratch instance never sees the owner's profiles |
| `ARDIA_SWITCHES` | `name=on\|off,…` | Kill switches (`platform/killSwitches.ts` `SWITCHES`, at most 8, on by default) and experiments (`EXPERIMENTS`: `serverWindowDragAllOpen`, `dragRegionEveryMount`, off by default). Honoured in every build (`docs/kill-switches.md`) |
| `ARDIA_TRACE` | `visibility` | Occlusion and each WebView attach/detach, `[ardiacore-vis]` in the system log |
| | `pip` · `pipZoom` | PiP windows to `/tmp/ac-pip-trace.log` · PiP zoom gestures, `[pip-zoom]` |
| | `trafficLights` | Every traffic-light change to `<data dir>/traffic-lights.log` |
| | `profileGate` | The browser process's parsed and gated command lines, at startup and after chrome://flags |
| `ARDIA_TEST` | `keychain=file` (+ `keychainHiddenReads=<n>`, `keychainFail=decode\|denied\|interaction\|entitlement\|io`) | A file-backed keychain in the data dir instead of the login keychain |
| | `safeStorageAnswer=start-over` | Answers the Safe Storage dialog with Start Over (background mode) |
| | `reauth=granted` | Grants macOS re-auth requests in background mode (otherwise refused) |
| | `bluetoothChooser` · `mediaRouteProvider` · `externalProtocolNoLaunch` · `systemMediaPermission=denied\|ask\|ask-slow` | Engine fakes: Bluetooth chooser events, a test Cast sink, external protocols recorded instead of opened, camera and microphone permission |
| | `externalProtocolApp=<app path>` | With `externalProtocolNoLaunch`, the app that answers for a link no installed app opens (an `obsidian://` link without Obsidian), so its prompt and recorded launch can be tested |
| | `applyProfileGate` | Applies the real-profile switch gate on the mock keychain too |
| | `screenRecording=allowed\|denied` | What the share sheet is told about macOS Screen Recording permission (Chrome still checks the real one); background mode never asks macOS for it |
| | `contextMenu` | Context menus dump to `<data dir>/context-menu.json` and take their pick from `….pick` |
| | `systemLocationPermission=ask\|denied\|granted` | The app's macOS location access (`ArdiaLocation`): `ask` is not determined and a request answers Allow. A background instance never asks macOS and reads as not determined without it |
| | `appMenu` · `appDialog` | The app's own menus (`showMenu`) dump to `<data dir>/menu.json` and take their pick from `….pick` · `confirm` and `prompt` dump to `dialog.json` and take their answer from `….pick` |
| | `pipSelfTest=close\|backToTab\|hover\|style` · `pipHover=close\|back` | PiP self-tests on the first PiP window (background mode), results in the data dir |
| | `fakeFullScreenMs=<ms>` | Length of the acted-out full-screen transition |
| | `shadersKeyWindow` | Metal views act as in the key window (the New Tab intro) |
| | `peekStrict` | Peek's test hooks stop relaxing its click checks |
| | `peekMesh=unavailable\|throws` · `peekReady=never` · `peekReduceMotion` · `peekSlow=<n>` | Peek's motion (`docs/peek-motion.md`): the Genie mesh reported missing or throwing on build, a page that never reports a drawn frame (the 150 ms timeout), Reduce Motion, and the Genie <n> times slower for captures |
| | `importSecret=<s>` · `importDiaBundleId=<id>` · `importDiaWindows=<json>` | Import's Safe Storage secret · the app Dia's tabs come from (opened hidden and quit by the import) · fixture windows answering for it, with no Automation prompt |
| | `controlDoorbell` | The control socket asks before admitting a program not signed with Ardia's Team ID, as a release does (test instances otherwise admit every process of the user; `docs/automation.md`). With `appDialog` the doorbell goes to `dialog.json` |
| | `cliInstallScript=<path>` | Another `ardia` installer script (the Linux and Windows hosts' installer; macOS no longer runs one) |
| | `applePasswordsPanel` | Background mode really opens macOS's Passwords panel for the key and Edit › AutoFill › Passwords… instead of logging it (`docs/testing.md`); the panel is another process's window and can show on screen |
| | `systemPanelRace` | Runs AppKit's delayed autofill show-or-hide pass right after the Passwords command, to check the panel survives it (`docs/testing.md`) |
| | `bundledPlugins=<dir>` | Built-in plugins come from this folder instead of `Ardia.app/Contents/Resources/Plugins` (`docs/plugins.md` › Built-in plugins) |
| | `legacySource=<home>` · `legacyCrashAfter=<step>` | The Netnyahoo → Ardia migration from a scratch home |
| | `bangsUrl` · `onboarding` · `whatsNew` · `telemetry` · `liveMock=<url>` · `calendarFixture` | Debug builds only: bang list, run onboarding, show What's New, send telemetry, live folders from a mock, the calendar fixture |
| | `cdpTabsVisible` | A tab that a DevTools-port client (`ARDIA_REMOTE_DEBUGGING_PORT`) attaches to stays visible to its renderer until that session detaches, as on the `ardia` command's token path (`ac_cli_visible_tabs.cc`; `docs/cli.md` › Input). The hold goes through `ardia::KeepTabVisible`, which the full screen controller discounts, so a page's full screen still reaches the window when no other visible capture is active |
| | `nativeDragRefused` | The engine refuses every macOS drag session a page asks for, as when one is already open, and ends the page's drag (`drag-end-check.mjs`; `docs/engine-build.md`, `chromium-drag-always-ends.patch`) |
| | `externalAppLaunch=1` | Windows self-check only: run each link in the data folder's `external-app-links.txt` through the real app-link gate and launch (`!` first marks one that must stay refused) |
| | `loginsDelay=<profile\|account>:<ms>`, `loginsReleaseAfter=<profile\|account>`, `loginsTimeout=<s>` | Sync's password read (`ac_passwords_logins`): hold one store's answer, drop the read as a profile shutdown does once that store has answered, and the bridge's deadline (30 s otherwise) |
| `ARDIA_FEEDBACK_URL` | URL | Report a Problem's endpoint, e.g. `http://127.0.0.1:4319/api/feedback` for `node infra/feedback/server.mjs --local <dir>` |
| `ARDIA_PREWARM` | set | Not a setting: an older running app sets it on the staged update it prewarms, which then exits at once |

`ARDIA_TEST` and `ARDIA_TRACE` count only in a test instance: a build that isn't signed for distribution (Debug and
train builds qualify; `release.sh` builds don't), a scratch `ARDIA_DATA_DIR`, and, in the engine, `--user-data-dir` at
`<data dir>/Chromium` on the mock keychain. Otherwise they're ignored with one log line. Seams marked background mode
also need `ARDIA_BACKGROUND`. A build from before the launch contract gets the old variable names from
`scripts/lib/launchEnv.mjs`, so carry-over checks against old releases still work.

## Report format (your final message)
1. What you built (bullets, user-visible terms first).
2. Files created/changed.
3. How you verified it (commands + results).
4. Anything unfinished, known bugs, or changes you need from other areas (a lockfile,
   files owned by others, integration points, a new engine framework).
