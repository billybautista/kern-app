import type { FeatureTaskInfo, ProviderInfo } from "protocol-ts";
import { useState } from "react";
import { Button } from "ui";
import { useI18n } from "../i18n";
import { ProviderModelPicker } from "./ProviderModelPicker";
import { modelName, providerName, taskModelEditable } from "./task-models";
import type { FeatureActions } from "./use-feature-actions";

export interface TaskModelControlProps {
  task: FeatureTaskInfo;
  providers: readonly ProviderInfo[];
  actions: FeatureActions;
  /** The task waits for a usage limit: a change applies at once. */
  waitingForLimit?: boolean;
  onChanged?: ((task: FeatureTaskInfo) => void) | undefined;
}

/**
 * What a task will use, with a way to change it until the task finishes. The
 * model is a footnote of the task: the picker stays closed until asked for.
 */
export function TaskModelControl({
  task,
  providers,
  actions,
  waitingForLimit = false,
  onChanged,
}: TaskModelControlProps) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const provider = task.provider ?? "";
  if (provider.length === 0) {
    return null;
  }
  const editable = taskModelEditable(task);
  const model =
    modelName(providers, provider, task.model) ?? t("task.model.defaultModel");
  const busy = actions.busy !== null;

  async function choose(
    choice: Parameters<FeatureActions["setTaskModel"]>[1],
  ): Promise<void> {
    const result = await actions.setTaskModel(task, choice);
    if (result !== null) {
      onChanged?.(result.task);
    }
  }

  return (
    <div
      data-testid="task-model"
      className="flex flex-col gap-[var(--kern-space-1)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]"
    >
      <span className="flex flex-wrap items-center gap-x-[var(--kern-space-2)]">
        <span data-testid="task-model-summary">
          {providerName(providers, provider)} · {model}
        </span>
        {task.modelChosen === true ? (
          <span>({t("task.model.chosen")})</span>
        ) : null}
        {editable ? (
          <Button
            size="sm"
            variant="ghost"
            data-testid="task-model-toggle"
            aria-expanded={open}
            aria-label={t("task.model.changeFor", { title: task.title })}
            onClick={() => setOpen((value) => !value)}
          >
            {open ? t("task.model.done") : t("task.model.change")}
          </Button>
        ) : null}
      </span>
      {editable && open ? (
        <div className="flex flex-col gap-[var(--kern-space-2)]">
          <div className="flex flex-wrap items-center gap-[var(--kern-space-2)]">
            <ProviderModelPicker
              value={{ provider, model: task.model ?? "" }}
              providers={providers}
              disabled={busy}
              compact
              providerAriaLabel={t("task.model.provider", {
                title: task.title,
              })}
              modelAriaLabel={t("task.model.model", { title: task.title })}
              onChange={(choice) => void choose(choice)}
            />
            {task.modelChosen === true ? (
              <Button
                size="sm"
                variant="ghost"
                data-testid="task-model-reset"
                disabled={busy}
                onClick={() => void choose(null)}
              >
                {t("task.model.reset")}
              </Button>
            ) : null}
          </div>
          {task.status === "running" && !waitingForLimit ? (
            <p data-testid="task-model-next-attempt">
              {t("task.model.nextAttempt")}
            </p>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
