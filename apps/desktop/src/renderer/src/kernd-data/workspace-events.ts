import { useSyncExternalStore } from "react";

let revision = 0;
const listeners = new Set<() => void>();

export function notifyWorkspacesChanged(): void {
  revision += 1;
  for (const listener of listeners) {
    listener();
  }
}

export function subscribeWorkspacesChanged(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function useWorkspacesRevision(): number {
  return useSyncExternalStore(
    subscribeWorkspacesChanged,
    () => revision,
    () => revision,
  );
}
