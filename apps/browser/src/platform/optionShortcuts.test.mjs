import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const read = (path) => readFileSync(new URL(`../../../../${path}`, import.meta.url), "utf8");

const engine = () => read("engine/ardiacore/src/ardia/core/ac_browser_window_keyboard.mm");

test("the engine hands an unhandled Option chord to the main menu, and tells the page it is a shortcut", () => {
  const source = engine();
  const preHandle = source.match(/PreHandleKeyboardEvent\([\s\S]*?\n\}\n/)?.[0];
  const handle = source.match(/ACBrowserWindow::HandleKeyboardEvent\([\s\S]*?\n\}\n/)?.[0];
  assert.ok(preHandle && handle, "found both key handlers");
  assert.match(preHandle, /NSEventModifierFlagOption[\s\S]*MenuHasKeyEquivalent\(NSApp\.mainMenu/);
  assert.match(handle, /NSEventModifierFlagOption[\s\S]*performKeyEquivalent/);
});
