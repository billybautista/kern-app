import type { HumanTaskItem } from "protocol-ts";
import { useState } from "react";
import { Button, Input, Textarea } from "ui";
import { MarkdownMessage } from "../chat/MarkdownMessage";
import { useI18n } from "../i18n";
import {
  type DeliveryTextEdit,
  deliveryApprovalData,
  deliveryTextsComplete,
  parseDeliveryProposal,
} from "./follow-model";
import { AnswerField, optionNeedsReason } from "./task-fields";
import type { FeatureActions } from "./use-feature-actions";

export function DeliveryApprovalCard({
  task,
  actions,
}: {
  task: HumanTaskItem;
  actions: FeatureActions;
}) {
  const { t } = useI18n();
  const proposal = parseDeliveryProposal(task.instructionsMd);
  const [edits, setEdits] = useState<DeliveryTextEdit[]>(
    () =>
      proposal?.repos.map((repo) => ({
        repoId: repo.repoId,
        commitMessage: repo.commitMessage,
        prTitle: repo.prTitle,
        prBody: repo.prBody,
      })) ?? [],
  );
  const [reason, setReason] = useState("");
  const disabled = actions.busy !== null;
  const trimmed = reason.trim();

  function patch(repoId: string, change: Partial<DeliveryTextEdit>): void {
    setEdits((current) =>
      current.map((edit) =>
        edit.repoId === repoId ? { ...edit, ...change } : edit,
      ),
    );
  }

  return (
    <>
      {proposal === null ? (
        <>
          <p className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
            {t("task.delivery.unparsed")}
          </p>
          <MarkdownMessage text={task.instructionsMd} />
        </>
      ) : (
        <>
          {proposal.intro.length > 0 ? (
            <MarkdownMessage text={proposal.intro} />
          ) : null}
          {proposal.repos.map((repo) => {
            const edit = edits.find((item) => item.repoId === repo.repoId);
            if (edit === undefined) {
              return null;
            }
            const id = `${task.id}-${repo.repoId}`;
            return (
              <section
                key={repo.repoId}
                data-testid="delivery-repo"
                data-repo-id={repo.repoId}
                className="flex flex-col gap-[var(--kern-space-2)] rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)] p-[var(--kern-space-3)]"
              >
                <h4 className="font-semibold">{repo.repoName}</h4>
                <div className="flex flex-col gap-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)]">
                  <label htmlFor={`${id}-commit`}>
                    {t("task.delivery.commitMessage")}
                  </label>
                  <Input
                    id={`${id}-commit`}
                    data-testid="delivery-commit"
                    value={edit.commitMessage}
                    disabled={disabled}
                    onChange={(event) =>
                      patch(repo.repoId, { commitMessage: event.target.value })
                    }
                  />
                </div>
                <div className="flex flex-col gap-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)]">
                  <label htmlFor={`${id}-title`}>
                    {t("task.delivery.prTitle")}
                  </label>
                  <Input
                    id={`${id}-title`}
                    data-testid="delivery-pr-title"
                    value={edit.prTitle}
                    disabled={disabled}
                    onChange={(event) =>
                      patch(repo.repoId, { prTitle: event.target.value })
                    }
                  />
                </div>
                <div className="flex flex-col gap-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)]">
                  <label htmlFor={`${id}-body`}>
                    {t("task.delivery.prBody")}
                  </label>
                  <Textarea
                    id={`${id}-body`}
                    data-testid="delivery-pr-body"
                    value={edit.prBody}
                    disabled={disabled}
                    onChange={(event) =>
                      patch(repo.repoId, { prBody: event.target.value })
                    }
                  />
                </div>
                <div className="flex flex-col gap-[var(--kern-space-1)]">
                  <h5 className="text-[length:var(--kern-font-size-xs)] font-semibold uppercase tracking-wide text-[var(--kern-color-text-muted)]">
                    {t("task.delivery.changes", { count: repo.changes.length })}
                  </h5>
                  <ul
                    data-testid="delivery-changes"
                    className="flex flex-col gap-[var(--kern-space-1)] font-[family-name:var(--kern-font-mono)] text-[length:var(--kern-font-size-xs)]"
                  >
                    {repo.changes.map((change) => (
                      <li key={change.path}>
                        {change.status.length > 0 ? `${change.status} ` : ""}
                        {change.path}
                        {change.additions !== null || change.deletions !== null
                          ? ` +${change.additions ?? 0} -${change.deletions ?? 0}`
                          : ""}
                      </li>
                    ))}
                  </ul>
                </div>
              </section>
            );
          })}
        </>
      )}
      <AnswerField
        id={`task-answer-${task.id}`}
        value={reason}
        onChange={setReason}
        disabled={disabled}
      />
      <div className="flex flex-wrap gap-[var(--kern-space-2)]">
        {task.options.map((option) => {
          const approves = option.id === "approve";
          return (
            <Button
              key={option.id}
              size="sm"
              variant={approves ? "primary" : "danger"}
              data-testid="task-option"
              data-option-id={option.id}
              disabled={
                disabled ||
                (approves && !deliveryTextsComplete(edits)) ||
                (optionNeedsReason(option.id) && trimmed.length === 0)
              }
              onClick={() =>
                void actions.respond(task, {
                  selectedOption: option.id,
                  ...(trimmed.length > 0 ? { text: trimmed } : {}),
                  ...(approves && proposal !== null
                    ? { data: deliveryApprovalData(edits) }
                    : {}),
                })
              }
            >
              {option.label}
            </Button>
          );
        })}
      </div>
    </>
  );
}
