import assert from "node:assert/strict";
import test from "node:test";

import { blankFrame, runScenario, transition } from "./gpui-ux-invariants.mjs";

test("one white, black or transparent compositor frame counts as a flash", () => {
  const fixture = { total: 10_000, white: 110, black: 340, transparent: 0 };
  assert.equal(blankFrame(fixture), undefined);
  for (const color of ["white", "black", "transparent"]) {
    assert.equal(blankFrame({ ...fixture, [color]: 9_700 }), color);
    assert.equal(blankFrame({ ...fixture, [color]: 9_699 }), undefined);
  }
  assert.equal(blankFrame({ blank: "capture returned no window content" }), "capture returned no window content");
  assert.equal(blankFrame({ ready: true }), undefined);
});

test("a white frame fails a transition even if the destination paints", async () => {
  const capture = { rows: [] };
  await assert.rejects(
    transition(capture, "open a local site", () => {
      capture.rows.push({ total: 100, white: 100 }, { total: 100, green: 100 });
    }, (frames) => frames.some((frame) => frame.green === 100)),
    /open a local site: a blank frame was visible/,
  );
});

test("a pending launch can finish after cancellation without starting checks or the next launch", async (t) => {
  const controller = new AbortController();
  const { promise, resolve } = Promise.withResolvers();
  const launch = t.mock.fn(() => promise);
  const check = t.mock.fn();
  const running = runScenario(controller.signal, launch, check);
  assert.equal(launch.mock.callCount(), 1);
  controller.abort();
  resolve({});
  await running;
  await runScenario(controller.signal, launch, check);
  assert.equal(check.mock.callCount(), 0);
  assert.equal(launch.mock.callCount(), 1);
});
