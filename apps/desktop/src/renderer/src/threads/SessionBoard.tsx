import { Maximize2, X } from "lucide-react";
import type { BoardCard, BoardColumnInfo, BoardWaitInfo } from "protocol-ts";
import { Badge, type BadgeTone, Button, ResizablePanel } from "ui";
import { type I18nKey, useI18n } from "../i18n";
import { useBoard } from "../kernd-data";
import {
  BOARD_MAX_WIDTH,
  BOARD_MIN_WIDTH,
  boardOpenStore,
  boardWidthStore,
} from "../state/layout-store";
import { usePersistedStore } from "../state/persisted-store";
import { BoardCardAgents } from "./BoardCardAgents";

export const BOARD_COLUMNS: ReadonlyArray<{
  id: BoardColumnInfo;
  labelKey: I18nKey;
}> = [
  { id: "backlog", labelKey: "board.column.backlog" },
  { id: "todo", labelKey: "board.column.todo" },
  { id: "in_progress", labelKey: "board.column.inProgress" },
  { id: "review", labelKey: "board.column.review" },
  { id: "done", labelKey: "board.column.done" },
];

export const WAITS: Record<
  BoardWaitInfo,
  { labelKey: I18nKey; tone: BadgeTone }
> = {
  user: { labelKey: "board.wait.user", tone: "warning" },
  dependencies: { labelKey: "board.wait.dependencies", tone: "info" },
  dependency_blocked: {
    labelKey: "board.wait.dependencyBlocked",
    tone: "danger",
  },
  zone: { labelKey: "board.wait.zone", tone: "info" },
  agent_slot: { labelKey: "board.wait.agentSlot", tone: "info" },
  heavy_slot: { labelKey: "board.wait.heavySlot", tone: "info" },
  usage_limit: { labelKey: "board.wait.usageLimit", tone: "info" },
  paused: { labelKey: "board.wait.paused", tone: "neutral" },
  blocked: { labelKey: "board.wait.blocked", tone: "danger" },
  interrupted: { labelKey: "board.wait.interrupted", tone: "warning" },
  failed: { labelKey: "board.wait.failed", tone: "danger" },
};

export function TaskSummary({
  card,
  repoNames,
  open,
  onOpen,
}: {
  card: BoardCard;
  repoNames: ReadonlyMap<string, string>;
  open: boolean;
  onOpen: () => void;
}) {
  const { t } = useI18n();
  const wait = card.waitingFor != null ? WAITS[card.waitingFor] : null;
  const details = [
    ...card.repoIds.flatMap((id) => repoNames.get(id) ?? []),
    ...(card.subtasksTotal > 0
      ? [
          t("feature.tasks.count", {
            done: card.subtasksDone,
            total: card.subtasksTotal,
          }),
        ]
      : []),
  ];
  return (
    <button
      type="button"
      data-testid="board-card"
      data-feature-id={card.feature.id}
      data-column={card.column}
      draggable={false}
      onClick={onOpen}
      aria-current={open ? "true" : undefined}
      className={`kern-focus-ring flex w-full cursor-pointer flex-col items-start gap-[var(--kern-space-2)] rounded-[var(--kern-radius-md)] border bg-[var(--kern-color-bg)] p-[var(--kern-space-3)] text-left transition-colors ${
        open
          ? "border-[var(--kern-color-accent-text)]"
          : "border-[var(--kern-color-border)] hover:border-[var(--kern-color-border-strong)]"
      }`}
    >
      <span className="flex w-full min-w-0 flex-col gap-[var(--kern-space-1)]">
        <span className="break-words">{card.feature.title}</span>
        {card.stepLabel != null &&
        card.column !== "done" &&
        (card.agents ?? []).length === 0 ? (
          <span
            data-testid="board-card-step"
            className="text-[length:var(--kern-font-size-sm)]"
          >
            {card.stepLabel}
          </span>
        ) : null}
        {details.length > 0 ? (
          <span className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
            {details.join(" · ")}
          </span>
        ) : null}
      </span>
      <BoardCardAgents card={card} />
      {wait !== null ? (
        <Badge tone={wait.tone} data-testid="board-card-wait">
          {t(wait.labelKey)}
        </Badge>
      ) : null}
      {card.feature.status === "cancelled" ? (
        <Badge tone="neutral">{t("feature.status.cancelled")}</Badge>
      ) : null}
    </button>
  );
}

/** The tasks of one session, beside its chat. `kernd` moves the cards. */
export function SessionBoard({
  threadId,
  openTaskId,
  repositories,
  onOpenFeature,
  onOpenLarge,
}: {
  threadId: string;
  openTaskId: string | null;
  repositories: ReadonlyArray<{ id: string; name: string }>;
  onOpenFeature: (featureId: string) => void;
  onOpenLarge: () => void;
}) {
  const { t } = useI18n();
  const board = useBoard(threadId);
  const width = usePersistedStore(boardWidthStore);
  const repoNames = new Map(repositories.map((repo) => [repo.id, repo.name]));

  return (
    <ResizablePanel
      side="right"
      width={width}
      minWidth={BOARD_MIN_WIDTH}
      maxWidth={BOARD_MAX_WIDTH}
      ariaLabel={t("board.resizeAria")}
      onWidthChange={boardWidthStore.set}
      data-testid="session-board"
    >
      <div className="flex h-11 shrink-0 items-center justify-between border-b border-[var(--kern-color-border)] pl-[var(--kern-space-4)] pr-[var(--kern-space-2)]">
        <h2 className="text-[length:var(--kern-font-size-md)] font-medium">
          {t("board.title")}
        </h2>
        <div className="flex items-center gap-[var(--kern-space-1)]">
          <Button
            size="sm"
            variant="ghost"
            className="w-7 px-0!"
            data-testid="session-board-open-large"
            aria-label={t("board.openPage")}
            title={t("board.openPage")}
            onClick={onOpenLarge}
          >
            <Maximize2 aria-hidden size={15} strokeWidth={1.75} />
          </Button>
          <Button
            size="sm"
            variant="ghost"
            className="w-7 px-0!"
            data-testid="session-board-close"
            aria-label={t("board.close")}
            title={t("board.close")}
            onClick={() => boardOpenStore.set(false)}
          >
            <X aria-hidden size={16} strokeWidth={1.75} />
          </Button>
        </div>
      </div>
      <div className="flex min-h-0 flex-1 flex-col gap-[var(--kern-space-5)] overflow-y-auto p-[var(--kern-space-4)]">
        {board.error !== null ? (
          <p
            role="alert"
            className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
          >
            {t(board.error)}
          </p>
        ) : null}
        {BOARD_COLUMNS.map((column) => {
          const cards = board.cards.filter((card) => card.column === column.id);
          return (
            <section
              key={column.id}
              data-testid="board-column"
              data-column={column.id}
              aria-labelledby={`board-column-${column.id}`}
              className="flex flex-col gap-[var(--kern-space-2)]"
            >
              <h3
                id={`board-column-${column.id}`}
                className="flex gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] font-medium text-[var(--kern-color-text-muted)]"
              >
                {t(column.labelKey)}
                <span className="tabular-nums">{cards.length}</span>
              </h3>
              {cards.length > 0 ? (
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
              ) : null}
            </section>
          );
        })}
      </div>
    </ResizablePanel>
  );
}
