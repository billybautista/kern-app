import { lstat, readlink, stat, symlink } from "node:fs/promises";
import { dirname, join, resolve } from "node:path";
import type { CliInstallStatus } from "../shared/kern-api";
import type { InvokeEventLike, IpcRegistryLike } from "./ipc-registry";

export const CLI_STATUS_CHANNEL = "cli:status";
export const CLI_INSTALL_CHANNEL = "cli:install";
export const CLI_COMMAND_NAME = "kern";
export const DEFAULT_CLI_LINK_DIR = "/usr/local/bin";

export interface CliInstallInput {
  /** Folder that gets the link; a test passes a temp dir. */
  linkDir: string;
  /** The `kern` binary inside the app. */
  bundledBinary: string;
}

function errorCode(error: unknown): string | undefined {
  return typeof error === "object" && error !== null && "code" in error
    ? String((error as { code: unknown }).code)
    : undefined;
}

function shellQuote(value: string): string {
  return `'${value.replaceAll("'", `'\\''`)}'`;
}

async function isFile(path: string): Promise<boolean> {
  try {
    return (await stat(path)).isFile();
  } catch {
    return false;
  }
}

/**
 * Looks at the name without touching it. It counts as installed only when it
 * is a symlink that points straight at the bundled binary; every other thing
 * with that name is somebody else's.
 */
export async function inspectCliLink(
  input: CliInstallInput,
): Promise<CliInstallStatus> {
  const linkPath = join(input.linkDir, CLI_COMMAND_NAME);
  if (!(await isFile(input.bundledBinary))) {
    return { state: "unavailable" };
  }
  let info: Awaited<ReturnType<typeof lstat>>;
  try {
    info = await lstat(linkPath);
  } catch (error) {
    if (errorCode(error) === "ENOENT" || errorCode(error) === "ENOTDIR") {
      return { state: "not_installed", linkPath };
    }
    throw error;
  }
  if (info.isSymbolicLink()) {
    const target = resolve(dirname(linkPath), await readlink(linkPath));
    if (target === resolve(input.bundledBinary)) {
      return { state: "installed", linkPath };
    }
    return { state: "taken", linkPath, by: "symlink", target };
  }
  return {
    state: "taken",
    linkPath,
    by: info.isDirectory() ? "directory" : "file",
  };
}

async function manualStatus(input: CliInstallInput): Promise<CliInstallStatus> {
  const linkPath = join(input.linkDir, CLI_COMMAND_NAME);
  const link = `ln -s ${shellQuote(input.bundledBinary)} ${shellQuote(linkPath)}`;
  let folderExists = true;
  try {
    folderExists = (await stat(input.linkDir)).isDirectory();
  } catch {
    folderExists = false;
  }
  const command = folderExists
    ? `sudo ${link}`
    : `sudo mkdir -p ${shellQuote(input.linkDir)} && sudo ${link}`;
  return { state: "manual", linkPath, command };
}

/**
 * Creates the symlink when the name is free. `symlink` fails with EEXIST on
 * anything already there, so nothing is ever replaced, not even by a race.
 * When the folder is not writable it returns the command for the user to run
 * and never asks for elevation.
 */
export async function installCliLink(
  input: CliInstallInput,
): Promise<CliInstallStatus> {
  const current = await inspectCliLink(input);
  if (current.state !== "not_installed") {
    return current;
  }
  try {
    await symlink(input.bundledBinary, current.linkPath);
  } catch (error) {
    const code = errorCode(error);
    if (code === "EEXIST") {
      return inspectCliLink(input);
    }
    if (
      code === "EACCES" ||
      code === "EPERM" ||
      code === "EROFS" ||
      code === "ENOENT"
    ) {
      return manualStatus(input);
    }
    throw error;
  }
  return { state: "installed", linkPath: current.linkPath };
}

export interface CliIpcOptions extends CliInstallInput {
  isAllowed: (event: InvokeEventLike) => boolean;
  ipc: IpcRegistryLike;
}

export function registerCliIpc(options: CliIpcOptions): () => void {
  const run = async (
    event: InvokeEventLike,
    action: (input: CliInstallInput) => Promise<CliInstallStatus>,
  ): Promise<CliInstallStatus> => {
    if (!options.isAllowed(event)) {
      return { state: "unavailable" };
    }
    try {
      return await action(options);
    } catch {
      return { state: "unavailable" };
    }
  };
  options.ipc.handle(CLI_STATUS_CHANNEL, (event) => run(event, inspectCliLink));
  options.ipc.handle(CLI_INSTALL_CHANNEL, (event) =>
    run(event, installCliLink),
  );
  return () => {
    options.ipc.removeHandler(CLI_STATUS_CHANNEL);
    options.ipc.removeHandler(CLI_INSTALL_CHANNEL);
  };
}
