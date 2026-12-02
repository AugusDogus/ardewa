import assert from "node:assert/strict";
import { after, test } from "node:test";
const { AGENT_COLOR_COUNT, agentColorOf, agentSessionsNow, colorSessions, sessionColorIndex, sessionsShownIn } = await import("./agentSessions.ts");
const { cliHoldSessions, cliHoldsClockForTests, holdForCli, releaseAllCliHolds, releaseFromCli, onCliHoldsChanged } = await import("./cliHolds.ts");
const { setConsentPeriod } = await import("../telemetry/consentPeriod.ts");
const { noteAgentSectionActivation, noteAgentSectionShown, takeCliCounts } = await import("../telemetry/cliCounts.ts");

let now = 0;
cliHoldsClockForTests(() => now);

after(() => {
  releaseAllCliHolds();
  cliHoldsClockForTests(() => performance.now());
});

test("a session's colour comes from its key alone", () => {
  for (const key of ["a1b2c3", "demo", "", "ünïcødé", "x".repeat(200)]) {
    const color = sessionColorIndex(key);
    assert.ok(Number.isInteger(color) && color >= 0 && color < AGENT_COLOR_COUNT);
    assert.equal(sessionColorIndex(key), color);
  }
  const spread = new Set(Array.from({ length: 64 }, (_, i) => sessionColorIndex(`session-${i}`)));
  assert.equal(spread.size, AGENT_COLOR_COUNT);
});

test("sessions that hash to one colour take the next free one, whatever order they arrive in", () => {
  const keys = Array.from({ length: 40 }, (_, i) => `k${i}`);
  const clash = keys.filter((key) => sessionColorIndex(key) === sessionColorIndex(keys[0])).slice(0, 2);
  assert.equal(clash.length, 2);
  const forward = colorSessions(clash.map((session) => ({ session, tabs: ["t"], live: false })));
  const backward = colorSessions([...clash].reverse().map((session) => ({ session, tabs: ["t"], live: false })));
  assert.deepEqual(forward, backward);
  assert.notEqual(forward[0].color, forward[1].color);
  const four = colorSessions(["a", "b", "c", "d"].map((session) => ({ session, tabs: [], live: false })));
  assert.equal(new Set(four.map((s) => s.color)).size, 4);
});

test("a tab's mark is the colour of the session holding it", () => {
  const sessions = colorSessions([
    { session: "one", tabs: ["t1", "t2"], live: false },
    { session: "two", tabs: ["t3"], live: true },
  ]);
  const one = sessions.find((s) => s.session === "one");
  const two = sessions.find((s) => s.session === "two");
  assert.equal(agentColorOf(sessions, "t2"), one.color);
  assert.equal(agentColorOf(sessions, "t3"), two.color);
  assert.equal(agentColorOf(sessions, "t9"), null);
});

test("the section lists only tabs of this profile that still exist, each once", () => {
  const sessions = colorSessions([
    { session: "one", tabs: ["t1", "gone", "work"], live: false },
    { session: "two", tabs: ["t1", "t4"], live: false },
    { session: "three", tabs: ["work"], live: false },
  ]);
  const tabs = { t1: { profileId: "p" }, t4: { profileId: "p" }, work: { profileId: "w" } };
  const shown = sessionsShownIn(sessions, tabs, "p");
  assert.deepEqual(
    shown.map((s) => [s.session, s.tabs]),
    [
      ["one", ["t1"]],
      ["two", ["t4"]],
    ],
  );
  assert.deepEqual(sessionsShownIn(sessions, tabs, "nobody"), []);
  assert.deepEqual(sessionsShownIn(sessions, tabs, "w").map((s) => s.session), ["one"]);
});

test("holds group by session across a tethered and an untethered lease", () => {
  releaseAllCliHolds();
  holdForCli("alpha", ["a", "b"], 120);
  holdForCli("alpha", ["c"], 120, { connection: 7, live: true });
  holdForCli("beta", ["d"], 120);
  const sessions = cliHoldSessions().sort((x, y) => x.session.localeCompare(y.session));
  assert.deepEqual(sessions, [
    { session: "alpha", tabs: ["a", "b", "c"], live: true },
    { session: "beta", tabs: ["d"], live: false },
  ]);
  releaseAllCliHolds();
});

test("the shared snapshot keeps its identity until the holds really change, and empties when a lease runs out", () => {
  releaseAllCliHolds();
  now = 0;
  let calls = 0;
  const stop = onCliHoldsChanged(() => calls++);
  holdForCli("s1", ["x"], 60);
  const first = agentSessionsNow();
  assert.deepEqual(first.map((s) => [s.session, s.tabs]), [["s1", ["x"]]]);
  holdForCli("s1", ["x"], 60);
  assert.equal(agentSessionsNow(), first);
  holdForCli("s1", ["x", "y"], 60);
  const grown = agentSessionsNow();
  assert.notEqual(grown, first);
  assert.deepEqual(grown[0].tabs, ["x", "y"]);
  assert.equal(grown[0].color, first[0].color);
  releaseFromCli("s1");
  assert.deepEqual(agentSessionsNow(), []);
  assert.ok(calls >= 4);
  holdForCli("s2", ["z"], 1);
  assert.equal(agentSessionsNow().length, 1);
  now = 5000;
  holdForCli("s3", [], 1);
  assert.deepEqual(agentSessionsNow(), []);
  stop();
  releaseAllCliHolds();
});

test("the section's counts follow sharing consent", () => {
  takeCliCounts();
  setConsentPeriod(true, "agent-section-test");
  noteAgentSectionShown();
  noteAgentSectionActivation();
  noteAgentSectionActivation();
  const counts = takeCliCounts();
  assert.deepEqual([counts.cli_agent_section_shows, counts.cli_agent_section_activations], [1, 2]);
  setConsentPeriod(false, "agent-section-test-off");
  noteAgentSectionShown();
  assert.equal(takeCliCounts().cli_agent_section_shows, 0);
});
