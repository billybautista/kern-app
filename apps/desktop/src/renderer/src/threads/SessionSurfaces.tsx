import { useEffect, useRef } from "react";
import { useI18n } from "../i18n";
import { useBacklog, useBoard } from "../kernd-data";
import {
  ProjectContextPanel,
  ProjectMemoryPanel,
} from "../projects/ProjectKnowledge";
import { registerSurface } from "../shell/surface-registry";
import { setRightPanelOpen } from "../state/layout-store";
import { selectPanelTab } from "../state/right-panel-focus";
import { PlanView } from "./PlanView";
import { BOARD_COLUMNS, TaskSummary } from "./SessionBoard";

const MUTED =
  "text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]";

function PlanSurface({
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
    <div className="[overflow-wrap:anywhere]">
      <PlanView
        threadId={threadId}
        state={state}
        reload={reload}
        onConfirmed={() => {
          setRightPanelOpen(true);
          selectPanelTab("session-tasks");
        }}
      />
    </div>
  );
}

function TasksSurface({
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

function NoProject() {
  const { t } = useI18n();
  return <p className={MUTED}>{t("session.panel.noProject")}</p>;
}

export interface SessionSurfacesArgs {
  /** Without a session thread there is no plan or task to show. */
  threadId: string | null;
  chatRunning: boolean;
  projectId: string | null;
  openTaskId: string | null;
  repositories: ReadonlyArray<{ id: string; name: string }>;
  onOpenFeature: (featureId: string) => void;
}

/**
 * Puts what belongs to the open session (plan, tasks, and what its project
 * knows) in the tabs of the right panel, beside the changes, files, browser
 * and terminal that are always there. They go away with the session.
 */
export function useSessionSurfaces({
  threadId,
  chatRunning,
  projectId,
  openTaskId,
  repositories,
  onOpenFeature,
}: SessionSurfacesArgs): void {
  const openFeature = useRef(onOpenFeature);
  openFeature.current = onOpenFeature;
  // The list is rebuilt on every render; what matters is what is in it.
  const repositoriesKey = repositories
    .map((repo) => `${repo.id}:${repo.name}`)
    .join("|");

  // biome-ignore lint/correctness/useExhaustiveDependencies: `repositories` is tracked through `repositoriesKey`.
  useEffect(() => {
    const cleanups: Array<() => void> = [];
    if (threadId !== null) {
      cleanups.push(
        registerSurface({
          id: "session-plan",
          titleKey: "session.panel.tab.plan",
          order: 10,
          render: () => (
            <PlanSurface threadId={threadId} chatRunning={chatRunning} />
          ),
        }),
        registerSurface({
          id: "session-tasks",
          titleKey: "session.panel.tab.tasks",
          order: 20,
          render: () => (
            <TasksSurface
              threadId={threadId}
              openTaskId={openTaskId}
              repositories={repositories}
              onOpenFeature={(featureId) => openFeature.current(featureId)}
            />
          ),
        }),
      );
    }
    cleanups.push(
      registerSurface({
        id: "session-context",
        titleKey: "session.panel.tab.context",
        order: 40,
        render: () =>
          projectId !== null ? (
            <ProjectContextPanel projectId={projectId} />
          ) : (
            <NoProject />
          ),
      }),
      registerSurface({
        id: "session-memory",
        titleKey: "session.panel.tab.memory",
        order: 50,
        render: () =>
          projectId !== null ? (
            <ProjectMemoryPanel projectId={projectId} />
          ) : (
            <NoProject />
          ),
      }),
    );
    return () => {
      for (const cleanup of cleanups) {
        cleanup();
      }
    };
  }, [threadId, chatRunning, projectId, openTaskId, repositoriesKey]);
}
