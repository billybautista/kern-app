import { useSyncExternalStore } from "react";

export interface PersistedStore<T> {
  readonly key: string;
  get(): T;
  getServerSnapshot(): T;
  set(next: T): void;
  update(updater: (current: T) => T): void;
  reset(): void;
  subscribe(listener: () => void): () => void;
}

function readRawStorage(key: string): string | null {
  try {
    if (typeof window === "undefined" || window.localStorage === undefined) {
      return null;
    }
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
}

function writeRawStorage(key: string, value: string): void {
  try {
    if (typeof window === "undefined" || window.localStorage === undefined) {
      return;
    }
    window.localStorage.setItem(key, value);
  } catch {
    // ignore quota or restricted storage errors
  }
}

function removeRawStorage(key: string): void {
  try {
    if (typeof window === "undefined" || window.localStorage === undefined) {
      return;
    }
    window.localStorage.removeItem(key);
  } catch {
    // ignore restricted storage errors
  }
}

export function createPersistedStore<T>(
  key: string,
  parse: (raw: unknown) => T | undefined,
  defaultValue: T,
): PersistedStore<T> {
  const listeners = new Set<() => void>();
  let hasInitialized = false;
  let lastRaw: string | null = null;
  let snapshot: T = defaultValue;

  function parseRawString(raw: string | null): T {
    if (raw === null) {
      return defaultValue;
    }
    try {
      const decoded: unknown = JSON.parse(raw);
      const parsed = parse(decoded);
      return parsed !== undefined ? parsed : defaultValue;
    } catch {
      return defaultValue;
    }
  }

  function get(): T {
    const raw = readRawStorage(key);
    if (!hasInitialized || raw !== lastRaw) {
      hasInitialized = true;
      lastRaw = raw;
      snapshot = parseRawString(raw);
    }
    return snapshot;
  }

  function emit(): void {
    for (const listener of listeners) {
      listener();
    }
  }

  function set(next: T): void {
    const validated = parse(next);
    const value = validated !== undefined ? validated : defaultValue;
    const serialized = JSON.stringify(value);
    writeRawStorage(key, serialized);
    hasInitialized = true;
    lastRaw = serialized;
    snapshot = value;
    emit();
  }

  function update(updater: (current: T) => T): void {
    set(updater(get()));
  }

  function reset(): void {
    removeRawStorage(key);
    hasInitialized = true;
    lastRaw = null;
    snapshot = defaultValue;
    emit();
  }

  function subscribe(listener: () => void): () => void {
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  }

  return {
    key,
    get,
    getServerSnapshot: () => defaultValue,
    set,
    update,
    reset,
    subscribe,
  };
}

export function usePersistedStore<T>(store: PersistedStore<T>): T {
  return useSyncExternalStore(
    store.subscribe,
    store.get,
    store.getServerSnapshot,
  );
}
