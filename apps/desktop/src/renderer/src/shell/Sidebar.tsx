import {
  Check,
  ChevronDown,
  ChevronsUpDown,
  CircleAlert,
  CircleCheck,
  CircleHelp,
  CircleX,
  Ellipsis,
  Folder,
  LoaderCircle,
  type LucideIcon,
  PanelLeft,
  Plus,
  Settings,
  Trash2,
} from "lucide-react";
import type {
  HumanTaskItem,
  ProjectInfo,
  ThreadInfo,
  WorkspaceSummary,
} from "protocol-ts";
import { type ReactNode, useState } from "react";
import { Menu, ResizablePanel } from "ui";
import { ConnectionStatus } from "../ConnectionStatus";
import { ProviderIcon } from "../chat/ProviderIcon";
import { featureStatusKey } from "../features/feature-status";
import { useI18n } from "../i18n";
import type { UseThreadsResult } from "../kernd-data";
import { DeleteProjectDialog } from "../projects/DeleteProjectDialog";
import { ProjectDialog } from "../projects/ProjectDialog";
import {
  SIDEBAR_MAX_WIDTH,
  SIDEBAR_MIN_WIDTH,
  sidebarWidthStore,
  toggleSidebarCollapsed,
  useSidebarCollapsed,
} from "../state/layout-store";
import { usePersistedStore } from "../state/persisted-store";
import { DeleteThreadDialog } from "../threads/DeleteThreadDialog";
import {
  type ThreadActivity,
  threadActivity,
} from "../threads/thread-activity";
import { currentTask, threadWaitsForUser } from "../threads/thread-state";
import type { ShellView } from "./TopBar";
import { threadAgeLabel } from "./thread-age";
import { useWindowFullscreen } from "./use-window-fullscreen";

const NOTE =
  "px-[var(--kern-space-4)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]";

const ICON_BUTTON =
  "kern-focus-ring flex h-6 w-6 shrink-0 cursor-pointer items-center justify-center rounded-[var(--kern-radius-sm)] text-[var(--kern-color-text-muted)] hover:text-[var(--kern-color-text)]";

function itemClass(active: boolean): string {
  return `kern-focus-ring mx-[var(--kern-space-2)] flex h-9 w-[calc(100%-var(--kern-space-4))] min-w-0 cursor-pointer items-center gap-[var(--kern-space-3)] rounded-[var(--kern-radius-md)] border pl-[var(--kern-space-3)] pr-[var(--kern-space-3)] text-left text-[length:var(--kern-font-size-md)] transition-colors ${
    active
      ? "border-transparent bg-[color-mix(in_srgb,var(--kern-color-text)_10%,transparent)] text-[var(--kern-color-text)]"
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
      <Icon aria-hidden size={16} strokeWidth={1.75} className="shrink-0" />
      {children}
    </button>
  );
}

function RailButton({
  icon: Icon,
  label,
  onClick,
  active = false,
  testId,
}: {
  icon: LucideIcon;
  label: string;
  onClick: () => void;
  active?: boolean;
  testId?: string;
}) {
  return (
    <button
      type="button"
      data-testid={testId}
      aria-label={label}
      title={label}
      aria-current={active ? "page" : undefined}
      onClick={onClick}
      className={`kern-focus-ring relative flex size-7 shrink-0 cursor-pointer items-center justify-center rounded-[var(--kern-radius-sm)] ${
        active
          ? "bg-[var(--kern-color-accent-soft)] text-[var(--kern-color-text)]"
          : "text-[var(--kern-color-text-muted)] hover:bg-[var(--kern-color-border)] hover:text-[var(--kern-color-text)]"
      }`}
    >
      <Icon aria-hidden size={15} strokeWidth={1.75} />
    </button>
  );
}

export interface SidebarProps {
  workspaces: readonly WorkspaceSummary[];
  activeWorkspaceId: string | null;
  view: ShellView;
  work: UseThreadsResult;
  openThreadId: string | null;
  environmentLabel: string;
  onSelectWorkspace: (workspaceId: string) => void;
  onCreateWorkspace: () => void;
  onOpenSettings: () => void;
  onOpenProject: (project: ProjectInfo) => void;
  openProjectId: string | null;
  onNewThread: (project: ProjectInfo) => void;
  onOpenThread: (thread: ThreadInfo) => void;
  /** A session was deleted for good; the app leaves it if it was on screen. */
  onThreadDeleted: (thread: ThreadInfo) => void;
  /** What waits for the user in the active workspace. */
  inboxTasks: readonly HumanTaskItem[];
  "data-testid"?: string | undefined;
}

export function Sidebar({
  workspaces,
  activeWorkspaceId,
  view,
  work,
  openThreadId,
  environmentLabel,
  onSelectWorkspace,
  onCreateWorkspace,
  onOpenSettings,
  onOpenProject,
  openProjectId,
  onNewThread,
  onOpenThread,
  onThreadDeleted,
  inboxTasks,
  "data-testid": testId,
}: SidebarProps) {
  const { t } = useI18n();
  const collapsed = useSidebarCollapsed();
  const fullscreen = useWindowFullscreen();
  const width = usePersistedStore(sidebarWidthStore);
  const activeWorkspace =
    workspaces.find((ws) => ws.id === activeWorkspaceId) ?? null;

  // Hidden: only the button to bring it back stays, beside the traffic lights.
  if (collapsed) {
    return (
      <div
        data-testid={testId}
        data-collapsed="true"
        className={`app-no-drag fixed top-2 z-50 ${fullscreen ? "left-3" : "left-20"}`}
      >
        <RailButton
          icon={PanelLeft}
          label={t("shell.sidebar.expand")}
          testId="sidebar-toggle"
          onClick={toggleSidebarCollapsed}
        />
      </div>
    );
  }

  return (
    <ResizablePanel
      side="left"
      width={width}
      minWidth={SIDEBAR_MIN_WIDTH}
      maxWidth={SIDEBAR_MAX_WIDTH}
      ariaLabel={t("shell.sidebar.resizeAria")}
      onWidthChange={sidebarWidthStore.set}
      className="bg-[var(--kern-color-sidebar)]!"
      data-testid={testId}
    >
      <div
        className={`app-drag-region flex h-11 shrink-0 items-center gap-[var(--kern-space-1)] pr-[var(--kern-space-2)] ${
          fullscreen ? "pl-3" : "pl-20"
        }`}
      >
        <span className="app-no-drag flex">
          <RailButton
            icon={PanelLeft}
            label={t("shell.sidebar.collapse")}
            testId="sidebar-toggle"
            onClick={toggleSidebarCollapsed}
          />
        </span>
        <h1 className="pl-[var(--kern-space-2)] text-[length:var(--kern-font-size-lg)] font-semibold text-[var(--kern-color-text)]">
          {t("app.name")}
        </h1>
      </div>
      <div className="p-[var(--kern-space-2)]">
        <Menu.Root>
          <Menu.Trigger asChild>
            <button
              type="button"
              data-testid="sidebar-workspace-menu"
              aria-label={t("shell.sidebar.switchWorkspace", {
                name: activeWorkspace?.name ?? t("shell.sidebar.noWorkspaces"),
              })}
              className="kern-focus-ring flex h-9 w-full cursor-pointer items-center justify-between gap-[var(--kern-space-2)] rounded-[var(--kern-radius-md)] px-[var(--kern-space-2)] text-left text-[length:var(--kern-font-size-md)] font-medium text-[var(--kern-color-text)] hover:bg-[var(--kern-color-border)]"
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
        <div className="flex min-h-0 flex-1 flex-col gap-[var(--kern-space-4)] overflow-y-auto pb-[var(--kern-space-3)]">
          <SidebarProjects
            key={activeWorkspaceId}
            workspaceId={activeWorkspaceId}
            work={work}
            inboxTasks={inboxTasks}
            openThreadId={view === "thread" ? openThreadId : null}
            openProjectId={view === "project" ? openProjectId : null}
            onOpenProject={onOpenProject}
            onNewThread={onNewThread}
            onOpenThread={onOpenThread}
            onThreadDeleted={onThreadDeleted}
          />
        </div>
      ) : (
        <div className="flex-1" />
      )}

      <div className="flex flex-col gap-[var(--kern-space-2)] py-[var(--kern-space-2)]">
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
    </ResizablePanel>
  );
}

export const ACTIVITY_STYLES = {
  working: {
    icon: LoaderCircle,
    tone: "text-[var(--kern-color-info)]",
    soft: "bg-[color-mix(in_srgb,var(--kern-color-info)_18%,transparent)]",
    spin: true,
    pill: false,
  },
  blocked: {
    icon: CircleX,
    tone: "text-[var(--kern-color-danger)]",
    soft: "bg-[color-mix(in_srgb,var(--kern-color-danger)_18%,transparent)]",
    spin: false,
    pill: true,
  },
  approval: {
    icon: CircleAlert,
    tone: "text-[var(--kern-color-warning)]",
    soft: "bg-[color-mix(in_srgb,var(--kern-color-warning)_20%,transparent)]",
    spin: false,
    pill: true,
  },
  question: {
    icon: CircleHelp,
    tone: "text-[var(--kern-color-warning)]",
    soft: "bg-[color-mix(in_srgb,var(--kern-color-warning)_20%,transparent)]",
    spin: false,
    pill: true,
  },
  failed: {
    icon: CircleX,
    tone: "text-[var(--kern-color-danger)]",
    soft: "bg-[color-mix(in_srgb,var(--kern-color-danger)_18%,transparent)]",
    spin: false,
    pill: false,
  },
  done: {
    icon: CircleCheck,
    tone: "text-[var(--kern-color-success)]",
    soft: "bg-[color-mix(in_srgb,var(--kern-color-success)_18%,transparent)]",
    spin: false,
    pill: false,
  },
} as const;

/** What waits for the user gets a labelled pill; the rest is a coloured badge. */
function ThreadActivityIcon({ activity }: { activity: ThreadActivity }) {
  const { t } = useI18n();
  const { icon: Icon, tone, soft, spin } = ACTIVITY_STYLES[activity];
  const label = t(`thread.activity.${activity}`);
  return (
    <span
      data-testid="sidebar-thread-activity"
      data-activity={activity}
      title={label}
      className={`flex size-5 shrink-0 items-center justify-center rounded-[var(--kern-radius-full)] group-focus-within:hidden group-hover:hidden ${soft} ${tone}`}
    >
      <Icon
        aria-hidden
        size={13}
        strokeWidth={2}
        className={spin ? "animate-spin" : undefined}
      />
      <span className="sr-only">{label}</span>
    </span>
  );
}

function SidebarThread({
  thread,
  selected,
  waits,
  onOpen,
  onDeleted,
}: {
  thread: ThreadInfo;
  selected: boolean;
  waits: boolean;
  onOpen: () => void;
  onDeleted: () => void;
}) {
  const { t } = useI18n();
  const [deleting, setDeleting] = useState(false);
  const status = currentTask(thread)?.status ?? null;
  const lastProvider = thread.providers?.at(-1);
  const activity = threadActivity(thread, waits);
  const emptyDot = (
    <span
      aria-hidden
      className="h-1.5 w-1.5 shrink-0 rounded-[var(--kern-radius-full)] border border-[var(--kern-color-border-strong)]"
    />
  );
  return (
    <li className="kern-enter group relative">
      <button
        type="button"
        data-testid="sidebar-thread"
        data-thread-id={thread.id}
        data-waits={waits ? "true" : "false"}
        aria-current={selected ? "page" : undefined}
        aria-label={thread.title}
        title={
          status === null
            ? thread.title
            : `${thread.title} · ${t(featureStatusKey(status))}`
        }
        onClick={onOpen}
        className={`${itemClass(selected)} relative h-auto! py-1.5 text-[length:var(--kern-font-size-sm)]! group-focus-within:pr-10 group-hover:pr-10`}
      >
        {selected ? (
          <span
            aria-hidden
            className="absolute top-1/2 left-0 h-5 w-[3px] -translate-y-1/2 rounded-[var(--kern-radius-full)] bg-[var(--kern-color-accent-text)]"
          />
        ) : null}
        {lastProvider !== undefined ? (
          <span
            data-testid="sidebar-thread-providers"
            className="flex shrink-0 items-center"
          >
            <ProviderIcon provider={lastProvider} size={14} />
          </span>
        ) : (
          emptyDot
        )}
        <span className="flex min-w-0 flex-1 flex-col gap-0.5">
          <span className="truncate">{thread.title}</span>
          <span
            data-testid="sidebar-thread-age"
            className="truncate text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]"
          >
            {activity !== null && ACTIVITY_STYLES[activity].pill ? (
              <span className={`font-medium ${ACTIVITY_STYLES[activity].tone}`}>
                {t(`thread.activity.${activity}`)}
                {" · "}
              </span>
            ) : null}
            {threadAgeLabel(thread.updatedAt, t)}
          </span>
        </span>
        {activity === null || activity === "done" ? null : (
          <ThreadActivityIcon activity={activity} />
        )}
      </button>
      <button
        type="button"
        data-testid="sidebar-thread-delete"
        aria-label={t("shell.sidebar.deleteChatAria", { title: thread.title })}
        title={t("shell.sidebar.deleteChat")}
        onClick={() => setDeleting(true)}
        className={`${ICON_BUTTON} absolute right-[var(--kern-space-4)] top-1.5 opacity-0 focus-visible:opacity-100 group-focus-within:opacity-100 group-hover:opacity-100`}
      >
        <Trash2 aria-hidden size={14} strokeWidth={1.75} />
      </button>
      <DeleteThreadDialog
        thread={thread}
        open={deleting}
        onOpenChange={setDeleting}
        onDeleted={onDeleted}
      />
    </li>
  );
}

function SidebarProject({
  project,
  threads,
  openThreadId,
  selected,
  inboxTasks,
  onOpenProject,
  onNewThread,
  onOpenThread,
  onThreadDeleted,
  onDeleted,
}: {
  project: ProjectInfo;
  threads: readonly ThreadInfo[];
  openThreadId: string | null;
  selected: boolean;
  onOpenProject: () => void;
  inboxTasks: readonly HumanTaskItem[];
  onNewThread: () => void;
  onOpenThread: (thread: ThreadInfo) => void;
  onThreadDeleted: (thread: ThreadInfo) => void;
  /** The project itself was deleted. */
  onDeleted: () => void;
}) {
  const { t } = useI18n();
  const [collapsed, setCollapsed] = useState(false);
  const [editing, setEditing] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const own = threads.filter(
    (thread) => thread.projectId === project.id && !thread.archived,
  );
  const waits = (thread: ThreadInfo): boolean =>
    threadWaitsForUser(thread, inboxTasks);
  return (
    <section
      data-testid="sidebar-project"
      data-project-id={project.id}
      aria-label={project.name}
      className="mb-[var(--kern-space-3)] flex flex-col"
    >
      <div className="relative">
        <button
          type="button"
          data-testid="sidebar-project-open"
          aria-current={selected ? "page" : undefined}
          onClick={() => {
            setCollapsed(false);
            onOpenProject();
          }}
          className={`${itemClass(selected)} pr-16! font-semibold text-[var(--kern-color-text)]!`}
        >
          <Folder
            aria-hidden
            size={16}
            strokeWidth={1.75}
            className="shrink-0 text-[var(--kern-color-text)]"
          />
          <span className="truncate">{project.name}</span>
        </button>
        <button
          type="button"
          data-testid="sidebar-project-toggle"
          aria-expanded={!collapsed}
          aria-label={t(
            collapsed
              ? "shell.sidebar.expandProject"
              : "shell.sidebar.collapseProject",
            { name: project.name },
          )}
          onClick={() => setCollapsed(!collapsed)}
          className={`${ICON_BUTTON} absolute right-[var(--kern-space-4)] top-1.5`}
        >
          <ChevronDown
            aria-hidden
            size={16}
            strokeWidth={1.75}
            className={`transition-transform ${collapsed ? "-rotate-90" : ""}`}
          />
        </button>
        <Menu.Root>
          <Menu.Trigger asChild>
            <button
              type="button"
              data-testid="sidebar-project-menu"
              aria-label={t("project.actions", { name: project.name })}
              className={`${ICON_BUTTON} absolute right-[calc(var(--kern-space-4)+28px)] top-1.5`}
            >
              <Ellipsis aria-hidden size={16} strokeWidth={1.75} />
            </button>
          </Menu.Trigger>
          <Menu.Content align="start">
            <Menu.Item onSelect={onNewThread}>
              {t("shell.sidebar.newChat")}
            </Menu.Item>
            <Menu.Item onSelect={() => setEditing(true)}>
              {t("project.edit")}
            </Menu.Item>
            {project.isGeneral ? null : (
              <Menu.Item
                className="text-[var(--kern-color-danger)]"
                onSelect={() => setDeleting(true)}
              >
                {t("project.delete")}
              </Menu.Item>
            )}
          </Menu.Content>
        </Menu.Root>
        <ProjectDialog
          open={editing}
          onOpenChange={setEditing}
          workspaceId={project.workspaceId}
          project={project}
          onSaved={() => {}}
        />
        <DeleteProjectDialog
          project={project}
          open={deleting}
          onOpenChange={setDeleting}
          onDeleted={onDeleted}
        />
      </div>
      {collapsed ? null : (
        <div className="flex flex-col">
          {own.length > 0 ? (
            <ul className="flex flex-col">
              {own.map((thread) => (
                <SidebarThread
                  key={thread.id}
                  thread={thread}
                  selected={thread.id === openThreadId}
                  waits={waits(thread)}
                  onOpen={() => onOpenThread(thread)}
                  onDeleted={() => onThreadDeleted(thread)}
                />
              ))}
            </ul>
          ) : null}
          {
            <button
              type="button"
              data-testid="sidebar-project-new-thread"
              aria-label={t("project.newThreadIn", { name: project.name })}
              onClick={onNewThread}
              className={`${itemClass(false)} gap-[var(--kern-space-2)]!`}
            >
              <Plus
                aria-hidden
                size={14}
                strokeWidth={1.75}
                className="shrink-0"
              />
              {t("shell.sidebar.newChat")}
            </button>
          }
        </div>
      )}
    </section>
  );
}

function SidebarProjects({
  workspaceId,
  work,
  inboxTasks,
  openThreadId,
  openProjectId,
  onOpenProject,
  onNewThread,
  onOpenThread,
  onThreadDeleted,
}: {
  workspaceId: string;
  work: UseThreadsResult;
  inboxTasks: readonly HumanTaskItem[];
  openThreadId: string | null;
  openProjectId: string | null;
  onOpenProject: (project: ProjectInfo) => void;
  onNewThread: (project: ProjectInfo) => void;
  onOpenThread: (thread: ThreadInfo) => void;
  onThreadDeleted: (thread: ThreadInfo) => void;
}) {
  const { t } = useI18n();
  const [creating, setCreating] = useState(false);
  const withoutProjects =
    !work.loading &&
    work.error === null &&
    work.projects.every((project) => project.isGeneral);
  // General only holds what was started without a project.
  const projects = work.projects.filter(
    (project) =>
      !project.isGeneral ||
      work.threads.some(
        (thread) => thread.projectId === project.id && !thread.archived,
      ),
  );

  return (
    <section
      aria-labelledby="sidebar-projects-heading"
      className="flex flex-col gap-[var(--kern-space-2)]"
    >
      <div className="flex h-7 items-center pl-[var(--kern-space-4)] pr-[var(--kern-space-2)]">
        <h2
          id="sidebar-projects-heading"
          className="flex-1 font-[family-name:var(--kern-font-sans)] text-[length:var(--kern-font-size-xs)] font-medium tracking-normal text-[var(--kern-color-text-muted)]"
        >
          {t("shell.sidebar.projects")}
        </h2>
        <button
          type="button"
          data-testid="sidebar-new-project"
          aria-label={t("project.create.title")}
          title={t("project.create.title")}
          onClick={() => setCreating(true)}
          className={ICON_BUTTON}
        >
          <Plus aria-hidden size={16} strokeWidth={1.75} />
        </button>
      </div>
      {work.loading ? (
        <p className={NOTE}>{t("shell.sidebar.loadingChats")}</p>
      ) : null}
      {work.error !== null ? (
        <p
          role="alert"
          className="px-[var(--kern-space-4)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t(work.error)}
        </p>
      ) : null}
      {withoutProjects ? (
        <>
          <p className={NOTE}>{t("shell.sidebar.noProjects")}</p>
          <button
            type="button"
            data-testid="sidebar-first-project"
            onClick={() => setCreating(true)}
            className={itemClass(false)}
          >
            <Plus
              aria-hidden
              size={16}
              strokeWidth={1.75}
              className="shrink-0"
            />
            {t("project.form.create")}
          </button>
        </>
      ) : null}
      {projects.map((project) => (
        <SidebarProject
          key={project.id}
          project={project}
          threads={work.threads}
          openThreadId={openThreadId}
          selected={project.id === openProjectId}
          inboxTasks={inboxTasks}
          onOpenProject={() => onOpenProject(project)}
          onNewThread={() => onNewThread(project)}
          onOpenThread={onOpenThread}
          onThreadDeleted={onThreadDeleted}
          onDeleted={() => {}}
        />
      ))}
      <ProjectDialog
        open={creating}
        onOpenChange={setCreating}
        workspaceId={workspaceId}
        project={null}
        onSaved={onNewThread}
      />
    </section>
  );
}
