import { Search, SquareTerminal } from "lucide-react";
import { Fragment } from "react";
import { Toggle } from "ui";
import { formatShortcutForDisplay } from "../commands/shortcut-parser";
import { type I18nKey, useI18n } from "../i18n";
import {
  setRightPanelOpen,
  useRightPanelOpen,
  useSidebarCollapsed,
} from "../state/layout-store";

export type ShellView =
  | "welcome"
  | "workspace-home"
  | "workspace-settings"
  | "workspace-create"
  | "thread"
  | "project"
  | "inbox";

const VIEW_LABEL_KEYS: Record<ShellView, I18nKey> = {
  welcome: "shell.view.welcome",
  "workspace-home": "shell.view.workspaceHome",
  "workspace-settings": "shell.view.workspaceSettings",
  "workspace-create": "shell.view.workspaceCreate",
  thread: "shell.view.thread",
  project: "shell.view.project",
  inbox: "shell.view.inbox",
};

export interface TopBarProps {
  activeWorkspaceName: string | null;
  view: ShellView;
  /** Project and thread on screen, when they have a name. */
  trail: readonly string[];
  onOpenPalette: () => void;
}

export function TopBar({
  activeWorkspaceName,
  view,
  trail,
  onOpenPalette,
}: TopBarProps) {
  const { t } = useI18n();
  const rightPanelOpen = useRightPanelOpen();
  const collapsed = useSidebarCollapsed();

  const showWorkspaceInBreadcrumb =
    activeWorkspaceName !== null &&
    view !== "welcome" &&
    view !== "workspace-create";
  const crumbs = [
    ...(showWorkspaceInBreadcrumb ? [activeWorkspaceName] : []),
    ...(trail.length > 0 ? trail : [t(VIEW_LABEL_KEYS[view])]),
  ];

  return (
    <header className="app-drag-region flex h-11 shrink-0 items-center border-b border-[var(--kern-color-border)] bg-[var(--kern-color-bg-elevated)]">
      <div
        className={`flex h-full shrink-0 items-center pl-20 ${collapsed ? "w-20" : "w-64"}`}
      >
        <h1
          className={`text-[length:var(--kern-font-size-lg)] font-medium text-[var(--kern-color-text)] ${collapsed ? "sr-only" : ""}`}
        >
          {t("app.name")}
        </h1>
      </div>
      <div className="flex min-w-0 flex-1 items-center justify-between gap-[var(--kern-space-3)] pl-[var(--kern-space-6)] pr-[var(--kern-space-3)]">
        <nav
          aria-label={t("shell.breadcrumbAria")}
          className="app-no-drag flex min-w-0 items-center gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)]"
        >
          {crumbs.map((crumb, index) => (
            // biome-ignore lint/suspicious/noArrayIndexKey: names can repeat, and the place in the path is the identity
            <Fragment key={index}>
              {index > 0 ? (
                <span
                  aria-hidden
                  className="text-[var(--kern-color-text-muted)]"
                >
                  /
                </span>
              ) : null}
              <span
                className={`truncate ${
                  index === crumbs.length - 1
                    ? "text-[var(--kern-color-text)]"
                    : "text-[var(--kern-color-text-muted)]"
                }`}
              >
                {crumb}
              </span>
            </Fragment>
          ))}
        </nav>

        <div className="app-no-drag flex shrink-0 items-center gap-[var(--kern-space-2)]">
          <button
            type="button"
            onClick={onOpenPalette}
            className="kern-focus-ring flex h-7 w-52 cursor-pointer items-center gap-[var(--kern-space-2)] rounded-[var(--kern-radius-sm)] border border-[var(--kern-color-border)] px-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)] transition-colors hover:border-[var(--kern-color-border-strong)] hover:text-[var(--kern-color-text)]"
          >
            <Search aria-hidden size={14} strokeWidth={1.75} />
            <span className="flex-1 text-left">{t("shell.paletteButton")}</span>
            <kbd className="font-[family-name:var(--kern-font-sans)] text-[length:var(--kern-font-size-xs)]">
              {formatShortcutForDisplay("Mod+K")}
            </kbd>
          </button>
          <Toggle
            aria-label={t("shell.rightPanel.toggle")}
            title={t("shell.surface.terminal")}
            pressed={rightPanelOpen}
            onPressedChange={setRightPanelOpen}
            className="h-7 w-7 px-0!"
          >
            <SquareTerminal aria-hidden size={18} strokeWidth={1.75} />
          </Toggle>
        </div>
      </div>
    </header>
  );
}
