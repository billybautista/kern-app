import { type BrowserWindow, session, WebContentsView } from "electron";
import { BROWSER_CHANNELS } from "./browser-ipc";
import type { BrowserViewDeps, PageViewLike } from "./browser-view";

const PARTITION = "kern-embedded-browser";

/**
 * Wires the browser manager to Electron. The page runs in its own session, with
 * no preload, sandboxed, and without permissions (camera, location, ...): it is
 * an untrusted site, not part of the app.
 */
export function createElectronBrowserDeps(
  getWindow: () => BrowserWindow | null,
): BrowserViewDeps {
  let permissionsClosed = false;
  return {
    createView(): PageViewLike {
      const pageSession = session.fromPartition(PARTITION);
      if (!permissionsClosed) {
        pageSession.setPermissionRequestHandler(
          (_contents, _permission, done) => done(false),
        );
        permissionsClosed = true;
      }
      const view = new WebContentsView({
        webPreferences: {
          session: pageSession,
          contextIsolation: true,
          sandbox: true,
          nodeIntegration: false,
          webSecurity: true,
        },
      });
      return view as unknown as PageViewLike;
    },
    attach(view) {
      getWindow()?.contentView.addChildView(view as unknown as WebContentsView);
    },
    detach(view) {
      const window = getWindow();
      if (window !== null && !window.isDestroyed()) {
        window.contentView.removeChildView(view as unknown as WebContentsView);
      }
    },
    emitState(state) {
      const window = getWindow();
      if (window !== null && !window.isDestroyed()) {
        window.webContents.send(BROWSER_CHANNELS.state, state);
      }
    },
  };
}
