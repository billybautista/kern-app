import { Textarea } from "ui";
import { useI18n } from "../i18n";

/** Options that need a written reason before they can be sent. */
export function optionNeedsReason(optionId: string): boolean {
  return optionId === "reject";
}

/** A change request without saying what to change cannot be sent either. */
export function optionNeedsText(optionId: string): boolean {
  return optionNeedsReason(optionId) || optionId.startsWith("revise");
}

export function AnswerField({
  id,
  value,
  onChange,
  disabled,
}: {
  id: string;
  value: string;
  onChange: (value: string) => void;
  disabled: boolean;
}) {
  const { t } = useI18n();
  return (
    <div className="flex flex-col gap-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)]">
      <label htmlFor={id}>{t("task.answer.label")}</label>
      <Textarea
        id={id}
        data-testid="task-answer"
        value={value}
        disabled={disabled}
        placeholder={t("task.answer.placeholder")}
        onChange={(event) => onChange(event.target.value)}
      />
    </div>
  );
}

export function ReasonField({
  id,
  label,
  value,
  onChange,
  disabled,
}: {
  id: string;
  label: string;
  value: string;
  onChange: (value: string) => void;
  disabled: boolean;
}) {
  return (
    <div className="flex flex-col gap-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)]">
      <label htmlFor={id}>{label}</label>
      <Textarea
        id={id}
        value={value}
        disabled={disabled}
        onChange={(event) => onChange(event.target.value)}
      />
    </div>
  );
}
