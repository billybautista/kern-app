import { createPersistedStore, usePersistedStore } from "./persisted-store";

export const RIGHT_PANEL_DEFAULT_WIDTH = 360;
export const RIGHT_PANEL_MIN_WIDTH = 280;
export const RIGHT_PANEL_MAX_WIDTH = 1100;

export const BOARD_DEFAULT_WIDTH = 300;
export const BOARD_MIN_WIDTH = 240;
export const BOARD_MAX_WIDTH = 520;

export function clampRightPanelWidth(value: number): number {
  return Math.min(
    RIGHT_PANEL_MAX_WIDTH,
    Math.max(RIGHT_PANEL_MIN_WIDTH, Math.round(value)),
  );
}

function parseBoardWidth(raw: unknown): number | undefined {
  return typeof raw === "number" && Number.isFinite(raw)
    ? Math.min(BOARD_MAX_WIDTH, Math.max(BOARD_MIN_WIDTH, Math.round(raw)))
    : undefined;
}

function parseRightPanelWidth(raw: unknown): number | undefined {
  if (typeof raw !== "number" || !Number.isFinite(raw)) {
    return undefined;
  }
  return clampRightPanelWidth(raw);
}

function parseBoolean(raw: unknown): boolean | undefined {
  return typeof raw === "boolean" ? raw : undefined;
}

export const rightPanelOpenStore = createPersistedStore<boolean>(
  "kern.rightPanel.open",
  parseBoolean,
  false,
);

export const rightPanelWidthStore = createPersistedStore<number>(
  "kern.rightPanel.width",
  parseRightPanelWidth,
  RIGHT_PANEL_DEFAULT_WIDTH,
);

export function useRightPanelOpen(): boolean {
  return usePersistedStore(rightPanelOpenStore);
}

export function useRightPanelWidth(): number {
  return usePersistedStore(rightPanelWidthStore);
}

export function setRightPanelOpen(open: boolean): void {
  rightPanelOpenStore.set(open);
}

export function toggleRightPanel(): void {
  rightPanelOpenStore.update((open) => !open);
}

export function setRightPanelWidth(width: number): void {
  rightPanelWidthStore.set(clampRightPanelWidth(width));
}

/** The board beside the chat of a session with several tasks. */
export const boardOpenStore = createPersistedStore<boolean>(
  "kern.board.open",
  parseBoolean,
  true,
);

export const boardWidthStore = createPersistedStore<number>(
  "kern.board.width",
  parseBoardWidth,
  BOARD_DEFAULT_WIDTH,
);

export const SESSION_PANEL_TABS = [
  "plan",
  "tasks",
  "changes",
  "context",
  "memory",
] as const;

export type SessionPanelTab = (typeof SESSION_PANEL_TABS)[number];

function parseSessionPanelTab(raw: unknown): SessionPanelTab | undefined {
  return SESSION_PANEL_TABS.find((tab) => tab === raw);
}

export const SESSION_PANEL_DEFAULT_WIDTH = 420;
export const SESSION_PANEL_MIN_WIDTH = 320;
export const SESSION_PANEL_MAX_WIDTH = 900;

/** The panel beside a session's chat: plan, tasks, changes, context and memory. */
export const sessionPanelOpenStore = createPersistedStore<boolean>(
  "kern.sessionPanel.open",
  parseBoolean,
  false,
);

export const sessionPanelTabStore = createPersistedStore<SessionPanelTab>(
  "kern.sessionPanel.tab",
  parseSessionPanelTab,
  "plan",
);

export const sessionPanelWidthStore = createPersistedStore<number>(
  "kern.sessionPanel.width",
  (raw) =>
    typeof raw === "number" && Number.isFinite(raw)
      ? Math.min(
          SESSION_PANEL_MAX_WIDTH,
          Math.max(SESSION_PANEL_MIN_WIDTH, Math.round(raw)),
        )
      : undefined,
  SESSION_PANEL_DEFAULT_WIDTH,
);

/** Opens the session panel on one tab. */
export function openSessionPanel(tab: SessionPanelTab): void {
  sessionPanelTabStore.set(tab);
  sessionPanelOpenStore.set(true);
}

/** The sidebar shrinks to a rail of icons. */
export const sidebarCollapsedStore = createPersistedStore<boolean>(
  "kern.sidebar.collapsed",
  parseBoolean,
  false,
);

export function useSidebarCollapsed(): boolean {
  return usePersistedStore(sidebarCollapsedStore);
}

export function toggleSidebarCollapsed(): void {
  sidebarCollapsedStore.update((collapsed) => !collapsed);
}
