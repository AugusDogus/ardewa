import type { BrowserState } from "../browser/store";
import { inPinnedContainer, pinnedItemsRemain, viewTabIds } from "../browser/model";
import { splitOf } from "../splits/splits";
import type { Tab } from "../browser/types";
import { hasOwnOrSharedPage, hasPage, isAsleep } from "../tabs/pageSession";
import { keptWithTopApp } from "../tabs/tabs";
import { newTabOpensOf } from "../settings/settings";
import { PLATFORM_FEATURES } from "../../lib/platformFeatures";

export const NEW_TAB_BAR_POLICY = {
  closeTabKeyOnlyDismissesBar: true,
  dismissOnWindowDeactivation: !PLATFORM_FEATURES.holdsBarOnKeyLoss,
  showOnceOverNewEmptyWindow: true,
  showOnLaunch: true,
  closingLastTabLeavesEmptyWindow: true,
};

export const newTabOpensBar = (s: Pick<BrowserState, "settings">) => newTabOpensOf(s.settings) === "commandBar";

export function isEmptyCardTab(s: Pick<BrowserState, "splits">, tab: Tab | undefined): tab is Tab {
  return !!tab && !tab.pin && !tab.url && !hasPage(tab) && !splitOf(s as BrowserState, tab.id);
}

export const hiddenEmptyCard = (s: BrowserState, tab: Tab) => !tab.pin && newTabOpensBar(s) && isEmptyCardTab(s, tab);

export function ignoredOnClose(s: BrowserState, id: string, keepTopApps = s.settings.keepTopAppsRunning): boolean {
  const tab = s.tabs[id];
  return !tab || isAsleep(tab) || hiddenEmptyCard(s, tab) || (keepTopApps && keptWithTopApp(s, id));
}

function emptiesWindow(s: BrowserState, id: string): boolean {
  const tab = s.tabs[id];
  const w = tab && s.windows[tab.windowId];
  if (!tab || !w || tab.profileId !== w.profileId || inPinnedContainer(s, id)) return false;
  return viewTabIds(s, w.id).every((t) => t === id || ignoredOnClose(s, t));
}

export function closesBesideKeptTopApps(s: BrowserState, id: string): boolean {
  const tab = s.tabs[id];
  const w = tab && s.windows[tab.windowId];
  if (!s.settings.keepTopAppsRunning || !w || !isEmptyCardTab(s, tab) || !emptiesWindow(s, id)) return false;
  return viewTabIds(s, w.id).some((t) => t !== id && keptWithTopApp(s, t) && hasOwnOrSharedPage(s.tabs[t]!));
}

export const lastTabOfWindow = (s: BrowserState, id: string) => emptiesWindow(s, id);

let lastTabKeepsWindow = false;
export const setLastTabKeepsWindow = (keeps: boolean) => void (lastTabKeepsWindow = keeps);

export function leavesEmptyWindow(s: BrowserState, id: string): boolean {
  const tab = s.tabs[id];
  const w = tab && s.windows[tab.windowId];
  if (!w || w.kind === "small") return false;
  if (lastTabKeepsWindow) return emptiesWindow(s, id);
  if (!isEmptyCardTab(s, tab) && pinnedItemsRemain(s, id)) return emptiesWindow(s, id);
  if (!NEW_TAB_BAR_POLICY.closingLastTabLeavesEmptyWindow || !newTabOpensBar(s)) return false;
  if (w.kind === "private" || isEmptyCardTab(s, tab)) return false;
  return emptiesWindow(s, id);
}
