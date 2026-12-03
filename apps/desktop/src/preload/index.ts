import { contextBridge, ipcRenderer } from "electron";
import type {
  KernApi,
  KerndEndpoint,
  KerndStatusEvent,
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
};

contextBridge.exposeInMainWorld("kern", kernApi);
