import type { WorkspaceSummary } from "protocol-ts";
import { type KeyboardEvent, useRef, useState } from "react";
import { Badge, Button } from "ui";
import { useI18n } from "../i18n";
import { useChats } from "../kernd-data";
import {
  requestChatHistoryReset,
  setSidebarChatFilter,
  useActiveChatId,
  useSidebarChatFilter,
} from "../state/active-chat-store";

export interface SidebarProps {
  workspaces: readonly WorkspaceSummary[];
  activeWorkspaceId: string | null;
  onSelectWorkspace: (workspaceId: string) => void;
  onCreateWorkspace: () => void;
  onOpenSettings: () => void;
  onOpenChat: (chatId: string | null) => void;
  onOpenInbox: () => void;
  /** Tasks that wait for the user in the active workspace. */
  inboxCount: number;
  "data-testid"?: string | undefined;
}

export function Sidebar({
  workspaces,
  activeWorkspaceId,
  onSelectWorkspace,
  onCreateWorkspace,
  onOpenSettings,
  onOpenChat,
  onOpenInbox,
  inboxCount,
  "data-testid": testId,
}: SidebarProps) {
  const { t } = useI18n();
  const chatFilter = useSidebarChatFilter();
  const activeChatId = useActiveChatId();
  const chats = useChats(activeWorkspaceId, chatFilter === "archived");
  const visibleChats =
    chatFilter === "archived" ? chats.archivedChats : chats.activeChats;
  const [focusedIndex, setFocusedIndex] = useState(0);
  const itemRefs = useRef<Array<HTMLButtonElement | null>>([]);

  const activeIndex = workspaces.findIndex((ws) => ws.id === activeWorkspaceId);
  const tabStopIndex =
    activeIndex >= 0
      ? activeIndex
      : Math.min(focusedIndex, Math.max(0, workspaces.length - 1));

  function handleItemKeyDown(
    event: KeyboardEvent<HTMLButtonElement>,
    index: number,
  ): void {
    if (workspaces.length === 0) {
      return;
    }
    let nextIndex: number | null = null;
    if (event.key === "ArrowDown") {
      nextIndex = (index + 1) % workspaces.length;
    } else if (event.key === "ArrowUp") {
      nextIndex = (index - 1 + workspaces.length) % workspaces.length;
    } else if (event.key === "Home") {
      nextIndex = 0;
    } else if (event.key === "End") {
      nextIndex = workspaces.length - 1;
    }

    if (nextIndex !== null) {
      event.preventDefault();
      setFocusedIndex(nextIndex);
      itemRefs.current[nextIndex]?.focus();
    }
  }

  return (
    <aside
      data-testid={testId}
      className="flex w-[260px] shrink-0 flex-col gap-[var(--kern-space-5)] border-r border-[var(--kern-color-border)] bg-[var(--kern-color-bg-elevated)] p-[var(--kern-space-4)]"
    >
      <div className="flex items-center justify-between gap-[var(--kern-space-2)]">
        <h1 className="text-[length:var(--kern-font-size-lg)] font-semibold tracking-tight text-[var(--kern-color-text)]">
          {t("app.name")}
        </h1>
      </div>

      <section
        aria-labelledby="sidebar-workspaces-heading"
        className="flex flex-col gap-[var(--kern-space-2)]"
      >
        <div className="flex items-center justify-between gap-[var(--kern-space-2)]">
          <h2
            id="sidebar-workspaces-heading"
            className="text-[length:var(--kern-font-size-xs)] font-semibold uppercase tracking-wide text-[var(--kern-color-text-muted)]"
          >
            {t("shell.sidebar.workspaces")}
          </h2>
          <Button size="sm" variant="ghost" onClick={onCreateWorkspace}>
            + {t("shell.sidebar.newWorkspace")}
          </Button>
        </div>

        {workspaces.length === 0 ? (
          <p className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
            {t("shell.sidebar.noWorkspaces")}
          </p>
        ) : (
          <ul className="flex flex-col gap-[var(--kern-space-1)]">
            {workspaces.map((ws, index) => {
              const isActive = ws.id === activeWorkspaceId;
              return (
                <li key={ws.id}>
                  <button
                    ref={(el) => {
                      itemRefs.current[index] = el;
                    }}
                    type="button"
                    tabIndex={index === tabStopIndex ? 0 : -1}
                    aria-current={isActive ? "page" : undefined}
                    onFocus={() => setFocusedIndex(index)}
                    onKeyDown={(event) => handleItemKeyDown(event, index)}
                    onClick={() => onSelectWorkspace(ws.id)}
                    className={`kern-focus-ring flex w-full cursor-pointer items-center justify-between gap-[var(--kern-space-2)] rounded-[var(--kern-radius-md)] px-[var(--kern-space-3)] py-[var(--kern-space-2)] text-left text-[length:var(--kern-font-size-sm)] transition-colors ${
                      isActive
                        ? "bg-[var(--kern-color-surface)] font-medium text-[var(--kern-color-text)] border border-[var(--kern-color-border-strong)]"
                        : "border border-transparent text-[var(--kern-color-text-muted)] hover:bg-[var(--kern-color-surface)] hover:text-[var(--kern-color-text)]"
                    }`}
                  >
                    <span className="truncate">{ws.name}</span>
                    <span className="shrink-0 font-[family-name:var(--kern-font-mono)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
                      {ws.repositoryCount}
                    </span>
                  </button>
                </li>
              );
            })}
          </ul>
        )}

        {activeWorkspaceId !== null ? (
          <Button
            size="sm"
            variant="secondary"
            className="mt-[var(--kern-space-1)] w-full justify-start"
            onClick={onOpenSettings}
          >
            {t("shell.sidebar.workspaceSettings")}
          </Button>
        ) : null}
      </section>

      {activeWorkspaceId !== null ? (
        <section
          aria-labelledby="sidebar-chats-heading"
          className="flex min-h-0 flex-1 flex-col gap-[var(--kern-space-2)] border-t border-[var(--kern-color-border)] pt-[var(--kern-space-4)]"
        >
          <div className="flex items-center justify-between gap-[var(--kern-space-2)]">
            <h2
              id="sidebar-chats-heading"
              className="text-[length:var(--kern-font-size-xs)] font-semibold uppercase tracking-wide text-[var(--kern-color-text-muted)]"
            >
              {t("shell.sidebar.chats")}
            </h2>
            <Button
              size="sm"
              variant="ghost"
              data-testid="sidebar-new-chat"
              onClick={() => {
                requestChatHistoryReset();
                onOpenChat(null);
              }}
            >
              + {t("shell.sidebar.newChat")}
            </Button>
          </div>
          <div className="flex gap-[var(--kern-space-1)]">
            <Button
              size="sm"
              variant={chatFilter === "active" ? "secondary" : "ghost"}
              aria-pressed={chatFilter === "active"}
              onClick={() => setSidebarChatFilter("active")}
            >
              {t("shell.sidebar.activeChats")}
            </Button>
            <Button
              size="sm"
              variant={chatFilter === "archived" ? "secondary" : "ghost"}
              aria-pressed={chatFilter === "archived"}
              onClick={() => setSidebarChatFilter("archived")}
            >
              {t("shell.sidebar.archivedChats")}
            </Button>
          </div>
          {chats.loading ? (
            <p className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
              {t("shell.sidebar.loadingChats")}
            </p>
          ) : null}
          {chats.error !== null ? (
            <p
              role="alert"
              className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-danger)]"
            >
              {t(chats.error)}
            </p>
          ) : null}
          {!chats.loading && visibleChats.length === 0 ? (
            <p className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
              {chatFilter === "archived"
                ? t("shell.sidebar.noArchivedChats")
                : t("shell.sidebar.noActiveChats")}
            </p>
          ) : (
            <ul className="flex min-h-0 flex-1 flex-col gap-[var(--kern-space-1)] overflow-y-auto">
              {visibleChats.map((chat) => {
                const selected = chat.id === activeChatId;
                return (
                  <li
                    key={chat.id}
                    className="flex items-center gap-[var(--kern-space-1)]"
                  >
                    <button
                      type="button"
                      data-testid="sidebar-chat-button"
                      aria-current={selected ? "page" : undefined}
                      onClick={() => {
                        requestChatHistoryReset();
                        onOpenChat(chat.id);
                      }}
                      className={`kern-focus-ring min-w-0 flex-1 truncate rounded-[var(--kern-radius-md)] px-[var(--kern-space-2)] py-[var(--kern-space-1)] text-left text-[length:var(--kern-font-size-sm)] ${
                        selected
                          ? "bg-[var(--kern-color-surface)] font-medium text-[var(--kern-color-text)]"
                          : "text-[var(--kern-color-text-muted)] hover:bg-[var(--kern-color-surface)] hover:text-[var(--kern-color-text)]"
                      }`}
                    >
                      {chat.title}
                    </button>
                    {chat.status !== "archived" ? (
                      <Button
                        size="sm"
                        variant="ghost"
                        aria-label={t("shell.sidebar.archiveChatAria", {
                          title: chat.title,
                        })}
                        disabled={chats.archivingId === chat.id}
                        onClick={() => void chats.archiveChat(chat.id)}
                      >
                        {t("shell.sidebar.archiveChat")}
                      </Button>
                    ) : null}
                  </li>
                );
              })}
            </ul>
          )}
        </section>
      ) : null}

      <section
        aria-labelledby="sidebar-features-heading"
        className="flex flex-col gap-[var(--kern-space-2)] border-t border-[var(--kern-color-border)] pt-[var(--kern-space-4)]"
      >
        <h2
          id="sidebar-features-heading"
          className="text-[length:var(--kern-font-size-xs)] font-semibold uppercase tracking-wide text-[var(--kern-color-text-muted)]"
        >
          {t("shell.sidebar.features")}
        </h2>
        {activeWorkspaceId !== null ? (
          <Button
            size="sm"
            variant={inboxCount > 0 ? "secondary" : "ghost"}
            className="w-full justify-between"
            data-testid="sidebar-inbox"
            aria-label={
              inboxCount > 0
                ? `${t("shell.sidebar.inbox")}: ${t("shell.sidebar.inboxCount", { count: inboxCount })}`
                : t("shell.sidebar.inbox")
            }
            onClick={onOpenInbox}
          >
            <span>{t("shell.sidebar.inbox")}</span>
            {inboxCount > 0 ? (
              <Badge tone="warning" data-testid="sidebar-inbox-count">
                {inboxCount}
              </Badge>
            ) : null}
          </Button>
        ) : null}
        <p className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
          {t("shell.sidebar.featuresEmpty")}
        </p>
      </section>
    </aside>
  );
}
