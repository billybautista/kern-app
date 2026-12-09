import type { FeatureTaskInfo, HumanTaskItem, ProviderInfo } from "protocol-ts";
import { useState } from "react";
import { Badge, Button } from "ui";
import { MarkdownMessage } from "../chat/MarkdownMessage";
import { useI18n } from "../i18n";
import { useProviders } from "../kernd-data";
import { type PlanRepoView, parsePlanView } from "./follow-model";
import { TaskModelControl } from "./TaskModelControl";
import { AnswerField, optionNeedsReason, optionNeedsText } from "./task-fields";
import { plannedTaskKey, plannedTaskLookup } from "./task-models";
import type { FeatureActions } from "./use-feature-actions";
import { usePlannedTasks } from "./use-planned-tasks";

function ItemList({ title, items }: { title: string; items: string[] }) {
  if (items.length === 0) {
    return null;
  }
  return (
    <div className="flex flex-col gap-[var(--kern-space-1)]">
      <h5 className="text-[length:var(--kern-font-size-xs)] font-medium text-[var(--kern-color-text-muted)]">
        {title}
      </h5>
      <ul className="list-disc pl-[var(--kern-space-5)] text-[length:var(--kern-font-size-sm)]">
        {items.map((item) => (
          <li key={item}>{item}</li>
        ))}
      </ul>
    </div>
  );
}

function PlanTasks({
  repo,
  tasks,
  planned,
  providers,
  actions,
  onChanged,
}: {
  repo: string;
  tasks: PlanRepoView["tasks"];
  planned: ReadonlyMap<string, FeatureTaskInfo>;
  providers: ProviderInfo[];
  actions: FeatureActions;
  onChanged: (task: FeatureTaskInfo) => void;
}) {
  const { t } = useI18n();
  if (tasks.length === 0) {
    return null;
  }
  return (
    <div className="flex flex-col gap-[var(--kern-space-1)]">
      <h5 className="text-[length:var(--kern-font-size-xs)] font-medium text-[var(--kern-color-text-muted)]">
        {t("task.plan.tasks")}
      </h5>
      <ol
        data-testid="plan-tasks"
        className="flex flex-col gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)]"
      >
        {tasks.map((task) => {
          const info = planned.get(plannedTaskKey(repo, task.id));
          return (
            <li
              key={task.id}
              data-testid="plan-task"
              className="flex flex-col gap-[var(--kern-space-1)]"
            >
              <span className="flex flex-wrap items-center gap-[var(--kern-space-2)]">
                <span className="font-medium">{task.title}</span>
                {task.size !== "normal" ? (
                  <Badge
                    tone={task.size === "delicate" ? "warning" : "neutral"}
                  >
                    {t(
                      task.size === "delicate"
                        ? "task.plan.taskSize.delicate"
                        : "task.plan.taskSize.small",
                    )}
                  </Badge>
                ) : null}
              </span>
              {info === undefined ? null : (
                <TaskModelControl
                  task={info}
                  providers={providers}
                  actions={actions}
                  onChanged={onChanged}
                />
              )}
              {task.files.length > 0 ? (
                <span className="text-[var(--kern-color-text-muted)]">
                  {t("task.plan.files")}: {task.files.join(", ")}
                </span>
              ) : null}
              {task.criteria.length > 0 ? (
                <span className="text-[var(--kern-color-text-muted)]">
                  {t("task.plan.criteria")}: {task.criteria.join(", ")}
                </span>
              ) : null}
            </li>
          );
        })}
      </ol>
    </div>
  );
}

export function PlanApprovalCard({
  task,
  actions,
}: {
  task: HumanTaskItem;
  actions: FeatureActions;
}) {
  const { t } = useI18n();
  const [text, setText] = useState("");
  const plan = parsePlanView(task.instructionsMd);
  const providers = useProviders().data ?? [];
  const planned = usePlannedTasks(task.featureId);
  const lookup =
    plan === null
      ? new Map<string, FeatureTaskInfo>()
      : plannedTaskLookup(plan, planned.tasks);
  const disabled = actions.busy !== null;
  const trimmed = text.trim();

  return (
    <>
      {plan === null ? (
        <MarkdownMessage text={task.instructionsMd} />
      ) : (
        <div
          data-testid="plan-view"
          className="flex flex-col gap-[var(--kern-space-3)]"
        >
          {plan.intro.length > 0 ? <MarkdownMessage text={plan.intro} /> : null}
          {plan.repos.map((repo) => (
            <section
              key={repo.repo}
              data-testid="plan-repo"
              className="flex flex-col gap-[var(--kern-space-2)] rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)] p-[var(--kern-space-3)]"
            >
              <h4 className="font-medium">{repo.repo}</h4>
              <ItemList title={t("task.plan.steps")} items={repo.steps} />
              <PlanTasks
                repo={repo.repo}
                tasks={repo.tasks}
                planned={lookup}
                providers={providers}
                actions={actions}
                onChanged={planned.replace}
              />
              <ItemList title={t("task.plan.files")} items={repo.likelyFiles} />
              <ItemList title={t("task.plan.risks")} items={repo.risks} />
            </section>
          ))}
        </div>
      )}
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
            variant={
              optionNeedsReason(option.id)
                ? "danger"
                : optionNeedsText(option.id)
                  ? "secondary"
                  : "primary"
            }
            data-testid="task-option"
            data-option-id={option.id}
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
      </div>
    </>
  );
}
