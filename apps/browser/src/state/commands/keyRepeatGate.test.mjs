import assert from "node:assert/strict";
import { test } from "node:test";
const { KEY_REPEAT_IGNORED_COMMANDS } = await import("./commandInteraction.ts");

test("the WebUI key handlers ignore autorepeat for Open Command Bar only", () => {
  assert.deepEqual([...KEY_REPEAT_IGNORED_COMMANDS].sort(), ["focusCommandBar"]);
});
