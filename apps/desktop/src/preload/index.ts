import { contextBridge } from "electron";
import type { KernApi } from "../shared/kern-api";

const kernApi: KernApi = {
  platform: process.platform,
  versions: {
    electron: process.versions.electron ?? "",
    chrome: process.versions.chrome ?? "",
    node: process.versions.node ?? "",
    app: __KERN_APP_VERSION__,
  },
};

contextBridge.exposeInMainWorld("kern", kernApi);
