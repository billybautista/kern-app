import type {
  BrowserBounds,
  BrowserPick,
  BrowserState,
} from "../shared/kern-api";
import type { BrowserViewManager } from "./browser-view";
import type { IpcRegistryLike } from "./ipc-registry";

export const BROWSER_CHANNELS = {
  open: "browser:open",
  navigate: "browser:navigate",
  back: "browser:back",
  forward: "browser:forward",
  reload: "browser:reload",
  setBounds: "browser:set-bounds",
  setVisible: "browser:set-visible",
  pick: "browser:pick",
  cancelPick: "browser:cancel-pick",
  close: "browser:close",
  state: "browser:state",
} as const;

export interface BrowserIpcOptions {
  ipc: IpcRegistryLike;
  manager: BrowserViewManager;
  isAllowed: (event: {
    senderFrame: { url: string } | null | undefined;
  }) => boolean;
}

function asBounds(value: unknown): BrowserBounds | null {
  if (typeof value !== "object" || value === null) {
    return null;
  }
  const record = value as Record<string, unknown>;
  const numbers = [record.x, record.y, record.width, record.height];
  if (!numbers.every((n) => typeof n === "number" && Number.isFinite(n))) {
    return null;
  }
  const [x, y, width, height] = numbers as [number, number, number, number];
  if (width < 0 || height < 0) {
    return null;
  }
  return {
    x: Math.round(x),
    y: Math.round(y),
    width: Math.round(width),
    height: Math.round(height),
  };
}

/** Registers the handlers of the embedded browser; returns the way to remove them. */
export function registerBrowserIpc(options: BrowserIpcOptions): () => void {
  const { ipc, manager, isAllowed } = options;
  const guarded =
    <T>(fallback: T, run: (...args: unknown[]) => T | Promise<T>) =>
    (
      event: { senderFrame: { url: string } | null | undefined },
      ...args: unknown[]
    ) =>
      isAllowed(event) ? run(...args) : fallback;
  const closed = (): BrowserState => manager.getState();

  const handlers: Array<
    [string, (event: never, ...args: unknown[]) => unknown]
  > = [
    [
      BROWSER_CHANNELS.open,
      guarded<Promise<BrowserState> | BrowserState>(closed(), (url, bounds) => {
        const parsed = asBounds(bounds);
        return typeof url === "string" && parsed !== null
          ? manager.open(url, parsed)
          : manager.getState();
      }),
    ],
    [
      BROWSER_CHANNELS.navigate,
      guarded<Promise<BrowserState> | BrowserState>(closed(), (url) =>
        typeof url === "string" ? manager.navigate(url) : manager.getState(),
      ),
    ],
    [BROWSER_CHANNELS.back, guarded(closed(), () => manager.back())],
    [BROWSER_CHANNELS.forward, guarded(closed(), () => manager.forward())],
    [BROWSER_CHANNELS.reload, guarded(closed(), () => manager.reload())],
    [
      BROWSER_CHANNELS.setBounds,
      guarded<void>(undefined, (bounds) => {
        const parsed = asBounds(bounds);
        if (parsed !== null) {
          manager.setBounds(parsed);
        }
      }),
    ],
    [
      BROWSER_CHANNELS.setVisible,
      guarded<void>(undefined, (visible) => {
        if (typeof visible === "boolean") {
          manager.setVisible(visible);
        }
      }),
    ],
    [
      BROWSER_CHANNELS.pick,
      guarded<Promise<BrowserPick | null> | null>(null, () =>
        manager.pickElement(),
      ),
    ],
    [
      BROWSER_CHANNELS.cancelPick,
      guarded<void>(undefined, () => manager.cancelPick()),
    ],
    [BROWSER_CHANNELS.close, guarded<void>(undefined, () => manager.close())],
  ];
  for (const [channel, handler] of handlers) {
    ipc.handle(channel, handler as Parameters<IpcRegistryLike["handle"]>[1]);
  }
  return () => {
    for (const [channel] of handlers) {
      ipc.removeHandler(channel);
    }
  };
}
