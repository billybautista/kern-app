import {
  ArrowLeft,
  BookOpen,
  Bot,
  Brain,
  ClipboardList,
  FileDiff,
  ListChecks,
  type LucideIcon,
  Maximize2,
  Minimize2,
  PanelRight,
  Plus,
  SquareCheck,
  Workflow,
  X,
} from "lucide-react";
import { Badge, Button, Menu, ResizablePanel, Tabs } from "ui";
import { type I18nKey, useI18n } from "../i18n";
import { useBacklog, useBoard } from "../kernd-data";
import {
  ProjectContextPanel,
  ProjectMemoryPanel,
} from "../projects/ProjectKnowledge";
import { ProjectTeamRules } from "../projects/ProjectTeamRules";
import { RepoDiffSurface } from "../repo-view/RepoDiffSurface";
import {
  closeSessionPanelTab,
  openSessionPanel,
  SESSION_PANEL_MAX_WIDTH,
  SESSION_PANEL_MIN_WIDTH,
  SESSION_PANEL_TABS,
  type SessionPanelTab,
  sessionDetailsOpenStore,
  sessionPanelFullscreenStore,
  sessionPanelOpenStore,
  sessionPanelOpenTabsStore,
  sessionPanelTabStore,
  sessionPanelWidthStore,
  useSessionPanelTab,
} from "../state/layout-store";
import { usePersistedStore } from "../state/persisted-store";
import { AgentPanelTab } from "../workflow/AgentPanelTab";
import {
  WorkflowView,
  workflowPreparing,
  workflowVersion,
} from "../workflow/WorkflowView";
import { GitCard } from "./GitCard";
import { PlanSummary } from "./PlanSummary";
import { PlanView } from "./PlanView";
import { type PlanPart, partOf, partVersion } from "./plan-anchors";
import type { PlanChat } from "./plan-chat";
import { BOARD_COLUMN_TONES, BOARD_COLUMNS, TaskSummary } from "./SessionBoard";
import { StageDeliveryPanel } from "./StageDeliveryPanel";
import { TaskBoardColumns } from "./TaskBoardColumns";
import { WorkingNotice } from "./WorkingNotice";

const TAB_LABEL_KEYS: Record<SessionPanelTab, I18nKey> = {
  plan: "plan.name.features",
  workflow: "session.panel.tab.workflow",
  technical: "plan.name.technical",
  tasks: "session.panel.tab.tasks",
  changes: "session.panel.tab.changes",
  context: "session.panel.tab.context",
  memory: "session.panel.tab.memory",
  agent: "session.panel.tab.agent",
};

const TAB_ICONS: Record<SessionPanelTab, LucideIcon> = {
  plan: ListChecks,
  workflow: Workflow,
  technical: ClipboardList,
  tasks: SquareCheck,
  changes: FileDiff,
  context: BookOpen,
  memory: Brain,
  agent: Bot,
};

const MUTED =
  "text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]";

function PlanTab({
  threadId,
  chatRunning,
  chat,
  chatBeside,
  part,
}: {
  threadId: string;
  chatRunning: boolean;
  chat: PlanChat | undefined;
  /** The full view: the plan gets a chat of its own at its right. */
  chatBeside: boolean;
  part: PlanPart;
}) {
  const { t } = useI18n();
  const { state, reload } = useBacklog(threadId, chatRunning);
  const latest = state?.versions.at(-1);
  const shown = state === null ? undefined : partVersion(state.versions, part);
  if (state === null || latest === undefined || shown === undefined) {
    const building =
      part === "technical" &&
      state?.running === true &&
      latest !== undefined &&
      partOf(latest) === "technical";
    if (building) {
      return (
        <WorkingNotice className="p-[var(--kern-space-4)]">
          {t("backlog.running")}
        </WorkingNotice>
      );
    }
    return (
      <p className={`p-[var(--kern-space-4)] ${MUTED}`}>
        {t(
          part === "technical"
            ? "session.panel.technical.empty"
            : "session.panel.plan.empty",
        )}
      </p>
    );
  }
  // The Features Plan the user already confirmed reads on its own; the plan
  // that is moving on is changed and confirmed in the Technical Plan.
  if (part === "features" && partOf(latest) !== "features") {
    return (
      <div
        data-testid="plan-features-confirmed"
        className="min-h-0 flex-1 overflow-y-auto p-[var(--kern-space-4)]"
      >
        <div className="mx-auto flex w-full max-w-3xl flex-col gap-[var(--kern-space-4)]">
          <Badge tone="success" className="self-start">
            {t("plan.approved")}
          </Badge>
          <PlanSummary backlog={shown} only="features" />
        </div>
      </div>
    );
  }
  return (
    <PlanView
      threadId={threadId}
      state={state}
      reload={reload}
      onConfirmed={() => openSessionPanel("tasks")}
      fixedFooter
      chat={chat}
      chatBeside={chatBeside}
    />
  );
}

function WorkflowTab({
  threadId,
  chatRunning,
}: {
  threadId: string;
  chatRunning: boolean;
}) {
  const { t } = useI18n();
  const { state, reload } = useBacklog(threadId, chatRunning);
  if (workflowPreparing(state)) {
    return <WorkingNotice>{t("backlog.running.workflow")}</WorkingNotice>;
  }
  if (state === null || workflowVersion(state) === undefined) {
    return <p className={MUTED}>{t("session.panel.workflow.empty")}</p>;
  }
  return <WorkflowView threadId={threadId} state={state} reload={reload} />;
}

function TasksTab({
  threadId,
  openTaskId,
  repositories,
  onOpenFeature,
  fullscreen,
  task,
}: {
  fullscreen: boolean;
  /** A task open in the board's place, with the way back to it. */
  task?: TaskInPanel | undefined;
  threadId: string;
  openTaskId: string | null;
  repositories: ReadonlyArray<{ id: string; name: string }>;
  onOpenFeature: (featureId: string) => void;
}) {
  const { t } = useI18n();
  const board = useBoard(threadId);
  const repoNames = new Map(repositories.map((repo) => [repo.id, repo.name]));
  // In full view the tasks are the board, with room for every column.
  if (fullscreen) {
    return (
      <TaskBoardColumns
        threadId={threadId}
        openTaskId={openTaskId}
        repositories={repositories}
        onOpenFeature={onOpenFeature}
      />
    );
  }
  // An open task takes the board's place instead of adding a column.
  if (task !== undefined) {
    return (
      <div className="flex flex-col gap-[var(--kern-space-2)]">
        <Button
          size="sm"
          variant="ghost"
          data-testid="task-back-to-board"
          className="-ml-[var(--kern-space-2)] self-start"
          onClick={task.onClose}
        >
          <ArrowLeft aria-hidden size={14} strokeWidth={1.75} />
          {t("board.page")}
        </Button>
        <section
          ref={task.slot}
          data-testid="task-thread"
          aria-label={t("session.task.details")}
          className="[overflow-wrap:anywhere]"
        />
      </div>
    );
  }
  if (board.error === null && board.cards.length === 0) {
    return <p className={MUTED}>{t("session.panel.tasks.empty")}</p>;
  }
  return (
    <div className="flex flex-col gap-[var(--kern-space-5)]">
      {/* The pull requests open from here once every task is integrated. */}
      <StageDeliveryPanel threadId={threadId} />
      {board.error !== null ? (
        <p role="alert" className="text-[var(--kern-color-danger)]">
          {t(board.error)}
        </p>
      ) : null}
      {BOARD_COLUMNS.map((column) => {
        const cards = board.cards.filter((card) => card.column === column.id);
        if (cards.length === 0) {
          return null;
        }
        return (
          <section
            key={column.id}
            data-column={column.id}
            className="flex flex-col gap-[var(--kern-space-2)]"
          >
            <h3
              className={`flex items-center gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] font-medium text-[var(--kern-color-text-muted)]`}
            >
              <span
                aria-hidden
                className={`size-1.5 shrink-0 rounded-[var(--kern-radius-full)] bg-current ${BOARD_COLUMN_TONES[column.id]}`}
              />
              <span className="flex-1 truncate">{t(column.labelKey)}</span>
              <span className="tabular-nums text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
                {cards.length}
              </span>
            </h3>
            <ul className="flex flex-col gap-[var(--kern-space-2)]">
              {cards.map((card) => (
                <li key={card.feature.id}>
                  <TaskSummary
                    card={card}
                    repoNames={repoNames}
                    open={card.feature.id === openTaskId}
                    onOpen={() => onOpenFeature(card.feature.id)}
                  />
                </li>
              ))}
            </ul>
          </section>
        );
      })}
    </div>
  );
}

/** Where an open task is drawn in the panel, and how to go back to the board. */
export interface TaskInPanel {
  slot: (element: HTMLElement | null) => void;
  onClose: () => void;
}

export interface SessionPanelProps {
  workspaceId: string;
  threadId: string | null;
  chatRunning: boolean;
  projectId: string | null;
  projectRepoIds: readonly string[] | null;
  /** The task open beside the chat; the changes follow it. */
  openTaskId: string | null;
  repositories: ReadonlyArray<{ id: string; name: string }>;
  onOpenFeature: (featureId: string) => void;
  /** The session's chat, where changes asked from the plan go. */
  planChat?: PlanChat | undefined;
  /** The task open now, drawn in the board's place. */
  task?: TaskInPanel | undefined;
}

/**
 * Everything about the session in one place beside its chat: the plan, the
 * tasks, the changes, and what the project knows (context and memory).
 */
export function SessionPanel({
  workspaceId,
  threadId,
  chatRunning,
  projectId,
  projectRepoIds,
  openTaskId,
  repositories,
  onOpenFeature,
  planChat,
  task,
}: SessionPanelProps) {
  const { t } = useI18n();
  const width = usePersistedStore(sessionPanelWidthStore);
  const fullscreen = usePersistedStore(sessionPanelFullscreenStore);
  const openTabs = usePersistedStore(sessionPanelOpenTabsStore);
  const tab = useSessionPanelTab();
  // The agent tab opens from an agent of the plan, never empty from the menu.
  const closedTabs = SESSION_PANEL_TABS.filter(
    (id) => id !== "agent" && !openTabs.includes(id),
  );

  const content = (
    <Tabs.Root
      value={tab}
      // Working in the panel puts the floating details away.
      onPointerDownCapture={() => sessionDetailsOpenStore.set(false)}
      className="h-full min-h-0 gap-0"
    >
      <div className="flex h-11 shrink-0 items-center justify-between gap-[var(--kern-space-2)] px-[var(--kern-space-2)]">
        <div
          role="tablist"
          aria-label={t("session.panel.title")}
          className="flex min-w-0 items-center gap-[var(--kern-space-1)] overflow-x-auto"
        >
          {openTabs.map((id) => {
            const Icon = TAB_ICONS[id];
            const active = id === tab;
            return (
              <div
                key={id}
                className={`flex h-8 shrink-0 items-center rounded-[var(--kern-radius-lg)] border ${
                  active
                    ? "border-[var(--kern-color-border)] bg-[var(--kern-color-surface)] text-[var(--kern-color-text)]"
                    : "border-transparent text-[var(--kern-color-text-muted)] hover:text-[var(--kern-color-text)]"
                }`}
              >
                <button
                  type="button"
                  role="tab"
                  aria-selected={active}
                  data-testid={`session-panel-tab-${id}`}
                  onClick={() => sessionPanelTabStore.set(id)}
                  className="kern-focus-ring flex h-full cursor-pointer items-center gap-[var(--kern-space-2)] rounded-[var(--kern-radius-lg)] pl-[var(--kern-space-3)] pr-[var(--kern-space-1)] text-[length:var(--kern-font-size-md)]"
                >
                  <Icon aria-hidden size={16} strokeWidth={1.75} />
                  {t(TAB_LABEL_KEYS[id])}
                </button>
                <button
                  type="button"
                  aria-label={t("session.panel.closeTab", {
                    name: t(TAB_LABEL_KEYS[id]),
                  })}
                  onClick={() => closeSessionPanelTab(id)}
                  className="kern-focus-ring mr-[var(--kern-space-1)] flex size-6 cursor-pointer items-center justify-center rounded-[var(--kern-radius-md)] hover:bg-[var(--kern-color-surface)]"
                >
                  <X aria-hidden size={14} strokeWidth={1.75} />
                </button>
              </div>
            );
          })}
          {closedTabs.length > 0 ? (
            <Menu.Root>
              <Menu.Trigger asChild>
                <Button
                  size="sm"
                  variant="ghost"
                  className="w-8 shrink-0 px-0!"
                  aria-label={t("session.panel.addTab")}
                  title={t("session.panel.addTab")}
                >
                  <Plus aria-hidden size={16} strokeWidth={1.75} />
                </Button>
              </Menu.Trigger>
              <Menu.Content align="start">
                {closedTabs.map((id) => (
                  <Menu.Item key={id} onSelect={() => openSessionPanel(id)}>
                    {t(TAB_LABEL_KEYS[id])}
                  </Menu.Item>
                ))}
              </Menu.Content>
            </Menu.Root>
          ) : null}
        </div>
        <div className="flex shrink-0 items-center gap-[var(--kern-space-1)]">
          {fullscreen ? (
            <Button
              size="sm"
              variant="secondary"
              data-testid="session-panel-exit-fullscreen"
              onClick={() => sessionPanelFullscreenStore.set(false)}
            >
              <Minimize2 aria-hidden size={14} strokeWidth={1.75} />
              {t("session.panel.exitFullscreen")}
            </Button>
          ) : (
            <Button
              size="sm"
              variant="ghost"
              className="w-8 px-0!"
              data-testid="session-panel-fullscreen"
              aria-label={t("session.panel.fullscreen")}
              title={t("session.panel.fullscreen")}
              onClick={() => sessionPanelFullscreenStore.set(true)}
            >
              <Maximize2 aria-hidden size={16} strokeWidth={1.75} />
            </Button>
          )}
          <Button
            size="sm"
            variant="ghost"
            className="w-8 shrink-0 bg-[var(--kern-color-surface)]! px-0!"
            aria-label={t("session.panel.close")}
            title={t("session.panel.close")}
            onClick={() => sessionPanelOpenStore.set(false)}
          >
            <PanelRight aria-hidden size={18} strokeWidth={1.75} />
          </Button>
        </div>
      </div>
      <Tabs.Content
        value="plan"
        className="flex min-h-0 flex-col overflow-hidden"
      >
        {threadId !== null ? (
          <PlanTab
            threadId={threadId}
            chatRunning={chatRunning}
            chat={planChat}
            chatBeside={fullscreen}
            part="features"
          />
        ) : (
          <p className={`p-[var(--kern-space-4)] ${MUTED}`}>
            {t("session.panel.plan.empty")}
          </p>
        )}
      </Tabs.Content>
      <Tabs.Content
        value="technical"
        className="flex min-h-0 flex-col overflow-hidden"
      >
        {threadId !== null ? (
          <PlanTab
            threadId={threadId}
            chatRunning={chatRunning}
            chat={planChat}
            chatBeside={fullscreen}
            part="technical"
          />
        ) : (
          <p className={`p-[var(--kern-space-4)] ${MUTED}`}>
            {t("session.panel.technical.empty")}
          </p>
        )}
      </Tabs.Content>
      <Tabs.Content
        value="workflow"
        className="overflow-y-auto p-[var(--kern-space-4)]"
      >
        {threadId !== null ? (
          <WorkflowTab threadId={threadId} chatRunning={chatRunning} />
        ) : (
          <p className={MUTED}>{t("session.panel.workflow.empty")}</p>
        )}
      </Tabs.Content>
      <Tabs.Content
        value="tasks"
        className="overflow-y-auto p-[var(--kern-space-4)]"
      >
        {threadId !== null ? (
          <TasksTab
            fullscreen={fullscreen}
            threadId={threadId}
            openTaskId={openTaskId}
            repositories={repositories}
            onOpenFeature={onOpenFeature}
            task={fullscreen ? undefined : task}
          />
        ) : (
          <p className={MUTED}>{t("session.panel.tasks.empty")}</p>
        )}
      </Tabs.Content>
      <Tabs.Content
        value="changes"
        className="overflow-y-auto p-[var(--kern-space-3)]"
      >
        <GitCard
          repositories={repositories.filter(
            (repo) =>
              projectRepoIds === null || projectRepoIds.includes(repo.id),
          )}
        />
        <RepoDiffSurface
          workspaceId={workspaceId}
          featureId={openTaskId}
          repoIds={projectRepoIds}
        />
      </Tabs.Content>
      <Tabs.Content
        value="context"
        className="overflow-y-auto p-[var(--kern-space-4)]"
      >
        {projectId !== null ? (
          <div className="flex flex-col gap-[var(--kern-space-6)]">
            <ProjectContextPanel projectId={projectId} />
            <ProjectTeamRules workspaceId={workspaceId} projectId={projectId} />
          </div>
        ) : (
          <p className={MUTED}>{t("session.panel.noProject")}</p>
        )}
      </Tabs.Content>
      <Tabs.Content
        value="memory"
        className="overflow-y-auto p-[var(--kern-space-4)]"
      >
        {projectId !== null ? (
          <ProjectMemoryPanel projectId={projectId} />
        ) : (
          <p className={MUTED}>{t("session.panel.noProject")}</p>
        )}
      </Tabs.Content>
      <Tabs.Content
        value="agent"
        className="overflow-y-auto p-[var(--kern-space-4)]"
      >
        {threadId !== null ? (
          <AgentPanelTab threadId={threadId} chatRunning={chatRunning} />
        ) : (
          <p className={MUTED}>{t("session.panel.agent.empty")}</p>
        )}
      </Tabs.Content>
    </Tabs.Root>
  );

  if (fullscreen) {
    return (
      <aside
        data-testid="session-panel"
        className="flex h-full min-h-0 min-w-0 flex-1 flex-col bg-[var(--kern-color-bg)]"
      >
        {content}
      </aside>
    );
  }
  return (
    <ResizablePanel
      side="right"
      width={width}
      minWidth={SESSION_PANEL_MIN_WIDTH}
      maxWidth={SESSION_PANEL_MAX_WIDTH}
      ariaLabel={t("session.panel.resizeAria")}
      onWidthChange={sessionPanelWidthStore.set}
      data-testid="session-panel"
    >
      {content}
    </ResizablePanel>
  );
}
