import type { HumanTaskItem } from "protocol-ts";
import { useState } from "react";
import { Button } from "ui";
import { MarkdownMessage } from "../chat/MarkdownMessage";
import { useI18n } from "../i18n";
import { manualCriterionIds } from "./follow-model";
import { ReasonField } from "./task-fields";
import type { FeatureActions } from "./use-feature-actions";

function revisionFromMarkdown(markdown: string): number | null {
  const match = /Revisión (\d+)\./.exec(markdown);
  const value = match?.[1];
  return value === undefined ? null : Number(value);
}

export function ManualVerificationCard({
  task,
  actions,
  deliveryRevision,
}: {
  task: HumanTaskItem;
  actions: FeatureActions;
  deliveryRevision: number | null;
}) {
  const { t } = useI18n();
  const criteria = manualCriterionIds(task.instructionsMd);
  const [criterion, setCriterion] = useState<string | null>(null);
  const [rejectReason, setRejectReason] = useState("");
  const [changeText, setChangeText] = useState("");
  const [waiveReason, setWaiveReason] = useState("");
  const revision =
    deliveryRevision ?? revisionFromMarkdown(task.instructionsMd);
  const disabled = actions.busy !== null || revision === null;
  const label = (id: string, fallback: string): string =>
    task.options.find((option) => option.id === id)?.label ?? fallback;

  return (
    <>
      <MarkdownMessage text={task.instructionsMd} />
      {revision === null ? (
        <p role="alert" className="text-[var(--kern-color-danger)]">
          {t("task.manual.noRevision")}
        </p>
      ) : null}
      <div>
        <Button
          size="sm"
          variant="primary"
          data-testid="manual-confirm"
          disabled={disabled}
          onClick={() => {
            if (revision !== null) {
              void actions.confirmManual(revision);
            }
          }}
        >
          {label("confirm", t("task.manual.confirm"))}
        </Button>
      </div>

      <fieldset
        data-testid="manual-reject"
        className="flex flex-col gap-[var(--kern-space-2)] border-t border-[var(--kern-color-border)] pt-[var(--kern-space-3)]"
      >
        <legend className="text-[length:var(--kern-font-size-sm)] font-semibold">
          {label("reject", t("task.manual.reject"))}
        </legend>
        {criteria.map((id) => (
          <label
            key={id}
            className="flex items-center gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)]"
          >
            <input
              type="radio"
              name={`criterion-${task.id}`}
              checked={criterion === id}
              disabled={disabled}
              onChange={() => setCriterion(id)}
            />
            {id}
          </label>
        ))}
        <ReasonField
          id={`manual-reject-${task.id}`}
          label={t("task.manual.reason")}
          value={rejectReason}
          onChange={setRejectReason}
          disabled={disabled}
        />
        <div>
          <Button
            size="sm"
            variant="danger"
            data-testid="manual-reject-submit"
            disabled={
              disabled || criterion === null || rejectReason.trim().length === 0
            }
            onClick={() => {
              if (revision !== null && criterion !== null) {
                void actions.rejectCriterion(
                  revision,
                  criterion,
                  rejectReason.trim(),
                );
              }
            }}
          >
            {t("task.manual.rejectSubmit")}
          </Button>
        </div>
      </fieldset>

      <fieldset
        data-testid="manual-change"
        className="flex flex-col gap-[var(--kern-space-2)] border-t border-[var(--kern-color-border)] pt-[var(--kern-space-3)]"
      >
        <legend className="text-[length:var(--kern-font-size-sm)] font-semibold">
          {label("change", t("task.manual.change"))}
        </legend>
        <ReasonField
          id={`manual-change-${task.id}`}
          label={t("task.manual.changeDescription")}
          value={changeText}
          onChange={setChangeText}
          disabled={disabled}
        />
        <div>
          <Button
            size="sm"
            variant="secondary"
            data-testid="manual-change-submit"
            disabled={disabled || changeText.trim().length === 0}
            onClick={() => {
              if (revision !== null) {
                void actions.requestChange(revision, changeText.trim());
              }
            }}
          >
            {t("task.manual.changeSubmit")}
          </Button>
        </div>
      </fieldset>

      <fieldset
        data-testid="manual-waive"
        className="flex flex-col gap-[var(--kern-space-2)] border-t border-[var(--kern-color-border)] pt-[var(--kern-space-3)]"
      >
        <legend className="text-[length:var(--kern-font-size-sm)] font-semibold">
          {label("waive", t("task.manual.waive"))}
        </legend>
        <ReasonField
          id={`manual-waive-${task.id}`}
          label={t("task.manual.reason")}
          value={waiveReason}
          onChange={setWaiveReason}
          disabled={disabled}
        />
        <div>
          <Button
            size="sm"
            variant="danger"
            data-testid="manual-waive-submit"
            disabled={disabled || waiveReason.trim().length === 0}
            onClick={() => {
              if (revision !== null) {
                void actions.completeAsIs(revision, waiveReason.trim());
              }
            }}
          >
            {t("task.manual.waiveSubmit")}
          </Button>
        </div>
      </fieldset>
    </>
  );
}
