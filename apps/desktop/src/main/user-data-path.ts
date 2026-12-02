import { join } from "node:path";

/** Matches `appId` in `apps/desktop/electron-builder.yml`. */
export const APP_ID = "app.kern.desktop";

/**
 * Resolves Electron's `userData` directory under the OS `appData` folder
 * (e.g. `~/Library/Application Support/app.kern.desktop` on macOS) so it
 * never collides with case-insensitive siblings such as `kern`.
 */
export function resolveUserDataPath(appDataDir: string): string {
  return join(appDataDir, APP_ID);
}
