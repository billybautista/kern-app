/// <reference types="vite/client" />

import type { KernApi } from "../../shared/kern-api";

declare global {
  interface Window {
    kern?: KernApi;
  }

  const __KERN_APP_VERSION__: string;
}
