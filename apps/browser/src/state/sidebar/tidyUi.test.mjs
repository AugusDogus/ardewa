import assert from "node:assert/strict";
import { test } from "node:test";
const { aiTidyNonce, groupsAddedIn } = await import("./tidyUi.ts");

test("each Tidy with AI press writes a new value, so the setting always changes and ardewa-ai hears it", () => {
  const first = aiTidyNonce("", 1_000_000);
  assert.notEqual(first, "");
  assert.notEqual(aiTidyNonce(first, 1_000_000), first, "two presses in the same millisecond still differ");
  assert.notEqual(aiTidyNonce(first, 1_000_001), first);
});

test("only unpinned groups made in this window after the press count as ardewa-ai's answer", () => {
  const groups = {
    old: { windowId: "w1", pinned: false },
    fresh: { windowId: "w1", pinned: false },
    pinned: { windowId: "w1", pinned: true },
    elsewhere: { windowId: "w2", pinned: false },
  };
  assert.deepEqual(groupsAddedIn({ groups }, "w1", new Set(["old"])), ["fresh"]);
  assert.deepEqual(groupsAddedIn({ groups }, "w3", new Set()), []);
});
