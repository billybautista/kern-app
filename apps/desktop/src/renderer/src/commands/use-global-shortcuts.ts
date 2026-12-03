import { useEffect } from "react";
import { getCommands } from "./command-registry";
import { matchesShortcut } from "./shortcut-parser";
import { getEffectiveShortcut, shortcutStore } from "./shortcut-store";

function isEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) {
    return false;
  }
  const tagName = target.tagName;
  if (tagName === "INPUT" || tagName === "TEXTAREA" || tagName === "SELECT") {
    return true;
  }
  return target.isContentEditable;
}

export function useGlobalShortcuts(disabled: boolean = false): void {
  useEffect(() => {
    if (disabled) {
      return;
    }

    const handleKeyDown = (event: KeyboardEvent): void => {
      if (event.defaultPrevented) {
        return;
      }

      const editable = isEditableTarget(event.target);
      const commands = getCommands();
      const overrides = shortcutStore.get();

      for (const command of commands) {
        if (editable && command.id !== "palette.open") {
          continue;
        }
        if (command.when !== undefined && !command.when()) {
          continue;
        }
        const shortcut = getEffectiveShortcut(command, overrides);
        if (shortcut === undefined) {
          continue;
        }
        if (matchesShortcut(event, shortcut)) {
          event.preventDefault();
          command.run();
          return;
        }
      }
    };

    window.addEventListener("keydown", handleKeyDown);
    return () => {
      window.removeEventListener("keydown", handleKeyDown);
    };
  }, [disabled]);
}
