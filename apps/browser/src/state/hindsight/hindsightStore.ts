import { defaultHindsightBackend, type HindsightBackend } from "./hindsightDb";
import { dropPages, emptyIndex, indexOf, putPage, searchIndex, storedPage, type HindsightHit, type HindsightIndex, type HindsightPage } from "./hindsightIndex";
import { HINDSIGHT_LIMITS } from "./hindsightText";

export type HindsightChannel = { post(message: unknown): void; listen(heard: (data: unknown) => void): void; close(): void };

type Message = { kind: "changed"; keys: string[] } | { kind: "cleared" };

const CHANNEL_NAME = "ardia.hindsight";
const MAX_MESSAGE_KEYS = 64;

let backend: HindsightBackend | null | undefined;
let channel: HindsightChannel | null | undefined;
let index: HindsightIndex | null = null;
let loading: Promise<HindsightIndex> | null = null;
let generation = 0;
let writes: Promise<void> = Promise.resolve();

const backendOf = () => (backend === undefined ? (backend = defaultHindsightBackend()) : backend);

function broadcastChannel(): HindsightChannel | null {
  if (typeof BroadcastChannel === "undefined") return null;
  const open = new BroadcastChannel(CHANNEL_NAME);
  return {
    post: (message) => open.postMessage(message),
    listen: (heard) => void (open.onmessage = (event: MessageEvent) => heard(event.data)),
    close: () => open.close(),
  };
}

function channelOf(): HindsightChannel | null {
  if (channel !== undefined) return channel;
  const opened = broadcastChannel();
  opened?.listen((data) => void heard(data));
  return (channel = opened);
}

export function setHindsightStorage(next: { backend: HindsightBackend | null; channel: HindsightChannel | null }) {
  channel?.close();
  backend = next.backend;
  channel = next.channel;
  channel?.listen((data) => void heard(data));
  index = null;
  loading = null;
  generation++;
  writes = Promise.resolve();
}

function messageOf(value: unknown): Message | null {
  if (typeof value !== "object" || value === null) return null;
  const { kind, keys } = value as { kind?: unknown; keys?: unknown };
  if (kind === "cleared") return { kind };
  if (kind !== "changed" || !Array.isArray(keys) || keys.length > MAX_MESSAGE_KEYS) return null;
  if (!keys.every((key) => typeof key === "string" && key.length > 0 && key.length <= HINDSIGHT_LIMITS.urlChars)) return null;
  return { kind, keys: keys as string[] };
}

async function heard(value: unknown) {
  const message = messageOf(value);
  if (!message) return;
  if (message.kind === "cleared") return forget();
  const current = index;
  const store = backendOf();
  if (!current || !store) return;
  const at = generation;
  const rows = await store.load(message.keys).catch(() => null);
  if (!rows || at !== generation || index !== current) return;
  message.keys.forEach((key, i) => {
    const page = storedPage(rows[i]);
    dropPages(current, [key]);
    if (page) putPage(current, page);
  });
}

function forget() {
  generation++;
  index = null;
  loading = null;
}

export function loadedIndex(): Promise<HindsightIndex> {
  if (index) return Promise.resolve(index);
  if (loading) return loading;
  const store = backendOf();
  const at = generation;
  channelOf();
  const load = (store ? store.loadAll() : Promise.resolve([] as unknown[]))
    .then((rows) => indexOf(rows.flatMap((row) => storedPage(row) ?? [])))
    .catch(() => emptyIndex())
    .then((built) => {
      if (at !== generation) return emptyIndex();
      index = built;
      return built;
    })
    .finally(() => {
      if (loading === load) loading = null;
    });
  loading = load;
  return load;
}

const serially = (task: () => Promise<void>) => (writes = writes.then(task, task));

export function recordPage(page: HindsightPage): Promise<boolean> {
  let saved = false;
  return serially(async () => {
    const at = generation;
    const current = await loadedIndex();
    if (at !== generation) return;
    const evicted = putPage(current, page);
    const store = backendOf();
    if (store) await store.write([page], evicted);
    if (at !== generation) return;
    saved = true;
    for (let i = 0; i < evicted.length + 1; i += MAX_MESSAGE_KEYS) channelOf()?.post({ kind: "changed", keys: [page.key, ...evicted].slice(i, i + MAX_MESSAGE_KEYS) });
  })
    .catch(() => {})
    .then(() => saved);
}

export function clearHindsight(): Promise<void> {
  forget();
  return serially(async () => {
    forget();
    await backendOf()?.clear();
    channelOf()?.post({ kind: "cleared" });
  }).catch(() => {});
}

export async function searchHindsight(query: string, options: { limit: number; profileId?: string; now: number }): Promise<HindsightHit[]> {
  const current = await loadedIndex();
  return searchIndex(current, query, options);
}

export const hindsightPageCount = () => index?.pages.size ?? 0;
