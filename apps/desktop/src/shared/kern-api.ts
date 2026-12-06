export interface KernVersions {
  electron: string;
  chrome: string;
  node: string;
  app: string;
}

export type KerndEndpoint = { url: string; token: string };

export type KerndStatusEvent =
  | { state: "starting" }
  | { state: "running"; version?: string }
  | { state: "restarting" }
  | { state: "failed" }
  | { state: "stopped" };

export interface OpenFeatureTarget {
  workspaceId: string;
  featureId: string;
}

export type NativeLocale = "es" | "en";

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
  system?: {
    setLocale(locale: NativeLocale): void;
    consumeOpenFeature(): Promise<OpenFeatureTarget | null>;
    onOpenFeature(listener: (target: OpenFeatureTarget) => void): () => void;
  };
}
