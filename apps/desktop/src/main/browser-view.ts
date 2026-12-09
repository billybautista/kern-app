import type {
  BrowserBounds,
  BrowserPick,
  BrowserState,
} from "../shared/kern-api";
import {
  CANCEL_PICK_SCRIPT,
  PICK_ELEMENT_SCRIPT,
} from "./browser-picker-script";

/** The part of `webContents` the manager uses, so tests can pass a fake. */
export interface PageContentsLike {
  loadURL(url: string): Promise<void>;
  getURL(): string;
  getTitle(): string;
  isLoading(): boolean;
  canGoBack(): boolean;
  canGoForward(): boolean;
  goBack(): void;
  goForward(): void;
  reload(): void;
  executeJavaScript(code: string): Promise<unknown>;
  capturePage(rect: BrowserBounds): Promise<{ toPNG(): Uint8Array }>;
  close(): void;
  isDestroyed(): boolean;
  on(event: string, listener: (...args: never[]) => void): void;
  setWindowOpenHandler(
    handler: (details: { url: string }) => { action: "deny" },
  ): void;
}

/** The part of `WebContentsView` the manager uses. */
export interface PageViewLike {
  webContents: PageContentsLike;
  setBounds(bounds: BrowserBounds): void;
  setVisible(visible: boolean): void;
}

export interface BrowserViewDeps {
  /** Creates the view, with no preload and no access to the app. */
  createView(): PageViewLike;
  attach(view: PageViewLike): void;
  detach(view: PageViewLike): void;
  emitState(state: BrowserState): void;
}

const CLOSED: BrowserState = {
  open: false,
  url: "",
  title: "",
  loading: false,
  canGoBack: false,
  canGoForward: false,
  error: null,
};

/**
 * Turns what the user typed into a URL the embedded browser may open, or null.
 * Only http and https are opened; a bare host gets a scheme (http for local
 * addresses, which have no certificate).
 */
export function normalizeBrowserUrl(raw: string): string | null {
  const text = raw.trim();
  if (text.length === 0 || /\s/.test(text)) {
    return null;
  }
  const hasScheme = /^[a-z][a-z0-9+.-]*:/i.test(text);
  const looksLikeHostPort = /^[^/]+:\d+(\/|$)/.test(text);
  let candidate = text;
  if (!hasScheme || looksLikeHostPort) {
    const local = /^(localhost|127\.0\.0\.1|\[::1\]|0\.0\.0\.0)(:|\/|$)/i.test(
      text,
    );
    candidate = `${local ? "http" : "https"}://${text}`;
  }
  try {
    const url = new URL(candidate);
    if (url.protocol !== "http:" && url.protocol !== "https:") {
      return null;
    }
    if (url.username !== "" || url.password !== "") {
      return null;
    }
    return url.toString();
  } catch {
    return null;
  }
}

function isPickResult(
  value: unknown,
): value is Omit<BrowserPick, "cropPngBase64"> {
  if (typeof value !== "object" || value === null) {
    return false;
  }
  const record = value as Record<string, unknown>;
  return (
    typeof record.selector === "string" &&
    typeof record.html === "string" &&
    typeof record.rect === "object" &&
    record.rect !== null
  );
}

function toBase64(bytes: Uint8Array): string {
  return Buffer.from(bytes).toString("base64");
}

/** One embedded browser view, controlled only from the main process. */
export class BrowserViewManager {
  private view: PageViewLike | null = null;
  private error: string | null = null;
  private picking = false;

  constructor(private readonly deps: BrowserViewDeps) {}

  isOpen(): boolean {
    return this.view !== null;
  }

  getState(): BrowserState {
    const view = this.view;
    if (view === null || view.webContents.isDestroyed()) {
      return CLOSED;
    }
    const contents = view.webContents;
    return {
      open: true,
      url: contents.getURL(),
      title: contents.getTitle(),
      loading: contents.isLoading(),
      canGoBack: contents.canGoBack(),
      canGoForward: contents.canGoForward(),
      error: this.error,
    };
  }

  async open(url: string, bounds: BrowserBounds): Promise<BrowserState> {
    if (this.view === null) {
      this.create();
    }
    this.view?.setBounds(bounds);
    return this.navigate(url);
  }

  async navigate(raw: string): Promise<BrowserState> {
    const view = this.view;
    const url = normalizeBrowserUrl(raw);
    if (view === null) {
      return CLOSED;
    }
    if (url === null) {
      this.error = "invalid-url";
      return this.publish();
    }
    this.error = null;
    try {
      await view.webContents.loadURL(url);
    } catch {
      // A failed load is reported by `did-fail-load`; the view stays usable.
    }
    return this.publish();
  }

  back(): BrowserState {
    const contents = this.view?.webContents;
    if (contents?.canGoBack()) {
      this.error = null;
      contents.goBack();
    }
    return this.publish();
  }

  forward(): BrowserState {
    const contents = this.view?.webContents;
    if (contents?.canGoForward()) {
      this.error = null;
      contents.goForward();
    }
    return this.publish();
  }

  reload(): BrowserState {
    if (this.view !== null) {
      this.error = null;
      this.view.webContents.reload();
    }
    return this.publish();
  }

  setBounds(bounds: BrowserBounds): void {
    this.view?.setBounds(bounds);
  }

  setVisible(visible: boolean): void {
    this.view?.setVisible(visible);
  }

  /** Lets the user click one element of the page. Null if cancelled or closed. */
  async pickElement(): Promise<BrowserPick | null> {
    const view = this.view;
    if (view === null || this.picking) {
      return null;
    }
    this.picking = true;
    try {
      const result =
        await view.webContents.executeJavaScript(PICK_ELEMENT_SCRIPT);
      if (!isPickResult(result)) {
        return null;
      }
      let cropPngBase64: string | null = null;
      const { rect } = result;
      if (
        rect.width > 0 &&
        rect.height > 0 &&
        !view.webContents.isDestroyed()
      ) {
        try {
          const image = await view.webContents.capturePage({
            x: Math.max(0, Math.floor(rect.x)),
            y: Math.max(0, Math.floor(rect.y)),
            width: Math.ceil(rect.width),
            height: Math.ceil(rect.height),
          });
          cropPngBase64 = toBase64(image.toPNG());
        } catch {
          cropPngBase64 = null;
        }
      }
      return { ...result, cropPngBase64 };
    } catch {
      return null;
    } finally {
      this.picking = false;
    }
  }

  cancelPick(): void {
    const contents = this.view?.webContents;
    if (this.picking && contents !== undefined && !contents.isDestroyed()) {
      void contents.executeJavaScript(CANCEL_PICK_SCRIPT).catch(() => {});
    }
  }

  close(): void {
    const view = this.view;
    if (view === null) {
      return;
    }
    this.view = null;
    this.error = null;
    this.picking = false;
    this.deps.detach(view);
    if (!view.webContents.isDestroyed()) {
      view.webContents.close();
    }
    this.deps.emitState(CLOSED);
  }

  private create(): void {
    const view = this.deps.createView();
    this.view = view;
    const contents = view.webContents;
    const refresh = (): void => {
      this.publish();
    };
    for (const event of [
      "did-navigate",
      "did-navigate-in-page",
      "page-title-updated",
      "did-start-loading",
      "did-stop-loading",
    ]) {
      contents.on(event, refresh);
    }
    contents.on("did-fail-load", ((
      _event: unknown,
      code: number,
      description: string,
      _url: string,
      isMainFrame: boolean,
    ) => {
      // -3 is a navigation replaced by another one, not a failure.
      if (isMainFrame && code !== -3) {
        this.error = description || "load-failed";
        this.publish();
      }
    }) as (...args: never[]) => void);
    contents.on("will-navigate", ((
      event: { preventDefault(): void },
      url: string,
    ) => {
      if (normalizeBrowserUrl(url) === null) {
        event.preventDefault();
      }
    }) as (...args: never[]) => void);
    // Pages cannot open windows of their own: the link opens in this view.
    contents.setWindowOpenHandler(({ url }) => {
      if (normalizeBrowserUrl(url) !== null) {
        void this.navigate(url);
      }
      return { action: "deny" };
    });
    this.deps.attach(view);
  }

  private publish(): BrowserState {
    const state = this.getState();
    this.deps.emitState(state);
    return state;
  }
}
