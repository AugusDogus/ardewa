import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { runInNewContext } from "node:vm";

const script = readFileSync(new URL("../../../../crates/ardia-engine/src/page_script.js", import.meta.url), "utf8");
const start = script.indexOf("  const apply = Reflect.apply;");
const end = script.indexOf("  const asNative = ", start);
assert.ok(start > 0 && end > start, "the page script installs the picker clock");
const pickerClock = script.slice(start, end);

test("a page's virtual clocks cannot move a native picker event", () => {
  class Event {
    get timeStamp() {
      return 990;
    }
  }
  const date = { now: () => 1_795_000_000_010 };
  const clock = { now: () => 1_000 };
  const window = { performance: clock };
  runInNewContext(pickerClock, { window, Event, Date: date, web: true, isTop: true });

  date.now = () => 0;
  clock.now = () => 200_000;
  Object.defineProperty(Event.prototype, "timeStamp", { get: () => 5 });
  assert.equal(Reflect.set(window, "__ardiaPickerInputTime", () => 0), false);
  assert.equal(window.__ardiaPickerInputTime(new Event()), 1_795_000_000_000);
});
