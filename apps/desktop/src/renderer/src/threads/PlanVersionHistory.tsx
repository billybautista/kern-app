import { ChevronRight, History } from "lucide-react";
import type { Backlog, BacklogKind } from "protocol-ts";
import { useState } from "react";
import { Button, Popover } from "ui";
import { type I18nKey, useI18n } from "../i18n";
import { PlanSummary } from "./PlanSummary";
import { planHistory } from "./plan-history";

const MUTED =
  "text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]";

const KIND_KEYS: Record<BacklogKind, I18nKey> = {
  task: "plan.kindName.task",
  set: "plan.kindName.set",
  stages: "plan.kindName.stages",
};

/** The tasks a version added and dropped against the one before it. */
function taskChanges(
  version: Backlog,
  before: Backlog | undefined,
): { added: string[]; removed: string[] } {
  const was = new Set(before?.items.map((item) => item.title) ?? []);
  const now = new Set(version.items.map((item) => item.title));
  return {
    added: [...now].filter((title) => !was.has(title)),
    removed: [...was].filter((title) => !now.has(title)),
  };
}

/**
 * How the plan got to where it is, kept out of the way in a floating panel:
 * each version the user was shown, newest first, with when it came and what
 * it changed, and the whole text of each earlier one to read back.
 */
export function PlanVersionHistory({
  versions,
  current,
  comparing,
  onCompare,
}: {
  versions: readonly Backlog[];
  current: Backlog;
  /** The earlier version the plan is compared with, if one. */
  comparing: number | null;
  /** Compare the plan on screen with an earlier version, or stop. */
  onCompare: (version: number | null) => void;
}) {
  const { t, locale } = useI18n();
  const [open, setOpen] = useState(false);
  const history = planHistory(versions, current);
  if (history.previous.length === 0) {
    return null;
  }
  const date = new Intl.DateTimeFormat(locale, {
    day: "numeric",
    month: "short",
    hour: "2-digit",
    minute: "2-digit",
  });
  const when = (version: Backlog) => {
    const at = new Date(version.createdAt);
    return Number.isNaN(at.getTime()) ? null : date.format(at);
  };
  const entries = [
    { number: history.number, version: current },
    ...history.previous,
  ];
  return (
    <Popover.Root open={open} onOpenChange={setOpen}>
      <Popover.Trigger asChild>
        <Button
          size="sm"
          variant="ghost"
          data-testid="plan-history-open"
          className="text-[var(--kern-color-text-muted)]!"
        >
          <History aria-hidden size={14} strokeWidth={1.75} />
          {t("plan.history.open", { version: history.number })}
        </Button>
      </Popover.Trigger>
      <Popover.Content
        align="end"
        aria-label={t("plan.history.title")}
        data-testid="plan-history"
        className="flex max-h-[60vh] w-[28rem] max-w-[calc(100vw-1rem)] flex-col gap-[var(--kern-space-2)] overflow-y-auto p-[var(--kern-space-4)]"
      >
        <h3 className="text-[length:var(--kern-font-size-xs)] font-semibold uppercase tracking-wider text-[var(--kern-color-text-muted)]">
          {t("plan.history.title")}
        </h3>
        <ol className="flex flex-col gap-[var(--kern-space-2)]">
          {entries.map(({ number, version }, index) => {
            const before = entries[index + 1]?.version;
            const { added, removed } = taskChanges(version, before);
            const edit = version.edit;
            const at = when(version);
            const isCurrent = version === current;
            const heading = (
              <span className="flex flex-wrap items-baseline gap-x-[var(--kern-space-2)]">
                <span className="font-medium text-[var(--kern-color-text)]">
                  {isCurrent
                    ? t("plan.history.current", { version: number })
                    : t("plan.history.version", { version: number })}
                </span>
                {at !== null ? <span className={MUTED}>{at}</span> : null}
              </span>
            );
            const changes =
              before === undefined ? (
                <p className={MUTED}>{t("plan.history.first")}</p>
              ) : (
                <div className={MUTED}>
                  {edit?.type === "classified" ? (
                    <p>
                      {t("plan.edit.classified", {
                        from: t(KIND_KEYS[edit.from]),
                        to: t(KIND_KEYS[edit.to]),
                      })}
                    </p>
                  ) : null}
                  {added.length > 0 ? (
                    <p>
                      {t("plan.changes.added", { items: added.join("; ") })}
                    </p>
                  ) : null}
                  {removed.length > 0 ? (
                    <p>
                      {t("plan.changes.removed", { items: removed.join("; ") })}
                    </p>
                  ) : null}
                  {edit?.type !== "classified" &&
                  added.length === 0 &&
                  removed.length === 0 ? (
                    <p>{t("plan.history.rewritten")}</p>
                  ) : null}
                </div>
              );
            return (
              <li
                key={version.version}
                data-testid="plan-history-version"
                data-version={version.version}
                className="flex flex-col gap-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)]"
              >
                {isCurrent ? (
                  <>
                    {heading}
                    {changes}
                  </>
                ) : (
                  <details className="group">
                    <summary className="flex cursor-pointer list-none items-center gap-[var(--kern-space-1)] [&::-webkit-details-marker]:hidden">
                      <ChevronRight
                        aria-hidden
                        size={14}
                        strokeWidth={2}
                        className="shrink-0 text-[var(--kern-color-text-muted)] transition-transform group-open:rotate-90"
                      />
                      {heading}
                      <Button
                        size="sm"
                        variant={
                          comparing === version.version ? "secondary" : "ghost"
                        }
                        data-testid="plan-history-compare"
                        aria-pressed={comparing === version.version}
                        className="ml-auto shrink-0 rounded-[var(--kern-radius-full)]!"
                        onClick={(event) => {
                          // The row opens to read the version; this button compares instead.
                          event.preventDefault();
                          onCompare(
                            comparing === version.version
                              ? null
                              : version.version,
                          );
                          setOpen(false);
                        }}
                      >
                        {t(
                          comparing === version.version
                            ? "plan.history.comparing"
                            : "plan.history.compare",
                        )}
                      </Button>
                    </summary>
                    <div className="flex flex-col gap-[var(--kern-space-2)] pt-[var(--kern-space-1)]">
                      {changes}
                      <div className="rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)] p-[var(--kern-space-3)]">
                        <PlanSummary backlog={version} />
                      </div>
                    </div>
                  </details>
                )}
              </li>
            );
          })}
        </ol>
      </Popover.Content>
    </Popover.Root>
  );
}
