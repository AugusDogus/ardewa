import { isPinnedRow, pinHomeOf, pinKeyOf, pinSection } from "../browser/model";
import type { Tab } from "../browser/types";
import { splitTabIds } from "../splits/splits";
import type { Item, Section } from "./pinMirror";
import { tileFolderOf } from "./tileFolders";
import { writingFromSync } from "./syncWrites";
import { samePage } from "../../lib/url";

export const memberSig = (t: Tab) => `${pinKeyOf(t)}\u0001${t.pinnedUrl ?? ""}\u0001${t.customTitle ?? ""}\u0001${t.customIcon ?? ""}\u0001${t.tileLetters ?? ""}\u0001${t.reopenAtPinnedUrl ?? ""}`;
export const tileSig = (t: Tab) =>
  `${pinKeyOf(t)}\u0001${t.pinnedUrl ?? ""}\u0001${t.customTitle ?? ""}\u0001${t.customIcon ?? ""}\u0001${t.tileLetters ?? ""}\u0001${t.reopenAtPinnedUrl ?? ""}\u0001${isPinnedRow(t) ? "r" : ""}\u0001${tileFolderOf(t)?.id ?? ""}\u0001${tileFolderOf(t)?.name ?? ""}\u0001${tileFolderOf(t)?.renamedAt ?? ""}`;

export const isTopAppItem = (item: Item) => !item.group && pinSection(item.tab) === "tile";
export const sidebarSection = (section: Section): Section => ({ ...section, items: section.items.filter((item) => !isTopAppItem(item)) });
export const topAppItems = (section: Section) => section.items.filter(isTopAppItem);
export const tilesSig = (tiles: Item[]) => tiles.map(({ tab }) => tileSig(tab)).join("\n");

const keyOf = (i: Item) => pinKeyOf(i.tab);

export function editedSidebarKeys(before: Section, afterPins: Section, moved: ReadonlySet<string>, signature: (section: Section) => string): Set<string> {
  const old = new Map(before.items.map((item, index) => [keyOf(item), { item, index }]));
  const single = (section: Section, item: Item) => signature({
    ...section,
    items: [item],
    splits: section.splits?.filter((split) => splitTabIds(split).includes(keyOf(item))),
  });
  const stillPinned = new Set(afterPins.items.map(keyOf));
  const edited = new Set([...old.keys()].filter((key) => !stillPinned.has(key)));
  const rows = sidebarSection(afterPins).items;
  let greatest = 0;
  for (const item of rows) {
    const key = keyOf(item);
    const was = old.get(key);
    if (!was || (moved.has(item.tab.id) && was.index < greatest) || single(before, was.item) !== single(afterPins, item)) edited.add(key);
    if (was) greatest = Math.max(greatest, was.index);
  }
  let lowest = before.items.length;
  for (let i = rows.length - 1; i >= 0; i--) {
    const item = rows[i]!;
    const key = keyOf(item);
    const was = old.get(key);
    if (!was) continue;
    if (moved.has(item.tab.id) && was.index > lowest) edited.add(key);
    lowest = Math.min(lowest, was.index);
  }
  return edited;
}

const EDITABLE = ["pinnedUrl", "customTitle", "customIcon", "tileLetters", "reopenAtPinnedUrl", "pin"] as const;
const sameField = (a: unknown, b: unknown) => JSON.stringify(a ?? null) === JSON.stringify(b ?? null);

function mergeTiles(parts: Item[][]): Item[] {
  const items = new Map<string, Item>();
  for (const part of parts) for (const tile of part) if (!items.has(keyOf(tile))) items.set(keyOf(tile), tile);
  const successors = new Map([...items.keys()].map((key) => [key, new Set<string>()]));
  const incoming = new Map([...items.keys()].map((key) => [key, 0]));
  for (const part of parts) {
    for (let i = 1; i < part.length; i++) {
      const from = keyOf(part[i - 1]!);
      const to = keyOf(part[i]!);
      const edges = successors.get(from)!;
      if (from === to || edges.has(to)) continue;
      edges.add(to);
      incoming.set(to, incoming.get(to)! + 1);
    }
  }
  const pending = new Set(items.keys());
  const ordered: Item[] = [];
  while (pending.size) {
    const key = [...pending].find((key) => incoming.get(key) === 0) ?? pending.values().next().value!;
    pending.delete(key);
    ordered.push(items.get(key)!);
    for (const to of successors.get(key)!) incoming.set(to, incoming.get(to)! - 1);
  }
  return ordered;
}

export function withTileChanges(target: Item[], before: Item[], after: Item[], blocked: Set<string>, reentry: "keepDetails" | "useSource"): Item[] {
  const beforeOf = new Map(before.map((i) => [keyOf(i), i]));
  const afterKeys = new Set(after.map(keyOf));
  const held = new Set(target.map(keyOf));
  const reentering = new Set(after.map(keyOf).filter((k) => !beforeOf.has(k) && held.has(k) && !blocked.has(k)));
  const out = target
    .filter((i) => afterKeys.has(keyOf(i)) || !beforeOf.has(keyOf(i)))
    .map((i) => {
      const now = after.find((a) => keyOf(a) === keyOf(i));
      if (!now || blocked.has(keyOf(i))) return i;
      if (reentering.has(keyOf(i))) return reentry === "useSource" ? now : { ...i, tab: { ...i.tab, pin: now.tab.pin } };
      const was = beforeOf.get(keyOf(i));
      if (!was) return i;
      const edited = EDITABLE.filter((f) => !sameField(was.tab[f], now.tab[f]));
      return edited.length ? { ...i, tab: { ...i.tab, ...Object.fromEntries(edited.map((f) => [f, now.tab[f]])) } } : i;
    });
  const shared = (keys: string[]) => keys.filter((k) => (beforeOf.has(k) && afterKeys.has(k)) || reentering.has(k));
  const sourceOrder = shared(after.map(keyOf));
  if (reentering.size || shared(before.map(keyOf)).join("\n") !== sourceOrder.join("\n")) {
    const inOut = new Set(out.map(keyOf));
    const order = sourceOrder.filter((k) => inOut.has(k));
    const slots = out.map((i, n) => (order.includes(keyOf(i)) ? n : -1)).filter((n) => n >= 0);
    const byKey = new Map(out.map((i) => [keyOf(i), i]));
    slots.forEach((slot, n) => (out[slot] = byKey.get(order[n]!)!));
  }
  after.forEach((item, n) => {
    const key = keyOf(item);
    if (beforeOf.has(key) || blocked.has(key) || out.some((i) => keyOf(i) === key)) return;
    let anchor = -1;
    for (let m = n - 1; m >= 0 && anchor < 0; m--) anchor = out.findIndex((i) => keyOf(i) === keyOf(after[m]!));
    out.splice(anchor + 1, 0, item);
  });
  return out;
}

function legacyTileCopies(parts: Item[][]): Item[][] {
  const explicit = new Set(parts.flat().flatMap(({ tab }) => tab.pinKey ? [tab.pinKey] : []));
  const earlier: Item[] = [];
  return parts.map((part) => {
    const distinct = part.filter(({ tab }) => explicit.has(pinKeyOf(tab)) || !earlier.some(({ tab: other }) =>
      !explicit.has(pinKeyOf(other)) && pinKeyOf(tab) !== pinKeyOf(other) &&
      samePage(pinHomeOf(tab), pinHomeOf(other)) &&
      EDITABLE.every((f) => f === "pinnedUrl" || sameField(tab[f], other[f]))
    ));
    earlier.push(...distinct);
    return distinct;
  });
}

export function mirroredTiles(ordered: string[], before: Map<string, Section>, sections: Map<string, Section>, blocked: Set<string>): Item[] {
  const tiles = new Map(ordered.map((id) => [id, topAppItems(sections.get(id)!)]));
  const prior = new Map([...before].map(([id, was]) => [id, topAppItems(was)]));
  const parts = ordered.map((id) => prior.get(id) ?? tiles.get(id)!).sort((a, b) => b.length - a.length);
  const edited = [...prior].filter(([id, was]) => tilesSig(was) !== tilesSig(tiles.get(id)!));
  const changes = writingFromSync() ? edited.reverse() : edited.slice(0, 1);
  const merged = mergeTiles(before.size ? parts : legacyTileCopies(parts));
  const wanted = changes.reduce((merged, [id, was]) => withTileChanges(merged, was, tiles.get(id)!, blocked, "useSource"), merged);
  return wanted.filter(({ tab }) => !blocked.has(pinKeyOf(tab)));
}
