import { join } from "node:path";

export interface KerndBinaryPathInput {
  isPackaged: boolean;
  resourcesPath: string;
  appPath: string;
  cargoTargetDir?: string | null;
}

export function resolveKerndBinaryPath(input: KerndBinaryPathInput): string {
  if (input.isPackaged) {
    return join(input.resourcesPath, "kernd");
  }
  const targetRoot =
    input.cargoTargetDir ?? join(input.appPath, "..", "..", "target");
  return join(targetRoot, "debug", "kernd");
}
