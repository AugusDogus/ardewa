import { controlSnapshot } from "../../platform/control";
import { activeTabId, isIncognitoProfile } from "../browser/model";
import { useBrowser, type BrowserState } from "../browser/store";
import { registerOmniboxProvider, type ProviderRow } from "../omnibox/providers";
import { liveOf, onLiveChange } from "../tabs/tabLive";
import { consentToken } from "../telemetry/choice";
import { noteHindsightSearchFound } from "../telemetry/usage";
import { clearHindsight, recordPage, searchHindsight } from "./hindsightStore";
import { cleanLine, HINDSIGHT_LIMITS, hindsightKey, indexableUrl, pageTextOf } from "./hindsightText";

export const HINDSIGHT_KEYWORD = "hs";
const SETTLE_MS = 2000;
const IDLE_TIMEOUT_MS = 3000;
const RECAPTURE_MS = 15 * 60_000;
const RECENT_LIMIT = 500;
const GLOBAL_MIN_CHARS = 3;
const GLOBAL_ROWS = 3;
const SCOPED_ROWS = 12;

type Snapshot = (tabId: string) => Promise<unknown>;

type HindsightDeps = { snapshot: Snapshot; now(): number; later(task: () => void, ms: number): () => void; idle(task: () => void): void };

const idleOrSoon = (task: () => void) => {
  const g = globalThis as { requestIdleCallback?: (task: () => void, options: { timeout: number }) => unknown };
  if (g.requestIdleCallback) g.requestIdleCallback(task, { timeout: IDLE_TIMEOUT_MS });
  else setTimeout(task, 0);
};

const DEFAULT_DEPS: HindsightDeps = {
  snapshot: (tabId) => controlSnapshot(tabId, { wholePage: true, maxTextBytes: HINDSIGHT_LIMITS.pageChars, maxRefs: HINDSIGHT_LIMITS.refs, occlusion: false }),
  now: () => Date.now(),
  later: (task, ms) => {
    const timer = setTimeout(task, ms);
    return () => clearTimeout(timer);
  },
  idle: idleOrSoon,
};

export function capturableUrl(s: BrowserState, windowId: string, tabId: string): string | null {
  if (!s.settings.hindsight) return null;
  const tab = s.tabs[tabId];
  const window = s.windows[windowId];
  if (!tab || !window || tab.windowId !== windowId || window.kind === "private") return null;
  if (isIncognitoProfile(tab.profileId) || isIncognitoProfile(window.profileId)) return null;
  if (tab.page.kind !== "loaded" || liveOf(tabId).isLoading || activeTabId(s, windowId) !== tabId) return null;
  return indexableUrl(tab.url);
}

function hindsightRows(hits: Awaited<ReturnType<typeof searchHindsight>>): ProviderRow[] {
  return hits.map(({ page, snippet }) => ({ title: page.title || page.url, url: page.url, subtitle: snippet }));
}

function providersFor(windowId: string, now: () => number) {
  let counted = "";
  const query = async (text: string, signal: AbortSignal, limit: number) => {
    const consent = consentToken();
    const typed = text.trim();
    if (signal.aborted || !useBrowser.getState().settings.hindsight) return [];
    const profileId = useBrowser.getState().windows[windowId]?.profileId;
    const rows = hindsightRows(await searchHindsight(typed, { limit, now: now(), ...(profileId ? { profileId } : {}) }));
    if (signal.aborted) return [];
    if (rows.length && !(counted && typed.toLowerCase().startsWith(counted))) noteHindsightSearchFound(consent);
    if (rows.length) counted = typed.toLowerCase();
    return rows;
  };
  return [
    { id: "hindsight", title: "Hindsight", query: (text: string, signal: AbortSignal) => (text.trim().length < GLOBAL_MIN_CHARS ? Promise.resolve([]) : query(text, signal, GLOBAL_ROWS)) },
    { id: "hindsight.search", title: "Hindsight", keyword: HINDSIGHT_KEYWORD, query: (text: string, signal: AbortSignal) => query(text, signal, SCOPED_ROWS) },
  ];
}

export function startHindsight(windowId: string, overrides: Partial<HindsightDeps> = {}): () => void {
  const deps = { ...DEFAULT_DEPS, ...overrides };
  const pending = new Map<string, () => void>();
  const recent = new Map<string, number>();
  let unregister: (() => void)[] = [];

  const capture = async (tabId: string) => {
    const before = useBrowser.getState();
    const url = capturableUrl(before, windowId, tabId);
    if (!url) return;
    const key = hindsightKey(url);
    const seen = recent.get(key);
    if (seen !== undefined && deps.now() - seen < RECAPTURE_MS) return;
    const snapshot = await deps.snapshot(tabId).catch(() => null);
    const after = useBrowser.getState();
    if (!snapshot || capturableUrl(after, windowId, tabId) !== url) return;
    const read = pageTextOf(snapshot);
    recent.delete(key);
    recent.set(key, deps.now());
    if (recent.size > RECENT_LIMIT) recent.delete(recent.keys().next().value!);
    if (!("text" in read)) return;
    const tab = after.tabs[tabId]!;
    await recordPage({ key, url, title: cleanLine(tab.title, HINDSIGHT_LIMITS.titleChars), text: read.text, profileId: tab.profileId, visitedAt: deps.now() });
  };

  const schedule = (tabId: string) => {
    if (!capturableUrl(useBrowser.getState(), windowId, tabId)) return;
    pending.get(tabId)?.();
    pending.set(
      tabId,
      deps.later(() => {
        pending.delete(tabId);
        deps.idle(() => void capture(tabId));
      }, SETTLE_MS),
    );
  };

  const scheduleShown = () => {
    const shown = activeTabId(useBrowser.getState(), windowId);
    if (shown) schedule(shown);
  };

  const turnOn = () => {
    if (unregister.length) return;
    unregister = providersFor(windowId, deps.now).map((provider) => registerOmniboxProvider(provider));
    scheduleShown();
  };

  const turnOff = () => {
    for (const stop of unregister) stop();
    unregister = [];
    for (const cancel of pending.values()) cancel();
    pending.clear();
    recent.clear();
  };

  const stopLive = onLiveChange((tabId, live, prev) => {
    if (prev.isLoading && !live.isLoading) schedule(tabId);
  });
  const stopWindows = useBrowser.subscribeTo(["windows", "tabs"], (s, prev) => {
    const shown = activeTabId(s, windowId);
    if (shown && (shown !== activeTabId(prev, windowId) || s.tabs[shown]?.url !== prev.tabs[shown]?.url)) schedule(shown);
  });
  const stopSettings = useBrowser.subscribeTo(["settings"], (s, prev) => {
    if (s.settings.hindsight === prev.settings.hindsight) return;
    if (s.settings.hindsight) return turnOn();
    turnOff();
    void clearHindsight();
  });

  if (useBrowser.getState().settings.hindsight) turnOn();
  return () => {
    stopLive();
    stopWindows();
    stopSettings();
    turnOff();
  };
}
