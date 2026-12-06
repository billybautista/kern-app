import { existsSync, mkdirSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { MacUpdater } from "electron-updater";

export type UpdatePhase =
  | { phase: "disabled" }
  | { phase: "idle" }
  | { phase: "checking" }
  | { phase: "downloading"; version: string }
  | { phase: "downloaded"; version: string }
  | { phase: "error"; message: string };

/**
 * Test-only feed. Production never reads a feed URL from the environment;
 * packaged release builds use the GitHub provider baked into app-update.yml.
 */
export type TestFeed =
  | { provider: "generic"; url: string }
  | {
      provider: "github";
      owner: string;
      repo: string;
      protocol: "http" | "https";
      host: string;
    };

export type DesktopUpdater = {
  readonly enabled: boolean;
  /** electron-updater is configured not to install when the user quits. */
  readonly installsOnQuit: false;
  check: () => Promise<void>;
  install: () => void;
  pendingVersion: () => string | null;
  remoteVersion: () => string | null;
  getPhase: () => UpdatePhase;
  onStatus: (listener: () => void) => () => void;
  /** Closes the macOS loopback proxy. Do not call this before install(). */
  close: () => void;
};

export function channelForVersion(version: string): {
  channel: "latest" | "beta";
  allowPrerelease: boolean;
} {
  if (
    /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)-beta\.(0|[1-9]\d*)$/.test(
      version,
    )
  ) {
    return { channel: "beta", allowPrerelease: true };
  }
  return { channel: "latest", allowPrerelease: false };
}

export function shouldEnableDesktopUpdater(input: {
  platform: NodeJS.Platform;
  isPackaged: boolean;
  resourcesPath: string;
}): boolean {
  return (
    input.platform === "darwin" &&
    input.isPackaged &&
    existsSync(join(input.resourcesPath, "app-update.yml"))
  );
}

function disabledUpdater(): DesktopUpdater {
  const phase: UpdatePhase = { phase: "disabled" };
  return {
    enabled: false,
    installsOnQuit: false,
    check: () => Promise.resolve(),
    install: () => {
      throw new Error("No verified update is ready to install");
    },
    pendingVersion: () => null,
    remoteVersion: () => null,
    getPhase: () => phase,
    onStatus: () => () => {},
    close: () => {},
  };
}

export function createDesktopUpdater(options: {
  version: string;
  platform: NodeJS.Platform;
  isPackaged: boolean;
  resourcesPath: string;
  userDataPath: string;
  cachePath: string;
  testFeed?: TestFeed;
  autoDownload?: boolean;
}): DesktopUpdater {
  const enabled =
    options.testFeed !== undefined ||
    shouldEnableDesktopUpdater({
      platform: options.platform,
      isPackaged: options.isPackaged,
      resourcesPath: options.resourcesPath,
    });
  if (!enabled) {
    return disabledUpdater();
  }

  mkdirSync(options.userDataPath, { recursive: true });
  mkdirSync(options.cachePath, { recursive: true });

  // A custom adapter makes electron-updater skip its Electron HTTP client.
  // Production keeps that client. Tests pass an adapter so downloads stay in
  // the temp cache, then install the real client before the feed is set.
  const updater =
    options.testFeed === undefined
      ? new MacUpdater()
      : new MacUpdater(undefined, {
          version: options.version,
          name: "Kern",
          isPackaged: true,
          appUpdateConfigPath: join(options.resourcesPath, "app-update.yml"),
          userDataPath: options.userDataPath,
          baseCachePath: options.cachePath,
          whenReady: () => Promise.resolve(),
          relaunch: () => {},
          quit: () => {},
          onQuit: () => {},
        });
  if (options.testFeed !== undefined) {
    const withExecutor = updater as MacUpdater & {
      httpExecutor: object | null;
    };
    const requireFromUpdater = createRequire(
      require.resolve("electron-updater"),
    );
    const { ElectronHttpExecutor } = requireFromUpdater(
      "./ElectronHttpExecutor",
    ) as {
      ElectronHttpExecutor: new (onLogin: () => void) => object;
    };
    withExecutor.httpExecutor = new ElectronHttpExecutor(() => {});
    updater.setFeedURL(options.testFeed);
  }
  const channel = channelForVersion(options.version);
  updater.autoDownload = options.autoDownload ?? true;
  updater.autoInstallOnAppQuit = false;
  updater.logger = null;
  if (options.testFeed !== undefined) {
    updater.disableDifferentialDownload = true;
  }
  // The channel setter turns allowDowngrade on. Force it off afterwards so a
  // beta install cannot move to an older build.
  updater.channel = channel.channel;
  updater.allowPrerelease = channel.allowPrerelease;
  updater.allowDowngrade = false;

  let phase: UpdatePhase = { phase: "idle" };
  let remoteVersion: string | null = null;
  let downloadedVersion: string | null = null;
  let installStarted = false;
  const listeners = new Set<() => void>();

  const setPhase = (next: UpdatePhase): void => {
    phase = next;
    for (const listener of listeners) {
      listener();
    }
  };

  const remember = (info: { version: string }): void => {
    remoteVersion = info.version;
  };

  updater.on("error", (error: Error) => {
    if (downloadedVersion !== null) {
      return;
    }
    setPhase({ phase: "error", message: error.message });
  });
  updater.on("update-available", (info) => {
    remember(info);
    if (updater.autoDownload && downloadedVersion === null) {
      setPhase({ phase: "downloading", version: info.version });
    }
  });
  updater.on("update-not-available", (info) => {
    remember(info);
    if (downloadedVersion === null) {
      setPhase({ phase: "idle" });
    }
  });
  updater.on("update-downloaded", (info) => {
    remember(info);
    downloadedVersion = info.version;
    setPhase({ phase: "downloaded", version: info.version });
  });

  return {
    enabled: true,
    installsOnQuit: false,
    async check() {
      setPhase({ phase: "checking" });
      try {
        // checkForUpdates resolves when the metadata is known. The zip download
        // is a second promise, and a bad checksum rejects that one.
        const result = await updater.checkForUpdates();
        if (result?.downloadPromise) {
          await result.downloadPromise;
        }
      } catch (error) {
        if (downloadedVersion === null && phase.phase !== "error") {
          const message =
            error instanceof Error ? error.message : "update check failed";
          setPhase({ phase: "error", message });
        }
      }
      if (downloadedVersion !== null) {
        setPhase({ phase: "downloaded", version: downloadedVersion });
      } else if (phase.phase === "checking" || phase.phase === "downloading") {
        setPhase({ phase: "idle" });
      }
    },
    install() {
      if (downloadedVersion === null || installStarted) {
        throw new Error("No verified update is ready to install");
      }
      installStarted = true;
      updater.quitAndInstall();
    },
    pendingVersion: () => downloadedVersion,
    remoteVersion: () => remoteVersion,
    getPhase: () => phase,
    onStatus(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    close() {
      const proxy = updater as unknown as {
        server?: { close: (callback?: () => void) => void } | null;
      };
      proxy.server?.close();
    },
  };
}
