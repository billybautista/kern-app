import type { HumanTaskItem } from "protocol-ts";
import { useState } from "react";
import { Button } from "ui";
import { MarkdownMessage } from "../chat/MarkdownMessage";
import { useI18n } from "../i18n";
import { CancelFeatureDialog } from "./CancelFeatureDialog";
import { DeliveryApprovalCard } from "./DeliveryApprovalCard";
import { stopsTheTask, taskPresentation } from "./follow-model";
import { PlanApprovalCard } from "./PlanApprovalCard";
import { AnswerField, optionNeedsReason, optionNeedsText } from "./task-fields";
import type { FeatureActions } from "./use-feature-actions";

export interface TaskCardProps {
  task: HumanTaskItem;
  actions: FeatureActions;
  /** Shown in the inbox, where the task is away from its feature. */
  featureLabel?: string | undefined;
  onOpenFeature?: (() => void) | undefined;
}

function GenericBody({
  task,
  actions,
}: Pick<TaskCardProps, "task" | "actions">) {
  const { t } = useI18n();
  const [text, setText] = useState("");
  const disabled = actions.busy !== null;
  const trimmed = text.trim();

  return (
    <>
      <MarkdownMessage text={task.instructionsMd} />
      <AnswerField
        id={`task-answer-${task.id}`}
        value={text}
        onChange={setText}
        disabled={disabled}
      />
      <div className="flex flex-wrap gap-[var(--kern-space-2)]">
        {task.options.map((option) => (
          <Button
            key={option.id}
            size="sm"
            variant={optionNeedsReason(option.id) ? "danger" : "secondary"}
            data-testid="task-option"
            data-option-id={option.id}
            title={option.description ?? undefined}
            disabled={
              disabled || (optionNeedsText(option.id) && trimmed.length === 0)
            }
            onClick={() =>
              void actions.respond(task, {
                selectedOption: option.id,
                ...(trimmed.length > 0 ? { text: trimmed } : {}),
              })
            }
          >
            {option.label}
          </Button>
        ))}
        {task.options.length === 0 ? (
          <Button
            size="sm"
            variant="primary"
            data-testid="task-send-answer"
            disabled={disabled || trimmed.length === 0}
            onClick={() => void actions.respond(task, { text: trimmed })}
          >
            {t("task.answer.send")}
          </Button>
        ) : null}
      </div>
    </>
  );
}

function PermissionBody({
  task,
  actions,
}: Pick<TaskCardProps, "task" | "actions">) {
  const { t } = useI18n();
  const disabled = actions.busy !== null;
  return (
    <>
      <p className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
        {t("task.permission.noValues")}
      </p>
      <pre
        data-testid="permission-details"
        className="whitespace-pre-wrap break-words rounded-[var(--kern-radius-md)] bg-[var(--kern-color-bg-sunken)] p-[var(--kern-space-3)] font-[family-name:var(--kern-font-mono)] text-[length:var(--kern-font-size-xs)]"
      >
        {task.instructionsMd}
      </pre>
      <div className="flex flex-wrap gap-[var(--kern-space-2)]">
        {task.options.map((option) => (
          <Button
            key={option.id}
            size="sm"
            variant={option.id === "deny" ? "danger" : "secondary"}
            data-testid="task-option"
            data-option-id={option.id}
            title={option.description ?? undefined}
            disabled={disabled}
            onClick={() =>
              void actions.respond(task, { selectedOption: option.id })
            }
          >
            {option.label}
          </Button>
        ))}
      </div>
    </>
  );
}

function TechnicalBlockBody({
  task,
  actions,
}: Pick<TaskCardProps, "task" | "actions">) {
  const { t } = useI18n();
  const [cancelling, setCancelling] = useState(false);
  return (
    <>
      <MarkdownMessage text={task.instructionsMd} />
      <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
        {t("feature.technical.hint")}
      </p>
      <div className="flex flex-wrap gap-[var(--kern-space-2)]">
        <Button
          size="sm"
          variant="primary"
          data-testid="technical-resume"
          disabled={actions.busy !== null}
          onClick={() => void actions.resume()}
        >
          {t("feature.controls.resume")}
        </Button>
        <Button
          size="sm"
          variant="ghost"
          data-testid="technical-cancel"
          className="text-[var(--kern-color-danger)]"
          disabled={actions.busy !== null}
          onClick={() => setCancelling(true)}
        >
          {t("feature.controls.cancel")}
        </Button>
      </div>
      <CancelFeatureDialog
        open={cancelling}
        onOpenChange={setCancelling}
        actions={actions}
      />
    </>
  );
}

export function TaskCard({
  task,
  actions,
  featureLabel,
  onOpenFeature,
}: TaskCardProps) {
  const { t } = useI18n();
  const presentation = taskPresentation(task);

  return (
    <article
      data-testid="task-card"
      data-task-id={task.id}
      data-task-kind={task.kind}
      // What waits for the user is the one thing in colour on the screen.
      className="flex flex-col gap-[var(--kern-space-3)] rounded-[var(--kern-radius-lg)] border border-[color-mix(in_srgb,var(--kern-color-warning)_45%,transparent)] p-[var(--kern-space-4)]"
    >
      <header className="flex flex-wrap items-center justify-between gap-[var(--kern-space-2)]">
        <div className="flex min-w-0 flex-col">
          {featureLabel !== undefined ? (
            <span className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
              {featureLabel}
            </span>
          ) : null}
          <h3 className="text-[length:var(--kern-font-size-md)] font-medium">
            {task.title}
          </h3>
        </div>
        <div className="flex items-center gap-[var(--kern-space-2)]">
          {stopsTheTask(task) ? (
            <span className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
              {t(`task.kind.${task.kind}`)}
            </span>
          ) : (
            <span
              data-testid="task-side"
              className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-info)]"
            >
              {t("task.side.badge")}
            </span>
          )}
          {onOpenFeature !== undefined ? (
            <Button size="sm" variant="ghost" onClick={onOpenFeature}>
              {t("task.openFeature")}
            </Button>
          ) : null}
        </div>
      </header>
      {presentation === "delivery" ? (
        <DeliveryApprovalCard task={task} actions={actions} />
      ) : presentation === "plan" ? (
        <PlanApprovalCard task={task} actions={actions} />
      ) : presentation === "permission" ? (
        <PermissionBody task={task} actions={actions} />
      ) : presentation === "technical" ? (
        <TechnicalBlockBody task={task} actions={actions} />
      ) : (
        <GenericBody task={task} actions={actions} />
      )}
      {actions.errorKey !== null ? (
        <p
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t(actions.errorKey)}
        </p>
      ) : null}
    </article>
  );
}
