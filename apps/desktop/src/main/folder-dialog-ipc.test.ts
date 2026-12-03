import { describe, expect, it, vi } from "vitest";
import {
  type FolderDialogInvokeEvent,
  type FolderDialogIpcRegistry,
  PICK_FOLDER_CHANNEL,
  registerFolderDialogIpc,
} from "./folder-dialog-ipc";
import { isAllowedRendererNavigation } from "./url-policy";

function createFakeIpc() {
  const handlers = new Map<
    string,
    (event: FolderDialogInvokeEvent) => Promise<string | null>
  >();
  const ipc: FolderDialogIpcRegistry = {
    handle(channel, listener) {
      handlers.set(channel, listener);
    },
    removeHandler(channel) {
      handlers.delete(channel);
    },
  };
  return { ipc, handlers };
}

function makeEvent(url: string | null): FolderDialogInvokeEvent {
  return {
    sender: {} as FolderDialogInvokeEvent["sender"],
    senderFrame: url === null ? null : { url },
  };
}

describe("folder-dialog-ipc", () => {
  const allowedFileRoot = "/app/renderer";
  const rendererDevUrl = "http://localhost:5173";

  it("opens a directory dialog and returns the selected folder path", async () => {
    const { ipc, handlers } = createFakeIpc();
    const fakeWindow = { id: 1 };
    const showOpenDialog = vi.fn(async () => ({
      canceled: false,
      filePaths: ["/Users/dev/project"],
    }));

    const unregister = registerFolderDialogIpc({
      ipc,
      showOpenDialog,
      getWindowFor: () => fakeWindow,
      isAllowed: (event) =>
        event.senderFrame !== null &&
        event.senderFrame !== undefined &&
        isAllowedRendererNavigation(event.senderFrame.url, {
          allowedFileRoot,
          rendererDevUrl,
        }),
    });

    const handler = handlers.get(PICK_FOLDER_CHANNEL);
    expect(handler).toBeDefined();

    const result = await handler?.(makeEvent("http://localhost:5173/"));
    expect(result).toBe("/Users/dev/project");
    expect(showOpenDialog).toHaveBeenCalledWith(fakeWindow, {
      properties: ["openDirectory", "createDirectory"],
    });

    unregister();
    expect(handlers.has(PICK_FOLDER_CHANNEL)).toBe(false);
  });

  it("returns null when the user cancels the dialog", async () => {
    const { ipc, handlers } = createFakeIpc();
    const showOpenDialog = vi.fn(async () => ({
      canceled: true,
      filePaths: [],
    }));

    registerFolderDialogIpc({
      ipc,
      showOpenDialog,
      getWindowFor: () => null,
      isAllowed: () => true,
    });

    const handler = handlers.get(PICK_FOLDER_CHANNEL);
    const result = await handler?.(makeEvent("http://localhost:5173/"));
    expect(result).toBeNull();
  });

  it("returns null without opening the dialog for a disallowed frame", async () => {
    const { ipc, handlers } = createFakeIpc();
    const showOpenDialog = vi.fn(async () => ({
      canceled: false,
      filePaths: ["/Users/dev/secret"],
    }));

    registerFolderDialogIpc({
      ipc,
      showOpenDialog,
      getWindowFor: () => null,
      isAllowed: (event) =>
        event.senderFrame !== null &&
        event.senderFrame !== undefined &&
        isAllowedRendererNavigation(event.senderFrame.url, {
          allowedFileRoot,
          rendererDevUrl,
        }),
    });

    const handler = handlers.get(PICK_FOLDER_CHANNEL);
    const resultCrossOrigin = await handler?.(
      makeEvent("https://evil.example/"),
    );
    const resultMissingFrame = await handler?.(makeEvent(null));

    expect(resultCrossOrigin).toBeNull();
    expect(resultMissingFrame).toBeNull();
    expect(showOpenDialog).not.toHaveBeenCalled();
  });
});
