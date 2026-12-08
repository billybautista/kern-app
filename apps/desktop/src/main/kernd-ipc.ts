import { type BrowserWindow, type IpcMainInvokeEvent, ipcMain } from "electron";
import type { KerndEndpoint, KerndStatusEvent } from "../shared/kern-api";
import type { KerndSupervisor, KerndSupervisorState } from "./kernd-supervisor";
import { isAllowedRendererNavigation } from "./url-policy";

export interface KerndIpcOptions {
  supervisor: KerndSupervisor;
  getWindows: () => BrowserWindow[];
  allowedFileRoot: string;
  rendererDevUrl: string | null;
}

function toStatusEvent(state: KerndSupervisorState): KerndStatusEvent {
  switch (state.state) {
    case "starting":
      return { state: "starting" };
    case "running":
      return state.attached === true
        ? { state: "running", version: state.version, attached: true }
        : { state: "running", version: state.version };
    case "incompatible":
      return {
        state: "incompatible",
        runningVersion: state.runningVersion,
        expectedVersion: state.expectedVersion,
      };
    case "restarting":
      return { state: "restarting" };
    case "failed":
      return { state: "failed" };
    case "stopped":
      return { state: "stopped" };
  }
}

function isAllowedInvoker(
  event: IpcMainInvokeEvent,
  options: KerndIpcOptions,
): boolean {
  const frame = event.senderFrame;
  if (frame === null || frame === undefined) {
    return false;
  }
  return isAllowedRendererNavigation(frame.url, {
    allowedFileRoot: options.allowedFileRoot,
    rendererDevUrl: options.rendererDevUrl,
  });
}

export function registerKerndIpc(options: KerndIpcOptions): () => void {
  const broadcast = (event: KerndStatusEvent): void => {
    for (const win of options.getWindows()) {
      if (!win.isDestroyed()) {
        win.webContents.send("kernd:status", event);
      }
    }
  };

  broadcast(toStatusEvent(options.supervisor.getState()));

  const offState = options.supervisor.onState((state) => {
    broadcast(toStatusEvent(state));
  });

  ipcMain.handle(
    "kernd:get-connection",
    (event: IpcMainInvokeEvent): KerndEndpoint | null => {
      if (!isAllowedInvoker(event, options)) {
        return null;
      }
      return options.supervisor.getConnection();
    },
  );

  return () => {
    offState();
    ipcMain.removeHandler("kernd:get-connection");
  };
}
