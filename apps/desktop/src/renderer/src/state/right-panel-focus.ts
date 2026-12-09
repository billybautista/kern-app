import { useSyncExternalStore } from "react";
import { setRightPanelOpen } from "./layout-store";

/** Which tab of the right panel is showing, and the file the diff should open on. */
interface PanelFocus {
  tabId: string | null;
  /** Path relative to the repo; matched by its end, since the chat may show a longer one. */
  diffPath: string | null;
}

let focus: PanelFocus = { tabId: null, diffPath: null };
const listeners = new Set<() => void>();

function emit(next: PanelFocus): void {
  focus = next;
  for (const listener of listeners) {
    listener();
  }
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function usePanelFocus(): PanelFocus {
  return useSyncExternalStore(
    subscribe,
    () => focus,
    () => focus,
  );
}

export function selectPanelTab(tabId: string): void {
  emit({ ...focus, tabId });
}

/** Opens the right panel on the diff, on one file when given. */
export function openDiffPanel(path: string | null = null): void {
  setRightPanelOpen(true);
  emit({ tabId: "diff", diffPath: path });
}

export function resetPanelFocusForTests(): void {
  emit({ tabId: null, diffPath: null });
}
