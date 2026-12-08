import type {
  DetectedRepository,
  PackageManager,
  RepoCommands,
  RepoStack,
  RepositoryConfig,
  RepositoryInput,
  RepositoryUpdate,
} from "protocol-ts";

export const COMMAND_FIELDS = [
  "install",
  "lint",
  "typecheck",
  "test",
  "build",
  "start",
  "e2e",
] as const;

export type CommandField = (typeof COMMAND_FIELDS)[number];

export interface RepoFormDraft {
  id?: string | undefined;
  name: string;
  path: string;
  stack: RepoStack;
  packageManager: PackageManager | null;
  commands: Record<CommandField, string>;
  portText: string;
  envFiles: string[];
}

export function defaultWorkspaceNameFromPath(rootPath: string): string {
  const segments = rootPath
    .split(/[/\\]+/)
    .map((segment) => segment.trim())
    .filter((segment) => segment.length > 0);
  return segments[segments.length - 1] ?? "workspace";
}

function commandsToDraft(commands: RepoCommands): Record<CommandField, string> {
  return {
    install: commands.install ?? "",
    lint: commands.lint ?? "",
    typecheck: commands.typecheck ?? "",
    test: commands.test ?? "",
    build: commands.build ?? "",
    start: commands.start ?? "",
    e2e: commands.e2e ?? "",
  };
}

export function draftFromDetected(repo: DetectedRepository): RepoFormDraft {
  return {
    name: repo.name,
    path: repo.path,
    stack: repo.stack,
    packageManager: repo.packageManager ?? null,
    commands: commandsToDraft(repo.commands),
    portText:
      repo.port !== undefined && repo.port !== null ? String(repo.port) : "",
    envFiles: [...repo.envFiles],
  };
}

export function draftFromConfig(repo: RepositoryConfig): RepoFormDraft {
  return {
    id: repo.id,
    name: repo.name,
    path: repo.path,
    stack: repo.stack,
    packageManager: repo.packageManager ?? null,
    commands: commandsToDraft(repo.commands),
    portText:
      repo.port !== undefined && repo.port !== null ? String(repo.port) : "",
    envFiles: [...repo.envFiles],
  };
}

export type PortValidation =
  | { valid: true; value: number | null }
  | { valid: false };

export function validatePort(portText: string): PortValidation {
  const trimmed = portText.trim();
  if (trimmed.length === 0) {
    return { valid: true, value: null };
  }
  if (!/^\d+$/.test(trimmed)) {
    return { valid: false };
  }
  const num = Number(trimmed);
  if (!Number.isInteger(num) || num < 1 || num > 65535) {
    return { valid: false };
  }
  return { valid: true, value: num };
}

function normalizeCommandValue(raw: string): string | null {
  const trimmed = raw.trim();
  return trimmed.length > 0 ? trimmed : null;
}

export function draftCommandsToRepoCommands(
  commands: Record<CommandField, string>,
): RepoCommands {
  return {
    install: normalizeCommandValue(commands.install),
    lint: normalizeCommandValue(commands.lint),
    typecheck: normalizeCommandValue(commands.typecheck),
    test: normalizeCommandValue(commands.test),
    build: normalizeCommandValue(commands.build),
    start: normalizeCommandValue(commands.start),
    e2e: normalizeCommandValue(commands.e2e),
  };
}

export function draftToRepositoryInput(
  draft: RepoFormDraft,
  portValue: number | null,
): RepositoryInput {
  return {
    name: draft.name,
    path: draft.path,
    stack: draft.stack,
    packageManager: draft.packageManager,
    commands: draftCommandsToRepoCommands(draft.commands),
    port: portValue,
    envFiles: [...draft.envFiles],
  };
}

export function diffRepositoryUpdate(
  original: RepositoryConfig,
  draft: RepoFormDraft,
  portValue: number | null,
): RepositoryUpdate | null {
  const nextCommands = draftCommandsToRepoCommands(draft.commands);
  const originalCommands = draftCommandsToRepoCommands(
    commandsToDraft(original.commands),
  );

  let commandsChanged = false;
  for (const field of COMMAND_FIELDS) {
    if (nextCommands[field] !== originalCommands[field]) {
      commandsChanged = true;
      break;
    }
  }

  const originalPort = original.port ?? null;
  const portChanged = originalPort !== portValue;

  if (!commandsChanged && !portChanged) {
    return null;
  }

  const update: RepositoryUpdate = { id: original.id };
  if (commandsChanged) {
    update.commands = nextCommands;
  }
  if (portChanged) {
    update.port = portValue;
  }
  return update;
}
