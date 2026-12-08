import type { HumanTaskItem } from "protocol-ts";
import { type ReactNode, useState } from "react";
import { Button } from "ui";
import { useI18n } from "../i18n";
import { TaskCard } from "./TaskCard";
import { useFeatureActions } from "./use-feature-actions";

/** Shows what waits for the user one decision at a time. */
export function PendingDecisions({
  tasks,
  children,
}: {
  tasks: readonly HumanTaskItem[];
  children: (task: HumanTaskItem) => ReactNode;
}) {
  const { t } = useI18n();
  const [shownId, setShownId] = useState<string | null>(null);
  const index = Math.max(
    0,
    tasks.findIndex((task) => task.id === shownId),
  );
  const task = tasks[index];
  if (task === undefined) {
    return null;
  }
  return (
    <section
      data-testid="pending-decisions"
      aria-label={t("feature.waiting.heading")}
      className="flex flex-col gap-[var(--kern-space-3)]"
    >
      <div className="flex h-7 items-center justify-between">
        <h3 className="text-[length:var(--kern-font-size-md)] font-medium">
          {t("feature.waiting.heading")}
        </h3>
        {tasks.length > 1 ? (
          <div className="flex items-center gap-[var(--kern-space-2)]">
            <span
              data-testid="pending-decisions-count"
              className="text-[length:var(--kern-font-size-sm)] tabular-nums text-[var(--kern-color-text-muted)]"
            >
              {t("decisions.position", {
                current: index + 1,
                total: tasks.length,
              })}
            </span>
            <Button
              size="sm"
              variant="ghost"
              data-testid="pending-decisions-next"
              onClick={() =>
                setShownId(tasks[(index + 1) % tasks.length]?.id ?? null)
              }
            >
              {t("decisions.next")}
            </Button>
          </div>
        ) : null}
      </div>
      {children(task)}
    </section>
  );
}

/** A decision away from its thread: in the inbox and on the board. */
export function DecisionCard({
  task,
  featureLabel,
  onOpenFeature,
  onDone,
}: {
  task: HumanTaskItem;
  featureLabel: string | undefined;
  onOpenFeature: (featureId: string) => void;
  onDone: () => void;
}) {
  const actions = useFeatureActions({
    featureId: task.featureId,
    onFeature: onDone,
    onTaskResult: onDone,
  });
  return (
    <TaskCard
      task={task}
      actions={actions}
      deliveryRevision={null}
      featureLabel={featureLabel}
      onOpenFeature={() => onOpenFeature(task.featureId)}
    />
  );
}
