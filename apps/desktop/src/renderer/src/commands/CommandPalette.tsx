import {
  type KeyboardEvent,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { Dialog, Input } from "ui";
import { useI18n } from "../i18n";
import { type Command, useCommands } from "./command-registry";
import { formatShortcutForDisplay } from "./shortcut-parser";
import { getEffectiveShortcut, useShortcutOverrides } from "./shortcut-store";

export interface CommandPaletteProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

export function CommandPalette({ open, onOpenChange }: CommandPaletteProps) {
  const { t } = useI18n();
  const commands = useCommands();
  const overrides = useShortcutOverrides();
  const [query, setQuery] = useState("");
  const [activeIndex, setActiveIndex] = useState(0);
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (open) {
      setQuery("");
      setActiveIndex(0);
    }
  }, [open]);

  const filtered = useMemo(() => {
    const needle = query.trim().toLowerCase();
    return commands.filter((command) => {
      if (command.when !== undefined && !command.when()) {
        return false;
      }
      if (needle.length === 0) {
        return true;
      }
      const title = t(command.titleKey, command.titleVars).toLowerCase();
      const section = t(command.section).toLowerCase();
      return (
        title.includes(needle) ||
        section.includes(needle) ||
        command.id.toLowerCase().includes(needle)
      );
    });
  }, [commands, query, t]);

  const safeIndex =
    filtered.length === 0 ? -1 : Math.min(activeIndex, filtered.length - 1);

  function executeCommand(command: Command): void {
    onOpenChange(false);
    command.run();
  }

  function handleSearchKeyDown(event: KeyboardEvent<HTMLInputElement>): void {
    if (event.key === "ArrowDown") {
      event.preventDefault();
      if (filtered.length > 0) {
        setActiveIndex((prev) => (prev + 1) % filtered.length);
      }
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      if (filtered.length > 0) {
        setActiveIndex(
          (prev) => (prev - 1 + filtered.length) % filtered.length,
        );
      }
    } else if (event.key === "Enter") {
      event.preventDefault();
      const selected = safeIndex >= 0 ? filtered[safeIndex] : undefined;
      if (selected !== undefined) {
        executeCommand(selected);
      }
    }
  }

  return (
    <Dialog.Root open={open} onOpenChange={onOpenChange}>
      <Dialog.Content
        aria-label={t("palette.title")}
        onOpenAutoFocus={(event) => {
          event.preventDefault();
          inputRef.current?.focus();
        }}
        className="max-w-xl p-[var(--kern-space-4)]"
      >
        <Dialog.Title>{t("palette.title")}</Dialog.Title>
        <Dialog.Description>{t("palette.description")}</Dialog.Description>

        <div className="mt-[var(--kern-space-3)]">
          <Input
            ref={inputRef}
            aria-label={t("palette.searchAria")}
            placeholder={t("palette.searchPlaceholder")}
            value={query}
            onChange={(event) => {
              setQuery(event.target.value);
              setActiveIndex(0);
            }}
            onKeyDown={handleSearchKeyDown}
          />
        </div>

        <div
          role="listbox"
          aria-label={t("palette.listAria")}
          className="mt-[var(--kern-space-3)] flex max-h-[300px] flex-col gap-[var(--kern-space-1)] overflow-y-auto"
        >
          {filtered.length === 0 ? (
            <p className="py-[var(--kern-space-4)] text-center text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
              {t("palette.empty")}
            </p>
          ) : (
            filtered.map((command, index) => {
              const isSelected = index === safeIndex;
              const shortcut = getEffectiveShortcut(command, overrides);
              return (
                <div
                  key={command.id}
                  role="option"
                  aria-selected={isSelected}
                  tabIndex={-1}
                  onMouseEnter={() => setActiveIndex(index)}
                  onClick={() => executeCommand(command)}
                  onKeyDown={(event) => {
                    if (event.key === "Enter") {
                      executeCommand(command);
                    }
                  }}
                  className={`flex cursor-pointer items-center justify-between gap-[var(--kern-space-3)] rounded-[var(--kern-radius-md)] px-[var(--kern-space-3)] py-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] transition-colors ${
                    isSelected
                      ? "bg-[var(--kern-color-surface)] text-[var(--kern-color-text)]"
                      : "text-[var(--kern-color-text-muted)] hover:bg-[var(--kern-color-surface)] hover:text-[var(--kern-color-text)]"
                  }`}
                >
                  <div className="flex min-w-0 flex-col">
                    <span className="truncate font-medium text-[var(--kern-color-text)]">
                      {t(command.titleKey, command.titleVars)}
                    </span>
                    <span className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
                      {t(command.section)}
                    </span>
                  </div>
                  {shortcut !== undefined ? (
                    <kbd className="shrink-0 rounded-[var(--kern-radius-sm)] border border-[var(--kern-color-border)] bg-[var(--kern-color-bg-sunken)] px-[var(--kern-space-2)] py-[2px] font-[family-name:var(--kern-font-mono)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
                      {formatShortcutForDisplay(shortcut)}
                    </kbd>
                  ) : null}
                </div>
              );
            })
          )}
        </div>
      </Dialog.Content>
    </Dialog.Root>
  );
}
