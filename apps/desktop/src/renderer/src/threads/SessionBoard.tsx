import { Link2, Link2Off } from "lucide-react";
import type { BoardCard, BoardColumnInfo, BoardWaitInfo } from "protocol-ts";
import { Badge, type BadgeTone } from "ui";
import { type I18nKey, useI18n } from "../i18n";
import { BoardCardAgents } from "./BoardCardAgents";
import { BoardCardCrew } from "./BoardCardCrew";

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

/** The colour of each column's dot; its title stays grey. */
export const BOARD_COLUMN_TONES: Record<BoardColumnInfo, string> = {
  backlog: "text-[var(--kern-color-text-muted)]",
  todo: "text-[var(--kern-color-warning)]",
  in_progress: "text-[var(--kern-color-info)]",
  review: "text-[var(--kern-color-accent-text)]",
  done: "text-[var(--kern-color-success)]",
};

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

const NOTE_TONES: Record<BadgeTone, string> = {
  neutral: "text-[var(--kern-color-text-muted)]",
  success: "text-[var(--kern-color-success)]",
  warning: "text-[var(--kern-color-warning)]",
  danger: "text-[var(--kern-color-danger)]",
  info: "text-[var(--kern-color-info)]",
};

/**
 * Why a card is not moving, in a line of its own: an icon and the reason in
 * the colour of its tone, wrapping like any text. Not a badge, which does not
 * wrap and overflowed the narrow cards.
 */
export function WaitNote({
  waitingFor,
  size = "sm",
}: {
  waitingFor: BoardWaitInfo;
  size?: "sm" | "md";
}) {
  const { t } = useI18n();
  const wait = WAITS[waitingFor];
  const Icon =
    waitingFor === "dependency_blocked"
      ? Link2Off
      : waitingFor === "dependencies"
        ? Link2
        : null;
  return (
    <span
      data-testid="board-card-wait"
      className={`flex w-full items-start gap-[var(--kern-space-2)] leading-snug ${NOTE_TONES[wait.tone]} ${
        size === "md"
          ? "text-[length:var(--kern-font-size-sm)]"
          : "text-[length:var(--kern-font-size-xs)]"
      }`}
    >
      {Icon !== null ? (
        <Icon
          aria-hidden
          size={14}
          strokeWidth={1.75}
          className="mt-px shrink-0"
        />
      ) : (
        <span
          aria-hidden
          className="mt-[0.4em] size-1.5 shrink-0 rounded-[var(--kern-radius-full)] bg-current"
        />
      )}
      <span className="min-w-0">{t(wait.labelKey)}</span>
    </span>
  );
}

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
      className={`kern-focus-ring flex w-full cursor-pointer flex-col items-start gap-[var(--kern-space-2)] rounded-[var(--kern-radius-lg)] border bg-[var(--kern-color-surface)] p-[var(--kern-space-3)] text-left transition-colors ${
        open
          ? "border-[var(--kern-color-border-strong)]"
          : "border-transparent hover:border-[var(--kern-color-border-strong)]"
      }`}
    >
      <span className="flex w-full min-w-0 flex-col gap-[var(--kern-space-1)]">
        <span className="break-words">{card.feature.title}</span>
        {card.stepLabel != null &&
        card.column !== "done" &&
        (card.agents ?? []).length === 0 ? (
          <span
            data-testid="board-card-step"
            className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]"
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
      <BoardCardCrew card={card} />
      <BoardCardAgents card={card} />
      {card.waitingFor != null ? (
        <WaitNote waitingFor={card.waitingFor} />
      ) : null}
      {card.feature.status === "cancelled" ? (
        <Badge tone="neutral">{t("feature.status.cancelled")}</Badge>
      ) : null}
    </button>
  );
}
