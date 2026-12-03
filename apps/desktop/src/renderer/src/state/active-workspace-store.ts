import { createPersistedStore, usePersistedStore } from "./persisted-store";

function parseWorkspaceId(raw: unknown): string | null | undefined {
  if (raw === null) {
    return null;
  }
  if (typeof raw === "string" && raw.trim().length > 0) {
    return raw;
  }
  return undefined;
}

export const activeWorkspaceStore = createPersistedStore<string | null>(
  "kern.activeWorkspaceId",
  parseWorkspaceId,
  null,
);

export function useActiveWorkspaceId(): string | null {
  return usePersistedStore(activeWorkspaceStore);
}

export function setActiveWorkspaceId(id: string | null): void {
  activeWorkspaceStore.set(id);
}
