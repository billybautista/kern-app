import type { BoardCard, BoardColumnInfo, BoardWaitInfo } from "protocol-ts";
import { Badge, type BadgeTone } from "ui";
import { type I18nKey, useI18n } from "../i18n";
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
  merge: { labelKey: "board.wait.merge", tone: "warning" },
  pull_request_closed: {
    labelKey: "board.wait.pullRequestClosed",
    tone: "danger",
  },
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
