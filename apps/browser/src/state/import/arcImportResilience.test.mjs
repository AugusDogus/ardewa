import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { beforeEach, test } from "node:test";
globalThis.require = createRequire(import.meta.url);
globalThis.__DEV__ = false;
globalThis.fetch = async () => ({ status: 200 });

let keysForgotten = 0;
let discardedTokens = [];
let writtenTokens = [];
let listeners = [];
let importHandler = null;
let diaTabsHandler = async () => ({ profiles: [], windowCount: 0, skipped: 0, duplicates: 0, favicons: [] });

globalThis.acTestNativeModules = {
  ArdiaImport: {
    addListener: (_name, fn) => {
      listeners.push(fn);
      return {
        remove() {
          listeners = listeners.filter((f) => f !== fn);
        },
      };
    },
    cancelImport() {},
    discardImported(token) {
      discardedTokens.push(token);
    },
    writeImported: async (token) => {
      writtenTokens.push(token);
      return JSON.stringify({ cookies: 1, cookiesRejected: 0, cookiesExisting: 0, addresses: 0, cards: 0 });
    },
    forgetUnlockedKeys() {
      keysForgotten += 1;
    },
    isBrowserUnlocked: () => true,
    listBrowsers: async () => "[]",
    listExtensions: async () => "[]",
    readDiaTabs: async () => JSON.stringify(await diaTabsHandler()),
    importData: async (jobId, browserId, profileId, kinds) => importHandler(jobId, browserId, profileId, kinds),
  },
};

await import("../../test-native/index.ts");
const { useBrowser } = await import("../browser/store.ts");
const { importNow, patchImport, startImport } = await import("./flow.ts");
const { runImport } = await import("./runImport.ts");
const { windowFor } = await import("./tabImport.ts");
const { mergeImportedBookmarks } = await import("./bookmarkMerge.ts");

const source = {
  id: "arc",
  name: "Arc",
  family: "arc",
  requiresExport: false,
  needsKeychain: false,
  sidebar: "arc",
  profiles: [{ id: "Default", name: "Default", path: "/arc", isDefault: true, available: ["spaces", "bookmarks"], spaces: [] }],
};

beforeEach(() => {
  keysForgotten = 0;
  discardedTokens = [];
  writtenTokens = [];
  listeners = [];
  diaTabsHandler = async () => ({ profiles: [], windowCount: 0, skipped: 0, duplicates: 0, favicons: [] });
  importHandler = async () =>
    JSON.stringify({
      browserId: "arc",
      profileId: "Default",
      history: [],
      historyCount: 0,
      tabs: [],
      tabGroups: [],
      credentials: [],
      cookieCount: 0,
      addressCount: 0,
      cardCount: 0,
      spaces: [],
      favorites: [],
      favicons: [],
      failed: [],
      warnings: [],
    });
  useBrowser.setState({ bookmarks: { nodes: {} } });
  useBrowser.getState().hydrate({});
});

test("an apply error after native progress marks the stage failed, discards vault tokens, and forgets keys", async () => {
  importHandler = async (jobId) => {
    for (const fn of [...listeners]) {
      fn({ jobId, type: "progress", kind: "spaces", phase: "start", processed: 0 });
      fn({ jobId, type: "progress", kind: "spaces", phase: "end", processed: 1 });
    }
    return JSON.stringify({
      browserId: "arc",
      profileId: "Default",
      history: [],
      historyCount: 0,
      tabs: [],
      tabGroups: [],
      credentials: [],
      cookieCount: 0,
      addressCount: 0,
      cardCount: 0,
      vaultToken: "tok-apply-fail",
      spaces: null,
      favorites: [],
      favicons: [],
      failed: [],
      warnings: [],
    });
  };
  patchImport({ source, sourceProfiles: ["Default"], spaces: [], target: "default", kinds: new Set(["spaces"]) });
  await runImport(new Set(["spaces"]));
  await new Promise((r) => setTimeout(r, 0));
  const step = importNow().step;
  assert.equal(step.name, "done");
  assert.equal(keysForgotten, 1);
  assert.deepEqual(discardedTokens, ["tok-apply-fail"]);
  assert.ok(step.failures.some((f) => f.kind === "spaces"));
  assert.ok(step.notes.some((n) => n.startsWith("The import stopped early")));
});

test("an aborted job that fails does not clear a replacement session's unlocked keys", async () => {
  let release;
  importHandler = () =>
    new Promise((resolve) => {
      release = () =>
        resolve(
          JSON.stringify({
            browserId: "arc",
            profileId: "Default",
            history: [],
            historyCount: 0,
            tabs: [],
            tabGroups: [],
            credentials: [],
            cookieCount: 0,
            addressCount: 0,
            cardCount: 0,
            vaultToken: "tok-aborted",
            spaces: null,
            favorites: [],
            favicons: [],
            failed: [],
            warnings: [],
          }),
        );
    });
  const stopFirst = startImport(0);
  patchImport({ source, sourceProfiles: ["Default"], spaces: [], target: "default", kinds: new Set(["spaces"]) });
  const firstRun = runImport(new Set(["spaces"]));
  const stopSecond = startImport(0);
  keysForgotten = 0;
  release();
  await firstRun;
  assert.equal(keysForgotten, 0);
  assert.deepEqual(discardedTokens, ["tok-aborted"]);
  stopFirst();
  const reset = startImport(0);
  void reset;
});

test("malformed Dia tabs replies never cause unhandled rejections or stop file-backed imports", async () => {
  const unhandled = [];
  const onUnhandled = (err) => unhandled.push(err);
  process.on("unhandledRejection", onUnhandled);
  const badReplies = [
    null,
    { windowCount: 1, profiles: null },
    { windowCount: 1, profiles: [{ id: "p1", index: 1, pinned: [], tabs: [] }] },
    { windowCount: 1, profiles: [{ id: "p1", name: "Personal", index: 1, pinned: [{ url: 42, title: "Bad", pinned: true }], tabs: [] }] },
    {
      windowCount: 1,
      profiles: [{ id: "p1", name: "Personal", index: 1, pinned: [], tabs: [{ url: "https://ok.example/", title: "Ok", pinned: false }] }],
      favicons: [{ page: null, icon: "", png: "" }],
    },
  ];
  try {
    const diaSource = {
      id: "dia",
      name: "Dia",
      family: "chromium",
      requiresExport: false,
      needsKeychain: false,
      asksAppForTabs: true,
      profiles: [
        { id: "Default", name: "Personal", path: "/dia/Default", isDefault: true, available: ["history", "tabs", "pinnedTabs"] },
        { id: "Profile 1", name: "Work", path: "/dia/Profile 1", isDefault: false, available: ["history", "tabs", "pinnedTabs"] },
      ],
    };
    for (const bad of badReplies) {
      diaTabsHandler = async () => bad;
      const seenProfiles = [];
      importHandler = async (_jobId, _browserId, profileId) => {
        seenProfiles.push(profileId);
        return JSON.stringify({
          browserId: "dia",
          profileId,
          history: [{ url: `https://${profileId.toLowerCase()}.example/`, title: profileId, visits: 1, lastVisit: 1_700_000_000_000 }],
          historyCount: 1,
          tabs: [],
          tabGroups: [],
          credentials: [],
          cookieCount: 0,
          addressCount: 0,
          cardCount: 0,
          spaces: [],
          favorites: [],
          favicons: [],
          failed: [],
          warnings: [],
        });
      };
      patchImport({
        source: diaSource,
        sourceProfiles: ["Default", "Profile 1"],
        spaces: [],
        target: "default",
        kinds: new Set(["history", "tabs", "pinnedTabs"]),
      });
      await runImport(new Set(["history", "tabs", "pinnedTabs"]));
      await new Promise((r) => setTimeout(r, 0));
      assert.deepEqual(seenProfiles, ["Default", "Profile 1"]);
      const step = importNow().step;
      assert.equal(step.name, "done");
      assert.ok(!step.failures.some((f) => f.kind === "history"));
    }
    assert.equal(unhandled.length, 0);
  } finally {
    process.off("unhandledRejection", onUnhandled);
  }
});

test("a job canceled during history apply discards its vault token without writing cookies", async () => {
  let releaseHistory;
  let notifyHistoryStarted;
  const historyStarted = new Promise((resolve) => {
    notifyHistoryStarted = resolve;
  });
  const origImportHistory = useBrowser.getState().importHistory;
  useBrowser.setState({
    importHistory: () =>
      new Promise((resolve) => {
        releaseHistory = () => resolve({ added: 1, batches: 1, failedBatches: 0 });
        notifyHistoryStarted();
      }),
  });
  try {
    importHandler = async () =>
      JSON.stringify({
        browserId: "arc",
        profileId: "Default",
        history: [{ url: "https://pause.example/", title: "Pause", visits: 1, lastVisit: 1_700_000_000_000 }],
        historyCount: 1,
        tabs: [],
        tabGroups: [],
        credentials: [],
        cookieCount: 2,
        addressCount: 0,
        cardCount: 0,
        vaultToken: "tok-cancel-mid-apply",
        spaces: [],
        favorites: [],
        favicons: [],
        failed: [],
        warnings: [],
      });
    const stopFirst = startImport(0);
    patchImport({ source, sourceProfiles: ["Default"], spaces: [], target: "default", kinds: new Set(["history", "cookies"]) });
    const run = runImport(new Set(["history", "cookies"]));
    await historyStarted;
    const reset = startImport(0);
    void reset;
    releaseHistory();
    await run;
    assert.deepEqual(writtenTokens, []);
    assert.deepEqual(discardedTokens, ["tok-cancel-mid-apply"]);
    stopFirst();
  } finally {
    useBrowser.setState({ importHistory: origImportHistory });
  }
});

test("windowFor skips Little Ardia and private windows in favour of a main window", () => {
  const s = useBrowser.getState();
  const mainId = s.createWindow({ profileId: "default" });
  const smallId = s.createWindow({ kind: "small", profileId: "default" });
  const privId = s.createWindow({ kind: "private", profileId: "incognito" });
  useBrowser.setState((cur) => ({ ui: { ...cur.ui, focusOrder: [smallId, privId, mainId] } }));
  assert.equal(windowFor("default"), mainId);
});

test("large flat bookmark imports and addBookmarkTree avoid spread call-argument limits", () => {
  const count = 150_000;
  const drafts = Array.from({ length: count }, (_, i) => ({
    title: `Link ${i}`,
    url: `https://bm-${i}.example/`,
  }));
  const added = useBrowser.getState().addBookmarkTree("default", drafts);
  assert.equal(added.length, count);

  const nodes = {
    root: { kind: "folder", id: "root", parentId: null, title: "Bar", children: [], addedAt: 1 },
  };
  const incoming = Array.from({ length: 20_000 }, (_, i) => ({
    type: "url",
    title: `Arc ${i}`,
    url: `https://arc-bm-${i}.example/`,
  }));
  const merged = mergeImportedBookmarks(nodes, new Set(), [{ rootId: "root", nodes: incoming }], {
    source: "Arc",
    engine: "default",
    made: {},
  });
  assert.equal(merged.links, 20_000);
});
