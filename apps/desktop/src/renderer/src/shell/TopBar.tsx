import { Button, Select, Toggle } from "ui";
import { ConnectionStatus } from "../ConnectionStatus";
import { formatShortcutForDisplay } from "../commands/shortcut-parser";
import { type I18nKey, useI18n } from "../i18n";
import { setRightPanelOpen, useRightPanelOpen } from "../state/layout-store";
import {
  setThemePreference,
  type ThemePreference,
  useThemePreference,
} from "../state/theme-store";

export type ShellView =
  | "welcome"
  | "workspace-home"
  | "workspace-settings"
  | "workspace-create"
  | "chat"
  | "inbox"
  | "feature";

const VIEW_LABEL_KEYS: Record<ShellView, I18nKey> = {
  welcome: "shell.view.welcome",
  "workspace-home": "shell.view.workspaceHome",
  "workspace-settings": "shell.view.workspaceSettings",
  "workspace-create": "shell.view.workspaceCreate",
  chat: "shell.view.chat",
  inbox: "shell.view.inbox",
  feature: "shell.view.feature",
};

export interface TopBarProps {
  activeWorkspaceName: string | null;
  view: ShellView;
  environmentLabel: string;
  onOpenPalette: () => void;
  onOpenShortcuts: () => void;
}

export function TopBar({
  activeWorkspaceName,
  view,
  environmentLabel,
  onOpenPalette,
  onOpenShortcuts,
}: TopBarProps) {
  const { t } = useI18n();
  const theme = useThemePreference();
  const rightPanelOpen = useRightPanelOpen();

  const showWorkspaceInBreadcrumb =
    activeWorkspaceName !== null &&
    (view === "workspace-home" ||
      view === "workspace-settings" ||
      view === "chat" ||
      view === "inbox");

  return (
    <header className="app-drag-region flex h-11 shrink-0 items-center justify-between gap-[var(--kern-space-3)] border-b border-[var(--kern-color-border)] bg-[var(--kern-color-bg-elevated)] pl-20 pr-[var(--kern-space-4)]">
      <div className="app-no-drag flex min-w-0 items-center gap-[var(--kern-space-3)]">
        <nav
          aria-label={t("shell.breadcrumbAria")}
          className="flex min-w-0 items-center gap-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)]"
        >
          {showWorkspaceInBreadcrumb ? (
            <>
              <span className="truncate font-medium text-[var(--kern-color-text)]">
                {activeWorkspaceName}
              </span>
              <span aria-hidden className="text-[var(--kern-color-text-muted)]">
                /
              </span>
            </>
          ) : null}
          <span className="truncate text-[var(--kern-color-text-muted)]">
            {t(VIEW_LABEL_KEYS[view])}
          </span>
        </nav>

        <span className="hidden text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)] sm:inline">
          {environmentLabel}
        </span>
      </div>

      <div className="app-no-drag flex shrink-0 items-center gap-[var(--kern-space-2)]">
        <Select
          aria-label={t("theme.label")}
          value={theme}
          onValueChange={(value) => {
            if (value === "dark" || value === "light" || value === "system") {
              setThemePreference(value as ThemePreference);
            }
          }}
          options={[
            { value: "dark", label: t("theme.dark") },
            { value: "light", label: t("theme.light") },
            { value: "system", label: t("theme.system") },
          ]}
          className="h-7 px-[var(--kern-space-2)] text-[length:var(--kern-font-size-xs)]"
        />

        <Button size="sm" variant="secondary" onClick={onOpenPalette}>
          <span>{t("shell.paletteButton")}</span>
          <kbd className="font-[family-name:var(--kern-font-mono)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
            {formatShortcutForDisplay("Mod+K")}
          </kbd>
        </Button>

        <Button size="sm" variant="ghost" onClick={onOpenShortcuts}>
          {t("shell.shortcutsButton")}
        </Button>

        <Toggle
          aria-label={t("shell.rightPanel.toggle")}
          pressed={rightPanelOpen}
          onPressedChange={setRightPanelOpen}
          className="h-7"
        >
          {t("shell.rightPanel.title")}
        </Toggle>

        <ConnectionStatus />
      </div>
    </header>
  );
}
