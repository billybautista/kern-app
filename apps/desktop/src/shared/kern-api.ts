export interface KernVersions {
  electron: string;
  chrome: string;
  node: string;
  app: string;
}

export type KerndEndpoint = { url: string; token: string };

export type KerndStatusEvent =
  | { state: "starting" }
  | { state: "running"; version?: string; attached?: boolean }
  | { state: "incompatible"; runningVersion: string; expectedVersion: string }
  | { state: "restarting" }
  | { state: "failed" }
  | { state: "stopped" };

export interface OpenFeatureTarget {
  workspaceId: string;
  featureId: string;
}

export type NativeLocale = "es" | "en";

export type CliInstallStatus =
  | { state: "installed"; linkPath: string }
  | { state: "not_installed"; linkPath: string }
  | { state: "unavailable" }
  /** Something else already uses the name; it is never touched. */
  | {
      state: "taken";
      linkPath: string;
      by: "file" | "directory" | "symlink";
      target?: string;
    }
  /** The folder is not writable: the user runs the command. */
  | { state: "manual"; linkPath: string; command: string };

export interface KernApi {
  platform: string;
  versions: KernVersions;
  kernd: {
    getConnection(): Promise<KerndEndpoint | null>;
    onStatus(listener: (event: KerndStatusEvent) => void): () => void;
  };
  dialog: {
    pickFolder(): Promise<string | null>;
  };
  diagnostics?: {
    /** Shows an exported diagnostics file in Finder. */
    reveal(path: string): Promise<boolean>;
  };
  cli?: {
    getStatus(): Promise<CliInstallStatus>;
    install(): Promise<CliInstallStatus>;
  };
  system?: {
    setLocale(locale: NativeLocale): void;
    consumeOpenFeature(): Promise<OpenFeatureTarget | null>;
    onOpenFeature(listener: (target: OpenFeatureTarget) => void): () => void;
  };
}
