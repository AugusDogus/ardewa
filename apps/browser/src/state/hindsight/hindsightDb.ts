import type { HindsightPage } from "./hindsightIndex";

export type HindsightBackend = {
  loadAll(): Promise<unknown[]>;
  load(keys: readonly string[]): Promise<unknown[]>;
  write(put: readonly HindsightPage[], drop: readonly string[]): Promise<void>;
  clear(): Promise<void>;
};

const DB_NAME = "ardia-hindsight";
const STORE = "pages";

const done = (request: IDBRequest) =>
  new Promise<unknown>((resolve, reject) => {
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });

const settled = (tx: IDBTransaction) =>
  new Promise<void>((resolve, reject) => {
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error);
    tx.onabort = () => reject(tx.error ?? new Error("Hindsight write aborted"));
  });

function connect(factory: IDBFactory, version?: number): Promise<IDBDatabase> {
  return new Promise<IDBDatabase>((resolve, reject) => {
    const request = version === undefined ? factory.open(DB_NAME) : factory.open(DB_NAME, version);
    request.onupgradeneeded = () => {
      if (!request.result.objectStoreNames.contains(STORE)) request.result.createObjectStore(STORE, { keyPath: "key" });
    };
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
}

async function connectWithStore(factory: IDBFactory): Promise<IDBDatabase> {
  const db = await connect(factory);
  if (db.objectStoreNames.contains(STORE)) return db;
  const version = db.version;
  db.close();
  return await connect(factory, version + 1);
}

export function indexedDbBackend(factory: IDBFactory): HindsightBackend {
  let opening: Promise<IDBDatabase> | null = null;
  const open = () =>
    (opening ??= connectWithStore(factory).then(
      (db) => {
        db.onversionchange = () => {
          db.close();
          opening = null;
        };
        db.onclose = () => void (opening = null);
        return db;
      },
      (error: unknown) => {
        opening = null;
        throw error;
      },
    ));
  return {
    async loadAll() {
      const db = await open();
      const rows = await done(db.transaction(STORE, "readonly").objectStore(STORE).getAll());
      return Array.isArray(rows) ? rows : [];
    },
    async load(keys) {
      const db = await open();
      const store = db.transaction(STORE, "readonly").objectStore(STORE);
      return await Promise.all(keys.map((key) => done(store.get(key))));
    },
    async write(put, drop) {
      const db = await open();
      const tx = db.transaction(STORE, "readwrite");
      const store = tx.objectStore(STORE);
      for (const key of drop) store.delete(key);
      for (const page of put) store.put({ ...page });
      await settled(tx);
    },
    async clear() {
      const db = await open();
      const tx = db.transaction(STORE, "readwrite");
      tx.objectStore(STORE).clear();
      await settled(tx);
    },
  };
}

export const defaultHindsightBackend = (): HindsightBackend | null => (typeof indexedDB === "undefined" ? null : indexedDbBackend(indexedDB));
