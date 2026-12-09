import { describe, expect, it, vi } from "vitest";
import type { BrowserBounds, BrowserState } from "../shared/kern-api";
import { registerBrowserIpc } from "./browser-ipc";
import {
  BrowserViewManager,
  normalizeBrowserUrl,
  type PageContentsLike,
  type PageViewLike,
} from "./browser-view";

const BOUNDS: BrowserBounds = { x: 10, y: 20, width: 800, height: 600 };

type Listener = (...args: never[]) => void;

function createFakeView(options: { pickResult?: () => Promise<unknown> } = {}) {
  const listeners = new Map<string, Listener[]>();
  const history: string[] = [];
  let index = -1;
  let destroyed = false;
  const captured: BrowserBounds[] = [];
  const contents: PageContentsLike = {
    loadURL: vi.fn(async (url: string) => {
      history.splice(index + 1);
      history.push(url);
      index = history.length - 1;
    }),
    getURL: () => history[index] ?? "",
    getTitle: () => "Fixture",
    isLoading: () => false,
    canGoBack: () => index > 0,
    canGoForward: () => index < history.length - 1,
    goBack: vi.fn(() => {
      index -= 1;
    }),
    goForward: vi.fn(() => {
      index += 1;
    }),
    reload: vi.fn(),
    executeJavaScript: vi.fn(async () =>
      options.pickResult === undefined ? null : options.pickResult(),
    ),
    capturePage: vi.fn(async (rect: BrowserBounds) => {
      captured.push(rect);
      return { toPNG: () => new Uint8Array([137, 80, 78, 71]) };
    }),
    close: vi.fn(() => {
      destroyed = true;
    }),
    isDestroyed: () => destroyed,
    on: (event, listener) => {
      listeners.set(event, [...(listeners.get(event) ?? []), listener]);
    },
    setWindowOpenHandler: vi.fn(),
  };
  const view: PageViewLike = {
    webContents: contents,
    setBounds: vi.fn(),
    setVisible: vi.fn(),
  };
  const fire = (event: string, ...args: unknown[]) => {
    for (const listener of listeners.get(event) ?? []) {
      (listener as (...a: unknown[]) => void)(...args);
    }
  };
  return { view, contents, fire, captured };
}

function createManager(fake = createFakeView()) {
  const attach = vi.fn();
  const detach = vi.fn();
  const states: BrowserState[] = [];
  const createView = vi.fn(() => fake.view);
  const manager = new BrowserViewManager({
    createView,
    attach,
    detach,
    emitState: (state) => states.push(state),
  });
  return { manager, fake, attach, detach, states, createView };
}

describe("normalizeBrowserUrl", () => {
  it("only lets http and https through", () => {
    expect(normalizeBrowserUrl("https://example.com")).toBe(
      "https://example.com/",
    );
    expect(normalizeBrowserUrl("file:///etc/passwd")).toBeNull();
    expect(normalizeBrowserUrl("javascript:alert(1)")).toBeNull();
    expect(normalizeBrowserUrl("https://user:pw@example.com")).toBeNull();
    expect(normalizeBrowserUrl("two words")).toBeNull();
    expect(normalizeBrowserUrl("   ")).toBeNull();
  });

  it("adds a scheme: http for local addresses, https for the rest", () => {
    expect(normalizeBrowserUrl("localhost:3000")).toBe(
      "http://localhost:3000/",
    );
    expect(normalizeBrowserUrl("127.0.0.1:5173/app")).toBe(
      "http://127.0.0.1:5173/app",
    );
    expect(normalizeBrowserUrl("example.com/docs")).toBe(
      "https://example.com/docs",
    );
  });
});

describe("BrowserViewManager", () => {
  it("creates the view once, attaches it and opens the page", async () => {
    const { manager, attach, createView, fake } = createManager();
    const state = await manager.open("localhost:3000", BOUNDS);
    await manager.open("localhost:3000/other", BOUNDS);
    expect(createView).toHaveBeenCalledTimes(1);
    expect(attach).toHaveBeenCalledTimes(1);
    expect(fake.view.setBounds).toHaveBeenCalledWith(BOUNDS);
    expect(state).toMatchObject({
      open: true,
      url: "http://localhost:3000/",
      error: null,
    });
  });

  it("navigates, goes back and forward and reloads", async () => {
    const { manager, fake } = createManager();
    await manager.open("https://a.test", BOUNDS);
    await manager.navigate("https://b.test");
    expect(manager.back().url).toBe("https://a.test/");
    expect(manager.back().canGoBack).toBe(false);
    expect(manager.forward().url).toBe("https://b.test/");
    manager.reload();
    expect(fake.contents.reload).toHaveBeenCalledTimes(1);
  });

  it("refuses a URL it may not open and keeps the page it had", async () => {
    const { manager, fake } = createManager();
    await manager.open("https://a.test", BOUNDS);
    const state = await manager.navigate("file:///etc/passwd");
    expect(state.error).toBe("invalid-url");
    expect(state.url).toBe("https://a.test/");
    expect(fake.contents.loadURL).toHaveBeenCalledTimes(1);
  });

  it("reports a failed load of the main page and ignores replaced navigations", async () => {
    const { manager, fake, states } = createManager();
    await manager.open("https://a.test", BOUNDS);
    fake.fire("did-fail-load", {}, -3, "ERR_ABORTED", "https://a.test/", true);
    expect(states.at(-1)?.error).toBeNull();
    fake.fire("did-fail-load", {}, -102, "ERR_CONNECTION_REFUSED", "x", false);
    expect(states.at(-1)?.error).toBeNull();
    fake.fire("did-fail-load", {}, -102, "ERR_CONNECTION_REFUSED", "x", true);
    expect(states.at(-1)?.error).toBe("ERR_CONNECTION_REFUSED");
  });

  it("blocks navigations away from http and https", async () => {
    const { manager, fake } = createManager();
    await manager.open("https://a.test", BOUNDS);
    const blocked = { preventDefault: vi.fn() };
    fake.fire("will-navigate", blocked, "file:///etc/passwd");
    expect(blocked.preventDefault).toHaveBeenCalled();
    const allowed = { preventDefault: vi.fn() };
    fake.fire("will-navigate", allowed, "https://b.test/");
    expect(allowed.preventDefault).not.toHaveBeenCalled();
  });

  it("destroys the view on close and publishes a closed state", async () => {
    const { manager, detach, fake, states } = createManager();
    await manager.open("https://a.test", BOUNDS);
    manager.close();
    manager.close();
    expect(detach).toHaveBeenCalledTimes(1);
    expect(fake.contents.close).toHaveBeenCalledTimes(1);
    expect(manager.isOpen()).toBe(false);
    expect(states.at(-1)?.open).toBe(false);
    expect(manager.getState().open).toBe(false);
  });

  it("can be opened again after it was closed", async () => {
    const { manager, createView } = createManager();
    await manager.open("https://a.test", BOUNDS);
    manager.close();
    await manager.open("https://a.test", BOUNDS);
    expect(createView).toHaveBeenCalledTimes(2);
  });
});

describe("element picker", () => {
  it("the manager adds the crop of the element to what the page returned", async () => {
    const description = {
      selector: "button.primary",
      tag: "button",
      text: "Guardar",
      html: "<button>Guardar</button>",
      styles: { color: "red" },
      rect: { x: 12.6, y: 30.2, width: 80.1, height: 24 },
      pageUrl: "http://localhost:3000/",
    };
    const fake = createFakeView({ pickResult: async () => description });
    const { manager } = createManager(fake);
    await manager.open("localhost:3000", BOUNDS);
    const pick = await manager.pickElement();
    expect(pick).toMatchObject({
      selector: "button.primary",
      html: "<button>Guardar</button>",
      cropPngBase64: "iVBORw==",
    });
    expect(fake.captured).toEqual([{ x: 12, y: 30, width: 81, height: 24 }]);
  });

  it("returns nothing when the user cancels or the view is closed", async () => {
    const fake = createFakeView({ pickResult: async () => null });
    const { manager } = createManager(fake);
    expect(await manager.pickElement()).toBeNull();
    await manager.open("localhost:3000", BOUNDS);
    expect(await manager.pickElement()).toBeNull();
  });
});

describe("registerBrowserIpc", () => {
  it("ignores callers that are not the app and validates the bounds", async () => {
    const handlers = new Map<
      string,
      (event: never, ...args: unknown[]) => unknown
    >();
    const { manager } = createManager();
    const open = vi.spyOn(manager, "open");
    const allowed = { senderFrame: { url: "app://ok" } };
    const denied = { senderFrame: { url: "https://evil.test" } };
    const unregister = registerBrowserIpc({
      ipc: {
        handle: (channel, listener) => handlers.set(channel, listener as never),
        removeHandler: (channel) => handlers.delete(channel),
      },
      manager,
      isAllowed: (event) => event.senderFrame?.url === "app://ok",
    });
    const call = (channel: string, event: unknown, ...args: unknown[]) =>
      handlers.get(channel)?.(event as never, ...args);

    await call("browser:open", denied, "https://a.test", BOUNDS);
    await call("browser:open", allowed, "https://a.test", { x: "a" });
    expect(open).not.toHaveBeenCalled();
    await call("browser:open", allowed, "https://a.test", BOUNDS);
    expect(open).toHaveBeenCalledWith("https://a.test", BOUNDS);

    unregister();
    expect(handlers.size).toBe(0);
  });
});
