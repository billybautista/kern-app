import { existsSync } from "node:fs";
import {
  type BrowserWindow,
  dialog,
  Menu,
  Notification,
  nativeImage,
  Tray,
} from "electron";
import WebSocket from "ws";
import type { KerndSupervisor } from "./kernd-supervisor";
import { bindSystemPresence } from "./system-bridge";
import type { SystemLocale } from "./system-copy";
import { systemCopy } from "./system-copy";
import { askCloseChoice } from "./system-dialog";
import type { ActivitySnapshot, OpenFeatureTarget } from "./system-presence";
import { SystemPresence } from "./system-presence";

export interface DesktopPresence {
  presence: SystemPresence;
  close(): Promise<void>;
  setLocale(locale: SystemLocale): void;
}

export function attachDesktopPresence(options: {
  supervisor: KerndSupervisor;
  getWindow(): BrowserWindow | null;
  showWindow(): BrowserWindow;
  iconPath: string;
}): DesktopPresence {
  let copy = systemCopy("es");
  let tray: Tray | null = null;
  let lastSnapshot: ActivitySnapshot | null = null;
  let bridge: ReturnType<typeof bindSystemPresence> | null = null;

  const presence = new SystemPresence(
    {
      queryActivity: () => bridge?.activity() ?? Promise.resolve(lastSnapshot),
      notify(notice) {
        if (!Notification.isSupported()) {
          return;
        }
        const notification = new Notification({
          title: notice.title,
          body: notice.body,
        });
        notification.on("click", () => {
          presence.openFeature(notice.target);
        });
        notification.show();
      },
      setTray(snapshot, openFeature) {
        lastSnapshot = snapshot;
        renderTray(snapshot, openFeature);
      },
      confirmClose: () => {
        const dialogOptions = {
          type: "question" as const,
          message: copy.closeMessage,
          buttons: [copy.background, copy.quit, copy.cancel],
          defaultId: 2,
          cancelId: 2,
          noLink: true,
        };
        return askCloseChoice(options.getWindow(), (parent) =>
          parent === null
            ? dialog.showMessageBox(dialogOptions)
            : dialog.showMessageBox(parent, dialogOptions),
        );
      },
      focusFeature(target) {
        deliver(target);
      },
    },
    "es",
  );

  function renderTray(
    snapshot: ActivitySnapshot,
    openFeature: (target: OpenFeatureTarget) => void,
  ): void {
    if (tray === null) {
      const image = existsSync(options.iconPath)
        ? nativeImage.createFromPath(options.iconPath)
        : nativeImage.createEmpty();
      tray = new Tray(image.isEmpty() ? nativeImage.createEmpty() : image);
    }
    const item = (feature: ActivitySnapshot["runningFeatures"][number]) => ({
      label: feature.title,
      click: () => {
        openFeature({
          workspaceId: feature.workspaceId,
          featureId: feature.id,
        });
      },
    });
    tray.setContextMenu(
      Menu.buildFromTemplate([
        { label: copy.trayRunning, enabled: false },
        ...(snapshot.runningFeatures.length > 0
          ? snapshot.runningFeatures.map(item)
          : [{ label: copy.trayIdle, enabled: false }]),
        { type: "separator" },
        { label: copy.trayPending, enabled: false },
        ...snapshot.pendingFeatures.map(item),
      ]),
    );
  }

  function deliver(target: OpenFeatureTarget): void {
    const window = options.showWindow();
    if (window.isMinimized()) {
      window.restore();
    }
    window.show();
    window.focus();
    const send = (): void => {
      if (!window.isDestroyed()) {
        window.webContents.send("system:open-feature", target);
      }
    };
    if (window.webContents.isLoading()) {
      window.webContents.once("did-finish-load", send);
    } else {
      send();
    }
  }

  bridge = bindSystemPresence(
    presence,
    () => options.supervisor.getConnection(),
    WebSocket as unknown as typeof globalThis.WebSocket,
  );
  options.supervisor.onState((state) => {
    if (state.state === "running") {
      bridge.start();
      void presence.refresh();
    }
  });

  return {
    presence,
    close: () => bridge.close(),
    setLocale(locale: SystemLocale) {
      copy = systemCopy(locale);
      presence.setLocale(locale);
      if (lastSnapshot !== null) {
        renderTray(lastSnapshot, (target) => presence.openFeature(target));
      }
    },
  };
}
