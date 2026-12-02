import assert from "node:assert/strict";
import { test } from "node:test";
import { createAppIconStore, type AppIconNative } from "./appIconRules.ts";

type Calls = { changed: string[]; failed: number };

function fakeNative(inUse: string, offered: string[], refuse: (id: string) => boolean = () => false): AppIconNative & { inUse: () => string } {
  let current = inUse;
  return {
    inUse: () => current,
    choices: async () => offered,
    current: async () => current,
    choose: async (id) => {
      if (refuse(id) || !offered.includes(id)) throw new Error("refused");
      current = id;
      return id;
    },
  };
}

function storeFor(native: AppIconNative) {
  const calls: Calls = { changed: [], failed: 0 };
  const icons = createAppIconStore(native, { changed: (id) => calls.changed.push(id), failed: () => (calls.failed += 1) });
  return { ...icons, calls };
}

test("loading reads the system's choices in the Mac's order and the icon in use", async () => {
  const { store, load } = storeFor(fakeNative("ocean-flat", ["ocean-flat", "default", "sparkle", "ocean"]));
  await load();
  assert.deepEqual(store.getState(), { offered: ["default", "ocean", "ocean-flat"], current: "ocean-flat", loaded: true });
});

test("a missing or failing module leaves nothing to choose, and an unknown icon in use reads as the default", async () => {
  const broken = storeFor({ choices: async () => Promise.reject(new Error("gone")), current: async () => "default", choose: async () => "default" });
  await broken.load();
  assert.deepEqual(broken.store.getState(), { offered: [], current: "default", loaded: true });
  const odd = storeFor(fakeNative("sparkle", ["default", "plum"]));
  await odd.load();
  assert.equal(odd.store.getState().current, "default");
});

test("choosing shows the new icon at once and keeps it when the system applies it", async () => {
  const native = fakeNative("default", ["default", "plum", "plum-flat"]);
  const { store, load, choose, calls } = storeFor(native);
  await load();
  const pending = choose("plum-flat");
  assert.equal(store.getState().current, "plum-flat");
  await pending;
  assert.equal(store.getState().current, "plum-flat");
  assert.equal(native.inUse(), "plum-flat");
  assert.deepEqual(calls, { changed: ["plum-flat"], failed: 0 });
});

test("a refused change puts the selection back where it was and reports the failure once", async () => {
  const native = fakeNative("midnight", ["default", "midnight", "noir"], (id) => id === "noir");
  const { store, load, choose, calls } = storeFor(native);
  await load();
  await choose("noir");
  assert.equal(store.getState().current, "midnight");
  assert.equal(native.inUse(), "midnight");
  assert.deepEqual(calls, { changed: [], failed: 1 });
});

test("an icon the system didn't offer, or the one already in use, is never sent to it", async () => {
  const native = fakeNative("default", ["default", "plum"]);
  const { store, load, choose, calls } = storeFor(native);
  await load();
  await choose("noir");
  await choose("default");
  assert.equal(store.getState().current, "default");
  assert.deepEqual(calls, { changed: [], failed: 0 });
});

test("a load that finishes after a choice doesn't put the old icon back", async () => {
  let answer: (id: string) => void = () => undefined;
  const native: AppIconNative = {
    choices: async () => ["default", "plum"],
    current: () => new Promise<string>((resolve) => (answer = resolve)),
    choose: async (id) => id,
  };
  const { store, load, choose } = storeFor(native);
  store.setState({ offered: ["default", "plum"] });
  const loading = load();
  await choose("plum");
  answer("default");
  await loading;
  assert.equal(store.getState().current, "plum");
});

function slowNative(inUse: string, offered: string[]) {
  let current = inUse;
  const waiting: (() => void)[] = [];
  const native: AppIconNative = {
    choices: async () => offered,
    current: async () => current,
    choose: (id) => {
      if (id === current) return Promise.resolve(current);
      return new Promise<string>((resolve) =>
        waiting.push(() => {
          current = id;
          resolve(id);
        }),
      );
    },
  };
  const settle = async () => {
    for (let turn = 0; turn < 5; turn++) await Promise.resolve();
  };
  return { native, inUse: () => current, applyNext: () => waiting.shift()?.(), settle };
}

test("choosing the old icon again while a change is still being applied ends on the icon the system shows", async () => {
  const system = slowNative("default", ["default", "plum"]);
  const { store, load, choose } = storeFor(system.native);
  await load();
  const first = choose("plum");
  const second = choose("default");
  await system.settle();
  system.applyNext();
  await system.settle();
  system.applyNext();
  await Promise.all([first, second]);
  assert.equal(system.inUse(), "default");
  assert.equal(store.getState().current, system.inUse());
});

test("a refresh that starts while a change is being applied doesn't put the old icon back", async () => {
  const system = slowNative("default", ["default", "plum"]);
  let answerChoices: (ids: string[]) => void = () => undefined;
  const { store, load, choose } = storeFor(system.native);
  await load();
  system.native.choices = () => new Promise<string[]>((resolve) => (answerChoices = resolve));
  const change = choose("plum");
  const refresh = load();
  await system.settle();
  system.applyNext();
  await change;
  answerChoices(["default", "plum"]);
  await refresh;
  assert.equal(system.inUse(), "plum");
  assert.equal(store.getState().current, "plum");
});

test("two refused changes and a failed read leave the last icon the system confirmed", async () => {
  const native = fakeNative("default", ["default", "plum", "ocean"], () => true);
  const { store, load, choose, calls } = storeFor(native);
  await load();
  native.current = () => Promise.reject(new Error("gone"));
  void choose("plum");
  await choose("ocean");
  assert.equal(store.getState().current, "default");
  assert.equal(calls.failed, 2);
});

test("a refresh that fails keeps the icons and the selection already read from the system", async () => {
  const native = fakeNative("plum", ["default", "plum", "ocean"]);
  const { store, load, choose } = storeFor(native);
  await load();
  const read = native.current;
  native.current = () => Promise.reject(new Error("gone"));
  await load();
  assert.deepEqual(store.getState(), { offered: ["default", "plum", "ocean"], current: "plum", loaded: true });
  native.current = read;
  await choose("ocean");
  assert.equal(store.getState().current, "ocean");
});
