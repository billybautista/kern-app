import { Users } from "lucide-react";
import type { Backlog, PlanLevel as Level } from "protocol-ts";
import { useState } from "react";
import { Button } from "ui";
import { type I18nKey, useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { backlogChanged } from "../kernd-data";
import { mapKerndErrorToI18nKey } from "../kernd-data/error-mapping";
import { PlanWorkflow } from "../workflow/PlanWorkflow";
import { PlanSeats } from "./PlanSeats";

const LEVEL_KEYS = {
  medium: "plan.level.medium",
  large: "plan.level.large",
} as const;

const OTHER: Record<Level, { level: Level; key: I18nKey }> = {
  medium: { level: "large", key: "plan.level.toLarge" },
  large: { level: "medium", key: "plan.level.toMedium" },
};

/**
 * How much of the team a plan needs, who works on it and why. Before it is
 * approved the plan can be made again for the other level.
 */
export function PlanLevelSection({
  backlog,
  level,
  threadId,
  editable,
  onChanged,
}: {
  backlog: Backlog;
  level: Level;
  threadId: string;
  editable: boolean;
  onChanged: () => Promise<void>;
}) {
  const { t } = useI18n();
  const [changing, setChanging] = useState(false);
  const [failed, setFailed] = useState<I18nKey | null>(null);
  const other = OTHER[level];
  const change = async () => {
    setChanging(true);
    setFailed(null);
    try {
      await getKerndClient().request("thread.plan_level", {
        threadId,
        version: backlog.version,
        level: other.level,
      });
    } catch (err: unknown) {
      setFailed(mapKerndErrorToI18nKey(err));
    }
    await onChanged();
    backlogChanged(threadId);
    setChanging(false);
  };
  return (
    <div
      data-testid="plan-level"
      data-level={level}
      className="flex flex-col gap-[var(--kern-space-2)]"
    >
      <p className="flex items-start gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-md)] leading-relaxed">
        <Users
          aria-hidden
          size={16}
          strokeWidth={2}
          className="mt-[0.3em] shrink-0 text-[var(--kern-color-accent-text)]"
        />
        <span className="flex min-w-0 flex-col">
          <span className="font-medium">{t(LEVEL_KEYS[level])}</span>
          {backlog.teamReason != null && backlog.teamReason !== "" ? (
            <span
              data-testid="plan-team-reason"
              className="text-[var(--kern-color-text-muted)]"
            >
              {backlog.teamReason}
            </span>
          ) : null}
        </span>
      </p>
      {(backlog.seats ?? []).length > 0 ? (
        <PlanSeats
          backlog={backlog}
          threadId={threadId}
          editable={editable}
          onChanged={onChanged}
        />
      ) : (
        <PlanWorkflow
          backlog={backlog}
          threadId={editable ? threadId : undefined}
        />
      )}
      {editable ? (
        <div>
          <Button
            size="sm"
            variant="ghost"
            data-testid="plan-level-change"
            disabled={changing}
            onClick={() => void change()}
          >
            {t(other.key)}
          </Button>
        </div>
      ) : null}
      {failed !== null ? (
        <p
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t(failed)}
        </p>
      ) : null}
    </div>
  );
}
