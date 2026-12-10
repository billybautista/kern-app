import type { I18nKey } from "../i18n";
import { useI18n } from "../i18n";

const REASON_KEYS: Record<string, I18nKey> = {
  starting: "feature.planQueue.starting",
  dependencies: "feature.planQueue.dependencies",
  blocked: "feature.planQueue.blocked",
  zone: "feature.planQueue.zone",
  concurrency: "feature.planQueue.concurrency",
  pending_decisions: "feature.planQueue.pending_decisions",
};

/**
 * A task of a confirmed plan has no start button: confirming the plan was the
 * go-ahead, and Kern starts it when it can. This says what it waits for.
 */
export function FeaturePlanQueueNote({ reason }: { reason: string }) {
  const { t } = useI18n();
  return (
    <p
      data-testid="feature-plan-queue"
      data-reason={reason}
      className="rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)] p-[var(--kern-space-4)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]"
    >
      {t(REASON_KEYS[reason] ?? "feature.planQueue.starting")}
    </p>
  );
}
