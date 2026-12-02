import { useBrowser, type BrowserState } from "../browser/store";
import { plural } from "../browser/model";
import { canUndoTidy, pinStatesOf, tidying, untidying, type Tidied, type TidyScope } from "../pins/tidy";
import { noteTidyTabsRun, noteTidyTabsUndo } from "../telemetry/tidyTabsCounts";
import { consentToken, type ConsentToken } from "../telemetry/consentPeriod";
import { showToast } from "../app/toasts";
import { ungroup } from "../groups/actions";
import { showUndoToast } from "./undoToast";

export const AI_TIDY_ANSWER_MS = 25_000;
export const AI_TIDY_SETTLE_MS = 700;

export function aiTidyNonce(previous: string, now = Date.now()): string {
  const next = now.toString(36);
  return next === previous ? `${next}.1` : next;
}

export function groupsAddedIn(s: Pick<BrowserState, "groups">, windowId: string, before: ReadonlySet<string>): string[] {
  return Object.entries(s.groups)
    .filter(([id, g]) => g.windowId === windowId && !g.pinned && !before.has(id))
    .map(([id]) => id);
}

export function tidy(windowId: string, scope: TidyScope, profileId?: string) {
  const consent = consentToken();
  if (scope === "tabs" && useBrowser.getState().settings.aiTidy) tidyWithAi(windowId, consent, profileId);
  else tidyBySite(windowId, scope, consent, profileId);
}

function tidyBySite(windowId: string, scope: TidyScope, consent: ConsentToken | null, profileId?: string, note?: string) {
  let tidied: Tidied | null = null;
  useBrowser.setState((s) => {
    const [next, done] = tidying(s, windowId, profileId, scope);
    tidied = done;
    return next;
  });
  const done = tidied as Tidied | null;
  if (!done) {
    if (note) showToast(windowId, note, undefined, { icon: "sparkles" });
    return;
  }
  if (scope === "tabs") noteTidyTabsRun(done.moved, consent);
  const duplicates = done.duplicates ? `Closed ${plural(done.duplicates, done.moved ? "duplicate" : "Duplicate Pin")}` : "";
  const moved = scope === "pins" ? `Tidied ${plural(done.moved, "Pin")} into ${plural(done.groups, "Folder")}` : `Tidied ${plural(done.moved, "Tab")} into ${plural(done.groups, "Group")}`;
  const pinsAfter = pinStatesOf(useBrowser.getState(), done);
  showUndoToast(windowId, done.moved ? moved : duplicates, "sparkles", {
    message: note ?? (done.moved && duplicates ? duplicates : undefined),
    undo: () => {
      useBrowser.setState((s) => untidying(s, done));
      if (scope === "tabs") noteTidyTabsUndo();
    },
    watched: (s) => [s.tabs],
    canUndo: (s) => canUndoTidy(s, pinsAfter),
  });
}

function tidyWithAi(windowId: string, consent: ConsentToken | null, profileId?: string) {
  const start = useBrowser.getState();
  const before = new Set(Object.keys(start.groups));
  let settled = false;
  let quiet: ReturnType<typeof setTimeout> | null = null;
  const finish = () => {
    if (settled) return;
    settled = true;
    stopWatching();
    clearTimeout(giveUp);
    const s = useBrowser.getState();
    const added = groupsAddedIn(s, windowId, before);
    const tabs = added.reduce((sum, id) => sum + (s.groups[id]?.tabIds.length ?? 0), 0);
    noteTidyTabsRun(tabs, consent);
    showUndoToast(windowId, `Tidied ${plural(tabs, "Tab")} into ${plural(added.length, "Folder")}`, "sparkles", {
      message: "Sorted by ardewa-ai",
      undo: () => {
        for (const id of added) if (useBrowser.getState().groups[id]) ungroup(id);
        noteTidyTabsUndo();
      },
      watched: (state) => [state.groups],
      canUndo: (state) => added.some((id) => state.groups[id]),
    });
  };
  const stopWatching = useBrowser.subscribeTo(["groups"], (s) => {
    if (settled || groupsAddedIn(s, windowId, before).length === 0) return;
    if (quiet !== null) clearTimeout(quiet);
    quiet = setTimeout(finish, AI_TIDY_SETTLE_MS);
  });
  const giveUp = setTimeout(() => {
    if (settled) return;
    settled = true;
    stopWatching();
    tidyBySite(windowId, "tabs", consent, profileId, "ardewa-ai didn't answer, so tabs were grouped by site. Start it with: ardewa-ai watch");
  }, AI_TIDY_ANSWER_MS);
  showToast(windowId, "Tidying with AI…", "ardewa-ai is sorting your tabs into folders", { icon: "sparkles" });
  start.updateSettings({ aiTidyRequest: aiTidyNonce(start.settings.aiTidyRequest) });
}
