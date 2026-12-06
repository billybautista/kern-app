export function createKerndShutdown(options: { stop: () => Promise<void> }): {
  shutdownOnce: () => Promise<void>;
  isComplete: () => boolean;
} {
  let pending: Promise<void> | null = null;
  let complete = false;
  return {
    isComplete: () => complete,
    shutdownOnce: () => {
      if (pending === null) {
        pending = options.stop().then(
          () => {
            complete = true;
          },
          (error: unknown) => {
            pending = null;
            throw error;
          },
        );
      }
      return pending;
    },
  };
}

/**
 * Normal quit stops kernd and does not install an update. The update path
 * calls the same shutdownOnce and waits for it before quitAndInstall.
 */
export function handleBeforeQuit(
  event: { preventDefault: () => void },
  state: {
    shutdownComplete: boolean;
    supervisorRunning: boolean;
    shutdownOnce: () => Promise<void>;
    quit: () => void;
  },
): void {
  if (state.shutdownComplete || !state.supervisorRunning) {
    return;
  }
  event.preventDefault();
  void state.shutdownOnce().then(() => {
    state.quit();
  });
}
