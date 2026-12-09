import { useState } from "react";
import { Button } from "ui";
import type { I18nKey } from "../i18n";
import { useI18n } from "../i18n";
import type { MetricsState, ToolEntry } from "./live-turn";

function metricValue(value: number | null, missing: string): string {
  return value === null ? missing : String(value);
}

export function MetricsBlock({ metrics }: { metrics: MetricsState }) {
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

export function ToolBlock({ tool }: { tool: ToolEntry }) {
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
