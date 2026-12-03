import { useSyncExternalStore } from "react";
import type { I18nKey, TranslateVars } from "../i18n";

export interface Command {
  id: string;
  titleKey: I18nKey;
  titleVars?: TranslateVars | undefined;
  section: I18nKey;
  defaultShortcut?: string | undefined;
  run(): void;
  when?(): boolean;
}

const commandMap = new Map<string, Command>();
const listeners = new Set<() => void>();
let snapshot: readonly Command[] = [];

function emit(): void {
  snapshot = Array.from(commandMap.values());
  for (const listener of listeners) {
    listener();
  }
}

export function registerCommand(command: Command): () => void {
  commandMap.set(command.id, command);
  emit();
  return () => {
    if (commandMap.get(command.id) === command) {
      commandMap.delete(command.id);
      emit();
    }
  };
}

export function getCommands(): readonly Command[] {
  return snapshot;
}

export function subscribeCommands(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function useCommands(): readonly Command[] {
  return useSyncExternalStore(subscribeCommands, getCommands, getCommands);
}

export function clearCommandsForTests(): void {
  commandMap.clear();
  emit();
}
