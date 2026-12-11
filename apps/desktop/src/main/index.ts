import { join, resolve } from "node:path";
import {
  app,
  BrowserWindow,
  dialog,
  ipcMain,
  Menu,
  shell,
  type WebContents,
} from "electron";
import { buildAppMenu } from "./app-menu";
import { createElectronBrowserDeps } from "./browser-electron";
import { registerBrowserIpc } from "./browser-ipc";
import { BrowserViewManager } from "./browser-view";
import { DEFAULT_CLI_LINK_DIR, registerCliIpc } from "./cli-installer";
import { createDesktopUpdater } from "./desktop-updater";
import { registerDiagnosticsIpc } from "./diagnostics-reveal";
import { registerFolderDialogIpc } from "./folder-dialog-ipc";
import {
  resolveKernBinaryPath,
  resolveKerndBinaryPath,
} from "./kernd-binary-path";
import { registerKerndIpc } from "./kernd-ipc";
import { createKerndShutdown, handleBeforeQuit } from "./kernd-shutdown";
import { KerndSupervisor } from "./kernd-supervisor";
import { hideIfAlive } from "./system-dialog";
import { attachDesktopPresence } from "./system-host";
import type { SystemPresence } from "./system-presence";
import { queryFeatureActivity } from "./update-activity";
import { showNativeUpdateDialog } from "./update-dialog";
import { createUpdateInstallFlow } from "./update-install";
import {
  isAllowedExternalUrl,
  isAllowedRendererNavigation,
} from "./url-policy";
import { resolveUserDataPath } from "./user-data-path";
import {
  loadWindowBounds,
  MIN_HEIGHT,
  MIN_WIDTH,
  saveWindowBounds,
} from "./window-bounds";

const BACKGROUND_COLOR = "#0f1115";

/** Same tree as loadFile(join(__dirname, '../renderer/index.html')). */
const allowedFileRoot = resolve(join(__dirname, "../renderer"));

let mainWindow: BrowserWindow | null = null;
let kerndSupervisor: KerndSupervisor | null = null;
let unregisterKerndIpc: (() => void) | null = null;
let unregisterFolderDialogIpc: (() => void) | null = null;
let unregisterDiagnosticsIpc: (() => void) | null = null;
let unregisterCliIpc: (() => void) | null = null;
let unregisterBrowserIpc: (() => void) | null = null;
let browserManager: BrowserViewManager | null = null;
let isQuitting = false;
let systemPresence: SystemPresence | null = null;
let onWindowClose: (
  event: { preventDefault(): void },
  window: BrowserWindow,
) => void = () => {};

const kerndShutdown = createKerndShutdown({
  stop: async () => {
    const supervisor = kerndSupervisor;
    if (supervisor !== null && supervisor.getState().state !== "stopped") {
      await supervisor.stop();
    }
    unregisterFolderDialogIpc?.();
    unregisterFolderDialogIpc = null;
    unregisterDiagnosticsIpc?.();
    unregisterDiagnosticsIpc = null;
    unregisterCliIpc?.();
    unregisterCliIpc = null;
    browserManager?.close();
    browserManager = null;
    unregisterBrowserIpc?.();
    unregisterBrowserIpc = null;
    unregisterKerndIpc?.();
    unregisterKerndIpc = null;
    kerndSupervisor = null;
    isQuitting = true;
  },
});

function openExternalIfAllowed(url: string): void {
  if (!isAllowedExternalUrl(url)) {
    let protocol = "invalid";
    try {
      protocol = new URL(url).protocol;
    } catch {
      // keep "invalid"
    }
    console.warn(
      `Rejected shell.openExternal for protocol ${protocol}: ${url}`,
    );
    return;
  }
  void shell.openExternal(url);
}

function attachNavigationGuards(contents: WebContents): void {
  contents.setWindowOpenHandler(({ url }) => {
    openExternalIfAllowed(url);
    return { action: "deny" };
  });

  const guardNavigation = (
    event: { preventDefault(): void },
    url: string,
  ): void => {
    const allowed = isAllowedRendererNavigation(url, {
      allowedFileRoot,
      rendererDevUrl: process.env.ELECTRON_RENDERER_URL ?? null,
    });
    if (allowed) {
      return;
    }
    event.preventDefault();
    openExternalIfAllowed(url);
  };

  contents.on("will-navigate", (event, url) => {
    guardNavigation(event, url);
  });

  contents.on("will-redirect", (event, url) => {
    guardNavigation(event, url);
  });

  contents.on("will-frame-navigate", (event) => {
    guardNavigation(event, event.url);
  });
}

function createMainWindow(): BrowserWindow {
  const userDataPath = app.getPath("userData");
  const bounds = loadWindowBounds(userDataPath);

  const window = new BrowserWindow({
    x: bounds.x,
    y: bounds.y,
    width: bounds.width,
    height: bounds.height,
    minWidth: MIN_WIDTH,
    minHeight: MIN_HEIGHT,
    backgroundColor: BACKGROUND_COLOR,
    show: false,
    ...(process.platform === "darwin"
      ? {
          titleBarStyle: "hiddenInset" as const,
          // First light 22px from the left edge, and the three centred on the
          // middle of the 44px bar of the sidebar, where its toggle and name sit.
          trafficLightPosition: { x: 16, y: 15 },
        }
      : {}),
    webPreferences: {
      preload: join(__dirname, "../preload/index.js"),
      contextIsolation: true,
      sandbox: true,
      nodeIntegration: false,
      webSecurity: true,
    },
  });

  const persistBounds = (): void => {
    if (window.isDestroyed()) {
      return;
    }
    saveWindowBounds(userDataPath, window.getBounds());
  };

  window.on("enter-full-screen", () =>
    window.webContents.send("system:fullscreen", true),
  );
  window.on("leave-full-screen", () =>
    window.webContents.send("system:fullscreen", false),
  );
  window.on("resize", persistBounds);
  window.on("move", persistBounds);
  window.on("close", (event) => {
    persistBounds();
    onWindowClose(event, window);
  });

  window.on("ready-to-show", () => {
    window.show();
  });

  attachNavigationGuards(window.webContents);
  // A reload of the app leaves no page behind a view the renderer lost track of.
  window.webContents.on(
    "did-start-navigation",
    (_event, _url, isInPlace, isMainFrame) => {
      if (isMainFrame && !isInPlace) {
        browserManager?.close();
      }
    },
  );

  if (
    process.env.ELECTRON_RENDERER_URL !== undefined &&
    process.env.ELECTRON_RENDERER_URL.length > 0
  ) {
    void window.loadURL(process.env.ELECTRON_RENDERER_URL);
  } else {
    void window.loadFile(join(__dirname, "../renderer/index.html"));
  }

  return window;
}

/** Focus alone does not bring back a window hidden in the background. */
function revealWindow(window: BrowserWindow): void {
  if (window.isMinimized()) {
    window.restore();
  }
  window.show();
  window.focus();
}

app.setPath("userData", resolveUserDataPath(app.getPath("appData")));

const gotSingleInstanceLock = app.requestSingleInstanceLock();
if (!gotSingleInstanceLock) {
  app.quit();
} else {
  app.on("second-instance", () => {
    if (mainWindow === null) {
      return;
    }
    if (mainWindow.isDestroyed()) {
      mainWindow = createMainWindow();
    } else {
      revealWindow(mainWindow);
    }
  });

  app.whenReady().then(() => {
    const binaryLocation = {
      isPackaged: app.isPackaged,
      resourcesPath: process.resourcesPath,
      appPath: app.getAppPath(),
      cargoTargetDir: process.env.CARGO_TARGET_DIR ?? null,
    };
    const binaryPath = resolveKerndBinaryPath(binaryLocation);
    const dataDir = app.getPath("userData");
    kerndSupervisor = new KerndSupervisor({
      binaryPath,
      dataDir,
      args: ["--data-dir", dataDir, "--exit-when-idle"],
      logger: {
        info: (msg) => console.log(msg),
        warn: (msg) => console.warn(msg),
        error: (msg) => console.error(msg),
      },
    });
    const rendererDevUrl = process.env.ELECTRON_RENDERER_URL ?? null;
    unregisterKerndIpc = registerKerndIpc({
      supervisor: kerndSupervisor,
      getWindows: () => BrowserWindow.getAllWindows(),
      allowedFileRoot,
      rendererDevUrl,
    });
    const isAllowedInvoker = (event: {
      senderFrame: { url: string } | null | undefined;
    }): boolean => {
      const frame = event.senderFrame;
      return (
        frame !== null &&
        frame !== undefined &&
        isAllowedRendererNavigation(frame.url, {
          allowedFileRoot,
          rendererDevUrl,
        })
      );
    };
    unregisterDiagnosticsIpc = registerDiagnosticsIpc({
      ipc: ipcMain,
      dataDir: () => dataDir,
      showItemInFolder: (path) => shell.showItemInFolder(path),
      isAllowed: isAllowedInvoker,
    });
    unregisterCliIpc = registerCliIpc({
      ipc: ipcMain,
      linkDir: process.env.KERN_CLI_LINK_DIR ?? DEFAULT_CLI_LINK_DIR,
      bundledBinary: resolveKernBinaryPath(binaryLocation),
      isAllowed: isAllowedInvoker,
    });
    browserManager = new BrowserViewManager(
      createElectronBrowserDeps(() => mainWindow),
    );
    unregisterBrowserIpc = registerBrowserIpc({
      ipc: ipcMain,
      manager: browserManager,
      isAllowed: isAllowedInvoker,
    });
    unregisterFolderDialogIpc = registerFolderDialogIpc({
      ipc: ipcMain,
      showOpenDialog: (win, dialogOptions) =>
        win !== null
          ? dialog.showOpenDialog(win, dialogOptions)
          : dialog.showOpenDialog(dialogOptions),
      getWindowFor: (event) => BrowserWindow.fromWebContents(event.sender),
      isAllowed: (event) => {
        const frame = event.senderFrame;
        if (frame === null || frame === undefined) {
          return false;
        }
        return isAllowedRendererNavigation(frame.url, {
          allowedFileRoot,
          rendererDevUrl,
        });
      },
    });
    kerndSupervisor.start();
    const desktopPresence = attachDesktopPresence({
      supervisor: kerndSupervisor,
      getWindow: () => mainWindow,
      showWindow: () => {
        if (mainWindow === null || mainWindow.isDestroyed()) {
          mainWindow = createMainWindow();
        }
        return mainWindow;
      },
      iconPath: join(app.getAppPath(), "build/icon.png"),
    });
    systemPresence = desktopPresence.presence;
    ipcMain.handle(
      "system:is-fullscreen",
      (event) =>
        BrowserWindow.fromWebContents(event.sender)?.isFullScreen() ?? false,
    );
    ipcMain.on("system:set-locale", (_event, locale: unknown) => {
      if (locale === "es" || locale === "en") {
        desktopPresence.setLocale(locale);
      }
    });
    ipcMain.handle("system:consume-open-feature", () =>
      desktopPresence.presence.consumeOpenFeature(),
    );
    onWindowClose = (event, window) => {
      if (isQuitting || systemPresence === null) {
        return;
      }
      event.preventDefault();
      void systemPresence.requestClose("window").then((action) => {
        if (action === "close") {
          window.destroy();
        } else if (action === "hide") {
          hideIfAlive(window);
        } else if (action === "quit") {
          isQuitting = true;
          void kerndShutdown.shutdownOnce().then(() => {
            app.quit();
          });
        }
      });
    };

    const userDataPath = app.getPath("userData");
    const desktopUpdater = createDesktopUpdater({
      version: app.getVersion(),
      platform: process.platform,
      isPackaged: app.isPackaged,
      resourcesPath: process.resourcesPath,
      userDataPath,
      cachePath: join(userDataPath, "updater-cache"),
    });
    const updates = createUpdateInstallFlow({
      updater: desktopUpdater,
      queryActivity: () =>
        queryFeatureActivity({
          endpoint: kerndSupervisor?.getConnection() ?? null,
        }),
      showDialog: (kind, version) =>
        showNativeUpdateDialog(mainWindow, kind, version),
      shutdownOnce: () => kerndShutdown.shutdownOnce(),
    });
    const renderMenu = (): void => {
      Menu.setApplicationMenu(
        buildAppMenu(
          desktopUpdater.enabled
            ? {
                updatesEnabled: true,
                pendingVersion: desktopUpdater.pendingVersion(),
                onCheckForUpdates: () => {
                  void updates.checkFromMenu();
                },
                onInstallPending: () => {
                  void updates.offerInstall();
                },
              }
            : undefined,
        ),
      );
    };
    desktopUpdater.onStatus(renderMenu);
    renderMenu();

    mainWindow = createMainWindow();
    void updates.start();

    app.on("activate", () => {
      if (mainWindow === null || mainWindow.isDestroyed()) {
        mainWindow = createMainWindow();
      } else {
        revealWindow(mainWindow);
      }
    });
  });

  app.on("window-all-closed", () => {
    if (process.platform !== "darwin") {
      app.quit();
    }
  });

  app.on("before-quit", (event) => {
    if (isQuitting || kerndShutdown.isComplete()) {
      return;
    }
    if (systemPresence === null) {
      const supervisor = kerndSupervisor;
      handleBeforeQuit(event, {
        shutdownComplete: kerndShutdown.isComplete(),
        supervisorRunning:
          supervisor !== null && supervisor.getState().state !== "stopped",
        shutdownOnce: () => kerndShutdown.shutdownOnce(),
        quit: () => {
          app.quit();
        },
      });
      return;
    }
    event.preventDefault();
    void systemPresence
      .requestClose("quit")
      .then((action) => {
        if (action === "quit") {
          isQuitting = true;
          void kerndShutdown.shutdownOnce().then(() => {
            app.quit();
          });
        } else if (action === "hide") {
          hideIfAlive(mainWindow);
        }
      })
      .catch(() => {
        isQuitting = true;
        void kerndShutdown.shutdownOnce().then(() => {
          app.quit();
        });
      });
  });
}
