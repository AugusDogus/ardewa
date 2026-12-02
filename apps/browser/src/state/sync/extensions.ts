import { useBrowser } from "../browser/store";
import { applyExtensionsSync, extensionsSyncState, onExtensionsSync, type ExtensionsSyncApply } from "../../platform/extensions";
import { readDocument, saveDocument } from "../../platform/documents";
import {
  extensionsAdapter,
  type ExtensionChange,
  type ExtensionChangeOutcome,
  type ExtensionHoldKind,
  type ExtensionIntent,
  type ExtensionsAdapter,
  type LocalExtensions,
} from "../../platform/sync";
import { engineProfile } from "../browser/model";
import { profileOpened } from "../profiles/profileLoading";
import { consentToken } from "../telemetry/client";
import { warnFor } from "../telemetry/logs";
import { noteExtensionHeldInstall, noteExtensionHoldUnsaved } from "../telemetry/syncSafetyCounts";
import { readSaved, unchanged, versionedJson, type Migrations, type SavedObject } from "../../lib/savedDocument";

const DOC = "sync-extensions.json";
const DOC_VERSION = 1;
const DOC_MIGRATIONS: Migrations = { 0: unchanged };
const INTENT_KINDS = new Set<ExtensionIntent["kind"]>(["installed", "uninstalled", "held", "held_inc"]);

type Intents = { generation: number; profiles: Record<string, Record<string, ExtensionIntent>> };

let intents: Intents | null = null;
let unreadable = false;

export function resetExtensionIntents() {
  intents = null;
  unreadable = false;
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === "object" && !Array.isArray(value);
}

function parseIntents(doc: SavedObject): Intents | null {
  let generation = 0;
  if ("generation" in doc && doc.generation !== undefined) {
    if (typeof doc.generation !== "number" || !Number.isSafeInteger(doc.generation) || doc.generation < 0) return null;
    generation = doc.generation;
  }
  if (!("profiles" in doc) || !isPlainObject(doc.profiles)) return null;
  const profiles: Record<string, Record<string, ExtensionIntent>> = {};
  for (const [profile, entries] of Object.entries(doc.profiles)) {
    if (!isPlainObject(entries)) return null;
    const byId: Record<string, ExtensionIntent> = {};
    for (const [id, entry] of Object.entries(entries)) {
      if (!isPlainObject(entry)) return null;
      const kind = entry.kind;
      const g = entry.g;
      if (typeof kind !== "string" || !INTENT_KINDS.has(kind as ExtensionIntent["kind"])) return null;
      if (typeof g !== "number" || !Number.isSafeInteger(g) || g < 0) return null;
      byId[id] = { kind: kind as ExtensionIntent["kind"], g };
    }
    profiles[profile] = byId;
  }
  return { generation, profiles };
}

function stored(): Intents {
  if (intents) return intents;
  try {
    const raw = readDocument(DOC);
    if (raw === null || raw === undefined) {
      unreadable = false;
      intents = { generation: 0, profiles: {} };
      return intents;
    }
    const read = readSaved(raw, DOC_VERSION, DOC_MIGRATIONS);
    if ("problem" in read) {
      unreadable = true;
      intents = { generation: 0, profiles: {} };
      return intents;
    }
    const parsed = parseIntents(read.doc);
    if (!parsed) {
      unreadable = true;
      intents = { generation: 0, profiles: {} };
      return intents;
    }
    unreadable = false;
    intents = parsed;
  } catch {
    unreadable = true;
    intents = { generation: 0, profiles: {} };
  }
  return intents;
}

async function save(): Promise<boolean> {
  if (unreadable) return false;
  try {
    await saveDocument(DOC, versionedJson(stored(), DOC_VERSION));
    return true;
  } catch {
    return false;
  }
}

function note(profile: string, id: string, kind: ExtensionIntent["kind"]) {
  const all = stored();
  (all.profiles[profile] ??= {})[id] = { kind, g: ++all.generation };
  void save();
}

async function stateOf(profile: string): Promise<LocalExtensions> {
  const { intents, ...state } = await extensionsSyncState(profile);
  for (const i of intents) note(profile, i.id, i.kind);
  return state;
}

async function readLocal(profile: string): Promise<LocalExtensions | null> {
  try {
    return await stateOf(profile);
  } catch {
    return null;
  }
}

const changeListeners = new Set<(profile: string) => void>();

export const onSyncedExtensionChange = (listener: (profile: string) => void) => void changeListeners.add(listener);

async function change(profile: string, c: ExtensionChange): Promise<ExtensionChangeOutcome> {
  const apply: ExtensionsSyncApply =
    c.kind === "cancel"
      ? { id: c.id, record: { removed: true } }
      : c.kind === "reconcile"
        ? { id: c.id, record: c.record, reconcileOnly: true, noEnableOn: c.noEnableOn, noEnableInc: c.noEnableInc }
        : { id: c.id, record: c.record, installOnly: true };
  const consent = consentToken();
  try {
    const reply = await applyExtensionsSync(profile, apply);
    if (c.kind === "install" && reply.state !== "queued") return "skipped";
    return true;
  } catch (error) {
    warnFor(consent, `[sync] extension ${c.kind} ${c.id} failed`, error);
    return false;
  } finally {
    for (const listener of changeListeners) listener(profile);
  }
}

export function extensionsAdapterFor(profileId: string): ExtensionsAdapter {
  const profile = () => engineProfile(useBrowser.getState(), profileId);
  let holdConsent = consentToken();
  let installConsent = consentToken();
  return extensionsAdapter({
    read: async () => (profileOpened(profile()) ? readLocal(profile()) : null),
    change: (c) => {
      installConsent = consentToken();
      return change(profile(), c);
    },
    intents: () => ({ ...stored().profiles[profile()] }),
    unreadable: () => {
      stored();
      return unreadable;
    },
    settleIntents: (published) => {
      const byId = stored().profiles[profile()];
      if (!byId) return;
      let changed = false;
      for (const [id, g] of Object.entries(published)) {
        if (byId[id]?.g !== g) continue;
        delete byId[id];
        changed = true;
      }
      if (changed) void save();
    },
    keepInstalled: (id) => note(profile(), id, "installed"),
    hold: async (id: string, kind: ExtensionHoldKind = "held") => {
      holdConsent = consentToken();
      const all = stored();
      if (unreadable) return false;
      const p = profile();
      const byId = (all.profiles[p] ??= {});
      if (byId[id]?.kind === kind) return true;
      const prev = byId[id];
      const created: ExtensionIntent = { kind, g: ++all.generation };
      byId[id] = created;
      if (!(await save())) {
        if (byId[id] === created) {
          if (prev) byId[id] = prev;
          else delete byId[id];
        }
        return false;
      }
      return true;
    },
    release: async (id: string, kind: ExtensionHoldKind = "held") => {
      const all = stored();
      if (unreadable) return false;
      const byId = all.profiles[profile()];
      if (byId?.[id]?.kind !== kind) return true;
      const prev = byId[id];
      delete byId[id];
      if (!(await save())) {
        if (byId[id] === undefined) byId[id] = prev;
        return false;
      }
      return true;
    },
    countHeldInstall: () => noteExtensionHeldInstall(installConsent),
    countHoldUnsaved: () => noteExtensionHoldUnsaved(holdConsent),
  });
}

let watching = false;

export function watchExtensionIntents(profiles: string[]) {
  if (!watching) {
    watching = true;
    onExtensionsSync(({ profile }) => void readLocal(profile));
  }
  for (const profile of profiles) void readLocal(profile);
}
