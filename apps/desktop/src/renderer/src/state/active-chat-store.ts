import { createPersistedStore, usePersistedStore } from "./persisted-store";

export type SidebarChatFilter = "active" | "archived";

function parseChatId(raw: unknown): string | null | undefined {
  if (raw === null) {
    return null;
  }
  if (typeof raw === "string" && raw.trim().length > 0) {
    return raw;
  }
  return undefined;
}

function parseSidebarChatFilter(raw: unknown): SidebarChatFilter | undefined {
  if (raw === "active" || raw === "archived") {
    return raw;
  }
  return undefined;
}

export const activeChatStore = createPersistedStore<string | null>(
  "kern.activeChatId",
  parseChatId,
  null,
);

export const sidebarChatFilterStore = createPersistedStore<SidebarChatFilter>(
  "kern.sidebarChatFilter",
  parseSidebarChatFilter,
  "active",
);

export function useActiveChatId(): string | null {
  return usePersistedStore(activeChatStore);
}

export function setActiveChatId(chatId: string | null): void {
  activeChatStore.set(chatId);
}

export function useSidebarChatFilter(): SidebarChatFilter {
  return usePersistedStore(sidebarChatFilterStore);
}

export function setSidebarChatFilter(filter: SidebarChatFilter): void {
  sidebarChatFilterStore.set(filter);
}

let historyResetPending = false;

/** Ask the open chat view to drop messages before applying the next id. */
export function requestChatHistoryReset(): void {
  historyResetPending = true;
}

export function consumeChatHistoryReset(): boolean {
  const pending = historyResetPending;
  historyResetPending = false;
  return pending;
}
