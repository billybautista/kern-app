import type { CloseChoice } from "./system-presence";

export interface DialogWindow {
  isDestroyed(): boolean;
  isVisible(): boolean;
}

/** A sheet needs a visible window. A hidden or destroyed one cannot host it. */
export function usableDialogParent<T extends DialogWindow>(
  window: T | null,
): T | null {
  if (window === null || window.isDestroyed() || !window.isVisible()) {
    return null;
  }
  return window;
}

/** The window may already be gone; staying in the background is still valid. */
export function hideIfAlive(
  window: { isDestroyed(): boolean; hide(): void } | null,
): void {
  if (window !== null && !window.isDestroyed()) {
    window.hide();
  }
}

export function choiceFromResponse(response: number): CloseChoice {
  if (response === 0) {
    return "background";
  }
  if (response === 1) {
    return "quit";
  }
  return "cancel";
}

/**
 * Asks with a visible parent, otherwise with no parent. If the sheet fails,
 * retries without a parent. If that also fails, quit so `before-quit` can finish.
 */
export async function askCloseChoice<T extends DialogWindow>(
  parent: T | null,
  show: (parent: T | null) => Promise<{ response: number }>,
): Promise<CloseChoice> {
  const usable = usableDialogParent(parent);
  try {
    return choiceFromResponse((await show(usable)).response);
  } catch {
    try {
      return choiceFromResponse((await show(null)).response);
    } catch {
      return "quit";
    }
  }
}
