import { useEffect, useState } from "react";
import { Button, Dialog } from "ui";
import { useI18n } from "../i18n";
import { useCommands } from "./command-registry";
import { eventToShortcut, formatShortcutForDisplay } from "./shortcut-parser";
import {
  getEffectiveShortcut,
  resetCommandShortcut,
  setCommandShortcut,
  useShortcutOverrides,
} from "./shortcut-store";

export interface ShortcutsDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onCapturingChange?: ((capturing: boolean) => void) | undefined;
}

export function ShortcutsDialog({
  open,
  onOpenChange,
  onCapturingChange,
}: ShortcutsDialogProps) {
  const { t } = useI18n();
  const commands = useCommands();
  const overrides = useShortcutOverrides();
  const [capturingId, setCapturingId] = useState<string | null>(null);
  const [conflictMessage, setConflictMessage] = useState<string | null>(null);

  useEffect(() => {
    if (!open) {
      setCapturingId(null);
      setConflictMessage(null);
    }
  }, [open]);

  useEffect(() => {
    onCapturingChange?.(capturingId !== null);
  }, [capturingId, onCapturingChange]);

  useEffect(() => {
    if (!open || capturingId === null) {
      return;
    }

    const handleKeyDown = (event: KeyboardEvent): void => {
      event.preventDefault();
      event.stopPropagation();

      if (event.key === "Escape") {
        setCapturingId(null);
        return;
      }

      const shortcut = eventToShortcut(event);
      if (shortcut === null) {
        return;
      }

      const result = setCommandShortcut(capturingId, shortcut, commands);
      if (!result.ok) {
        if (result.reason === "conflict") {
          setConflictMessage(
            t("shortcuts.conflict", {
              shortcut: formatShortcutForDisplay(shortcut),
              command: t(
                result.conflictCommand.titleKey,
                result.conflictCommand.titleVars,
              ),
            }),
          );
        }
        setCapturingId(null);
        return;
      }

      setConflictMessage(null);
      setCapturingId(null);
    };

    window.addEventListener("keydown", handleKeyDown, true);
    return () => {
      window.removeEventListener("keydown", handleKeyDown, true);
    };
  }, [capturingId, commands, open, t]);

  return (
    <Dialog.Root open={open} onOpenChange={onOpenChange}>
      <Dialog.Content className="max-w-xl">
        <Dialog.Title>{t("shortcuts.title")}</Dialog.Title>
        <Dialog.Description>{t("shortcuts.description")}</Dialog.Description>

        {conflictMessage !== null ? (
          <div
            role="alert"
            className="mt-[var(--kern-space-3)] rounded-[var(--kern-radius-md)] border border-[var(--kern-color-danger)] bg-[color-mix(in_srgb,var(--kern-color-danger)_12%,transparent)] px-[var(--kern-space-3)] py-[var(--kern-space-2)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-danger)]"
          >
            {conflictMessage}
          </div>
        ) : null}

        <div className="mt-[var(--kern-space-4)] flex max-h-[340px] flex-col gap-[var(--kern-space-2)] overflow-y-auto">
          {commands.map((command) => {
            const effective = getEffectiveShortcut(command, overrides);
            const hasOverride = command.id in overrides;
            const isCapturing = capturingId === command.id;
            const title = t(command.titleKey, command.titleVars);

            return (
              <div
                key={command.id}
                data-command-id={command.id}
                className="flex items-center justify-between gap-[var(--kern-space-3)] rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)] bg-[var(--kern-color-surface)] px-[var(--kern-space-3)] py-[var(--kern-space-2)]"
              >
                <div className="min-w-0">
                  <p className="truncate text-[length:var(--kern-font-size-sm)] font-medium text-[var(--kern-color-text)]">
                    {title}
                  </p>
                  <p className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
                    {t(command.section)}
                  </p>
                </div>

                <div className="flex shrink-0 items-center gap-[var(--kern-space-2)]">
                  <kbd className="rounded-[var(--kern-radius-sm)] border border-[var(--kern-color-border)] bg-[var(--kern-color-bg-sunken)] px-[var(--kern-space-2)] py-[2px] font-[family-name:var(--kern-font-mono)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text)]">
                    {isCapturing
                      ? t("shortcuts.listening")
                      : effective !== undefined
                        ? formatShortcutForDisplay(effective)
                        : t("shortcuts.none")}
                  </kbd>

                  {isCapturing ? (
                    <Button
                      size="sm"
                      variant="ghost"
                      onClick={() => setCapturingId(null)}
                    >
                      {t("shortcuts.cancel")}
                    </Button>
                  ) : (
                    <Button
                      size="sm"
                      variant="secondary"
                      aria-label={`${t("shortcuts.change")}: ${title}`}
                      onClick={() => {
                        setConflictMessage(null);
                        setCapturingId(command.id);
                      }}
                    >
                      {t("shortcuts.change")}
                    </Button>
                  )}

                  {hasOverride ? (
                    <Button
                      size="sm"
                      variant="ghost"
                      aria-label={`${t("shortcuts.reset")}: ${title}`}
                      onClick={() => {
                        setConflictMessage(null);
                        resetCommandShortcut(command.id);
                      }}
                    >
                      {t("shortcuts.reset")}
                    </Button>
                  ) : null}
                </div>
              </div>
            );
          })}
        </div>

        <div className="mt-[var(--kern-space-4)] flex justify-end">
          <Dialog.Close asChild>
            <Button variant="secondary">{t("shortcuts.close")}</Button>
          </Dialog.Close>
        </div>
      </Dialog.Content>
    </Dialog.Root>
  );
}
