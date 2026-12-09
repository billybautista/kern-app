import { ChevronRight } from "lucide-react";
import { useState } from "react";
import { Badge, Button } from "ui";
import type { I18nKey } from "../i18n";
import { useI18n } from "../i18n";
import {
  type FileEntry,
  type LiveTurn,
  type MetricsState,
  reasoningOf,
  type ToolEntry,
  type TurnClock,
} from "./live-turn";

function metricValue(value: number | null, missing: string): string {
  return value === null ? missing : String(value);
}

function MetricsBlock({ metrics }: { metrics: MetricsState }) {
  const { t } = useI18n();
  const missing = t("chat.metrics.notReported");
  const cost =
    metrics.costUsd === null ? missing : `USD ${String(metrics.costUsd)}`;

  return (
    <section
      aria-label={t("chat.metrics.heading")}
      className="flex flex-wrap gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]"
    >
      <span>
        {t("chat.metrics.inputTokens", {
          value: metricValue(metrics.inputTokens, missing),
        })}
      </span>
      <span>
        {t("chat.metrics.outputTokens", {
          value: metricValue(metrics.outputTokens, missing),
        })}
      </span>
      <span>
        {t("chat.metrics.cacheReadTokens", {
          value: metricValue(metrics.cacheReadTokens, missing),
        })}
      </span>
      <span>
        {t("chat.metrics.cacheWriteTokens", {
          value: metricValue(metrics.cacheWriteTokens, missing),
        })}
      </span>
      <span>{t("chat.metrics.costUsd", { value: cost })}</span>
    </section>
  );
}

function ToolBlock({ tool }: { tool: ToolEntry }) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const statusKey: I18nKey =
    tool.status === "running"
      ? "chat.tools.running"
      : tool.status === "error"
        ? "chat.tools.error"
        : "chat.tools.done";

  return (
    <div className="rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)]">
      <Button
        size="sm"
        variant="ghost"
        className="w-full justify-between"
        aria-expanded={open}
        onClick={() => setOpen((value) => !value)}
      >
        <span className="truncate">{tool.name}</span>
        <span className="text-[var(--kern-color-text-muted)]">
          {t(statusKey)}
        </span>
      </Button>
      {open ? (
        <div className="flex flex-col gap-[var(--kern-space-2)] px-[var(--kern-space-3)] pb-[var(--kern-space-3)]">
          {tool.inputText !== null ? (
            <pre className="overflow-x-auto whitespace-pre-wrap font-[family-name:var(--kern-font-mono)] text-[length:var(--kern-font-size-xs)]">
              {t("chat.tools.input")}
              {"\n"}
              {tool.inputText}
            </pre>
          ) : null}
          {tool.outputText !== null ? (
            <pre className="overflow-x-auto whitespace-pre-wrap font-[family-name:var(--kern-font-mono)] text-[length:var(--kern-font-size-xs)]">
              {t("chat.tools.output")}
              {"\n"}
              {tool.outputText}
            </pre>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

function duration(seconds: number): string {
  return seconds < 60
    ? `${seconds} s`
    : `${Math.floor(seconds / 60)} min ${seconds % 60} s`;
}

/** Shown only while the turn is alive, with the times the daemon reports. */
function TurnIndicator({ clock }: { clock: TurnClock }) {
  const { t } = useI18n();
  const idle = clock.state === "idle";
  return (
    <p
      role="status"
      data-testid="turn-indicator"
      data-state={clock.state}
      className={`text-[length:var(--kern-font-size-sm)] ${
        idle
          ? "text-[var(--kern-color-danger)]"
          : "text-[var(--kern-color-text-muted)]"
      }`}
    >
      {idle
        ? t("chat.turn.idle", { time: duration(clock.idleSeconds) })
        : t("chat.turn.working", { time: duration(clock.elapsedSeconds) })}
    </p>
  );
}

const PLAN_STATUS_KEYS: Record<LiveTurn["plan"][number]["status"], I18nKey> = {
  pending: "chat.plan.pending",
  in_progress: "chat.plan.inProgress",
  completed: "chat.plan.completed",
};

const FILE_KIND_KEYS: Record<FileEntry["kind"], I18nKey> = {
  created: "chat.files.created",
  modified: "chat.files.modified",
  deleted: "chat.files.deleted",
  renamed: "chat.files.renamed",
};

/** What the agent does now, or what it did, in one line. */
function ActivitySummary({ live }: { live: LiveTurn }) {
  const { t } = useI18n();
  const running = live.tools.findLast((tool) => tool.status === "running");
  const lastLine = live.draftText.trimEnd().split("\n").at(-1) ?? "";
  const text =
    running !== undefined
      ? t("chat.activity.using", { tool: running.name })
      : live.tools.length > 0 || live.files.length > 0
        ? t("chat.activity.summary", {
            tools: live.tools.length,
            files: live.files.length,
          })
        : lastLine.length > 0
          ? lastLine
          : t("chat.metrics.heading");
  return <span className="min-w-0 truncate">{text}</span>;
}

export interface ChatActivityProps {
  live: LiveTurn;
  /** Puts what the agent writes in the closed detail too. */
  compact?: boolean;
  respondingId: string | null;
  onRespond: (requestId: string, decision: "allow" | "deny") => void;
}

export function ChatActivity({
  live,
  compact = false,
  respondingId,
  onRespond,
}: ChatActivityProps) {
  const { t } = useI18n();
  const showMetrics =
    live.metrics.inputTokens !== null ||
    live.metrics.outputTokens !== null ||
    live.metrics.cacheReadTokens !== null ||
    live.metrics.cacheWriteTokens !== null ||
    live.metrics.costUsd !== null;

  const clock =
    live.clock !== null && live.clock.state !== "finished" ? live.clock : null;
  const reasoning = reasoningOf(live);

  if (
    clock === null &&
    reasoning.length === 0 &&
    live.plan.length === 0 &&
    live.draftText.length === 0 &&
    live.tools.length === 0 &&
    live.files.length === 0 &&
    live.permissions.length === 0 &&
    live.failedMessage === null &&
    !showMetrics
  ) {
    return null;
  }

  const draft =
    live.draftText.length > 0 ? (
      <p data-testid="chat-streaming-draft" className="whitespace-pre-wrap">
        <span className="sr-only">{t("chat.streaming.label")}</span>
        {live.draftText}
      </p>
    ) : null;
  const hasDetail =
    live.tools.length > 0 ||
    live.files.length > 0 ||
    live.plan.length > 0 ||
    showMetrics ||
    (compact && live.draftText.length > 0);

  return (
    <section
      aria-label={t("chat.activity.heading")}
      className="flex flex-col gap-[var(--kern-space-3)] py-[var(--kern-space-2)]"
    >
      {clock !== null ? <TurnIndicator clock={clock} /> : null}

      {reasoning.length > 0 ? (
        <details data-testid="reasoning-summary">
          <summary className="kern-focus-ring cursor-pointer text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
            {t("chat.reasoning.heading")}
          </summary>
          <p className="mt-[var(--kern-space-2)] whitespace-pre-wrap text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
            {reasoning}
          </p>
        </details>
      ) : null}

      {compact ? null : draft}

      {live.failedMessage !== null ? (
        <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]">
          {t("chat.turnFailed.label")} {live.failedMessage}
        </p>
      ) : null}

      {hasDetail ? (
        <details data-testid="activity-detail">
          <summary className="kern-focus-ring flex cursor-pointer items-center gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
            <ChevronRight
              aria-hidden
              size={14}
              strokeWidth={1.75}
              className="shrink-0 [details[open]_&]:rotate-90"
            />
            <ActivitySummary live={live} />
          </summary>
          <div className="mt-[var(--kern-space-3)] flex flex-col gap-[var(--kern-space-3)]">
            {compact ? draft : null}
            {live.plan.length > 0 ? (
              <div className="flex flex-col gap-[var(--kern-space-1)]">
                <h3 className="text-[length:var(--kern-font-size-xs)] font-medium text-[var(--kern-color-text-muted)]">
                  {t("chat.plan.heading")}
                </h3>
                <ul
                  data-testid="turn-plan"
                  className="flex flex-col gap-[var(--kern-space-1)]"
                >
                  {live.plan.map((entry, index) => (
                    <li
                      // Entries have no identity: the plan is replaced whole.
                      // biome-ignore lint/suspicious/noArrayIndexKey: see above
                      key={index}
                      className="flex items-center justify-between gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)]"
                    >
                      <span>{entry.text}</span>
                      <Badge tone="neutral">
                        {t(PLAN_STATUS_KEYS[entry.status])}
                      </Badge>
                    </li>
                  ))}
                </ul>
              </div>
            ) : null}
            {live.tools.length > 0 ? (
              <div className="flex flex-col gap-[var(--kern-space-2)]">
                <h3 className="text-[length:var(--kern-font-size-xs)] font-medium text-[var(--kern-color-text-muted)]">
                  {t("chat.tools.heading")}
                </h3>
                {live.tools.map((tool) => (
                  <ToolBlock key={tool.callId} tool={tool} />
                ))}
              </div>
            ) : null}

            {live.files.length > 0 ? (
              <div className="flex flex-col gap-[var(--kern-space-1)]">
                <h3 className="text-[length:var(--kern-font-size-xs)] font-medium text-[var(--kern-color-text-muted)]">
                  {t("chat.files.heading")}
                </h3>
                <ul className="flex flex-col gap-[var(--kern-space-1)]">
                  {live.files.map((file) => (
                    <li
                      key={`${file.path}:${file.kind}`}
                      className="flex items-center justify-between gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)]"
                    >
                      <span className="truncate font-[family-name:var(--kern-font-mono)]">
                        {file.path}
                      </span>
                      <Badge tone="neutral">
                        {t(FILE_KIND_KEYS[file.kind])}
                      </Badge>
                    </li>
                  ))}
                </ul>
              </div>
            ) : null}

            {showMetrics ? <MetricsBlock metrics={live.metrics} /> : null}
          </div>
        </details>
      ) : null}

      {live.permissions.map((permission) => {
        const heading =
          permission.kind === "question"
            ? t("chat.permission.questionHeading")
            : t("chat.permission.heading");
        const busy = respondingId === permission.requestId;
        return (
          <article
            key={permission.requestId}
            data-testid="chat-permission-card"
            className="flex flex-col gap-[var(--kern-space-2)] rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border-strong)] p-[var(--kern-space-3)]"
          >
            <h3 className="text-[length:var(--kern-font-size-sm)] font-medium">
              {heading}
            </h3>
            <p>{permission.title}</p>
            {permission.details !== null ? (
              <p className="whitespace-pre-wrap text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
                {permission.details}
              </p>
            ) : null}
            {permission.decision === "allow" ? (
              <p>{t("chat.permission.allowed")}</p>
            ) : null}
            {permission.decision === "deny" ? (
              <p>{t("chat.permission.denied")}</p>
            ) : null}
            {permission.decision === null ? (
              <div className="flex gap-[var(--kern-space-2)]">
                <Button
                  variant="primary"
                  size="sm"
                  disabled={busy}
                  onClick={() => onRespond(permission.requestId, "allow")}
                >
                  {t("chat.permission.allow")}
                </Button>
                <Button
                  variant="danger"
                  size="sm"
                  disabled={busy}
                  onClick={() => onRespond(permission.requestId, "deny")}
                >
                  {t("chat.permission.deny")}
                </Button>
              </div>
            ) : null}
            {permission.error ? (
              <p className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-danger)]">
                {t("errors.generic")}
              </p>
            ) : null}
          </article>
        );
      })}
    </section>
  );
}
