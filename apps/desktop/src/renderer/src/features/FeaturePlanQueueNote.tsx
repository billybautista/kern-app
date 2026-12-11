import type { FeatureDetail, PlanDependencyInfo } from "protocol-ts";
import { Fragment, useState } from "react";
import { Button } from "ui";
import type { I18nKey } from "../i18n";
import { useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { mapKerndErrorToI18nKey } from "../kernd-data";
import { CancelFeatureDialog } from "./CancelFeatureDialog";
import type { FeatureActions } from "./use-feature-actions";

const REASON_KEYS: Record<string, I18nKey> = {
  starting: "feature.planQueue.starting",
  dependencies: "feature.planQueue.dependencies",
  blocked: "feature.planQueue.blocked",
  zone: "feature.planQueue.zone",
  concurrency: "feature.planQueue.concurrency",
  pending_decisions: "feature.planQueue.pending_decisions",
};

const NOTE =
  "rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)] p-[var(--kern-space-4)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]";

/**
 * A task of a confirmed plan has no start button: confirming the plan was the
 * go-ahead, and Kern starts it when it can. This says what it waits for, and
 * when that is a blocked task, the two ways out.
 */
export function FeaturePlanQueueNote({
  reason,
  featureId,
  dependencies = [],
  actions,
  onFeature,
  onOpenFeature,
}: {
  reason: string;
  featureId?: string;
  dependencies?: readonly PlanDependencyInfo[];
  actions?: FeatureActions;
  onFeature?: (detail: FeatureDetail) => void;
  onOpenFeature?: ((featureId: string) => void) | undefined;
}) {
  const { t } = useI18n();
  const [busy, setBusy] = useState(false);
  const [errorKey, setErrorKey] = useState<I18nKey | null>(null);
  const [cancelling, setCancelling] = useState(false);
  if (
    reason !== "blocked" ||
    dependencies.length === 0 ||
    featureId === undefined ||
    actions === undefined
  ) {
    return (
      <p data-testid="feature-plan-queue" data-reason={reason} className={NOTE}>
        {t(REASON_KEYS[reason] ?? "feature.planQueue.starting")}
      </p>
    );
  }
  const skip = async () => {
    setBusy(true);
    setErrorKey(null);
    try {
      onFeature?.(
        await getKerndClient().request("feature.skip_blocked_dependencies", {
          featureId,
        }),
      );
    } catch (error) {
      setErrorKey(mapKerndErrorToI18nKey(error));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div
      data-testid="feature-plan-queue"
      data-reason={reason}
      className={`${NOTE} flex flex-col gap-[var(--kern-space-3)]`}
    >
      <p>
        {t("feature.planQueue.blockedBy.before")}{" "}
        {dependencies.map((dependency, index) => (
          <Fragment key={dependency.featureId}>
            {index > 0 ? ", " : null}
            {onOpenFeature !== undefined ? (
              <button
                type="button"
                data-testid="feature-plan-queue-dependency"
                title={dependency.title}
                className="kern-focus-ring font-medium text-[var(--kern-color-accent-text)] underline-offset-2 hover:underline"
                onClick={() => onOpenFeature(dependency.featureId)}
              >
                {dependency.readableId}
              </button>
            ) : (
              <span className="font-medium" title={dependency.title}>
                {dependency.readableId}
              </span>
            )}
          </Fragment>
        ))}
        {", "}
        {t(
          dependencies.length === 1
            ? "feature.planQueue.blockedBy.one"
            : "feature.planQueue.blockedBy.many",
        )}
      </p>
      <div className="flex flex-wrap gap-[var(--kern-space-2)]">
        <Button
          size="sm"
          variant="secondary"
          data-testid="feature-plan-queue-skip"
          disabled={busy || actions.busy !== null}
          onClick={() => void skip()}
        >
          {t("feature.planQueue.skip")}
        </Button>
        <Button
          size="sm"
          variant="ghost"
          data-testid="feature-plan-queue-cancel"
          disabled={busy || actions.busy !== null}
          onClick={() => setCancelling(true)}
        >
          {t("feature.controls.cancel")}
        </Button>
      </div>
      {errorKey !== null ? (
        <p role="alert" className="text-[var(--kern-color-danger)]">
          {t(errorKey)}
        </p>
      ) : null}
      <CancelFeatureDialog
        open={cancelling}
        onOpenChange={setCancelling}
        actions={actions}
      />
    </div>
  );
}
