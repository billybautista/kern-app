import {
  createPersistedStore,
  usePersistedStore,
} from "../state/persisted-store";
import type { Command } from "./command-registry";
import { normalizeShortcut } from "./shortcut-parser";

export type ShortcutOverrides = Record<string, string>;

function parseOverrides(raw: unknown): ShortcutOverrides | undefined {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) {
    return undefined;
  }
  const result: ShortcutOverrides = {};
  for (const [commandId, value] of Object.entries(
    raw as Record<string, unknown>,
  )) {
    if (typeof value !== "string") {
      continue;
    }
    const normalized = normalizeShortcut(value);
    if (normalized !== null) {
      result[commandId] = normalized;
    }
  }
  return result;
}

export const shortcutStore = createPersistedStore<ShortcutOverrides>(
  "kern.shortcuts",
  parseOverrides,
  {},
);

export function useShortcutOverrides(): ShortcutOverrides {
  return usePersistedStore(shortcutStore);
}

export function getEffectiveShortcut(
  command: Command,
  overrides: ShortcutOverrides = shortcutStore.get(),
): string | undefined {
  const override = overrides[command.id];
  if (override !== undefined) {
    return override;
  }
  if (command.defaultShortcut === undefined) {
    return undefined;
  }
  return normalizeShortcut(command.defaultShortcut) ?? command.defaultShortcut;
}

export function findShortcutConflict(
  shortcut: string,
  targetCommandId: string,
  commands: readonly Command[],
  overrides: ShortcutOverrides = shortcutStore.get(),
): Command | null {
  const normalized = normalizeShortcut(shortcut);
  if (normalized === null) {
    return null;
  }

  for (const command of commands) {
    if (command.id === targetCommandId) {
      continue;
    }
    const effective = getEffectiveShortcut(command, overrides);
    if (
      effective !== undefined &&
      normalizeShortcut(effective) === normalized
    ) {
      return command;
    }
  }

  return null;
}

export type SetShortcutResult =
  | { ok: true; shortcut: string }
  | { ok: false; reason: "invalid" }
  | { ok: false; reason: "conflict"; conflictCommand: Command };

export function setCommandShortcut(
  commandId: string,
  rawShortcut: string,
  commands: readonly Command[],
): SetShortcutResult {
  const normalized = normalizeShortcut(rawShortcut);
  if (normalized === null) {
    return { ok: false, reason: "invalid" };
  }

  const current = shortcutStore.get();
  const conflict = findShortcutConflict(
    normalized,
    commandId,
    commands,
    current,
  );
  if (conflict !== null) {
    return { ok: false, reason: "conflict", conflictCommand: conflict };
  }

  const command = commands.find((item) => item.id === commandId);
  const defaultNormalized =
    command?.defaultShortcut !== undefined
      ? normalizeShortcut(command.defaultShortcut)
      : null;

  const next: ShortcutOverrides = { ...current };
  if (defaultNormalized === normalized) {
    delete next[commandId];
  } else {
    next[commandId] = normalized;
  }
  shortcutStore.set(next);

  return { ok: true, shortcut: normalized };
}

export function resetCommandShortcut(commandId: string): void {
  const current = shortcutStore.get();
  if (!(commandId in current)) {
    return;
  }
  const next: ShortcutOverrides = { ...current };
  delete next[commandId];
  shortcutStore.set(next);
}
