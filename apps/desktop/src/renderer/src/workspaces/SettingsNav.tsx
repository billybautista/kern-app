import { ArrowLeft, Search, X } from "lucide-react";
import { useState } from "react";
import { type I18nKey, useI18n } from "../i18n";
import {
  findPage,
  SETTINGS_ENTRIES,
  SETTINGS_GROUPS,
  type SettingsPageId,
} from "./settings-pages";

export interface SettingsNavProps {
  current: SettingsPageId;
  onSelect: (page: SettingsPageId) => void;
  /** The CLI link only exists in the desktop app. */
  hasCli: boolean;
  /** Back to where the user was; the menu sits in the sidebar's place. */
  onBack?: (() => void) | undefined;
}

function navButtonClass(active: boolean): string {
  return `kern-focus-ring flex w-full cursor-pointer items-center gap-[var(--kern-space-2)] rounded-[var(--kern-radius-md)] px-[var(--kern-space-2)] py-[var(--kern-space-2)] text-left text-[length:var(--kern-font-size-sm)] transition-colors ${
    active
      ? "bg-[var(--kern-color-surface)] text-[var(--kern-color-text)]"
      : "text-[var(--kern-color-text-muted)] hover:bg-[var(--kern-color-surface)] hover:text-[var(--kern-color-text)]"
  }`;
}

export function SettingsNav({
  current,
  onSelect,
  hasCli,
  onBack,
}: SettingsNavProps) {
  const { t } = useI18n();
  const [query, setQuery] = useState("");
  const needle = query.trim().toLowerCase();

  const results = SETTINGS_ENTRIES.filter(
    (entry) => hasCli || entry.labelKey !== "cli.title",
  ).filter((entry) => {
    const page = findPage(entry.page);
    return (
      t(entry.labelKey).toLowerCase().includes(needle) ||
      t(page.labelKey).toLowerCase().includes(needle)
    );
  });

  return (
    <nav
      aria-label={t("settings.nav.aria")}
      className="flex w-64 shrink-0 flex-col gap-[var(--kern-space-4)] overflow-y-auto bg-[var(--kern-color-sidebar)] px-[var(--kern-space-3)] pb-[var(--kern-space-3)]"
    >
      {/* Room for the window buttons, and a handle to move the window. */}
      <div
        aria-hidden
        className="app-drag-region -mb-[var(--kern-space-2)] h-9 shrink-0"
      />
      {onBack !== undefined ? (
        <button
          type="button"
          data-testid="settings-back"
          onClick={onBack}
          className={navButtonClass(false)}
        >
          <ArrowLeft aria-hidden size={16} strokeWidth={1.75} />
          {t("settings.back")}
        </button>
      ) : null}
      <div className="relative">
        <Search
          aria-hidden
          size={14}
          strokeWidth={1.75}
          className="pointer-events-none absolute left-[var(--kern-space-3)] top-1/2 -translate-y-1/2 text-[var(--kern-color-text-muted)]"
        />
        <input
          type="search"
          value={query}
          placeholder={t("settings.search.placeholder")}
          aria-label={t("settings.search.placeholder")}
          onChange={(event) => setQuery(event.target.value)}
          onKeyDown={(event) => {
            // The nav lives inside the settings form; Enter must not save it.
            if (event.key === "Enter") {
              event.preventDefault();
            }
          }}
          className="kern-focus-ring h-8 w-full rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border-strong)] bg-transparent pl-8 pr-8 text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text)] placeholder:text-[var(--kern-color-text-muted)] [&::-webkit-search-cancel-button]:hidden"
        />
        {query.length > 0 ? (
          <button
            type="button"
            aria-label={t("settings.search.clear")}
            onClick={() => setQuery("")}
            className="kern-focus-ring absolute right-[var(--kern-space-2)] top-1/2 -translate-y-1/2 cursor-pointer rounded-[var(--kern-radius-sm)] text-[var(--kern-color-text-muted)] hover:text-[var(--kern-color-text)]"
          >
            <X size={14} strokeWidth={1.75} />
          </button>
        ) : null}
      </div>

      {needle.length > 0 ? (
        results.length === 0 ? (
          <p className="px-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
            {t("settings.search.empty", { query: query.trim() })}
          </p>
        ) : (
          <ul className="flex flex-col gap-[var(--kern-space-1)]">
            {results.map((entry) => {
              const page = findPage(entry.page);
              return (
                <li key={`${entry.page}-${entry.labelKey}`}>
                  <button
                    type="button"
                    className={navButtonClass(false)}
                    onClick={() => {
                      onSelect(entry.page);
                      setQuery("");
                    }}
                  >
                    <span className="flex min-w-0 flex-col">
                      <span className="truncate">{t(entry.labelKey)}</span>
                      <span className="truncate text-[length:var(--kern-font-size-xs)] opacity-70">
                        {t(page.labelKey)}
                      </span>
                    </span>
                  </button>
                </li>
              );
            })}
          </ul>
        )
      ) : (
        SETTINGS_GROUPS.map((group) => (
          <div
            key={group.titleKey}
            className="flex flex-col gap-[var(--kern-space-1)]"
          >
            <span className="px-[var(--kern-space-2)] pb-[var(--kern-space-1)] text-[length:var(--kern-font-size-xs)] font-medium text-[var(--kern-color-text-muted)]">
              {t(group.titleKey)}
            </span>
            {group.pages.map((page) => {
              const active = page.id === current;
              return (
                <button
                  key={page.id}
                  type="button"
                  aria-current={active ? "page" : undefined}
                  className={navButtonClass(active)}
                  onClick={() => onSelect(page.id)}
                >
                  {t(page.labelKey as I18nKey)}
                </button>
              );
            })}
          </div>
        ))
      )}
    </nav>
  );
}
