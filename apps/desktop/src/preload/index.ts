import { contextBridge, ipcRenderer } from "electron";
import type {
  CliInstallStatus,
  KernApi,
  KerndEndpoint,
  KerndStatusEvent,
  NativeLocale,
  OpenFeatureTarget,
} from "../shared/kern-api";

const kernApi: KernApi = {
  platform: process.platform,
  versions: {
    electron: process.versions.electron ?? "",
    chrome: process.versions.chrome ?? "",
    node: process.versions.node ?? "",
    app: __KERN_APP_VERSION__,
  },
  kernd: {
    getConnection(): Promise<KerndEndpoint | null> {
      return ipcRenderer.invoke("kernd:get-connection");
    },
    onStatus(listener: (event: KerndStatusEvent) => void): () => void {
      const wrapper = (
        _event: Electron.IpcRendererEvent,
        payload: KerndStatusEvent,
      ) => {
        listener(payload);
      };
      ipcRenderer.on("kernd:status", wrapper);
      return () => {
        ipcRenderer.removeListener("kernd:status", wrapper);
      };
    },
  },
  dialog: {
    pickFolder(): Promise<string | null> {
      return ipcRenderer.invoke("dialog:pick-folder");
    },
  },
  diagnostics: {
    reveal(path: string): Promise<boolean> {
      return ipcRenderer.invoke("diagnostics:reveal", path);
    },
  },
  cli: {
    getStatus(): Promise<CliInstallStatus> {
      return ipcRenderer.invoke("cli:status");
    },
    install(): Promise<CliInstallStatus> {
      return ipcRenderer.invoke("cli:install");
    },
  },
  system: {
    setLocale(locale: NativeLocale): void {
      ipcRenderer.send("system:set-locale", locale);
    },
    consumeOpenFeature(): Promise<OpenFeatureTarget | null> {
      return ipcRenderer.invoke("system:consume-open-feature");
    },
    onOpenFeature(listener: (target: OpenFeatureTarget) => void): () => void {
      const wrapper = (
        _event: Electron.IpcRendererEvent,
        payload: OpenFeatureTarget,
      ) => {
        listener(payload);
      };
      ipcRenderer.on("system:open-feature", wrapper);
      return () => {
        ipcRenderer.removeListener("system:open-feature", wrapper);
      };
    },
  },
};

contextBridge.exposeInMainWorld("kern", kernApi);
