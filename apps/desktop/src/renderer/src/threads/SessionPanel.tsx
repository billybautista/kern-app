import { X } from "lucide-react";
import { Button, ResizablePanel, Tabs } from "ui";
import { type I18nKey, useI18n } from "../i18n";
import { useBacklog, useBoard } from "../kernd-data";
import {
  ProjectContextPanel,
  ProjectMemoryPanel,
} from "../projects/ProjectKnowledge";
import { RepoDiffSurface } from "../repo-view/RepoDiffSurface";
import {
  openSessionPanel,
  SESSION_PANEL_MAX_WIDTH,
  SESSION_PANEL_MIN_WIDTH,
  SESSION_PANEL_TABS,
  type SessionPanelTab,
  sessionPanelOpenStore,
  sessionPanelTabStore,
  sessionPanelWidthStore,
} from "../state/layout-store";
import { usePersistedStore } from "../state/persisted-store";
import { GitCard } from "./GitCard";
import { PlanView } from "./PlanView";
import { BOARD_COLUMNS, TaskSummary } from "./SessionBoard";

const TAB_LABEL_KEYS: Record<SessionPanelTab, I18nKey> = {
  plan: "session.panel.tab.plan",
  tasks: "session.panel.tab.tasks",
  changes: "session.panel.tab.changes",
  context: "session.panel.tab.context",
  memory: "session.panel.tab.memory",
};

const MUTED =
  "text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]";

function PlanTab({
  threadId,
  chatRunning,
}: {
  threadId: string;
  chatRunning: boolean;
}) {
  const { t } = useI18n();
  const { state, reload } = useBacklog(threadId, chatRunning);
  if (state === null || state.versions.length === 0) {
    return <p className={MUTED}>{t("session.panel.plan.empty")}</p>;
  }
  return (
    <PlanView
      threadId={threadId}
      state={state}
      reload={reload}
      onConfirmed={() => openSessionPanel("tasks")}
    />
  );
}

function TasksTab({
  threadId,
  openTaskId,
  repositories,
  onOpenFeature,
}: {
  threadId: string;
  openTaskId: string | null;
  repositories: ReadonlyArray<{ id: string; name: string }>;
  onOpenFeature: (featureId: string) => void;
}) {
  const { t } = useI18n();
  const board = useBoard(threadId);
  const repoNames = new Map(repositories.map((repo) => [repo.id, repo.name]));
  if (board.error === null && board.cards.length === 0) {
    return <p className={MUTED}>{t("session.panel.tasks.empty")}</p>;
  }
  return (
    <div className="flex flex-col gap-[var(--kern-space-5)]">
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
            <h3 className="flex gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] font-medium text-[var(--kern-color-text-muted)]">
              {t(column.labelKey)}
              <span className="tabular-nums">{cards.length}</span>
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
}: SessionPanelProps) {
  const { t } = useI18n();
  const width = usePersistedStore(sessionPanelWidthStore);
  const tab = usePersistedStore(sessionPanelTabStore);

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
      <Tabs.Root
        value={tab}
        onValueChange={(next) => {
          const found = SESSION_PANEL_TABS.find((item) => item === next);
          if (found !== undefined) {
            sessionPanelTabStore.set(found);
          }
        }}
        className="h-full min-h-0 gap-0"
      >
        <div className="flex h-11 shrink-0 items-center justify-between gap-[var(--kern-space-2)] border-b border-[var(--kern-color-border)] px-[var(--kern-space-2)]">
          <Tabs.List
            aria-label={t("session.panel.title")}
            className="min-w-0 self-center! overflow-x-auto"
          >
            {SESSION_PANEL_TABS.map((id) => (
              <Tabs.Trigger
                key={id}
                value={id}
                className="px-[var(--kern-space-2)]!"
              >
                {t(TAB_LABEL_KEYS[id])}
              </Tabs.Trigger>
            ))}
          </Tabs.List>
          <Button
            size="sm"
            variant="ghost"
            className="w-7 shrink-0 px-0!"
            aria-label={t("session.panel.close")}
            title={t("session.panel.close")}
            onClick={() => sessionPanelOpenStore.set(false)}
          >
            <X aria-hidden size={16} strokeWidth={1.75} />
          </Button>
        </div>
        <Tabs.Content
          value="plan"
          className="overflow-y-auto p-[var(--kern-space-4)] [overflow-wrap:anywhere]"
        >
          {threadId !== null ? (
            <PlanTab threadId={threadId} chatRunning={chatRunning} />
          ) : (
            <p className={MUTED}>{t("session.panel.plan.empty")}</p>
          )}
        </Tabs.Content>
        <Tabs.Content
          value="tasks"
          className="overflow-y-auto p-[var(--kern-space-4)]"
        >
          {threadId !== null ? (
            <TasksTab
              threadId={threadId}
              openTaskId={openTaskId}
              repositories={repositories}
              onOpenFeature={onOpenFeature}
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
            <ProjectContextPanel projectId={projectId} />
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
      </Tabs.Root>
    </ResizablePanel>
  );
}
