import { Workflow } from "lucide-react";
import { useI18n } from "../i18n";
import { useBacklog } from "../kernd-data";
import {
  WorkflowView,
  workflowPreparing,
  workflowVersion,
} from "../workflow/WorkflowView";
import { planCardFrame } from "./plan-card-frame";
import { WorkingNotice } from "./WorkingNotice";

/**
 * The workflow of the request in the chat: on its own while it waits to be
 * confirmed, and at the top of the Technical Plan's card once that is written.
 */
export function WorkflowCard({
  threadId,
  chatRunning,
  grouped = false,
}: {
  threadId: string;
  chatRunning: boolean;
  /** Inside the group with the Technical Plan, which draws the border. */
  grouped?: boolean;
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
      className={planCardFrame(grouped)}
    >
      <h3 className="flex items-center gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-md)] font-semibold text-[var(--kern-color-text)] [&>svg]:text-[var(--kern-color-text-muted)]">
        <Workflow aria-hidden size={16} strokeWidth={2} />
        {t("workflow.card.title")}
      </h3>
      {preparing ? (
        <WorkingNotice data-testid="workflow-preparing">
          {t("backlog.running.workflow")}
        </WorkingNotice>
      ) : (
        <WorkflowView threadId={threadId} state={state} reload={reload} />
      )}
    </section>
  );
}
