import { createRequire } from "node:module";
import type {
  BrowserWindow,
  IpcMainInvokeEvent,
  OpenDialogOptions,
  OpenDialogReturnValue,
} from "electron";

export const PICK_FOLDER_CHANNEL = "dialog:pick-folder";

export interface FolderDialogInvokeEvent {
  sender: IpcMainInvokeEvent["sender"];
  senderFrame: { url: string } | null | undefined;
}

export interface FolderDialogIpcRegistry {
  handle(
    channel: string,
    listener: (event: FolderDialogInvokeEvent) => Promise<string | null>,
  ): void;
  removeHandler(channel: string): void;
}

export interface FolderDialogIpcOptions<TWindow = BrowserWindow> {
  showOpenDialog: (
    window: TWindow | null,
    options: OpenDialogOptions,
  ) => Promise<OpenDialogReturnValue>;
  getWindowFor: (event: FolderDialogInvokeEvent) => TWindow | null;
  isAllowed: (event: FolderDialogInvokeEvent) => boolean;
  ipc?: FolderDialogIpcRegistry | undefined;
}

function resolveDefaultIpcMain(): FolderDialogIpcRegistry {
  const req = createRequire(import.meta.url);
  const electron = req("electron") as { ipcMain: FolderDialogIpcRegistry };
  return electron.ipcMain;
}

export function createPickFolderHandler<TWindow = BrowserWindow>(
  options: Omit<FolderDialogIpcOptions<TWindow>, "ipc">,
): (event: FolderDialogInvokeEvent) => Promise<string | null> {
  return async (event: FolderDialogInvokeEvent): Promise<string | null> => {
    if (!options.isAllowed(event)) {
      return null;
    }

    const parentWindow = options.getWindowFor(event);
    const result = await options.showOpenDialog(parentWindow, {
      properties: ["openDirectory", "createDirectory"],
    });

    if (result.canceled) {
      return null;
    }

    const firstPath = result.filePaths[0];
    return typeof firstPath === "string" && firstPath.length > 0
      ? firstPath
      : null;
  };
}

export function registerFolderDialogIpc<TWindow = BrowserWindow>(
  options: FolderDialogIpcOptions<TWindow>,
): () => void {
  const ipc = options.ipc ?? resolveDefaultIpcMain();
  const handler = createPickFolderHandler(options);

  ipc.handle(PICK_FOLDER_CHANNEL, handler);

  return () => {
    ipc.removeHandler(PICK_FOLDER_CHANNEL);
  };
}
