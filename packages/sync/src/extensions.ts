import type { Adapter, Extraction } from "./scopeState.ts";

export type LocalExtension = {
  id: string;
  syncable: boolean;
  version?: string;
  approved?: boolean;
  fingerprint?: string;
  userDisabled?: boolean;
  incognito?: boolean;
  pinned?: boolean;
};

export type LocalExtensions = { ready: boolean; extensions: LocalExtension[]; pending: string[]; settling?: string[]; queued?: string[] };

type ExtensionState = { on: boolean; inc: boolean; pin: boolean };
type ExtensionRemoval = { removed: true };

export type ExtensionIntent = { kind: "installed" | "uninstalled" | "held" | "held_inc"; g: number };

export type ExtensionHoldKind = "held" | "held_inc";

export type ExtensionChangeOutcome = boolean | "skipped";

export type ExtensionChange =
  | { kind: "install"; id: string; record: ExtensionState }
  | { kind: "reconcile"; id: string; record: { on?: boolean; inc?: boolean; pin: boolean }; noEnableOn?: boolean; noEnableInc?: boolean }
  | { kind: "cancel"; id: string };

interface ExtensionsHost {
  read(): Promise<LocalExtensions | null>;
  change(change: ExtensionChange): Promise<ExtensionChangeOutcome>;
  intents(): Record<string, ExtensionIntent>;
  settleIntents(published: Record<string, number>): void;
  keepInstalled(id: string): void;
  hold(id: string, kind?: ExtensionHoldKind): Promise<boolean> | boolean;
  release(id: string, kind?: ExtensionHoldKind): Promise<boolean> | boolean;
  unreadable?(): boolean;
  countHeldInstall?(): void;
  countHoldUnsaved?(): void;
}

export type ExtensionsAdapter = Adapter & {
  reconcile(visible: Map<string, unknown>, now: number, held?: () => boolean): Promise<void>;
};

export const EXTENSION_PREFIX = "ext:";
const EXTENSION_APPROVAL_PREFIX = "ext:v:";
const EXTENSION_RETRY_MS = 3_600_000;
const EXTENSION_ID = /^[a-p]{32}$/;

export const isValidExtensionId = (id: string) => EXTENSION_ID.test(id);
export const extensionKey = (id: string) => `${EXTENSION_PREFIX}${id}`;
export const extensionApprovalKey = (id: string) => `${EXTENSION_APPROVAL_PREFIX}${id}`;
const extensionIdOf = (key: string) =>
  key.startsWith(EXTENSION_APPROVAL_PREFIX) ? key.slice(EXTENSION_APPROVAL_PREFIX.length) : key.slice(EXTENSION_PREFIX.length);
const isStateKey = (key: string) => key.startsWith(EXTENSION_PREFIX) && !key.startsWith(EXTENSION_APPROVAL_PREFIX);

const isRemoval = (v: unknown): v is ExtensionRemoval => !!v && typeof v === "object" && (v as ExtensionRemoval).removed === true;

const isExtensionState = (v: unknown): v is ExtensionState =>
  !!v &&
  typeof v === "object" &&
  !isRemoval(v) &&
  typeof (v as ExtensionState).on === "boolean" &&
  typeof (v as ExtensionState).inc === "boolean" &&
  typeof (v as ExtensionState).pin === "boolean";

const localState = (e: LocalExtension): ExtensionState => ({ on: !e.userDisabled, inc: !!e.incognito, pin: !!e.pinned });

const sameState = (a: ExtensionState, b: ExtensionState) => a.on === b.on && a.inc === b.inc && a.pin === b.pin;

const arrivesOff = (record: ExtensionState): ExtensionState => ({ on: false, inc: false, pin: record.pin });

export function extensionsAdapter(host: ExtensionsHost): ExtensionsAdapter {
  const tried = new Map<string, number>();
  const unsettled = new Set<string>();
  const firstSightIds = new Set<string>();
  const run = async (change: ExtensionChange): Promise<ExtensionChangeOutcome> => {
    const outcome = await host.change(change);
    if (outcome !== false) unsettled.delete(change.id);
    else unsettled.add(change.id);
    return outcome;
  };

  const reconcileOne = async (
    id: string,
    record: unknown,
    local: LocalExtensions,
    intents: Record<string, ExtensionIntent>,
    joined: boolean,
    priorBase: unknown,
    unreadable: boolean,
    held: () => boolean,
  ) => {
    if (held()) return false;
    if (!isValidExtensionId(id)) return true;
    const e = local.extensions.find((x) => x.id === id);
    const pending = local.pending.includes(id);
    const queued = !!local.queued?.includes(id);
    const heldHere = intents[id]?.kind === "held";
    const heldInc = intents[id]?.kind === "held_inc";
    if (isRemoval(record)) {
      if (intents[id]?.kind === "installed") return true;
      if (!e && (pending || queued)) {
        const outcome = await run({ kind: "cancel", id });
        if (outcome === false) return false;
        if (heldHere && !(await host.release(id, "held"))) return false;
        return true;
      }
      if (!e && heldHere && !(await host.release(id, "held"))) return false;
      if (!heldHere && !joined && e?.syncable) host.keepInstalled(id);
      return true;
    }
    if (!isExtensionState(record)) return true;
    if (e) {
      if (!e.syncable) return true;
      const here = localState(e);
      const firstSight = !joined || priorBase === undefined;
      const clampOn = unreadable || heldHere || firstSight;
      const clampInc = clampOn || heldInc;
      const wanted: ExtensionState = {
        on: clampOn ? record.on && here.on : record.on,
        inc: clampInc ? record.inc && here.inc : record.inc,
        pin: record.pin,
      };
      if (clampOn && record.on && !here.on && !heldHere) {
        if (!(await host.hold(id, "held"))) {
          host.countHoldUnsaved?.();
          return false;
        }
      } else if (!heldHere && clampInc && record.inc && !here.inc && !heldInc) {
        if (!(await host.hold(id, "held_inc"))) {
          host.countHoldUnsaved?.();
          return false;
        }
      }
      if (!sameState(wanted, here)) {
        if (held()) return false;
        const omitOn = clampOn && record.on && !here.on;
        const omitInc = clampInc && record.inc && !here.inc;
        const patch: { on?: boolean; inc?: boolean; pin: boolean } = { pin: wanted.pin };
        if (!omitOn) patch.on = wanted.on;
        if (!omitInc) patch.inc = wanted.inc;
        return (await run({ kind: "reconcile", id, record: patch, noEnableOn: clampOn, noEnableInc: clampInc })) !== false;
      }
      unsettled.delete(id);
      return true;
    }
    if (intents[id]?.kind === "uninstalled") return true;
    if (!(await host.hold(id, "held"))) {
      host.countHoldUnsaved?.();
      return false;
    }
    if (held()) return false;
    const outcome = await run({ kind: "install", id, record: arrivesOff(record) });
    if (outcome === true) host.countHeldInstall?.();
    return outcome !== false;
  };

  return {
    prefix: EXTENSION_PREFIX,
    adoptRemoteOnJoin: true,
    extract: async (base, queued, _now, known, remote) => {
      const local = await host.read();
      if (!local?.ready) return null;
      const intents = host.intents();
      const unreadable = !!host.unreadable?.();
      const values = new Map<string, unknown>();
      const captured: Record<string, number> = {};
      const installed = new Set<string>();
      const settling = new Set([...local.pending, ...(local.settling ?? []), ...unsettled]);
      for (const e of local.extensions) {
        if (!e.syncable || !e.version) continue;
        installed.add(e.id);
        if (settling.has(e.id)) continue;
        if (unreadable && e.userDisabled) continue;
        const key = extensionKey(e.id);
        const stored = base(key);
        const baseInc = isExtensionState(stored) && stored.inc;
        let holdInc = intents[e.id]?.kind === "held_inc";
        if (intents[e.id]?.kind === "held") {
          if (e.userDisabled) continue;
          if (!e.incognito && baseInc) {
            if (!(await host.hold(e.id, "held_inc"))) continue;
            holdInc = true;
          } else {
            await host.release(e.id, "held");
          }
        }
        const explicit = intents[e.id]?.kind === "installed";
        if (!explicit && ((known(key) && stored === undefined) || isRemoval(stored))) continue;
        if (stored === undefined) {
          firstSightIds.add(e.id);
        } else {
          const current = remote(key);
          if (isExtensionState(current) && isExtensionState(stored) && sameState(current, stored)) {
            firstSightIds.delete(e.id);
          }
        }
        let state = localState(e);
        if (holdInc) {
          if (state.inc || !baseInc) await host.release(e.id, "held_inc");
          else state = { ...state, inc: true };
        } else if (unreadable && !state.inc && baseInc) {
          state = { ...state, inc: true };
        }
        values.set(key, state);
        if (explicit) captured[e.id] = intents[e.id]!.g;
      }
      for (const [id, intent] of Object.entries(intents)) {
        if (intent.kind !== "uninstalled" || installed.has(id)) continue;
        values.set(extensionKey(id), { removed: true } satisfies ExtensionRemoval);
        captured[id] = intent.g;
      }
      return {
        values,
        ignore: (key) => !values.has(key),
        republish: (key) => isStateKey(key) && extensionIdOf(key) in captured && !queued(key),
        published: (keys) => {
          const settled = Object.fromEntries([...keys].filter(isStateKey).map(extensionIdOf).filter((id) => id in captured).map((id) => [id, captured[id]!]));
          if (Object.keys(settled).length) host.settleIntents(settled);
        },
      } satisfies Extraction;
    },
    apply: async (visible, changed, base, records) => {
      const local = await host.read();
      if (!local?.ready) return false;
      const intents = host.intents();
      const unreadable = !!host.unreadable?.();
      let ok = true;
      for (const id of new Set([...changed].filter(isStateKey).map(extensionIdOf))) {
        const key = extensionKey(id);
        const wasFirstSight = firstSightIds.has(id);
        const priorBase = wasFirstSight ? undefined : base(key);
        const applied = await reconcileOne(id, visible.get(key), local, intents, records.joined, priorBase, unreadable, records.held);
        if (applied && wasFirstSight) firstSightIds.delete(id);
        ok = applied && ok;
      }
      return ok && !records.held();
    },
    reconcile: async (visible, now, held = () => false) => {
      const local = await host.read();
      if (!local?.ready) return;
      const intents = host.intents();
      const unreadable = !!host.unreadable?.();
      for (const [key, record] of visible) {
        if (!isStateKey(key) || !isExtensionState(record)) continue;
        const id = extensionIdOf(key);
        if (!isValidExtensionId(id)) continue;
        if (local.extensions.some((x) => x.id === id)) continue;
        if (held()) return;
        if (local.pending.includes(id) || now - (tried.get(id) ?? -Infinity) < EXTENSION_RETRY_MS) continue;
        tried.set(id, now);
        await reconcileOne(id, record, local, intents, true, record, unreadable, held);
      }
    },
  };
}
