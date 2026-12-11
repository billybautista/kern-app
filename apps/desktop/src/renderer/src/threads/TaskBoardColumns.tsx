import { Hash } from "lucide-react";
import type { BoardCard } from "protocol-ts";
import { Badge } from "ui";
import { useI18n } from "../i18n";
import { useBoard } from "../kernd-data";
import { BoardCardAgents } from "./BoardCardAgents";
import { BoardCardCrew } from "./BoardCardCrew";
import { BOARD_COLUMN_TONES, BOARD_COLUMNS, WaitNote } from "./SessionBoard";
import { StageDeliveryPanel } from "./StageDeliveryPanel";

function TaskBoardCard({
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
  const repos = card.repoIds.flatMap((id) => repoNames.get(id) ?? []);
  const subtasks =
    card.subtasksTotal > 0
      ? t("feature.tasks.count", {
          done: card.subtasksDone,
          total: card.subtasksTotal,
        })
      : null;
  return (
    <button
      type="button"
      data-testid="board-card"
      data-feature-id={card.feature.id}
      data-column={card.column}
      draggable={false}
      onClick={onOpen}
      aria-current={open ? "true" : undefined}
      className={`kern-focus-ring flex w-full cursor-pointer flex-col items-start gap-[var(--kern-space-2)] rounded-[var(--kern-radius-xl)] border bg-[var(--kern-color-surface)] px-[var(--kern-space-5)] py-[var(--kern-space-4)] text-left transition-colors ${
        open
          ? "border-[var(--kern-color-border-strong)]"
          : "border-transparent hover:border-[var(--kern-color-border-strong)]"
      }`}
    >
      <span className="break-words text-[length:var(--kern-font-size-lg)] font-medium leading-snug">
        {card.feature.title}
      </span>
      {card.stepLabel != null &&
      card.column !== "done" &&
      (card.agents ?? []).length === 0 ? (
        <span
          data-testid="board-card-step"
          className="flex items-center gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-md)]"
        >
          <span
            aria-hidden
            className="size-2 shrink-0 rounded-[var(--kern-radius-full)] bg-[var(--kern-color-accent-text)]"
          />
          {card.stepLabel}
        </span>
      ) : null}
      <BoardCardCrew card={card} />
      <BoardCardAgents card={card} />
      <span className="flex w-full min-w-0 flex-wrap items-center justify-between gap-x-[var(--kern-space-2)] gap-y-[var(--kern-space-2)] text-[length:var(--kern-font-size-md)] text-[var(--kern-color-text-muted)]">
        {repos.length > 0 || subtasks !== null ? (
          <span className="flex min-w-0 flex-wrap items-center gap-x-[var(--kern-space-3)]">
            {repos.map((name) => (
              <span key={name} className="flex items-center gap-0.5">
                <Hash aria-hidden size={13} strokeWidth={1.75} />
                {name}
              </span>
            ))}
            {subtasks !== null ? <span>{subtasks}</span> : null}
          </span>
        ) : null}
      </span>
      {card.waitingFor != null ? (
        <WaitNote waitingFor={card.waitingFor} size="md" />
      ) : null}
      {card.feature.status === "cancelled" ? (
        <Badge tone="neutral">{t("feature.status.cancelled")}</Badge>
      ) : null}
    </button>
  );
}

/** The tasks of a session as kanban columns, for the panel in full view. */
export function TaskBoardColumns({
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

  return (
    <div
      data-testid="board-page"
      className="flex flex-col gap-[var(--kern-space-8)] p-[var(--kern-space-6)]"
    >
      <header className="flex max-w-3xl flex-col gap-[var(--kern-space-3)]">
        <h1 className="font-[family-name:var(--kern-font-plan)] text-[length:var(--kern-font-size-3xl)] font-semibold leading-9 tracking-tight">
          {t("board.page.heading")}
        </h1>
        {/* The pull requests open from here once every task is integrated. */}
        <StageDeliveryPanel threadId={threadId} />
      </header>
      {board.error !== null ? (
        <p
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t(board.error)}
        </p>
      ) : null}
      <div className="grid auto-cols-[minmax(14rem,1fr)] grid-flow-col gap-[var(--kern-space-5)] overflow-x-auto pb-[var(--kern-space-2)]">
        {BOARD_COLUMNS.map((column) => {
          const cards = board.cards.filter((card) => card.column === column.id);
          return (
            <section
              key={column.id}
              data-testid="board-column"
              data-column={column.id}
              aria-labelledby={`board-page-column-${column.id}`}
              className="flex min-h-48 flex-col gap-[var(--kern-space-3)]"
            >
              <h3
                id={`board-page-column-${column.id}`}
                className={`flex h-10 items-center gap-[var(--kern-space-2)] px-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)] font-medium text-[var(--kern-color-text-muted)]`}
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
              {cards.length > 0 ? (
                <ul className="flex flex-col gap-[var(--kern-space-3)]">
                  {cards.map((card) => (
                    <li key={card.feature.id}>
                      <TaskBoardCard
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
    </div>
  );
}
