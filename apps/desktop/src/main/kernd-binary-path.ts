import { join } from "node:path";

export interface KerndBinaryPathInput {
  isPackaged: boolean;
  resourcesPath: string;
  appPath: string;
  cargoTargetDir?: string | null;
}

function resolveBundledBinary(
  input: KerndBinaryPathInput,
  name: string,
): string {
  if (input.isPackaged) {
    return join(input.resourcesPath, name);
  }
  const targetRoot =
    input.cargoTargetDir ?? join(input.appPath, "..", "..", "target");
  return join(targetRoot, "debug", name);
}

export function resolveKerndBinaryPath(input: KerndBinaryPathInput): string {
  return resolveBundledBinary(input, "kernd");
}

/** The `kern` command line client ships next to `kernd`. */
export function resolveKernBinaryPath(input: KerndBinaryPathInput): string {
  return resolveBundledBinary(input, "kern");
}
