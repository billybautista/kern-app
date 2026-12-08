import type { HumanTaskItem } from "protocol-ts";
import { useI18n } from "../i18n";
import { type UseInboxResult, useFeatures } from "../kernd-data";
import { TaskCard } from "./TaskCard";
import { useFeatureActions } from "./use-feature-actions";

function InboxTask({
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

export function InboxView({
  inbox,
  workspaceId,
  onOpenFeature,
}: {
  inbox: UseInboxResult;
  workspaceId: string | null;
  onOpenFeature: (featureId: string) => void;
}) {
  const { t } = useI18n();
  const { features } = useFeatures(workspaceId);
  const featureLabels = new Map(
    features.map((feature) => [
      feature.id,
      `${feature.readableId} · ${feature.title}`,
    ]),
  );
  return (
    <div
      data-testid="inbox-view"
      className="mx-auto flex w-full max-w-3xl flex-col gap-[var(--kern-space-4)] px-[var(--kern-space-6)] py-[var(--kern-space-7)]"
    >
      <h2 className="text-[length:var(--kern-font-size-2xl)] font-medium">
        {t("inbox.heading")}
      </h2>
      {inbox.error !== null ? (
        <p role="alert" className="text-[var(--kern-color-danger)]">
          {t(inbox.error)}
        </p>
      ) : null}
      {inbox.loading ? (
        <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
          {t("inbox.loading")}
        </p>
      ) : null}
      {!inbox.loading && inbox.tasks.length === 0 && inbox.error === null ? (
        <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
          {t("inbox.empty")}
        </p>
      ) : null}
      {inbox.tasks.map((task) => (
        <InboxTask
          key={task.id}
          task={task}
          featureLabel={featureLabels.get(task.featureId)}
          onOpenFeature={onOpenFeature}
          onDone={inbox.reload}
        />
      ))}
    </div>
  );
}
