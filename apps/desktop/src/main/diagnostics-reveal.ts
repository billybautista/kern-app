import { realpathSync, statSync } from "node:fs";
import { basename, isAbsolute, join, sep } from "node:path";
import type { InvokeEventLike, IpcRegistryLike } from "./ipc-registry";

export const REVEAL_DIAGNOSTICS_CHANNEL = "diagnostics:reveal";

/** Folder of the data dir where kernd writes its exports. */
export const DIAGNOSTICS_DIR = "diagnostics";

const EXPORT_NAME = /^kern-diagnostics-[\w.-]+\.txt$/;

/**
 * The real path of an export kernd wrote, or null for anything else: a path
 * outside the diagnostics folder, another kind of file, a link that leads
 * out of it or a file that does not exist.
 */
export function resolveRevealablePath(
  candidate: unknown,
  dataDir: string,
): string | null {
  if (typeof candidate !== "string" || !isAbsolute(candidate)) {
    return null;
  }
  try {
    const folder = realpathSync(join(dataDir, DIAGNOSTICS_DIR));
    const file = realpathSync(candidate);
    if (!file.startsWith(folder + sep) || !EXPORT_NAME.test(basename(file))) {
      return null;
    }
    return statSync(file).isFile() ? file : null;
  } catch {
    return null;
  }
}

export interface DiagnosticsIpcOptions {
  dataDir: () => string;
  showItemInFolder: (path: string) => void;
  isAllowed: (event: InvokeEventLike) => boolean;
  ipc: IpcRegistryLike;
}

export function registerDiagnosticsIpc(
  options: DiagnosticsIpcOptions,
): () => void {
  options.ipc.handle(
    REVEAL_DIAGNOSTICS_CHANNEL,
    (event, candidate): boolean => {
      if (!options.isAllowed(event)) {
        return false;
      }
      const path = resolveRevealablePath(candidate, options.dataDir());
      if (path === null) {
        return false;
      }
      options.showItemInFolder(path);
      return true;
    },
  );
  return () => {
    options.ipc.removeHandler(REVEAL_DIAGNOSTICS_CHANNEL);
  };
}
