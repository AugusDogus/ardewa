import assert from "node:assert/strict";
import { test } from "node:test";

globalThis.__DEV__ = false;
await import("../../test-native/index.ts");
const { useBrowser } = await import("../browser/store.ts");
const { setLive } = await import("../tabs/tabLive.ts");
const { useRegisteredProviders } = await import("../omnibox/providers.ts");
const { startHindsight, HINDSIGHT_KEYWORD } = await import("./hindsight.ts");
const { clearHindsight, hindsightPageCount, loadedIndex, recordPage, searchHindsight, setHindsightStorage } = await import("./hindsightStore.ts");

const S = () => useBrowser.getState();
const flush = async () => {
  for (let i = 0; i < 20; i++) await new Promise((r) => setImmediate(r));
};

function fakeBackend() {
  const rows = new Map();
  const calls = { clear: 0, write: 0 };
  return {
    rows,
    calls,
    async loadAll() {
      return [...rows.values()].map((row) => ({ ...row }));
    },
    async load(keys) {
      return keys.map((key) => (rows.has(key) ? { ...rows.get(key) } : undefined));
    },
    async write(put, drop) {
      calls.write++;
      for (const key of drop) rows.delete(key);
      for (const page of put) rows.set(page.key, { ...page });
    },
    async clear() {
      calls.clear++;
      rows.clear();
    },
  };
}

function fakeChannel() {
  const sent = [];
  let heard = null;
  return { sent, deliver: (data) => heard?.(data), post: (m) => sent.push(m), listen: (h) => void (heard = h), close: () => {} };
}

function manualClock() {
  const timers = [];
  return {
    later: (task) => {
      timers.push(task);
      return () => timers.splice(timers.indexOf(task) >>> 0, 1);
    },
    idle: (task) => task(),
    run: () => timers.splice(0).forEach((t) => t()),
  };
}

const SNAPSHOT = { refs: [{ role: "heading", name: "Ocean Diary" }, { role: "text", name: "The sea otter keeps the urchins in check, protecting the kelp canopy." }] };

function setup({ hindsight = true, snapshot = async () => SNAPSHOT } = {}) {
  const backend = fakeBackend();
  const channel = fakeChannel();
  setHindsightStorage({ backend, channel });
  S().hydrate({});
  S().updateSettings({ hindsight });
  const windowId = S().createWindow({ url: "http://localhost:8771/kelp.html" });
  const tabId = Object.values(S().tabs).find((t) => t.windowId === windowId).id;
  useBrowser.setState((s) => ({ tabs: { ...s.tabs, [tabId]: { ...s.tabs[tabId], title: "Ocean Diary", page: { kind: "loaded", nav: { url: s.tabs[tabId].url, seq: 1 } } } } }));
  const clock = manualClock();
  const snapshots = [];
  const stop = startHindsight(windowId, { later: clock.later, idle: clock.idle, now: () => 1_800_000_000_000, snapshot: (id) => (snapshots.push(id), snapshot(id)) });
  return { backend, channel, windowId, tabId, clock, snapshots, stop };
}

const finishLoading = (tabId) => {
  setLive(tabId, { isLoading: true });
  setLive(tabId, { isLoading: false });
};

test("a shown page that finishes loading is read once it settles and lands in the index and the store", async () => {
  const { backend, channel, tabId, clock, snapshots, stop } = setup();
  finishLoading(tabId);
  assert.deepEqual(snapshots, [], "nothing is read before the page settles");
  clock.run();
  await flush();
  assert.deepEqual(snapshots, [tabId]);
  assert.equal(backend.rows.size, 1);
  assert.match(backend.rows.get("http://localhost:8771/kelp.html").text, /sea otter/);
  assert.deepEqual(channel.sent, [{ kind: "changed", keys: ["http://localhost:8771/kelp.html"] }]);
  const hits = await searchHindsight("urchins", { limit: 3, now: 1_800_000_000_000 });
  assert.equal(hits[0].page.title, "Ocean Diary");
  finishLoading(tabId);
  clock.run();
  await flush();
  assert.equal(snapshots.length, 1, "the same page isn't read again right away");
  stop();
});

test("turning the setting off deletes the index and the store, and unregisters the providers", async () => {
  const { backend, channel, tabId, clock, stop } = setup();
  assert.deepEqual(useRegisteredProviders.getState().list.filter((p) => p.id.startsWith("hindsight")).map((p) => [p.id, p.keyword]), [["hindsight", undefined], ["hindsight.search", HINDSIGHT_KEYWORD]]);
  finishLoading(tabId);
  clock.run();
  await flush();
  assert.equal(backend.rows.size, 1);
  S().updateSettings({ hindsight: false });
  await flush();
  assert.equal(backend.rows.size, 0);
  assert.equal(backend.calls.clear, 1);
  assert.deepEqual(channel.sent.at(-1), { kind: "cleared" });
  assert.equal(hindsightPageCount(), 0);
  assert.equal(useRegisteredProviders.getState().list.filter((p) => p.id.startsWith("hindsight")).length, 0);
  finishLoading(tabId);
  clock.run();
  await flush();
  assert.equal(backend.rows.size, 0, "nothing is read while it's off");
  stop();
});

test("private windows, incognito profiles, unshown tabs, non-web pages and password pages are never read", async () => {
  const off = setup({ hindsight: false });
  finishLoading(off.tabId);
  off.clock.run();
  await flush();
  assert.deepEqual(off.snapshots, []);
  off.stop();

  const priv = setup();
  useBrowser.setState((s) => ({ windows: { ...s.windows, [priv.windowId]: { ...s.windows[priv.windowId], kind: "private" } } }));
  finishLoading(priv.tabId);
  priv.clock.run();
  await flush();
  assert.deepEqual(priv.snapshots, []);
  priv.stop();

  const local = setup();
  useBrowser.setState((s) => ({ tabs: { ...s.tabs, [local.tabId]: { ...s.tabs[local.tabId], url: "file:///home/me/notes.html" } } }));
  finishLoading(local.tabId);
  local.clock.run();
  await flush();
  assert.deepEqual(local.snapshots, []);
  local.stop();

  const login = setup({ snapshot: async () => ({ refs: [{ role: "text", name: "Sign in" }, { role: "textbox", redacted: true }] }) });
  finishLoading(login.tabId);
  login.clock.run();
  await flush();
  assert.deepEqual(login.snapshots, [login.tabId]);
  assert.equal(login.backend.rows.size, 0);
  login.stop();

  const moved = setup({ snapshot: async (id) => (useBrowser.setState((s) => ({ tabs: { ...s.tabs, [id]: { ...s.tabs[id], url: "https://elsewhere.test/" } } })), SNAPSHOT) });
  finishLoading(moved.tabId);
  moved.clock.run();
  await flush();
  assert.equal(moved.backend.rows.size, 0, "a page that navigated while it was read is dropped");
  moved.stop();
});

test("another window's changes and clears reach this window's loaded index, and bad messages are ignored", async () => {
  const { backend, channel, stop } = setup();
  await loadedIndex();
  backend.rows.set("https://other.test", { key: "https://other.test", url: "https://other.test/", title: "Other", text: "walrus tusks", profileId: "default", visitedAt: 1 });
  channel.deliver({ kind: "changed", keys: ["https://other.test"] });
  await flush();
  assert.equal(hindsightPageCount(), 1);
  for (const bad of [null, "cleared", { kind: "changed", keys: "x" }, { kind: "changed", keys: [1] }, { kind: "changed", keys: Array(65).fill("k") }, { kind: "other" }]) channel.deliver(bad);
  await flush();
  assert.equal(hindsightPageCount(), 1);
  backend.rows.delete("https://other.test");
  channel.deliver({ kind: "changed", keys: ["https://other.test"] });
  await flush();
  assert.equal(hindsightPageCount(), 0, "a page another window evicted leaves");
  await recordPage({ key: "https://a.test/", url: "https://a.test/", title: "A", text: "x", profileId: "default", visitedAt: 2 });
  channel.deliver({ kind: "cleared" });
  assert.equal(hindsightPageCount(), 0);
  stop();
});

test("Clear Hindsight empties the store even while a write is queued", async () => {
  const { backend, stop } = setup();
  const write = recordPage({ key: "https://a.test/", url: "https://a.test/", title: "A", text: "alpha", profileId: "default", visitedAt: 2 });
  await clearHindsight();
  await write;
  assert.equal(backend.rows.size, 0);
  assert.equal((await searchHindsight("alpha", { limit: 3, now: 3 })).length, 0);
  stop();
});

test("the providers answer only long enough queries without a keyword, and the window's profile only", async () => {
  const { stop } = setup();
  await recordPage({ key: "https://a.test/", url: "https://a.test/", title: "A", text: "quokka migration", profileId: "default", visitedAt: 2 });
  await recordPage({ key: "https://b.test/", url: "https://b.test/", title: "B", text: "quokka party", profileId: "work", visitedAt: 2 });
  const [global, scoped] = useRegisteredProviders.getState().list.filter((p) => p.id.startsWith("hindsight"));
  const signal = new AbortController().signal;
  assert.deepEqual(await global.query("qu", signal), []);
  const rows = await global.query("quokka", signal);
  assert.deepEqual(rows.map((r) => r.url), ["https://a.test/"]);
  assert.match(rows[0].subtitle, /quokka migration/);
  assert.equal((await scoped.query("q", signal)).length, 1);
  stop();
});
