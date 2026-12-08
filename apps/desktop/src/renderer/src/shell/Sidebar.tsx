import {
  Archive,
  Check,
  ChevronsUpDown,
  House,
  Inbox,
  type LucideIcon,
  MessageSquarePlus,
  Plus,
  Settings,
} from "lucide-react";
import type { FeatureStatus, WorkspaceSummary } from "protocol-ts";
import type { ReactNode } from "react";
import { Menu, Toggle } from "ui";
import { ConnectionStatus } from "../ConnectionStatus";
import {
  featureStatusKey,
  featureStatusTone,
} from "../features/feature-status";
import { useI18n } from "../i18n";
import { useChats, useFeatures } from "../kernd-data";
import {
  requestChatHistoryReset,
  setSidebarChatFilter,
  useActiveChatId,
  useSidebarChatFilter,
} from "../state/active-chat-store";
import type { ShellView } from "./TopBar";

const MAX_SIDEBAR_FEATURES = 8;

const FINISHED: ReadonlySet<FeatureStatus> = new Set([
  "completed",
  "cancelled",
]);

const STATUS_DOT_CLASSES = {
  neutral: "bg-[var(--kern-color-text-muted)]",
  success: "bg-[var(--kern-color-success)]",
  warning: "bg-[var(--kern-color-warning)]",
  danger: "bg-[var(--kern-color-danger)]",
  info: "bg-[var(--kern-color-info)]",
} as const;

function itemClass(active: boolean): string {
  return `kern-focus-ring flex h-8 w-full min-w-0 cursor-pointer items-center gap-[var(--kern-space-3)] border-l-2 pl-[calc(var(--kern-space-4)-2px)] pr-[var(--kern-space-3)] text-left text-[length:var(--kern-font-size-md)] transition-colors ${
    active
      ? "border-[var(--kern-color-accent-text)] bg-[var(--kern-color-accent-soft)] text-[var(--kern-color-text)]"
      : "border-transparent text-[var(--kern-color-text-muted)] hover:bg-[var(--kern-color-surface)] hover:text-[var(--kern-color-text)]"
  }`;
}

function NavItem({
  icon: Icon,
  active,
  onClick,
  children,
  "aria-label": ariaLabel,
  "data-testid": testId,
}: {
  icon: LucideIcon;
  active: boolean;
  onClick: () => void;
  children: ReactNode;
  "aria-label"?: string | undefined;
  "data-testid"?: string | undefined;
}) {
  return (
    <button
      type="button"
      data-testid={testId}
      aria-label={ariaLabel}
      aria-current={active ? "page" : undefined}
      onClick={onClick}
      className={itemClass(active)}
    >
      <Icon aria-hidden size={18} strokeWidth={1.75} className="shrink-0" />
      {children}
    </button>
  );
}

export interface SidebarProps {
  workspaces: readonly WorkspaceSummary[];
  activeWorkspaceId: string | null;
  view: ShellView;
  focusedFeatureId: string | null;
  environmentLabel: string;
  onSelectWorkspace: (workspaceId: string) => void;
  onCreateWorkspace: () => void;
  onOpenHome: () => void;
  onOpenSettings: () => void;
  onOpenChat: (chatId: string | null) => void;
  onOpenInbox: () => void;
  onOpenFeature: (featureId: string) => void;
  /** Tasks that wait for the user in the active workspace. */
  inboxCount: number;
  "data-testid"?: string | undefined;
}

export function Sidebar({
  workspaces,
  activeWorkspaceId,
  view,
  focusedFeatureId,
  environmentLabel,
  onSelectWorkspace,
  onCreateWorkspace,
  onOpenHome,
  onOpenSettings,
  onOpenChat,
  onOpenInbox,
  onOpenFeature,
  inboxCount,
  "data-testid": testId,
}: SidebarProps) {
  const { t } = useI18n();
  const activeWorkspace =
    workspaces.find((ws) => ws.id === activeWorkspaceId) ?? null;

  return (
    <aside
      data-testid={testId}
      className="flex w-64 shrink-0 flex-col border-r border-[var(--kern-color-border)] bg-[var(--kern-color-bg-elevated)]"
    >
      <div className="p-[var(--kern-space-2)]">
        <Menu.Root>
          <Menu.Trigger asChild>
            <button
              type="button"
              data-testid="sidebar-workspace-menu"
              aria-label={t("shell.sidebar.switchWorkspace", {
                name: activeWorkspace?.name ?? t("shell.sidebar.noWorkspaces"),
              })}
              className="kern-focus-ring flex h-9 w-full cursor-pointer items-center justify-between gap-[var(--kern-space-2)] rounded-[var(--kern-radius-sm)] px-[var(--kern-space-2)] text-left text-[length:var(--kern-font-size-md)] font-medium text-[var(--kern-color-text)] hover:bg-[var(--kern-color-surface)]"
            >
              <span className="truncate">
                {activeWorkspace?.name ?? t("shell.sidebar.noWorkspaces")}
              </span>
              <ChevronsUpDown
                aria-hidden
                size={14}
                strokeWidth={1.75}
                className="shrink-0 text-[var(--kern-color-text-muted)]"
              />
            </button>
          </Menu.Trigger>
          <Menu.Content
            align="start"
            className="max-h-[60vh] w-60 overflow-y-auto"
          >
            {workspaces.map((ws) => (
              <Menu.Item key={ws.id} onSelect={() => onSelectWorkspace(ws.id)}>
                <span className="truncate">{ws.name}</span>
                {ws.id === activeWorkspaceId ? (
                  <Check
                    aria-hidden
                    size={14}
                    strokeWidth={1.75}
                    className="shrink-0 text-[var(--kern-color-accent-text)]"
                  />
                ) : null}
              </Menu.Item>
            ))}
            {workspaces.length > 0 ? <Menu.Separator /> : null}
            <Menu.Item onSelect={onCreateWorkspace}>
              <span>{t("shell.sidebar.newWorkspace")}</span>
              <Plus aria-hidden size={14} strokeWidth={1.75} />
            </Menu.Item>
          </Menu.Content>
        </Menu.Root>
      </div>

      {activeWorkspaceId !== null ? (
        <>
          <nav
            aria-label={t("shell.sidebar.navAria")}
            className="flex flex-col pb-[var(--kern-space-3)]"
          >
            <NavItem
              icon={House}
              active={view === "workspace-home"}
              data-testid="sidebar-home"
              onClick={onOpenHome}
            >
              {t("shell.view.workspaceHome")}
            </NavItem>
            <NavItem
              icon={MessageSquarePlus}
              active={false}
              data-testid="sidebar-new-chat"
              onClick={() => {
                requestChatHistoryReset();
                onOpenChat(null);
              }}
            >
              {t("shell.sidebar.newChat")}
            </NavItem>
            <NavItem
              icon={Inbox}
              active={view === "inbox"}
              data-testid="sidebar-inbox"
              aria-label={
                inboxCount > 0
                  ? `${t("shell.sidebar.inbox")}: ${t("shell.sidebar.inboxCount", { count: inboxCount })}`
                  : t("shell.sidebar.inbox")
              }
              onClick={onOpenInbox}
            >
              <span className="flex-1">{t("shell.view.inbox")}</span>
              {inboxCount > 0 ? (
                <span
                  data-testid="sidebar-inbox-count"
                  className="text-[length:var(--kern-font-size-sm)] font-medium tabular-nums text-[var(--kern-color-warning)]"
                >
                  {inboxCount}
                </span>
              ) : null}
            </NavItem>
          </nav>

          <div className="flex min-h-0 flex-1 flex-col gap-[var(--kern-space-4)] overflow-y-auto pb-[var(--kern-space-3)]">
            <SidebarFeatures
              workspaceId={activeWorkspaceId}
              focusedFeatureId={view === "feature" ? focusedFeatureId : null}
              onOpenFeature={onOpenFeature}
            />
            <SidebarChats
              workspaceId={activeWorkspaceId}
              chatOpen={view === "chat"}
              onOpenChat={onOpenChat}
            />
          </div>
        </>
      ) : (
        <div className="flex-1" />
      )}

      <div className="flex flex-col gap-[var(--kern-space-2)] border-t border-[var(--kern-color-border)] py-[var(--kern-space-2)]">
        {activeWorkspaceId !== null ? (
          <NavItem
            icon={Settings}
            active={view === "workspace-settings"}
            aria-label={t("shell.sidebar.workspaceSettings")}
            onClick={onOpenSettings}
          >
            {t("shell.view.workspaceSettings")}
          </NavItem>
        ) : null}
        <div className="flex flex-col gap-[var(--kern-space-1)] px-[var(--kern-space-4)] pb-[var(--kern-space-1)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
          <ConnectionStatus />
          <span>{environmentLabel}</span>
        </div>
      </div>
    </aside>
  );
}

function SectionHeading({ id, children }: { id: string; children: ReactNode }) {
  return (
    <h2
      id={id}
      className="font-[family-name:var(--kern-font-sans)] text-[length:var(--kern-font-size-xs)] font-medium tracking-normal text-[var(--kern-color-text-muted)]"
    >
      {children}
    </h2>
  );
}

function SidebarFeatures({
  workspaceId,
  focusedFeatureId,
  onOpenFeature,
}: {
  workspaceId: string;
  focusedFeatureId: string | null;
  onOpenFeature: (featureId: string) => void;
}) {
  const { t } = useI18n();
  const { features, loading } = useFeatures(workspaceId);
  const open = features
    .filter(
      (feature) =>
        !FINISHED.has(feature.status) || feature.id === focusedFeatureId,
    )
    .sort((left, right) => right.updatedAt.localeCompare(left.updatedAt))
    .slice(0, MAX_SIDEBAR_FEATURES);

  return (
    <section
      aria-labelledby="sidebar-features-heading"
      className="flex flex-col gap-[var(--kern-space-1)]"
    >
      <div className="flex h-7 items-center px-[var(--kern-space-4)]">
        <SectionHeading id="sidebar-features-heading">
          {t("shell.sidebar.features")}
        </SectionHeading>
      </div>
      {open.length === 0 && !loading ? (
        <p className="px-[var(--kern-space-4)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
          {t("shell.sidebar.featuresEmpty")}
        </p>
      ) : (
        <ul className="flex flex-col">
          {open.map((feature) => (
            <li key={feature.id}>
              <button
                type="button"
                data-testid="sidebar-feature"
                aria-current={
                  feature.id === focusedFeatureId ? "page" : undefined
                }
                title={`${feature.title} · ${t(featureStatusKey(feature.status))}`}
                onClick={() => onOpenFeature(feature.id)}
                className={itemClass(feature.id === focusedFeatureId)}
              >
                <span
                  aria-hidden
                  className={`h-1.5 w-1.5 shrink-0 rounded-[var(--kern-radius-full)] ${STATUS_DOT_CLASSES[featureStatusTone(feature.status)]}`}
                />
                <span className="truncate">{feature.title}</span>
                <span className="sr-only">
                  {t(featureStatusKey(feature.status))}
                </span>
              </button>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

function SidebarChats({
  workspaceId,
  chatOpen,
  onOpenChat,
}: {
  workspaceId: string;
  chatOpen: boolean;
  onOpenChat: (chatId: string | null) => void;
}) {
  const { t } = useI18n();
  const chatFilter = useSidebarChatFilter();
  const activeChatId = useActiveChatId();
  const archived = chatFilter === "archived";
  const chats = useChats(workspaceId, archived);
  const visibleChats = archived ? chats.archivedChats : chats.activeChats;

  return (
    <section
      aria-labelledby="sidebar-chats-heading"
      className="flex flex-col gap-[var(--kern-space-1)]"
    >
      <div className="flex h-7 items-center justify-between pl-[var(--kern-space-4)] pr-[var(--kern-space-2)]">
        <SectionHeading id="sidebar-chats-heading">
          {t("shell.sidebar.chats")}
        </SectionHeading>
        <Toggle
          aria-label={t("shell.sidebar.archivedChats")}
          title={t("shell.sidebar.archivedChats")}
          pressed={archived}
          onPressedChange={(pressed) =>
            setSidebarChatFilter(pressed ? "archived" : "active")
          }
          className="h-7 w-7 px-0!"
        >
          <Archive aria-hidden size={14} strokeWidth={1.75} />
        </Toggle>
      </div>
      {chats.loading ? (
        <p className="px-[var(--kern-space-4)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
          {t("shell.sidebar.loadingChats")}
        </p>
      ) : null}
      {chats.error !== null ? (
        <p
          role="alert"
          className="px-[var(--kern-space-4)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t(chats.error)}
        </p>
      ) : null}
      {!chats.loading && visibleChats.length === 0 ? (
        <p className="px-[var(--kern-space-4)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
          {archived
            ? t("shell.sidebar.noArchivedChats")
            : t("shell.sidebar.noActiveChats")}
        </p>
      ) : (
        <ul className="flex flex-col">
          {visibleChats.map((chat) => {
            const selected = chatOpen && chat.id === activeChatId;
            return (
              <li key={chat.id} className="group relative">
                <button
                  type="button"
                  data-testid="sidebar-chat-button"
                  aria-current={selected ? "page" : undefined}
                  onClick={() => {
                    requestChatHistoryReset();
                    onOpenChat(chat.id);
                  }}
                  className={`${itemClass(selected)} group-focus-within:pr-10 group-hover:pr-10`}
                >
                  <span className="truncate">{chat.title}</span>
                </button>
                {chat.status !== "archived" ? (
                  <button
                    type="button"
                    aria-label={t("shell.sidebar.archiveChatAria", {
                      title: chat.title,
                    })}
                    title={t("shell.sidebar.archiveChat")}
                    disabled={chats.archivingId === chat.id}
                    onClick={() => void chats.archiveChat(chat.id)}
                    className="kern-focus-ring absolute right-[var(--kern-space-2)] top-1 flex h-6 w-6 cursor-pointer items-center justify-center rounded-[var(--kern-radius-sm)] text-[var(--kern-color-text-muted)] opacity-0 hover:text-[var(--kern-color-text)] focus-visible:opacity-100 group-focus-within:opacity-100 group-hover:opacity-100 disabled:cursor-not-allowed"
                  >
                    <Archive aria-hidden size={14} strokeWidth={1.75} />
                  </button>
                ) : null}
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}
