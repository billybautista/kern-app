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
  /** Only in the desktop app: the web build has no embedded browser. */
  browser?: BrowserApi;
  system?: {
    setLocale(locale: NativeLocale): void;
    consumeOpenFeature(): Promise<OpenFeatureTarget | null>;
    /** Whether the window is in macOS full screen (no traffic lights). */
    isFullscreen(): Promise<boolean>;
    onFullscreenChange(listener: (fullscreen: boolean) => void): () => void;
    onOpenFeature(listener: (target: OpenFeatureTarget) => void): () => void;
  };
}

/** Rectangle in CSS pixels, relative to the window content. */
export interface BrowserBounds {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface BrowserState {
  open: boolean;
  url: string;
  title: string;
  loading: boolean;
  canGoBack: boolean;
  canGoForward: boolean;
  /** Set when the last load failed; cleared by the next navigation. */
  error: string | null;
}

/** What the element picker captured. */
export interface BrowserPick {
  selector: string;
  tag: string;
  text: string;
  html: string;
  styles: Record<string, string>;
  rect: BrowserBounds;
  pageUrl: string;
  /** PNG of the element as base64, or null when it could not be captured. */
  cropPngBase64: string | null;
}

export interface BrowserApi {
  open(url: string, bounds: BrowserBounds): Promise<BrowserState>;
  navigate(url: string): Promise<BrowserState>;
  back(): Promise<BrowserState>;
  forward(): Promise<BrowserState>;
  reload(): Promise<BrowserState>;
  setBounds(bounds: BrowserBounds): void;
  setVisible(visible: boolean): void;
  pickElement(): Promise<BrowserPick | null>;
  cancelPick(): void;
  close(): Promise<void>;
  onState(listener: (state: BrowserState) => void): () => void;
}
