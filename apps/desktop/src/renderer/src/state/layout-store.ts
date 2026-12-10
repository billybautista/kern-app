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
  "kern.board.docked.open",
  parseBoolean,
  false,
);

export const boardWidthStore = createPersistedStore<number>(
  "kern.board.width",
  parseBoardWidth,
  BOARD_DEFAULT_WIDTH,
);

export const SESSION_PANEL_TABS = [
  "plan",
  "workflow",
  "technical",
  "tasks",
  "changes",
  "context",
  "memory",
  "agent",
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

/** The floating summary of the session: changes, plan and tasks. */
export const sessionDetailsOpenStore = createPersistedStore<boolean>(
  "kern.sessionDetails.open",
  parseBoolean,
  true,
);

/** The side panel takes the whole session area instead of sitting beside the chat. */
export const sessionPanelFullscreenStore = createPersistedStore<boolean>(
  "kern.sessionPanel.fullscreen",
  parseBoolean,
  false,
);

const SESSION_PANEL_DEFAULT_TABS: readonly SessionPanelTab[] = ["changes"];

/** The tabs the user has open in the panel, in the order they were opened. */
export const sessionPanelOpenTabsStore = createPersistedStore<
  readonly SessionPanelTab[]
>(
  "kern.sessionPanel.openTabs",
  (raw) =>
    Array.isArray(raw)
      ? SESSION_PANEL_TABS.filter((tab) => raw.includes(tab))
      : undefined,
  SESSION_PANEL_DEFAULT_TABS,
);

/** The tab the session panel shows: the chosen one, while it is still open. */
export function useSessionPanelTab(): SessionPanelTab {
  const stored = usePersistedStore(sessionPanelTabStore);
  const open = usePersistedStore(sessionPanelOpenTabsStore);
  return open.includes(stored) ? stored : (open[0] ?? stored);
}

/**
 * Opens the panel on one tab. A closed panel starts with just that tab; one
 * that is already open gets the tab added beside the others.
 */
export function openSessionPanel(tab: SessionPanelTab): void {
  const open = sessionPanelOpenStore.get()
    ? sessionPanelOpenTabsStore.get()
    : [];
  if (!open.includes(tab)) {
    sessionPanelOpenTabsStore.set([...open, tab]);
  }
  sessionPanelTabStore.set(tab);
  sessionPanelOpenStore.set(true);
}

/** Closes one tab; closing the last one closes the panel. */
export function closeSessionPanelTab(tab: SessionPanelTab): void {
  const open = sessionPanelOpenTabsStore.get();
  const next = open.filter((item) => item !== tab);
  if (next.length === 0) {
    sessionPanelOpenTabsStore.set(SESSION_PANEL_DEFAULT_TABS);
    sessionPanelOpenStore.set(false);
    return;
  }
  sessionPanelOpenTabsStore.set(next);
  if (sessionPanelTabStore.get() === tab) {
    const index = open.indexOf(tab);
    sessionPanelTabStore.set(next[Math.min(index, next.length - 1)] ?? tab);
  }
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

/** The agent of a plan open in the panel's agent tab. */
export interface OpenAgent {
  threadId: string;
  step: string;
}

export const sessionPanelAgentStore = createPersistedStore<OpenAgent | null>(
  "kern.sessionPanel.agent",
  (raw) =>
    typeof raw === "object" &&
    raw !== null &&
    "threadId" in raw &&
    "step" in raw &&
    typeof raw.threadId === "string" &&
    typeof raw.step === "string"
      ? { threadId: raw.threadId, step: raw.step }
      : undefined,
  null,
);

/** Opens one agent of a session's plan in the panel, to see and edit it. */
export function openAgentPanel(threadId: string, step: string): void {
  sessionPanelAgentStore.set({ threadId, step });
  openSessionPanel("agent");
}
