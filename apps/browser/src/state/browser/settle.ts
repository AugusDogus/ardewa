import type { BrowserState } from "./store";
import { settleNesting } from "../groups/groups";
import { settleShownTabs } from "../groups/shownTabs";
import { forgetClosedWindowMutes } from "../tabs/mute";
import { forgetClosedWindowCleanUps } from "../pins/tabCleanup";
import { forgetMovedAnchors } from "../pins/organize";
import { livePinTables } from "../pins/pinChoices";
import { settlePeeks } from "../peek/peek";
import { pinnedTabsLeaveLive, settlePinHomes } from "../pins/pinHomes";
import { sidebarMoves } from "../pins/sidebarOrderEdits";
import { mirrorPins } from "../pins/pinMirror";
import { settleSharedPins } from "../pins/pinShare";
import { settleTileFolders } from "../pins/tileFolders";
import { mirrorTopApps } from "../pins/topApps";
import { mirrorTabs, pagesIntoSplits, unshareTabs } from "../tabs/tabShare";
import { splitsWhereUnavailable } from "../splits/splits";

type SettleStep = (s: BrowserState, prev: BrowserState) => BrowserState | null;

const patched =
  <P extends Partial<BrowserState>>(step: (s: BrowserState, prev: BrowserState) => P | null): SettleStep =>
  (s, prev) => {
    const patch = step(s, prev);
    return patch ? { ...s, ...patch } : null;
  };

const mirrorPinnedSections = (authored: BrowserState, prev: BrowserState, moved?: ReadonlySet<string>) => {
  const mirrored = mirrorPins(authored, prev, moved) ?? authored;
  return mirrorTopApps(mirrored, prev, authored) ?? (mirrored === authored ? null : mirrored);
};

export const SETTLE_STEPS: readonly (readonly [string, SettleStep])[] = [
  ["splitsWhereUnavailable", patched((s) => splitsWhereUnavailable(s))],
  ["forgetClosedWindowMutes", patched(forgetClosedWindowMutes)],
  ["forgetClosedWindowCleanUps", patched(forgetClosedWindowCleanUps)],
  ["forgetMovedAnchors", patched(forgetMovedAnchors)],
  ["settleNesting", patched((s, prev) => (s.groups === prev.groups && Object.values(s.windows).every((w) => w.tabIds === prev.windows[w.id]?.tabIds) ? null : settleNesting(s)))],
  ["settleShownTabs", patched(settleShownTabs)],
  ["livePinTables", patched(livePinTables)],
  ["settlePeeks", settlePeeks],
  ["settlePinHomes", patched(settlePinHomes)],
  ["unshareTabs", unshareTabs],
  ["pagesIntoSplits", pagesIntoSplits],
  ["settleSharedPins", settleSharedPins],
  ["settleTileFolders", settleTileFolders],
  ["mirrorPinnedSections", mirrorPinnedSections],
  ["mirrorTabs", mirrorTabs],
  ["pinnedTabsLeaveLive", patched(pinnedTabsLeaveLive)],
];

const SETTLE_ROUNDS = 8;

export class SettleDidNotConverge extends Error {
  readonly steps: string[];
  readonly settled: BrowserState;
  constructor(steps: string[], settled: BrowserState) {
    super(`The store didn't settle in ${SETTLE_ROUNDS} rounds; still changing: ${steps.join(", ")}`);
    this.steps = steps;
    this.settled = settled;
  }
}

export function settle(next: BrowserState, prev: BrowserState, steps = SETTLE_STEPS): BrowserState {
  const moved = next[sidebarMoves];
  let s = next;
  if (moved) {
    const { [sidebarMoves]: _, ...clean } = next;
    s = clean;
  }
  let base = prev;
  let pinsBase = prev;
  for (let round = 0; round < SETTLE_ROUNDS; round++) {
    const input = s;
    const changed: string[] = [];
    for (const [name, step] of steps) {
      const out = step === mirrorPinnedSections ? mirrorPinnedSections(s, pinsBase, round === 0 ? moved : undefined) : step(s, base);
      if (step === mirrorPinnedSections) pinsBase = out ?? s;
      if (!out || out === s) continue;
      s = out;
      changed.push(name);
    }
    if (!changed.length) return s;
    if (round === SETTLE_ROUNDS - 1) throw new SettleDidNotConverge(changed, s);
    base = input;
  }
  return s;
}
