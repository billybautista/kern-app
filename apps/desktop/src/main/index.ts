import { join } from "node:path";
import { app, BrowserWindow, Menu, shell, type WebContents } from "electron";
import { buildAppMenu } from "./app-menu";
import {
  loadWindowBounds,
  MIN_HEIGHT,
  MIN_WIDTH,
  saveWindowBounds,
} from "./window-bounds";

const BACKGROUND_COLOR = "#0f1115";

let mainWindow: BrowserWindow | null = null;

const gotSingleInstanceLock = app.requestSingleInstanceLock();
if (!gotSingleInstanceLock) {
  app.quit();
} else {
  app.on("second-instance", () => {
    if (mainWindow === null) {
      return;
    }
    if (mainWindow.isMinimized()) {
      mainWindow.restore();
    }
    mainWindow.focus();
  });
}

function parseUrl(value: string): URL | null {
  try {
    return new URL(value);
  } catch {
    return null;
  }
}

function isAllowedRendererUrl(url: string): boolean {
  const candidate = parseUrl(url);
  if (candidate === null) {
    return false;
  }

  if (candidate.protocol === "file:") {
    return true;
  }

  // userinfo can rewrite host parsing (e.g. http://127.0.0.1:5173@evil.com)
  if (candidate.username !== "" || candidate.password !== "") {
    return false;
  }

  const rendererUrl = process.env.ELECTRON_RENDERER_URL;
  if (rendererUrl === undefined || rendererUrl.length === 0) {
    return false;
  }

  const allowed = parseUrl(rendererUrl);
  if (allowed === null) {
    return false;
  }

  return candidate.origin === allowed.origin;
}

function attachNavigationGuards(contents: WebContents): void {
  contents.setWindowOpenHandler(({ url }) => {
    void shell.openExternal(url);
    return { action: "deny" };
  });

  contents.on("will-navigate", (event, url) => {
    if (!isAllowedRendererUrl(url)) {
      event.preventDefault();
      void shell.openExternal(url);
    }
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
      ? { titleBarStyle: "hiddenInset" as const }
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

  window.on("resize", persistBounds);
  window.on("move", persistBounds);
  window.on("close", persistBounds);

  window.on("ready-to-show", () => {
    window.show();
  });

  attachNavigationGuards(window.webContents);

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

app.whenReady().then(() => {
  Menu.setApplicationMenu(buildAppMenu());
  mainWindow = createMainWindow();

  app.on("activate", () => {
    if (BrowserWindow.getAllWindows().length === 0) {
      mainWindow = createMainWindow();
    } else if (mainWindow !== null) {
      mainWindow.focus();
    }
  });
});

app.on("window-all-closed", () => {
  if (process.platform !== "darwin") {
    app.quit();
  }
});
