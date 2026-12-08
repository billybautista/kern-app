export interface InvokeEventLike {
  senderFrame: { url: string } | null | undefined;
}

/** The part of `ipcMain` these handlers use, so tests can pass a fake. */
export interface IpcRegistryLike {
  handle(
    channel: string,
    listener: (event: InvokeEventLike, ...args: unknown[]) => unknown,
  ): void;
  removeHandler(channel: string): void;
}
