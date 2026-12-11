import { Plus, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { useI18n } from "../i18n";

const FIELD =
  "field-sizing-content min-h-10 w-full flex-1 resize-none bg-transparent px-[var(--kern-space-2)] py-[var(--kern-space-2)] text-[length:var(--kern-font-size-md)] leading-snug text-[var(--kern-color-text)] outline-none placeholder:text-[var(--kern-color-text-muted)] disabled:cursor-not-allowed";

function settled(rows: readonly string[]): string[] {
  return [
    ...new Set(rows.map((row) => row.trim()).filter((row) => row !== "")),
  ];
}

/**
 * The rules of a step as inputs: one per rule, always one empty at the end to
 * write the next, and a button below that opens another. Empty inputs are not
 * rules; they are left out of what is reported.
 */
export function RuleInputsEditor({
  rules,
  onChange,
  disabled = false,
  stepName,
}: {
  rules: readonly string[];
  onChange: (rules: string[]) => void;
  disabled?: boolean | undefined;
  /** Names the fields for screen readers. */
  stepName: string;
}) {
  const { t } = useI18n();
  const [rows, setRows] = useState<string[]>(() =>
    rules.length > 0 ? [...rules, ""] : [""],
  );
  const [focusAt, setFocusAt] = useState<number | null>(null);
  const fields = useRef<(HTMLTextAreaElement | null)[]>([]);

  // The rules changed from outside (discarded, reset, applied): follow them.
  useEffect(() => {
    if (settled(rows).join("\n") !== rules.join("\n")) {
      setRows(rules.length > 0 ? [...rules, ""] : [""]);
    }
  }, [rules, rows]);

  useEffect(() => {
    if (focusAt !== null) {
      fields.current[focusAt]?.focus();
      setFocusAt(null);
    }
  }, [focusAt]);

  const update = (next: string[]) => {
    setRows(next);
    onChange(settled(next));
  };
  const lastIndex = rows.length - 1;

  return (
    <div
      data-testid="step-rules-editor"
      className="flex flex-col gap-[var(--kern-space-2)]"
    >
      {rows.map((row, index) => (
        <div
          // Inputs have no id of their own: the position is the identity.
          // biome-ignore lint/suspicious/noArrayIndexKey: see above
          key={index}
          data-testid="step-rule"
          className="group flex items-start gap-[var(--kern-space-1)] rounded-[var(--kern-radius-md)] bg-[var(--kern-color-surface)] px-[var(--kern-space-2)] focus-within:ring-1 focus-within:ring-[var(--kern-color-accent-text)]"
        >
          <textarea
            ref={(node) => {
              fields.current[index] = node;
            }}
            rows={1}
            value={row}
            disabled={disabled}
            data-testid={
              index === lastIndex && row === "" ? "step-rule-new" : undefined
            }
            aria-label={t("workflow.rules.editAria", {
              step: stepName,
              index: index + 1,
            })}
            placeholder={t("workflow.rules.addPlaceholder")}
            className={FIELD}
            onChange={(event) =>
              update(
                rows.map((value, at) =>
                  at === index ? event.target.value : value,
                ),
              )
            }
            onKeyDown={(event) => {
              if (event.key !== "Enter" || event.shiftKey) {
                return;
              }
              event.preventDefault();
              if (row.trim() === "") {
                return;
              }
              // Enter on the last one opens the next, ready to type.
              if (index === lastIndex) {
                setRows([...rows, ""]);
              }
              setFocusAt(index + 1);
            }}
          />
          {rows.length > 1 && !disabled ? (
            <button
              type="button"
              aria-label={t("workflow.rules.removeAria", {
                step: stepName,
                index: index + 1,
              })}
              onClick={() => update(rows.filter((_, at) => at !== index))}
              className="kern-focus-ring mt-1 flex size-8 shrink-0 cursor-pointer items-center justify-center rounded-[var(--kern-radius-full)] text-[var(--kern-color-text-muted)] opacity-0 hover:text-[var(--kern-color-text)] focus-visible:opacity-100 group-focus-within:opacity-100 group-hover:opacity-100"
            >
              <X aria-hidden size={14} strokeWidth={1.75} />
            </button>
          ) : null}
        </div>
      ))}
      {!disabled ? (
        <button
          type="button"
          data-testid="step-rule-add"
          onClick={() => {
            setRows([...rows, ""]);
            setFocusAt(rows.length);
          }}
          className="kern-focus-ring flex h-11 w-full cursor-pointer items-center justify-center gap-[var(--kern-space-2)] rounded-[var(--kern-radius-md)] border border-dashed border-[var(--kern-color-border-strong)] text-[length:var(--kern-font-size-md)] text-[var(--kern-color-text-muted)] transition-colors hover:text-[var(--kern-color-text)]"
        >
          <Plus aria-hidden size={14} strokeWidth={1.75} />
          {t("workflow.rules.addRule")}
        </button>
      ) : null}
    </div>
  );
}
