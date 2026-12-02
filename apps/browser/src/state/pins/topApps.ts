import type { BrowserState } from "../browser/store";
import { isPinnedRow, makeTab, pinKeyOf, pinSection, snapshotTab, TILE_PIN } from "../browser/model";
import type { ParkedPins, Tab } from "../browser/types";
import { dataGroups, dataIdOf, sharingProfiles } from "../profiles/profiles";
import { isRegularWindow } from "../windows/small";
import { writingFromSync } from "./syncWrites";
import { noteTopAppsSharing, sharingStartedBySync } from "../telemetry/topAppsSharing";
import { conform, pinnedGroupsOf, pinsMayDiffer, profilesOf, sectionOf, union, type Item, type Section } from "./pinMirror";
import { isTopAppItem, tilesSig, topAppItems, withTileChanges } from "./tileMirror";

type Sharing = Pick<BrowserState, "profiles">;
type Circles = Pick<BrowserState, "profiles" | "profileOrder">;

export const isTopApp = (t: Pick<Tab, "pin">) => pinSection(t) === "tile";

const sharingDataOf = (s: Sharing, profileId: string) => {
  const p = s.profiles[profileId];
  return p?.shareTopApps ? dataIdOf(p) : undefined;
};

export function topAppsShared(s: Sharing, a: string, b: string): boolean {
  if (a === b) return false;
  const data = sharingDataOf(s, a);
  return !!data && data === sharingDataOf(s, b);
}

export const sameTopApp = (s: Sharing, a: Pick<Tab, "pin" | "profileId">, b: Pick<Tab, "pin" | "profileId">) =>
  isTopApp(a) && isTopApp(b) && topAppsShared(s, a.profileId, b.profileId);

function topAppCircles(s: Circles): string[][] {
  return dataGroups(s)
    .map((g) => g.profileIds.filter((id) => s.profiles[id]!.shareTopApps))
    .filter((ids) => ids.length > 1);
}

export const topAppSiblings = (s: Circles, profileId: string): string[] =>
  s.profiles[profileId]?.shareTopApps ? sharingProfiles(s, profileId).filter((id) => s.profiles[id]!.shareTopApps) : [];

const circleKey = (ids: string[]) => [...ids].sort().join(",");

let lastCircles: { profiles: unknown; profileOrder: unknown; key: string } | null = null;

function circlesKey(s: Circles): string {
  if (lastCircles && lastCircles.profiles === s.profiles && lastCircles.profileOrder === s.profileOrder) return lastCircles.key;
  const key = topAppCircles(s)
    .map(circleKey)
    .sort()
    .join("|");
  lastCircles = { profiles: s.profiles, profileOrder: s.profileOrder, key };
  return key;
}

export function sharingChanged(s: Circles, prev: Circles): boolean {
  if (s.profiles === prev.profiles && s.profileOrder === prev.profileOrder) return false;
  return circlesKey(s) !== circlesKey(prev);
}

const topAppSig = (x: Section) => tilesSig(topAppItems(x));

type ParkedPin = ParkedPins["tabs"][number];
const isParkedTile = (p: ParkedPin) => !p.groupId && !isPinnedRow(p);

function parkedSection(s: Pick<BrowserState, "parkedPins">, profileId: string): Section {
  const tiles = (s.parkedPins[profileId]?.tabs ?? []).filter(isParkedTile);
  const items = tiles.map(({ id, groupId: _, restoreFrom: __, ...snap }) => ({
    tab: { ...makeTab("", profileId, snap.url, { ...snap, profileId, pin: snap.pin ?? TILE_PIN, pinnedUrl: snap.pinnedUrl || snap.url }), id },
    group: null,
  }));
  return { items, groups: new Map(), own: [] };
}

function withParkedTiles(s: BrowserState, profileId: string, tiles: Item[]): BrowserState {
  const park = s.parkedPins[profileId] ?? { tabs: [], groups: [] };
  const old = new Map(park.tabs.filter(isParkedTile).map((p) => [p.id, p]));
  const entries: ParkedPin[] = tiles.map(({ tab }) => {
    const id = pinKeyOf(tab);
    const was = old.get(id);
    const kept = { pin: tab.pin, customTitle: tab.customTitle, customIcon: tab.customIcon, tileLetters: tab.tileLetters, reopenAtPinnedUrl: tab.reopenAtPinnedUrl, pinnedUrl: tab.pinnedUrl };
    const home = tab.pinnedUrl || tab.url;
    return was && (was.pinnedUrl || was.url) === home ? { ...was, ...kept } : { ...snapshotTab(tab), url: home, profileId, id, groupId: null };
  });
  const ids = new Set(entries.map((p) => p.id));
  const rest = park.tabs.filter((p) => !isParkedTile(p) && !ids.has(p.id));
  return { ...s, parkedPins: { ...s.parkedPins, [profileId]: { ...park, tabs: [...entries, ...rest] } } };
}

type Member = { window: string | null; profileId: string };

const shownAnywhere = (s: BrowserState, p: string) => Object.values(s.windows).some((w) => isRegularWindow(w) && profilesOf(s, w).has(p));

function keepEmptiedParks(s: BrowserState, prev: BrowserState, circles: string[][]): BrowserState | null {
  if (s.parkedPins === prev.parkedPins) return null;
  const emptied = circles.flat().filter((p) => prev.parkedPins[p] && !s.parkedPins[p] && !shownAnywhere(s, p));
  if (!emptied.length) return null;
  return { ...s, parkedPins: { ...s.parkedPins, ...Object.fromEntries(emptied.map((p) => [p, { tabs: [], groups: [] }])) } };
}

export function mirrorTopApps(s: BrowserState, prev: BrowserState, authored: BrowserState = s): BrowserState | null {
  const key = circlesKey(s);
  const recorded = key !== s.topAppsMerged ? { ...s, topAppsMerged: key } : s;
  const onlyRecorded = recorded === s ? null : recorded;
  if (!key) return onlyRecorded;
  if (!onlyRecorded && s.parkedPins === prev.parkedPins && (writingFromSync() || !pinsMayDiffer(s, prev))) return null;
  const circles = topAppCircles(s);
  const merged = s.topAppsMerged.split("|").map((k) => new Set(k.split(",")));
  const joining = new Set(circles.filter((c) => !merged.some((m) => c.every((id) => m.has(id)))).map(circleKey));
  const kept = writingFromSync() ? keepEmptiedParks(recorded, prev, circles) : null;
  if (!joining.size && (kept || writingFromSync())) return kept ?? onlyRecorded;
  if (!joining.size && !pinsMayDiffer(s, prev) && s.parkedPins === prev.parkedPins) return onlyRecorded;
  const order = [...new Set([...s.ui.focusOrder, ...s.windowOrder])].filter((id) => isRegularWindow(s.windows[id]));
  const prevGroups = pinnedGroupsOf(prev);
  const authoredGroups = pinnedGroupsOf(authored);
  const hadPlace = (p: string) => shownAnywhere(prev, p);
  let next: BrowserState = kept ?? recorded;
  const copiedProfiles = new Set<string>();
  let copiedTiles = 0;
  let removedTiles = 0;
  const copiedCircles = new Set<string>();
  const copied = (circle: string[], profileId: string, own: Item[], tiles: Item[]) => {
    copiedCircles.add(circleKey(circle));
    if (copiedProfiles.has(profileId)) return;
    copiedProfiles.add(profileId);
    const had = new Set(own.map((x) => pinKeyOf(x.tab)));
    const has = new Set(tiles.map((x) => pinKeyOf(x.tab)));
    copiedTiles += [...has].filter((key) => !had.has(key)).length;
    removedTiles += [...had].filter((key) => !has.has(key)).length;
  };
  for (const circle of circles) {
    const turnedOn = joining.has(circleKey(circle));
    if (!turnedOn && writingFromSync()) continue;
    const members = circle.flatMap((p): Member[] => {
      const windows = order.filter((w) => profilesOf(next, next.windows[w]!).has(p));
      return windows.length ? windows.map((w) => ({ window: w, profileId: p })) : [{ window: null, profileId: p }];
    });
    if (members.length < 2) continue;
    const nowGroups = pinnedGroupsOf(next);
    const sectionNow = (m: Member) => (m.window ? sectionOf(next, next.windows[m.window]!, m.profileId, nowGroups) : parkedSection(next, m.profileId));
    const sections = members.map(sectionNow);
    const sigs = sections.map(topAppSig);
    if (new Set(sigs).size === 1) continue;
    const beforeSections = members.map(({ window: w, profileId: p }) => {
      const before = w ? prev.windows[w] : undefined;
      if (isRegularWindow(before) && profilesOf(prev, before).has(p)) return sectionOf(prev, before, p, prevGroups);
      return !hadPlace(p) && prev.parkedPins[p] ? parkedSection(prev, p) : null;
    });
    const old = beforeSections.flatMap((section, i) => section ? [i] : []);
    const edits = turnedOn ? [] : old.flatMap((i) => {
      const { window: w, profileId: p } = members[i]!;
      const before = topAppItems(beforeSections[i]!);
      const after = topAppItems(w ? sectionOf(authored, authored.windows[w]!, p, authoredGroups) : parkedSection(authored, p));
      if (tilesSig(before) === tilesSig(after)) return [];
      const present = new Set(after.map(({ tab }) => pinKeyOf(tab)));
      return [{ i, before, after, removed: before.some(({ tab }) => !present.has(pinKeyOf(tab))) }];
    });
    const edit = edits.find(({ removed }) => removed) ?? edits[0];
    const source = edit?.i ?? -1;
    const receives = (i: number) => source >= 0 || turnedOn || (old.length > 0 && !old.includes(i));
    const merged = source >= 0 ? [] : topAppItems(union((old.length ? old : members.map((_, i) => i)).map((i) => ({ ...sections[i]!, items: topAppItems(sections[i]!) }))));
    members.forEach(({ window: w, profileId: p }, i) => {
      if (i === source || !receives(i)) return;
      const blocked = new Set(sections[i]!.items.filter((x) => !isTopAppItem(x)).map((x) => pinKeyOf(x.tab)));
      if (!w) for (const e of next.parkedPins[p]?.tabs ?? []) if (!isParkedTile(e)) blocked.add(e.id);
      const own = topAppItems(sections[i]!);
      const tiles = edit ? withTileChanges(own, edit.before, edit.after, blocked, "keepDetails") : merged.filter((x) => !blocked.has(pinKeyOf(x.tab)));
      if (tilesSig(tiles) === sigs[i]) return;
      if (!w) {
        next = withParkedTiles(next, p, tiles);
        copied(circle, p, own, tiles);
        return;
      }
      if (!next.windows[w]) return;
      const section = sectionOf(next, next.windows[w]!, p, pinnedGroupsOf(next));
      next = conform(next, w, p, { ...section, items: [...section.items.filter((x) => !isTopAppItem(x)), ...tiles] });
      copied(circle, p, own, tiles);
    });
  }
  if (copiedProfiles.size) {
    noteTopAppsSharing("top_apps_mirrored", {
      circles: circles.length,
      joining_circles: joining.size,
      circles_changed: copiedCircles.size,
      profiles_changed: copiedProfiles.size,
      tiles: copiedTiles,
      tiles_removed: removedTiles,
      from_sync: writingFromSync() || sharingStartedBySync(),
    });
  }
  return next === s ? null : next;
}
