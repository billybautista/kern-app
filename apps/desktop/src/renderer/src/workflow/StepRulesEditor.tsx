import { Plus, X } from "lucide-react";
import { useState } from "react";
import { Button, Input } from "ui";
import { useI18n } from "../i18n";

/**
 * The rules of one step as a list: each one edited on its own line, removed
 * with its button, and a new one added at the end. A rule is trimmed only when
 * it is committed (Enter or leaving the field), never while it is typed.
 */
export function StepRulesEditor({
  rules,
  onChange,
  disabled,
  stepName,
}: {
  rules: readonly string[];
  onChange: (rules: string[]) => void;
  disabled?: boolean | undefined;
  /** Names the fields for screen readers. */
  stepName: string;
}) {
  const { t } = useI18n();
  const [editing, setEditing] = useState<{
    index: number;
    text: string;
  } | null>(null);
  const [adding, setAdding] = useState("");

  const commitEdit = () => {
    if (editing === null) {
      return;
    }
    const text = editing.text.trim();
    const next = [...rules];
    // Rules are kept unique: one edited into another's text merges with it.
    if (
      text === "" ||
      rules.some((rule, at) => at !== editing.index && rule === text)
    ) {
      next.splice(editing.index, 1);
    } else {
      next[editing.index] = text;
    }
    setEditing(null);
    if (next.join("\n") !== rules.join("\n")) {
      onChange(next);
    }
  };
  const commitAdd = () => {
    const text = adding.trim();
    if (text === "") {
      return;
    }
    setAdding("");
    if (!rules.includes(text)) {
      onChange([...rules, text]);
    }
  };

  return (
    <div
      data-testid="step-rules-editor"
      className="flex flex-col gap-[var(--kern-space-1)]"
    >
      {rules.length > 0 ? (
        <ol className="flex flex-col gap-[var(--kern-space-1)]">
          {rules.map((rule, index) => (
            <li
              key={rule}
              data-testid="step-rule"
              className="flex items-center gap-[var(--kern-space-1)]"
            >
              <Input
                aria-label={t("workflow.rules.editAria", {
                  step: stepName,
                  index: index + 1,
                })}
                value={editing?.index === index ? editing.text : rule}
                disabled={disabled}
                onFocus={() => setEditing({ index, text: rule })}
                onChange={(event) =>
                  setEditing({ index, text: event.target.value })
                }
                onBlur={commitEdit}
                onKeyDown={(event) => {
                  if (event.key === "Enter") {
                    event.preventDefault();
                    event.currentTarget.blur();
                  } else if (event.key === "Escape") {
                    setEditing(null);
                    event.currentTarget.blur();
                  }
                }}
              />
              <Button
                size="sm"
                variant="ghost"
                aria-label={t("workflow.rules.removeAria", {
                  step: stepName,
                  index: index + 1,
                })}
                disabled={disabled}
                onClick={() => onChange(rules.filter((_, at) => at !== index))}
              >
                <X aria-hidden size={14} strokeWidth={1.75} />
              </Button>
            </li>
          ))}
        </ol>
      ) : null}
      <div className="flex items-center gap-[var(--kern-space-1)]">
        <Input
          data-testid="step-rule-new"
          aria-label={t("workflow.rules.addAria", { step: stepName })}
          placeholder={t("workflow.rules.addPlaceholder")}
          value={adding}
          disabled={disabled}
          onChange={(event) => setAdding(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter") {
              event.preventDefault();
              commitAdd();
            }
          }}
        />
        <Button
          size="sm"
          variant="secondary"
          data-testid="step-rule-add"
          disabled={disabled || adding.trim() === ""}
          onClick={commitAdd}
        >
          <Plus aria-hidden size={14} strokeWidth={1.75} />
          {t("workflow.rules.add")}
        </Button>
      </div>
    </div>
  );
}
