import { ardiaError } from "@ardia/core";
import type { BrowserProfile, DiaTabsProfile, DiaTabsResult, ImportKind, ImportResult } from "../../platform/importModule";
import type { ConsentToken } from "../telemetry/client";
import { importDiaProfile } from "./apply";
import { importModule } from "./importApi";
import { importDiaSpace } from "./sidebarTree";

export type AppTabs = { result: DiaTabsResult } | { note: string };
export type DiaSpacesImported = { tabs: number; groups: number; skipped: number; ownProfiles: number };
export type AppTabsImported = { tabs: number; delivered: ReadonlySet<ImportKind> };

const NOT_BROUGHT = "Dia's tabs couldn't be brought over:";

function validDiaTab(tab: unknown): boolean {
  if (!tab || typeof tab !== "object") return false;
  const t = tab as Record<string, unknown>;
  return (
    typeof t.url === "string" &&
    typeof t.title === "string" &&
    typeof t.pinned === "boolean" &&
    (t.customTitle === undefined || typeof t.customTitle === "string") &&
    (t.splitId === undefined || typeof t.splitId === "string")
  );
}

function validDiaFavicon(favicon: unknown): boolean {
  if (!favicon || typeof favicon !== "object") return false;
  const f = favicon as Record<string, unknown>;
  return typeof f.page === "string" && typeof f.icon === "string" && typeof f.png === "string";
}

function validDiaProfile(profile: unknown): boolean {
  if (!profile || typeof profile !== "object") return false;
  const p = profile as Record<string, unknown>;
  return (
    typeof p.id === "string" &&
    typeof p.name === "string" &&
    typeof p.index === "number" &&
    Number.isFinite(p.index) &&
    Array.isArray(p.pinned) &&
    p.pinned.every(validDiaTab) &&
    Array.isArray(p.tabs) &&
    p.tabs.every(validDiaTab)
  );
}

export function validDiaTabs(result: unknown): result is DiaTabsResult {
  if (!result || typeof result !== "object") return false;
  const r = result as Record<string, unknown>;
  return (
    typeof r.windowCount === "number" &&
    Number.isFinite(r.windowCount) &&
    Array.isArray(r.profiles) &&
    r.profiles.every(validDiaProfile) &&
    (r.favicons === undefined || (Array.isArray(r.favicons) && r.favicons.every(validDiaFavicon)))
  );
}

const nameKey = (name: string) => name.trim().toLowerCase();

export function diaProfilesFor(dia: DiaTabsResult, profiles: { id: string; name: string }[]): Map<string, DiaTabsProfile> {
  const count = (names: string[]) => names.reduce((m, n) => m.set(n, (m.get(n) ?? 0) + 1), new Map<string, number>());
  const onDisk = count(profiles.map((p) => nameKey(p.name)));
  const inDia = count(dia.profiles.map((d) => nameKey(d.name)));
  const unique = (name: string) => onDisk.get(name) === 1 && inDia.get(name) === 1;
  const out = new Map<string, DiaTabsProfile>();
  const taken = new Set<string>();
  for (const p of profiles) {
    const key = nameKey(p.name);
    const named = unique(key) ? dia.profiles.find((d) => nameKey(d.name) === key) : undefined;
    if (named) {
      out.set(p.id, named);
      taken.add(named.id);
    }
  }
  const claimed = new Set([...onDisk.keys()].filter((name) => inDia.has(name)));
  profiles.forEach((p, position) => {
    if (out.has(p.id)) return;
    const byPosition = dia.profiles.find((d) => d.index === position + 1 && !taken.has(d.id) && !(unique(nameKey(d.name)) && claimed.has(nameKey(d.name))));
    if (!byPosition) return;
    out.set(p.id, byPosition);
    taken.add(byPosition.id);
  });
  return out;
}

export function diaProfilesWithoutFolder(
  dia: DiaTabsResult,
  profiles: { id: string; name: string }[],
  kinds: { pinned: boolean; open: boolean } = { pinned: true, open: true },
): DiaTabsProfile[] {
  const matched = new Set([...diaProfilesFor(dia, profiles).values()].map((d) => d.id));
  return dia.profiles.filter((d) => !matched.has(d.id) && ((kinds.pinned && d.pinned.length > 0) || (kinds.open && d.tabs.length > 0)));
}

export function readAppTabs(): Promise<AppTabs> {
  return Promise.resolve()
    .then(() => importModule().readDiaTabs())
    .then((result): AppTabs => {
      if (!validDiaTabs(result)) return { note: `${NOT_BROUGHT} Dia didn't answer.` };
      return result.windowCount > 0 ? { result } : { note: `${NOT_BROUGHT} Dia had no windows open.` };
    })
    .catch((e: unknown): AppTabs => {
      const { code } = ardiaError(e);
      if (code === "locked")
        return { note: `${NOT_BROUGHT} macOS didn't allow Ardia to ask Dia for them. Allow it in System Settings › Privacy & Security › Automation, then import again.` };
      return { note: `${NOT_BROUGHT} ${code === "notRunning" ? "Dia didn't open." : "Dia didn't answer."}` };
    });
}

export async function importDiaSpaces(
  dest: string,
  result: ImportResult,
  nextDestination: (name: string, color?: string, emoji?: string, shareWith?: string | null) => Promise<string>,
  signal: AbortSignal,
  consent: ConsentToken | null,
): Promise<DiaSpacesImported> {
  const out: DiaSpacesImported = { tabs: 0, groups: 0, skipped: 0, ownProfiles: 0 };
  const primary = result.diaSidebar ? result.diaSidebar.primarySpaceId : result.spaces[0]?.id;
  for (const space of result.spaces) {
    const into = space.id === primary ? dest : await nextDestination(space.name, space.color, undefined, dest);
    if (signal.aborted) return out;
    const r = importDiaSpace(into, space, result.favicons, consent);
    out.tabs += r.tabs;
    out.groups += r.groups;
    out.skipped += r.skipped;
    if (into !== dest) out.ownProfiles += 1;
  }
  return out;
}

export function importAppTabs(dest: string, tabs: AppTabs, profiles: BrowserProfile[], profileId: string, wanted: ReadonlySet<ImportKind>): AppTabsImported | null {
  if (!("result" in tabs)) return null;
  const dia = diaProfilesFor(tabs.result, profiles).get(profileId);
  if (!dia) return null;
  const delivered = new Set<ImportKind>([...(dia.pinned.length ? (["pinnedTabs"] as const) : []), ...(dia.tabs.length ? (["tabs"] as const) : [])]);
  return { tabs: importDiaProfile(dest, dia, { pinned: wanted.has("pinnedTabs"), open: wanted.has("tabs") }, tabs.result.favicons), delivered };
}
