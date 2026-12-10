import { Workflow } from "lucide-react";
import { useI18n } from "../i18n";
import { useBacklog } from "../kernd-data";
import {
  WorkflowView,
  workflowPreparing,
  workflowVersion,
} from "../workflow/WorkflowView";

/** The workflow of the request, in the chat and apart from the plan card. */
export function WorkflowCard({
  threadId,
  chatRunning,
}: {
  threadId: string;
  chatRunning: boolean;
}) {
  const { t } = useI18n();
  const { state, reload } = useBacklog(threadId, chatRunning);
  const preparing = workflowPreparing(state);
  if (state === null || (!preparing && workflowVersion(state) === undefined)) {
    return null;
  }
  return (
    <section
      data-testid="workflow-card"
      aria-label={t("workflow.card.title")}
      className="my-[var(--kern-space-3)] flex w-full flex-col gap-[var(--kern-space-3)] rounded-[var(--kern-radius-xl)] border border-[var(--kern-color-border-strong)] bg-[var(--kern-color-surface)] p-[var(--kern-space-6)] shadow-sm"
    >
      <h3 className="flex items-center gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-md)] font-semibold uppercase tracking-wider text-[var(--kern-color-accent-text)]">
        <Workflow aria-hidden size={16} strokeWidth={2} />
        {t("workflow.card.title")}
      </h3>
      {preparing ? (
        <p
          data-testid="workflow-preparing"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]"
        >
          {t("backlog.running.workflow")}
        </p>
      ) : (
        <WorkflowView threadId={threadId} state={state} reload={reload} />
      )}
    </section>
  );
}
