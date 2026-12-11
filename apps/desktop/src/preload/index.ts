import { contextBridge, ipcRenderer } from "electron";
import type {
  BrowserBounds,
  BrowserPick,
  BrowserState,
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
  browser: {
    open(url: string, bounds: BrowserBounds): Promise<BrowserState> {
      return ipcRenderer.invoke("browser:open", url, bounds);
    },
    navigate(url: string): Promise<BrowserState> {
      return ipcRenderer.invoke("browser:navigate", url);
    },
    back(): Promise<BrowserState> {
      return ipcRenderer.invoke("browser:back");
    },
    forward(): Promise<BrowserState> {
      return ipcRenderer.invoke("browser:forward");
    },
    reload(): Promise<BrowserState> {
      return ipcRenderer.invoke("browser:reload");
    },
    setBounds(bounds: BrowserBounds): void {
      void ipcRenderer.invoke("browser:set-bounds", bounds);
    },
    setVisible(visible: boolean): void {
      void ipcRenderer.invoke("browser:set-visible", visible);
    },
    pickElement(): Promise<BrowserPick | null> {
      return ipcRenderer.invoke("browser:pick");
    },
    cancelPick(): void {
      void ipcRenderer.invoke("browser:cancel-pick");
    },
    async close(): Promise<void> {
      await ipcRenderer.invoke("browser:close");
    },
    onState(listener: (state: BrowserState) => void): () => void {
      const wrapper = (
        _event: Electron.IpcRendererEvent,
        payload: BrowserState,
      ) => {
        listener(payload);
      };
      ipcRenderer.on("browser:state", wrapper);
      return () => {
        ipcRenderer.removeListener("browser:state", wrapper);
      };
    },
  },
  system: {
    setLocale(locale: NativeLocale): void {
      ipcRenderer.send("system:set-locale", locale);
    },
    consumeOpenFeature(): Promise<OpenFeatureTarget | null> {
      return ipcRenderer.invoke("system:consume-open-feature");
    },
    isFullscreen(): Promise<boolean> {
      return ipcRenderer.invoke("system:is-fullscreen");
    },
    onFullscreenChange(listener: (fullscreen: boolean) => void): () => void {
      const wrapper = (_event: Electron.IpcRendererEvent, payload: boolean) => {
        listener(payload);
      };
      ipcRenderer.on("system:fullscreen", wrapper);
      return () => {
        ipcRenderer.removeListener("system:fullscreen", wrapper);
      };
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
